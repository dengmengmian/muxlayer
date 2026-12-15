use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RouteProfile {
    pub id: String,
    pub name: String,
    pub input_protocol: String,
    pub mode: String, // "manual" | "failover"
    /// failover 候选排序策略："priority"（默认）| "cheapest" | "fastest"
    pub selection_strategy: String,
    pub active_provider_id: Option<String>,
    pub enabled: bool,
    pub is_default: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_route_profile_serde() {
        let profile = RouteProfile {
            id: "rp1".to_string(),
            name: "Default".to_string(),
            input_protocol: "openai_responses".to_string(),
            mode: "manual".to_string(),
            selection_strategy: "priority".to_string(),
            active_provider_id: Some("p1".to_string()),
            enabled: true,
            is_default: true,
            created_at: "2024-01-01".to_string(),
            updated_at: "2024-01-01".to_string(),
        };
        let json = serde_json::to_string(&profile).unwrap();
        assert!(json.contains("Default"));
        let de: RouteProfile = serde_json::from_str(&json).unwrap();
        assert_eq!(de.id, "rp1");
        assert!(de.is_default);
    }

    #[test]
    fn test_route_profile_view_serde() {
        let view = RouteProfileView {
            id: "rp1".to_string(),
            name: "Default".to_string(),
            input_protocol: "openai_responses".to_string(),
            mode: "manual".to_string(),
            selection_strategy: "priority".to_string(),
            active_provider_id: Some("p1".to_string()),
            active_provider_name: Some("OpenAI".to_string()),
            enabled: true,
            is_default: false,
            providers_count: 2,
            created_at: "2024-01-01".to_string(),
            updated_at: "2024-01-01".to_string(),
            primary_provider_id: Some("p1".to_string()),
            primary_provider_name: Some("OpenAI".to_string()),
            in_effect: false,
            not_in_effect_reason: Some(RouteNotInEffectReason::NotDefault),
            version: "v".to_string(),
        };
        let json = serde_json::to_string(&view).unwrap();
        let de: RouteProfileView = serde_json::from_str(&json).unwrap();
        assert_eq!(de.providers_count, 2);
    }

    #[test]
    fn test_create_route_profile_input_serde() {
        let input = CreateRouteProfileInput {
            name: "New".to_string(),
            input_protocol: "openai_responses".to_string(),
            mode: Some("failover".to_string()),
        };
        let json = serde_json::to_string(&input).unwrap();
        let de: CreateRouteProfileInput = serde_json::from_str(&json).unwrap();
        assert_eq!(de.mode, Some("failover".to_string()));
    }

    #[test]
    fn test_add_provider_to_route_input_serde() {
        let input = AddProviderToRouteInput {
            priority: Some(1),
            model_override: Some("gpt-4o".to_string()),
            cooldown_seconds: Some(300),
            failover_on_status_codes: Some("[429,500]".to_string()),
            failover_on_error_keywords: Some("[\"timeout\"]".to_string()),
            routing_conditions: Some(r#"{"has_images":true}"#.to_string()),
        };
        let json = serde_json::to_string(&input).unwrap();
        let de: AddProviderToRouteInput = serde_json::from_str(&json).unwrap();
        assert_eq!(de.cooldown_seconds, Some(300));
    }

    #[test]
    fn test_provider_runtime_status_serde() {
        let status = ProviderRuntimeStatus {
            provider_id: "p1".to_string(),
            available: true,
            consecutive_failures: 0,
            last_error: None,
            last_error_code: None,
            last_error_at: None,
            cooldown_until: None,
            quota_exhausted: false,
            last_probe_ok: None,
            last_probe_at: None,
            last_probe_latency_ms: None,
            last_probe_error: None,
            updated_at: "2024-01-01".to_string(),
        };
        let json = serde_json::to_string(&status).unwrap();
        let de: ProviderRuntimeStatus = serde_json::from_str(&json).unwrap();
        assert!(de.available);
        assert!(!de.quota_exhausted);
    }
}

/// 线路当前不处理请求的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum RouteNotInEffectReason {
    /// 同一入口协议只有默认方案会处理请求。
    NotDefault,
    Disabled,
    NoMembers,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RouteProfileView {
    pub id: String,
    pub name: String,
    pub input_protocol: String,
    pub mode: String,
    pub selection_strategy: String,
    pub active_provider_id: Option<String>,
    pub active_provider_name: Option<String>,
    pub enabled: bool,
    pub is_default: bool,
    pub providers_count: i64,
    pub created_at: String,
    pub updated_at: String,
    /// 没有附加条件的请求先交给谁(手动与故障转移模式统一口径)。
    /// 线路为空,或由「最便宜/最快」策略逐次决定时为 null。
    pub primary_provider_id: Option<String>,
    /// 首选供应商的名字;首选已不存在时为 null。
    pub primary_provider_name: Option<String>,
    /// 这条线路现在是否真的在处理请求。
    pub in_effect: bool,
    pub not_in_effect_reason: Option<RouteNotInEffectReason>,
    /// 线路配置的版本。修改时原样带回,线路已被改过则拒绝。
    pub version: String,
}

/// 预览时拿到的线路版本,执行时带回。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct RouteProfileVersion {
    pub profile_id: String,
    pub version: String,
}

/// 把某供应商设为某条线路首选的影响。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RoutePrimaryChange {
    pub profile_id: String,
    pub profile_name: String,
    pub input_protocol: String,
    pub is_default: bool,
    pub in_effect: bool,
    pub mode: String,
    pub version: String,
    pub from_provider_id: Option<String>,
    pub from_provider_name: Option<String>,
    pub from_availability: Option<crate::models::provider::ProviderAvailability>,
    pub to_provider_id: String,
    pub to_provider_name: String,
    pub to_availability: crate::models::provider::ProviderAvailability,
    /// false = 已经是首选,执行也不会改动。
    pub changed: bool,
    /// 目标供应商目前不在这条线路里,执行后会加入。
    pub joins_route: bool,
    /// 目标供应商在这条线路里带有附加条件,执行后会清除(首选要能接所有请求)。
    pub clears_conditions: bool,
    /// 不能执行的原因(错误码)。
    pub blocked_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct RouteMemberBrief {
    pub provider_id: String,
    pub provider_name: String,
}

/// 删除供应商对一条线路的影响。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RouteDeleteImpact {
    pub profile_id: String,
    pub profile_name: String,
    pub input_protocol: String,
    pub in_effect: bool,
    pub version: String,
    /// 是这条线路的首选。
    pub is_primary: bool,
    /// 删除后线路里还剩谁。
    pub remaining_members: Vec<RouteMemberBrief>,
    /// 删除后线路为空,经过它的请求会失败。
    pub becomes_empty: bool,
    /// 删除时必须为这条线路指定新的首选。
    pub needs_replacement: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct ProviderDeleteImpact {
    pub provider_id: String,
    pub provider_name: String,
    /// 是全局备用;删除后全局备用为空,不会自动换成别人。
    pub is_global_fallback: bool,
    pub routes: Vec<RouteDeleteImpact>,
}

/// 删除供应商时,为它担任首选的线路指定接替者。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RoutePrimaryReplacement {
    pub profile_id: String,
    pub version: String,
    pub new_primary_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RouteProfileDetail {
    pub profile: RouteProfileView,
    pub providers: Vec<RouteProfileProviderView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RouteProfileProviderView {
    pub id: String,
    pub provider_id: String,
    pub provider_name: String,
    pub provider_type: String,
    pub provider_protocol: String,
    pub has_anthropic_url: bool,
    pub supports_vision: Option<bool>,
    pub model_capabilities: Option<String>,
    pub priority: i64,
    pub enabled: bool,
    pub model_override: Option<String>,
    pub cooldown_seconds: i64,
    pub failover_on_status_codes: Option<String>,
    pub failover_on_error_keywords: Option<String>,
    pub routing_conditions: Option<String>,
    pub runtime_available: bool,
    pub cooldown_until: Option<String>,
    pub consecutive_failures: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct CreateRouteProfileInput {
    pub name: String,
    pub input_protocol: String,
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct UpdateRouteProfileInput {
    pub name: Option<String>,
    pub mode: Option<String>,
    pub selection_strategy: Option<String>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct AddProviderToRouteInput {
    pub priority: Option<i64>,
    pub model_override: Option<String>,
    pub cooldown_seconds: Option<i64>,
    pub failover_on_status_codes: Option<String>,
    pub failover_on_error_keywords: Option<String>,
    pub routing_conditions: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct ProviderRuntimeStatus {
    pub provider_id: String,
    pub available: bool,
    pub consecutive_failures: i64,
    pub last_error: Option<String>,
    pub last_error_code: Option<String>,
    pub last_error_at: Option<String>,
    pub cooldown_until: Option<String>,
    pub quota_exhausted: bool,
    /// 主动健康探测结果（后台定期探测，仅展示，不参与路由决策）
    pub last_probe_ok: Option<bool>,
    pub last_probe_at: Option<String>,
    pub last_probe_latency_ms: Option<i64>,
    pub last_probe_error: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RouteProfileStats {
    pub route_profile_id: String,
    pub request_count: i64,
    pub success_count: i64,
    pub error_count: i64,
    pub success_rate: f64,
    pub avg_latency_ms: i64,
    pub cost: f64,
    /// 用了 Token 但没有价格的次数；大于 0 时 `cost` 只是已知部分。
    #[serde(default)]
    pub unpriced_count: i64,
}
