//! 线路的真实运行状态。
//!
//! 每一项都有明确出处:「正在应答」来自 [`activity`] 登记表,「最近应答 / 切换」来自请求
//! 日志,「预计使用」由真正的选路函数算出。没有依据就返回空,由界面显示「未知」。

use std::collections::HashMap;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::errors::AppError;
use crate::gateway::activity::{self, ActiveRequest};
use crate::gateway::budget::{self, BudgetDecision};
use crate::gateway::provider_selector::{self, RequestAnalysis, RoutingConditions};
use crate::models::provider::Provider;
use crate::models::request_log::{FailureKind, ProviderFailure, RequestSummary};
use crate::models::route_profile::{RouteProfileProviderView, RouteProfileView};
use crate::storage;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum MemberState {
    /// 最近一次真实请求成功。
    Healthy,
    /// 没有真实请求记录,不能断言可用。
    Unknown,
    CoolingDown,
    /// 最近一次真实请求失败,但还没进入冷却。
    Failing,
    MissingCredential,
    /// 在这条线路里被停用。
    DisabledInLine,
    /// 供应商整体被停用。
    ProviderDisabled,
    /// 分流条件无法解析,选路时会跳过它。
    InvalidConditions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct LineMember {
    pub provider_id: String,
    pub provider_name: String,
    pub position: i64,
    pub state: MemberState,
    pub cooldown_until: Option<String>,
    pub last_success_at: Option<String>,
    pub last_failure: Option<ProviderFailure>,
    pub model_override: Option<String>,
    pub routing_conditions: Option<String>,
}

/// 预计使用的供应商为什么不是配置的首选。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ExpectedReason {
    Preferred,
    /// 按最便宜 / 最快排序,没有固定首选。
    Strategy,
    PreferredDisabled,
    PreferredCoolingDown,
    /// 首选带分流条件,普通请求不满足。
    PreferredConditional,
    PreferredNotInLine,
    /// 没有设置首选,用排在最前的。
    NoPreference,
    /// 超出预算,强制用最便宜的。
    BudgetCheapest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct ExpectedProvider {
    pub provider_id: String,
    pub provider_name: String,
    pub model: String,
    pub reason: ExpectedReason,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct LineStatus {
    pub profile: RouteProfileView,
    /// 网关当前是否真的使用这个方案(同协议下只有默认且启用的生效)。
    pub is_effective: bool,
    pub preferred_provider_id: Option<String>,
    /// 下一条普通文字请求预计走谁;生效方案才有。
    pub expected: Option<ExpectedProvider>,
    /// 现在发请求会直接失败的原因码,如线路为空。
    pub blocked_code: Option<String>,
    /// 有分流条件时,不同请求可能走不同供应商。
    pub has_conditions: bool,
    pub members: Vec<LineMember>,
    /// 正在处理的请求及各自的实际供应商。
    pub active: Vec<ActiveRequest>,
    /// 最近一次成功应答。
    pub last_answer: Option<RequestSummary>,
    /// 最近一次发生过自动切换的请求。
    pub last_switch: Option<RequestSummary>,
    /// 最近一次最终失败的请求(不含用户取消)。
    pub last_failure: Option<RequestSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum BudgetState {
    Normal,
    Blocking,
    ForcingCheapest,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct LineOverview {
    pub lines: Vec<LineStatus>,
    pub budget: BudgetState,
    /// 没有归属到任何方案的进行中请求(选路之前,或走全局备用)。
    pub unassigned_active: Vec<ActiveRequest>,
}

fn is_cooling(until: Option<&str>) -> bool {
    until
        .and_then(|u| chrono::DateTime::parse_from_rfc3339(u).ok())
        .is_some_and(|u| u > chrono::Utc::now())
}

fn has_credential(provider: &Provider) -> bool {
    crate::providers::adapter::ProviderConfig::from_provider(provider).is_ok()
}

fn member_state(
    member: &RouteProfileProviderView,
    provider: Option<&Provider>,
    last_success: Option<&str>,
    last_failure: Option<&ProviderFailure>,
) -> MemberState {
    if !member.enabled {
        return MemberState::DisabledInLine;
    }
    let Some(provider) = provider.filter(|p| p.enabled) else {
        return MemberState::ProviderDisabled;
    };
    if !has_credential(provider) {
        return MemberState::MissingCredential;
    }
    if member
        .routing_conditions
        .as_deref()
        .is_some_and(|raw| serde_json::from_str::<RoutingConditions>(raw).is_err())
    {
        return MemberState::InvalidConditions;
    }
    if is_cooling(member.cooldown_until.as_deref()) {
        return MemberState::CoolingDown;
    }
    match (last_success, last_failure) {
        (None, None) => MemberState::Unknown,
        (Some(success), Some(failure)) if failure.at.as_str() > success => failing(failure),
        (Some(_), _) => MemberState::Healthy,
        (None, Some(failure)) => failing(failure),
    }
}

/// 请求本身有问题(参数不合法)不能算供应商故障。
fn failing(failure: &ProviderFailure) -> MemberState {
    match failure.kind {
        FailureKind::InvalidRequest | FailureKind::Budget | FailureKind::NoRoute => {
            MemberState::Unknown
        }
        _ => MemberState::Failing,
    }
}

fn preferred_id(
    profile: &RouteProfileView,
    members: &[RouteProfileProviderView],
    global_active: Option<&str>,
) -> Option<String> {
    if profile.mode == "manual" {
        return profile
            .active_provider_id
            .clone()
            .or_else(|| global_active.map(str::to_string));
    }
    if profile.selection_strategy != "priority" {
        return None;
    }
    members.first().map(|m| m.provider_id.clone())
}

fn expected_reason(
    profile: &RouteProfileView,
    preferred: Option<&str>,
    expected_id: &str,
    members: &[LineMember],
    forced_cheapest: bool,
) -> ExpectedReason {
    if forced_cheapest {
        return ExpectedReason::BudgetCheapest;
    }
    if preferred == Some(expected_id) {
        return ExpectedReason::Preferred;
    }
    let Some(preferred) = preferred else {
        return if profile.mode == "manual" {
            ExpectedReason::NoPreference
        } else {
            ExpectedReason::Strategy
        };
    };
    match members
        .iter()
        .find(|m| m.provider_id == preferred)
        .map(|m| m.state)
    {
        None => ExpectedReason::PreferredNotInLine,
        Some(MemberState::DisabledInLine | MemberState::ProviderDisabled) => {
            ExpectedReason::PreferredDisabled
        }
        Some(MemberState::CoolingDown) => ExpectedReason::PreferredCoolingDown,
        Some(_) => ExpectedReason::PreferredConditional,
    }
}

/// 没有图片、没有工具的短文本请求:界面上「下一条请求预计走谁」的参照。
fn plain_request() -> RequestAnalysis {
    RequestAnalysis {
        input_char_count: 0,
        has_images: false,
        has_tools: false,
        tool_count: 0,
        system_text: String::new(),
        message_count: 1,
    }
}

pub fn overview(conn: &Connection) -> Result<LineOverview, AppError> {
    let decision = budget::evaluate_from_conn(conn)?;
    let force_cheapest = matches!(decision, BudgetDecision::ForceCheapest { .. });
    let providers: HashMap<String, Provider> = storage::providers::list_all(conn)?
        .into_iter()
        .map(|p| (p.id.clone(), p))
        .collect();
    let global_active = storage::gateway_settings::get(conn)?.active_provider_id;
    let mut active = activity::active_requests();
    let mut lines = Vec::new();

    for profile in storage::route_profiles::list_all(conn)? {
        let members = storage::route_profiles::list_providers(conn, &profile.id)?;
        let effective =
            storage::route_profiles::get_default_for_protocol(conn, &profile.input_protocol)?;
        let is_effective = effective.is_some_and(|p| p.id == profile.id);

        let mut views = Vec::with_capacity(members.len());
        for (index, member) in members.iter().enumerate() {
            let last = storage::request_logs::provider_last_results(
                conn,
                &member.provider_id,
                &member.provider_name,
            )?;
            views.push(LineMember {
                provider_id: member.provider_id.clone(),
                provider_name: member.provider_name.clone(),
                position: index as i64 + 1,
                state: member_state(
                    member,
                    providers.get(&member.provider_id),
                    last.last_success_at.as_deref(),
                    last.last_failure.as_ref(),
                ),
                cooldown_until: member
                    .cooldown_until
                    .clone()
                    .filter(|until| is_cooling(Some(until))),
                last_success_at: last.last_success_at,
                last_failure: last.last_failure,
                model_override: member.model_override.clone(),
                routing_conditions: member.routing_conditions.clone(),
            });
        }

        let preferred = preferred_id(&profile, &members, global_active.as_deref());
        let (expected, blocked_code) = if !is_effective {
            (None, None)
        } else {
            let selected = provider_selector::select_for_failover_with_conn(
                conn,
                &profile.input_protocol,
                None,
                Some(&plain_request()),
            )
            .and_then(|mut selection| {
                if force_cheapest {
                    budget::apply_force_cheapest_with_conn(conn, &mut selection)?;
                }
                Ok(selection)
            });
            match selected {
                Ok(s) => (
                    Some(ExpectedProvider {
                        reason: expected_reason(
                            &profile,
                            preferred.as_deref(),
                            &s.provider.id,
                            &views,
                            force_cheapest,
                        ),
                        provider_id: s.provider.id,
                        provider_name: s.provider.name,
                        model: s.model,
                    }),
                    None,
                ),
                Err(e) => (None, Some(e.code)),
            }
        };

        let (mine, rest): (Vec<_>, Vec<_>) = active
            .into_iter()
            .partition(|r| r.route_profile_id.as_deref() == Some(profile.id.as_str()));
        active = rest;

        let latest =
            |cond: &str| storage::request_logs::latest_for_profile(conn, &profile.id, cond);
        lines.push(LineStatus {
            is_effective,
            preferred_provider_id: preferred,
            expected,
            blocked_code,
            has_conditions: members.iter().any(|m| m.routing_conditions.is_some()),
            members: views,
            active: mine,
            last_answer: latest("status_code >= 200 AND status_code < 300")?,
            last_switch: latest("attempt_index > 1")?,
            last_failure: latest("status_code >= 400 AND status_code != 499")?,
            profile,
        });
    }

    Ok(LineOverview {
        lines,
        budget: match decision {
            BudgetDecision::Allow => BudgetState::Normal,
            BudgetDecision::Block { .. } => BudgetState::Blocking,
            BudgetDecision::ForceCheapest { .. } => BudgetState::ForcingCheapest,
        },
        unassigned_active: active,
    })
}
