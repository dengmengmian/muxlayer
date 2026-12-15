//! 线路首选:谁先接没有附加条件的请求。
//!
//! 手动模式看 `active_provider_id`,故障转移模式看成员顺序——两处都能决定「先向谁付费」。
//! 这里把两者收成一个口径,并让每次改动都先预览、再带版本执行,不静默换供应商。

use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};

use crate::errors::{codes, AppError};
use crate::models::provider::Provider;
use crate::models::route_profile::{
    AddProviderToRouteInput, ProviderDeleteImpact, RouteDeleteImpact, RouteMemberBrief,
    RouteNotInEffectReason, RoutePrimaryChange, RouteProfile, RouteProfileProviderView,
    RouteProfileVersion, RouteProfileView,
};
use crate::storage::{gateway_settings, providers, route_profiles};

const MODE_MANUAL: &str = "manual";
const STRATEGY_PRIORITY: &str = "priority";

/// 一条线路的完整配置快照。
struct Route {
    profile: RouteProfile,
    members: Vec<RouteProfileProviderView>,
    global_fallback: Option<String>,
}

impl Route {
    fn load(conn: &Connection, profile_id: &str) -> Result<Self, AppError> {
        Ok(Self {
            profile: route_profiles::get_by_id(conn, profile_id)?,
            members: route_profiles::list_providers(conn, profile_id)?,
            global_fallback: gateway_settings::get(conn)?.active_provider_id,
        })
    }

    fn load_all(conn: &Connection) -> Result<Vec<Self>, AppError> {
        let mut stmt =
            conn.prepare("SELECT id FROM route_profiles ORDER BY is_default DESC, created_at ASC")?;
        let ids = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        ids.iter().map(|id| Self::load(conn, id)).collect()
    }

    fn member(&self, provider_id: &str) -> Option<&RouteProfileProviderView> {
        self.members.iter().find(|m| m.provider_id == provider_id)
    }

    fn decided_by_strategy(&self) -> bool {
        self.profile.mode != MODE_MANUAL && self.profile.selection_strategy != STRATEGY_PRIORITY
    }

    fn primary(&self) -> Option<String> {
        if self.members.is_empty() || self.decided_by_strategy() {
            return None;
        }
        if self.profile.mode != MODE_MANUAL {
            return self
                .members
                .iter()
                .find(|m| m.enabled && !has_conditions(m))
                .map(|m| m.provider_id.clone());
        }
        if let Some(chosen) = &self.profile.active_provider_id {
            return Some(chosen.clone());
        }
        // 没有自己的首选:跟随全局备用,否则用第一个成员(与网关选路一致)。
        self.global_fallback
            .as_deref()
            .and_then(|id| self.member(id))
            .or_else(|| self.members.iter().find(|m| m.enabled))
            .map(|m| m.provider_id.clone())
    }

    /// 配置内容的指纹。成员改动不会更新 `updated_at`,时间戳也可能同毫秒,所以按内容算。
    /// 只含配置,不含冷却等运行状态——后者随时在变,不该让用户的修改被拒。
    fn version(&self) -> String {
        let members: Vec<_> = self
            .members
            .iter()
            .map(|m| {
                serde_json::json!([
                    m.provider_id,
                    m.priority,
                    m.enabled,
                    m.model_override,
                    m.cooldown_seconds,
                    m.failover_on_status_codes,
                    m.failover_on_error_keywords,
                    m.routing_conditions,
                ])
            })
            .collect();
        let p = &self.profile;
        let follows_global = p.active_provider_id.is_none();
        let content = serde_json::json!([
            p.name,
            p.mode,
            p.selection_strategy,
            p.active_provider_id,
            p.enabled,
            p.is_default,
            follows_global.then_some(&self.global_fallback),
            members,
        ]);
        format!("{:x}", Sha256::digest(content.to_string().as_bytes()))[..16].to_string()
    }

    fn not_in_effect_reason(&self) -> Option<RouteNotInEffectReason> {
        if !self.profile.enabled {
            Some(RouteNotInEffectReason::Disabled)
        } else if !self.profile.is_default {
            Some(RouteNotInEffectReason::NotDefault)
        } else if self.members.is_empty() {
            Some(RouteNotInEffectReason::NoMembers)
        } else {
            None
        }
    }

    fn into_view(self, conn: &Connection) -> Result<RouteProfileView, AppError> {
        let primary_provider_id = self.primary();
        let reason = self.not_in_effect_reason();
        let version = self.version();
        let p = self.profile;
        Ok(RouteProfileView {
            active_provider_name: name_of(conn, p.active_provider_id.as_deref())?,
            primary_provider_name: name_of(conn, primary_provider_id.as_deref())?,
            primary_provider_id,
            in_effect: reason.is_none(),
            not_in_effect_reason: reason,
            version,
            providers_count: self.members.len() as i64,
            id: p.id,
            name: p.name,
            input_protocol: p.input_protocol,
            mode: p.mode,
            selection_strategy: p.selection_strategy,
            active_provider_id: p.active_provider_id,
            enabled: p.enabled,
            is_default: p.is_default,
            created_at: p.created_at,
            updated_at: p.updated_at,
        })
    }
}

fn has_conditions(member: &RouteProfileProviderView) -> bool {
    member
        .routing_conditions
        .as_deref()
        .is_some_and(|raw| !matches!(raw.trim(), "" | "{}" | "null"))
}

fn name_of(conn: &Connection, provider_id: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(id) = provider_id else {
        return Ok(None);
    };
    Ok(find_provider(conn, id)?.map(|p| p.name))
}

fn find_provider(conn: &Connection, id: &str) -> Result<Option<Provider>, AppError> {
    match providers::get_by_id(conn, id) {
        Ok(provider) => Ok(Some(provider)),
        Err(e) if e.code == "NOT_FOUND" => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn view(conn: &Connection, profile_id: &str) -> Result<RouteProfileView, AppError> {
    Route::load(conn, profile_id)?.into_view(conn)
}

pub fn view_all(conn: &Connection) -> Result<Vec<RouteProfileView>, AppError> {
    Route::load_all(conn)?
        .into_iter()
        .map(|route| route.into_view(conn))
        .collect()
}

pub fn primary_of(conn: &Connection, profile_id: &str) -> Result<Option<String>, AppError> {
    Ok(Route::load(conn, profile_id)?.primary())
}

pub fn version_of(conn: &Connection, profile_id: &str) -> Result<String, AppError> {
    Ok(Route::load(conn, profile_id)?.version())
}

/// 版本对不上就拒绝。`expected = None` 表示调用方没有做版本检查。
pub fn check_version(
    conn: &Connection,
    profile_id: &str,
    expected: Option<&str>,
) -> Result<(), AppError> {
    let Some(expected) = expected else {
        return Ok(());
    };
    if version_of(conn, profile_id)? == expected {
        return Ok(());
    }
    Err(AppError::new(
        codes::ROUTE_PROFILE_VERSION_CONFLICT,
        "The route was changed after it was loaded",
    )
    .with_detail(profile_id.to_string())
    .with_suggestion("Reload the route and try again."))
}

/// 版本检查与修改放在同一个事务里。
pub fn with_version<T>(
    conn: &Connection,
    profile_id: &str,
    expected: Option<&str>,
    change: impl FnOnce(&Connection) -> Result<T, AppError>,
) -> Result<T, AppError> {
    route_profiles::in_savepoint(conn, |c| {
        check_version(c, profile_id, expected)?;
        change(c)
    })
}

/// 预览把 `provider_id` 设为首选的影响。`profile_ids` 为空表示全部线路。
pub fn preview_change(
    conn: &Connection,
    provider_id: &str,
    profile_ids: &[String],
) -> Result<Vec<RoutePrimaryChange>, AppError> {
    let target = providers::get_by_id(conn, provider_id)?;
    let routes = if profile_ids.is_empty() {
        Route::load_all(conn)?
    } else {
        profile_ids
            .iter()
            .map(|id| Route::load(conn, id))
            .collect::<Result<Vec<_>, _>>()?
    };
    routes
        .iter()
        .map(|route| describe_change(conn, route, &target))
        .collect()
}

fn describe_change(
    conn: &Connection,
    route: &Route,
    target: &Provider,
) -> Result<RoutePrimaryChange, AppError> {
    let from_provider_id = route.primary();
    let from = match from_provider_id.as_deref() {
        Some(id) => find_provider(conn, id)?,
        None => None,
    };
    let member = route.member(&target.id);
    let clears_conditions = member.is_some_and(has_conditions);
    let usable_member = member.is_some_and(|m| m.enabled) && !clears_conditions;
    Ok(RoutePrimaryChange {
        profile_id: route.profile.id.clone(),
        profile_name: route.profile.name.clone(),
        input_protocol: route.profile.input_protocol.clone(),
        is_default: route.profile.is_default,
        in_effect: route.not_in_effect_reason().is_none(),
        mode: route.profile.mode.clone(),
        version: route.version(),
        changed: from_provider_id.as_deref() != Some(&target.id) || !usable_member,
        from_provider_id,
        from_provider_name: from.as_ref().map(|p| p.name.clone()),
        from_availability: from.as_ref().map(Provider::availability),
        to_provider_id: target.id.clone(),
        to_provider_name: target.name.clone(),
        to_availability: target.availability(),
        joins_route: member.is_none(),
        clears_conditions,
        blocked_code: blocked_code(route, target).map(String::from),
    })
}

fn blocked_code(route: &Route, target: &Provider) -> Option<&'static str> {
    if !target.enabled {
        Some(codes::PROVIDER_DISABLED)
    } else if route.decided_by_strategy() {
        Some(codes::ROUTE_PRIMARY_DECIDED_BY_STRATEGY)
    } else {
        None
    }
}

/// 按预览结果执行。任何一条线路的版本变了或不能设置,整批都不生效。
pub fn apply_change(
    conn: &Connection,
    provider_id: &str,
    targets: &[RouteProfileVersion],
) -> Result<Vec<RouteProfileView>, AppError> {
    if targets.is_empty() {
        return Err(AppError::validation("No route selected"));
    }
    route_profiles::in_savepoint(conn, |c| {
        for target in targets {
            check_version(c, &target.profile_id, Some(&target.version))?;
        }
        targets
            .iter()
            .map(|target| {
                set_primary(c, &target.profile_id, provider_id)?;
                view(c, &target.profile_id)
            })
            .collect()
    })
}

/// 把供应商设为线路首选:不在线路里则加入,同时更新手动指定和成员顺序,
/// 这样切换模式后首选不变。
pub fn set_primary(conn: &Connection, profile_id: &str, provider_id: &str) -> Result<(), AppError> {
    let target = providers::get_by_id(conn, provider_id)?;
    let route = Route::load(conn, profile_id)?;
    if let Some(code) = blocked_code(&route, &target) {
        return Err(AppError::new(
            code,
            match code {
                codes::PROVIDER_DISABLED => "The provider is disabled",
                _ => "This route picks providers by cost or speed, so it has no fixed primary",
            },
        )
        .with_detail(profile_id.to_string()));
    }
    route_profiles::in_savepoint(conn, |c| {
        if route.member(provider_id).is_none() {
            route_profiles::add_provider(
                c,
                profile_id,
                provider_id,
                AddProviderToRouteInput::default(),
            )?;
        }
        c.execute(
            "UPDATE route_profile_providers SET enabled = 1, routing_conditions = NULL
             WHERE route_profile_id = ?1 AND provider_id = ?2",
            params![profile_id, provider_id],
        )?;
        route_profiles::set_active_provider(c, profile_id, provider_id)?;
        route_profiles::reorder_providers(c, profile_id, &order_with_first(&route, provider_id))
    })
}

/// 切换模式后恢复原来的首选。原首选带条件或已不在线路里时不强改,以免动到用户的条件。
pub fn keep_primary_after_mode_change(
    conn: &Connection,
    profile_id: &str,
    primary: &str,
) -> Result<(), AppError> {
    let route = Route::load(conn, profile_id)?;
    let movable = route
        .member(primary)
        .is_some_and(|m| m.enabled && !has_conditions(m));
    if !movable || route.decided_by_strategy() {
        return Ok(());
    }
    route_profiles::set_active_provider(conn, profile_id, primary)?;
    route_profiles::reorder_providers(conn, profile_id, &order_with_first(&route, primary))
}

/// 带条件的成员(如「后台任务走本地」)继续排在前面,首选排在其余成员之前。
fn order_with_first(route: &Route, provider_id: &str) -> Vec<String> {
    let others: Vec<_> = route
        .members
        .iter()
        .filter(|m| m.provider_id != provider_id)
        .collect();
    let position = others
        .iter()
        .position(|m| m.enabled && !has_conditions(m))
        .unwrap_or(others.len());
    let mut order: Vec<String> = others.iter().map(|m| m.provider_id.clone()).collect();
    order.insert(position, provider_id.to_string());
    order
}

/// 用户在托盘或命令行里「切换供应商」:改全局备用,并让原本以旧全局备用为首选的
/// 默认线路一起切过去。用户单独指定过首选的线路不动。
pub fn switch_global(conn: &Connection, provider_id: &str) -> Result<Provider, AppError> {
    route_profiles::in_savepoint(conn, |c| {
        let previous = gateway_settings::get(c)?.active_provider_id;
        let following: Vec<String> = Route::load_all(c)?
            .iter()
            .filter(|r| r.profile.is_default && !r.decided_by_strategy())
            .filter(|r| r.members.is_empty() || (previous.is_some() && r.primary() == previous))
            .map(|r| r.profile.id.clone())
            .collect();
        let provider = providers::set_active(c, provider_id)?;
        for profile_id in &following {
            set_primary(c, profile_id, provider_id)?;
        }
        Ok(provider)
    })
}

pub fn delete_impact(
    conn: &Connection,
    provider_id: &str,
) -> Result<ProviderDeleteImpact, AppError> {
    let provider = providers::get_by_id(conn, provider_id)?;
    let routes = Route::load_all(conn)?
        .iter()
        .filter(|r| {
            r.member(provider_id).is_some()
                || r.profile.active_provider_id.as_deref() == Some(provider_id)
        })
        .map(|route| {
            let remaining_members: Vec<_> = route
                .members
                .iter()
                .filter(|m| m.provider_id != provider_id)
                .map(|m| RouteMemberBrief {
                    provider_id: m.provider_id.clone(),
                    provider_name: m.provider_name.clone(),
                })
                .collect();
            let is_primary = route.primary().as_deref() == Some(provider_id);
            RouteDeleteImpact {
                profile_id: route.profile.id.clone(),
                profile_name: route.profile.name.clone(),
                input_protocol: route.profile.input_protocol.clone(),
                in_effect: route.not_in_effect_reason().is_none(),
                version: route.version(),
                is_primary,
                becomes_empty: remaining_members.is_empty(),
                needs_replacement: is_primary && !remaining_members.is_empty(),
                remaining_members,
            }
        })
        .collect();
    Ok(ProviderDeleteImpact {
        provider_id: provider.id,
        provider_name: provider.name,
        is_global_fallback: gateway_settings::get(conn)?.active_provider_id.as_deref()
            == Some(provider_id),
        routes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::provider::{CreateProviderInput, ProviderAvailability, UpdateProviderInput};
    use crate::models::route_profile::{RoutePrimaryReplacement, UpdateRouteProfileInput};

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        conn
    }

    fn provider(conn: &Connection, name: &str) -> String {
        providers::create(
            conn,
            CreateProviderInput {
                name: name.into(),
                provider_type: "openai".into(),
                base_url: "https://api.example.com/v1".into(),
                api_key: Some("sk-test".into()),
                default_model: "m".into(),
                protocol: r#"["openai_chat_completions"]"#.into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id
    }

    fn route(conn: &Connection, protocol: &str) -> String {
        route_profiles::get_default_for_protocol(conn, protocol)
            .unwrap()
            .unwrap()
            .id
    }

    fn members(conn: &Connection, profile_id: &str) -> Vec<String> {
        route_profiles::list_providers(conn, profile_id)
            .unwrap()
            .into_iter()
            .map(|m| m.provider_id)
            .collect()
    }

    fn set_mode(conn: &Connection, profile_id: &str, mode: &str) {
        route_profiles::update(
            conn,
            profile_id,
            UpdateRouteProfileInput {
                mode: Some(mode.into()),
                ..Default::default()
            },
        )
        .unwrap();
    }

    fn versions(changes: &[RoutePrimaryChange]) -> Vec<RouteProfileVersion> {
        changes
            .iter()
            .map(|c| RouteProfileVersion {
                profile_id: c.profile_id.clone(),
                version: c.version.clone(),
            })
            .collect()
    }

    #[test]
    fn batch_primary_is_previewed_then_applied_to_chosen_routes_only() {
        let conn = conn();
        let seed = providers::list_all(&conn).unwrap()[0].id.clone();
        let a = provider(&conn, "A");
        let preview = preview_change(&conn, &a, &[]).unwrap();
        assert_eq!(preview.len(), 3);
        for change in &preview {
            assert_eq!(change.from_provider_id.as_deref(), Some(seed.as_str()));
            assert_eq!(
                change.from_availability,
                Some(ProviderAvailability::MissingCredentials)
            );
            assert!(change.changed && change.joins_route && change.in_effect);
        }
        assert_eq!(members(&conn, &preview[0].profile_id), vec![seed.clone()]);

        let chosen = versions(&preview[..2]);
        let views = apply_change(&conn, &a, &chosen).unwrap();
        assert!(views
            .iter()
            .all(|v| v.primary_provider_id.as_deref() == Some(a.as_str())));
        assert_eq!(
            primary_of(&conn, &preview[2].profile_id).unwrap(),
            Some(seed)
        );
        assert!(!preview_change(&conn, &a, &[]).unwrap()[0].changed);
    }

    #[test]
    fn batch_is_rejected_as_a_whole_when_any_route_changed_after_preview() {
        let conn = conn();
        let a = provider(&conn, "A");
        let b = provider(&conn, "B");
        let preview = preview_change(&conn, &a, &[]).unwrap();
        route_profiles::add_provider(&conn, &preview[2].profile_id, &b, Default::default())
            .unwrap();
        let err = apply_change(&conn, &a, &versions(&preview)).unwrap_err();
        assert_eq!(err.code, codes::ROUTE_PROFILE_VERSION_CONFLICT);
        for change in &preview {
            assert_ne!(
                primary_of(&conn, &change.profile_id).unwrap().as_deref(),
                Some(a.as_str())
            );
        }
        assert!(conn.is_autocommit());
    }

    #[test]
    fn primary_stays_the_same_when_switching_between_manual_and_failover() {
        let conn = conn();
        let a = provider(&conn, "A");
        let id = route(&conn, "openai_responses");
        set_primary(&conn, &id, &a).unwrap();
        for mode in ["failover", "manual", "failover"] {
            set_mode(&conn, &id, mode);
            assert_eq!(
                primary_of(&conn, &id).unwrap().as_deref(),
                Some(a.as_str()),
                "{mode}"
            );
        }
        // 故障转移下只调顺序,再切回手动,先付费给谁也不能变。
        let mut order = members(&conn, &id);
        order.reverse();
        route_profiles::reorder_providers(&conn, &id, &order).unwrap();
        set_mode(&conn, &id, "manual");
        assert_eq!(primary_of(&conn, &id).unwrap(), Some(order[0].clone()));
    }

    #[test]
    fn primary_goes_after_conditional_members_and_drops_its_own_conditions() {
        let conn = conn();
        let a = provider(&conn, "A");
        let local = provider(&conn, "Local");
        let id = route(&conn, "openai_responses");
        let seed = members(&conn, &id)[0].clone();
        set_mode(&conn, &id, "failover");
        for (pid, priority) in [(&local, 0), (&a, 5)] {
            route_profiles::add_provider(
                &conn,
                &id,
                pid,
                AddProviderToRouteInput {
                    priority: Some(priority),
                    routing_conditions: Some(r#"{"has_images":true}"#.into()),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        assert!(preview_change(&conn, &a, std::slice::from_ref(&id)).unwrap()[0].clears_conditions);
        set_primary(&conn, &id, &a).unwrap();
        assert_eq!(members(&conn, &id), vec![local, a.clone(), seed]);
        assert_eq!(primary_of(&conn, &id).unwrap(), Some(a));
    }

    #[test]
    fn disabled_provider_and_cost_sorted_route_are_refused_with_a_code() {
        let conn = conn();
        let a = provider(&conn, "A");
        let id = route(&conn, "openai_responses");
        providers::update(
            &conn,
            &a,
            UpdateProviderInput {
                enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            set_primary(&conn, &id, &a).unwrap_err().code,
            codes::PROVIDER_DISABLED
        );
        let b = provider(&conn, "B");
        route_profiles::update(
            &conn,
            &id,
            UpdateRouteProfileInput {
                mode: Some("failover".into()),
                selection_strategy: Some("cheapest".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let preview = preview_change(&conn, &b, std::slice::from_ref(&id)).unwrap();
        assert_eq!(
            preview[0].blocked_code.as_deref(),
            Some(codes::ROUTE_PRIMARY_DECIDED_BY_STRATEGY)
        );
        assert_eq!(preview[0].from_provider_id, None);
        assert!(apply_change(&conn, &b, &versions(&preview)).is_err());
    }

    #[test]
    fn runtime_cooldown_does_not_change_the_version() {
        let conn = conn();
        let id = route(&conn, "openai_responses");
        let before = version_of(&conn, &id).unwrap();
        conn.execute(
            "UPDATE provider_runtime_status SET available = 0, consecutive_failures = 9",
            [],
        )
        .unwrap();
        assert_eq!(version_of(&conn, &id).unwrap(), before);
    }

    #[test]
    fn deleting_a_primary_needs_an_explicit_replacement() {
        let conn = conn();
        let a = provider(&conn, "A");
        let b = provider(&conn, "B");
        let id = route(&conn, "openai_responses");
        set_primary(&conn, &id, &a).unwrap();
        route_profiles::add_provider(&conn, &id, &b, Default::default()).unwrap();

        let impact = delete_impact(&conn, &a).unwrap();
        assert_eq!(impact.routes.len(), 1);
        let r = &impact.routes[0];
        assert!(r.is_primary && r.needs_replacement && !r.becomes_empty);
        assert_eq!(r.remaining_members.len(), 2);

        let err = providers::delete(&conn, &a).unwrap_err();
        assert_eq!(err.code, codes::PROVIDER_DELETE_NEEDS_REPLACEMENT);
        assert!(providers::get_by_id(&conn, &a).is_ok());

        let replacement = |version: &str| {
            [RoutePrimaryReplacement {
                profile_id: id.clone(),
                version: version.into(),
                new_primary_id: b.clone(),
            }]
        };
        let err =
            providers::delete_with_replacements(&conn, &a, &replacement("stale")).unwrap_err();
        assert_eq!(err.code, codes::ROUTE_PROFILE_VERSION_CONFLICT);
        providers::delete_with_replacements(&conn, &a, &replacement(&r.version)).unwrap();
        assert_eq!(primary_of(&conn, &id).unwrap(), Some(b));
        assert!(providers::get_by_id(&conn, &a).is_err());
    }

    #[test]
    fn deleting_the_only_member_leaves_the_route_empty() {
        let conn = conn();
        let seed = providers::list_all(&conn).unwrap()[0].id.clone();
        provider(&conn, "Other");
        let impact = delete_impact(&conn, &seed).unwrap();
        assert!(impact.is_global_fallback);
        assert!(impact
            .routes
            .iter()
            .all(|r| r.becomes_empty && !r.needs_replacement));
        providers::delete(&conn, &seed).unwrap();
        for v in view_all(&conn).unwrap() {
            assert_eq!(v.primary_provider_id, None);
            assert_eq!(v.active_provider_id, None);
            assert!(!v.in_effect);
            assert_eq!(
                v.not_in_effect_reason,
                Some(RouteNotInEffectReason::NoMembers)
            );
        }
    }

    #[test]
    fn switching_globally_moves_only_default_routes_that_followed_the_old_one() {
        let conn = conn();
        let a = provider(&conn, "A");
        let own = provider(&conn, "Own");
        let independent = route(&conn, "anthropic_messages");
        set_primary(&conn, &independent, &own).unwrap();
        switch_global(&conn, &a).unwrap();
        assert_eq!(
            primary_of(&conn, &route(&conn, "openai_responses")).unwrap(),
            Some(a.clone())
        );
        assert_eq!(primary_of(&conn, &independent).unwrap(), Some(own));
        assert_eq!(
            gateway_settings::get(&conn).unwrap().active_provider_id,
            Some(a)
        );
    }
}
