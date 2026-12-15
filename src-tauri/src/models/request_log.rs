use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RequestLogListItem {
    pub id: String,
    pub request_id: String,
    pub timestamp: String,
    pub client: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub route: Option<String>,
    pub status_code: Option<i64>,
    pub latency_ms: Option<i64>,
    pub error_message: Option<String>,
    /// 'gateway' / 'claude_session' / 'codex_session' / 'gemini_session'
    pub source: Option<String>,
    /// 会话指纹：gateway 来源走 session_affinity；客户端日志来源是文件里的 session id
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RequestLogDetail {
    pub id: String,
    pub request_id: String,
    pub timestamp: String,
    pub client: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub route: Option<String>,
    pub status_code: Option<i64>,
    pub latency_ms: Option<i64>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cost: Option<f64>,
    pub cache_write_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub raw_request: Option<String>,
    pub converted_request: Option<String>,
    pub raw_response: Option<String>,
    pub converted_response: Option<String>,
    pub sse_events: Option<String>,
    pub tool_calls: Option<String>,
    pub error_message: Option<String>,
    pub trace_json: Option<String>,
    pub source: Option<String>,
    pub session_id: Option<String>,
    pub external_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RequestLogFilter {
    pub client: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub route_profile_id: Option<String>,
    pub status: Option<String>,
    pub error_type: Option<String>,
    pub keyword: Option<String>,
    /// 'gateway' / 'claude_session' / 'codex_session' / 'gemini_session' /
    /// 'session_log'（聚合：所有非 gateway 来源）。
    pub source: Option<String>,
    /// 按指定 session_id 过滤——「按会话分组」视图点开某条 session 时用。
    pub session_id: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// 一条逻辑请求的最终结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum RequestOutcome {
    Succeeded,
    /// 前面的供应商失败,自动切换后成功。
    SucceededAfterSwitch,
    Failed,
    /// 客户端在得到完整应答前断开。
    Cancelled,
    /// 超出每日预算,网关没有发往上游。
    Blocked,
    /// 从客户端本地日志导入的用量,不经过网关,没有成败可言。
    Imported,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Budget,
    Cancelled,
    NoRoute,
    MissingCredential,
    Network,
    Auth,
    RateLimited,
    Quota,
    Timeout,
    Server,
    InvalidRequest,
    Other,
}

/// 请求列表的查询条件。时间为 UTC RFC3339,半开区间 [from, to)。
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct RequestQuery {
    pub from: Option<String>,
    pub to: Option<String>,
    pub client: Option<String>,
    /// 任意一次尝试用过该供应商即命中。
    pub provider: Option<String>,
    pub model: Option<String>,
    pub route: Option<String>,
    pub route_profile_id: Option<String>,
    pub outcome: Option<RequestOutcome>,
    pub failure_kind: Option<FailureKind>,
    pub keyword: Option<String>,
    /// 'gateway' / 'imported' / 具体来源名。
    pub source: Option<String>,
    pub session_id: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RequestSummary {
    /// 最后一次尝试的日志行 id,查原始内容用。
    pub log_id: String,
    pub request_id: String,
    pub timestamp: String,
    pub client: Option<String>,
    pub route: Option<String>,
    pub route_profile_id: Option<String>,
    pub outcome: RequestOutcome,
    pub failure_kind: Option<FailureKind>,
    /// 最后一次尝试的供应商;成功时就是实际应答方。
    pub provider: Option<String>,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub status_code: Option<i64>,
    /// 从网关收到请求算起的总耗时。
    pub latency_ms: Option<i64>,
    pub attempts: i64,
    /// 之前失败或被跳过的供应商,按尝试顺序。
    pub abandoned_providers: Vec<String>,
    /// 各次尝试合计。None 表示上游没有报告,不等于 0。
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_write_tokens: Option<i64>,
    /// 含各次尝试和为它发出的历史压缩调用。
    pub cost: Option<f64>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub source: String,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RequestPage {
    pub items: Vec<RequestSummary>,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RequestAttempt {
    pub log_id: String,
    pub index: Option<i64>,
    pub provider: Option<String>,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub status_code: Option<i64>,
    pub latency_ms: Option<i64>,
    pub failure_kind: Option<FailureKind>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub finished_at: String,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_write_tokens: Option<i64>,
    pub cost: Option<f64>,
    /// 计价依据 JSON;旧记录没有。
    pub cost_basis: Option<String>,
}

/// 网关为完成某条请求额外发出的调用(目前只有历史压缩摘要)。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct InternalCall {
    pub log_id: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub status_code: Option<i64>,
    pub latency_ms: Option<i64>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cost: Option<f64>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct RequestTrace {
    pub summary: RequestSummary,
    pub attempts: Vec<RequestAttempt>,
    pub internal_calls: Vec<InternalCall>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct ProviderFailure {
    pub at: String,
    pub kind: FailureKind,
    pub status_code: Option<i64>,
    pub request_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct ProviderLastResults {
    pub last_success_at: Option<String>,
    pub last_failure: Option<ProviderFailure>,
}

/// 按 session 维度聚合的用量摘要。Logs 页「按会话分组」视图用。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct SessionUsageSummary {
    pub session_id: String,
    /// 该 session 多数请求的 source。混合时填 'mixed'。
    pub source: String,
    pub provider: Option<String>,
    /// 该会话用过的全部 provider（去重，按出现顺序近似）。
    pub providers: Vec<String>,
    pub model: Option<String>,
    pub first_seen: String,
    pub last_seen: String,
    pub request_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub cost: f64,
    /// 有花费却算不出金额的次数;大于 0 时 `cost` 只是已知部分。
    pub unpriced_count: i64,
}

/// 成本仪表盘用：按某维度（模型 / 客户端 / 供应商）聚合的成本与用量。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct CostBreakdown {
    /// 维度值：模型名 或 客户端名。
    pub key: String,
    /// 该维度下出现过的一个 provider（按客户端聚合时仅供参考）。
    pub provider: Option<String>,
    pub request_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub cost: f64,
    /// 有 Token 但没算出费用的次数；大于 0 时 `cost` 只是已知部分。
    #[serde(default)]
    pub unpriced_count: i64,
    /// 该模型在价格表里有没有价（仅按模型聚合时有意义）。用于 UI 区分
    /// "$0 是真免费" vs "$0 是缺价算不出"，避免假成功。按客户端聚合时恒为 true。
    pub has_price: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct ProviderLatencyPoint {
    pub timestamp: String,
    pub model: Option<String>,
    pub latency_ms: i64,
    pub status_code: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct ProviderModelStats {
    pub model: String,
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

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct ProviderDetailStats {
    pub provider: String,
    pub latency_points: Vec<ProviderLatencyPoint>,
    pub model_stats: Vec<ProviderModelStats>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_request_log_list_item_serde() {
        let item = RequestLogListItem {
            id: "1".to_string(),
            request_id: "req_1".to_string(),
            timestamp: "2024-01-01T00:00:00Z".to_string(),
            client: Some("codex".to_string()),
            provider: Some("openai".to_string()),
            model: Some("gpt-4".to_string()),
            route: Some("/v1/responses".to_string()),
            status_code: Some(200),
            latency_ms: Some(500),
            error_message: None,
            source: Some("gateway".to_string()),
            session_id: None,
        };
        let json = serde_json::to_string(&item).unwrap();
        assert!(json.contains("req_1"));
        let de: RequestLogListItem = serde_json::from_str(&json).unwrap();
        assert_eq!(de.id, "1");
        assert_eq!(de.status_code, Some(200));
    }

    #[test]
    fn test_request_log_filter_serde() {
        let filter = RequestLogFilter {
            client: Some("codex".to_string()),
            provider: None,
            model: None,
            route_profile_id: None,
            status: Some("success".to_string()),
            error_type: None,
            keyword: Some("error".to_string()),
            source: None,
            session_id: None,
            limit: Some(50),
            offset: Some(0),
        };
        let json = serde_json::to_string(&filter).unwrap();
        let de: RequestLogFilter = serde_json::from_str(&json).unwrap();
        assert_eq!(de.client, Some("codex".to_string()));
        assert_eq!(de.limit, Some(50));
    }

    #[test]
    fn test_request_log_detail_serde() {
        let detail = RequestLogDetail {
            id: "1".to_string(),
            request_id: "req_1".to_string(),
            timestamp: "2024-01-01T00:00:00Z".to_string(),
            client: Some("codex".to_string()),
            provider: Some("openai".to_string()),
            model: Some("gpt-4".to_string()),
            route: Some("/v1/responses".to_string()),
            status_code: Some(200),
            latency_ms: Some(500),
            input_tokens: Some(100),
            output_tokens: Some(50),
            cost: Some(0.0123),
            cache_write_tokens: Some(10),
            cache_read_tokens: Some(20),
            raw_request: Some(r#"{"input":"hello"}"#.to_string()),
            converted_request: None,
            raw_response: Some(r#"{"output":"hi"}"#.to_string()),
            converted_response: None,
            sse_events: None,
            tool_calls: None,
            error_message: None,
            trace_json: None,
            source: Some("gateway".to_string()),
            session_id: None,
            external_id: None,
        };
        let json = serde_json::to_string(&detail).unwrap();
        assert!(json.contains("hello"));
        let de: RequestLogDetail = serde_json::from_str(&json).unwrap();
        assert_eq!(de.input_tokens, Some(100));
        assert_eq!(de.cache_read_tokens, Some(20));
        assert_eq!(de.cost, Some(0.0123));
    }
}
