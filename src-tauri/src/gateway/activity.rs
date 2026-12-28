//! 正在处理的请求的权威登记表。
//!
//! 界面上「谁正在应答」只能来自这里,不能由供应商排序或健康状态推测。一条逻辑请求
//! 从进入网关([`begin`])到响应体流完或被丢弃([`RequestGuard`])为止都算「正在处理」。
//! 日志写入也从这里取「这是第几次尝试、实际用的哪个供应商」,不用每个协议入口各传一遍。

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::{Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::Instant;

use axum::body::Body;
use axum::response::Response;
use http_body::{Body as HttpBody, Frame, SizeHint};
use serde::{Deserialize, Serialize};

use crate::gateway::provider_selector::{ProviderCandidate, ProviderSelection};
use crate::storage::db::DbPool;

/// 已结束的请求保留多少条供后写的日志查尝试信息(流式日志在响应体结束之后才落库)。
const FINISHED_KEEP: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum RequestPhase {
    /// 正在选供应商,还没发往上游。
    Selecting,
    /// 已发往上游,等待应答。
    Waiting,
    /// 上一个供应商失败,正在试下一个。
    Switching,
    /// 上游已应答,正在向客户端返回内容。
    Responding,
}

/// 一次上游尝试。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct AttemptRef {
    pub index: i64,
    pub provider_id: String,
    pub provider_name: String,
    pub model: String,
}

/// 已放弃的尝试及原因。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct AbandonedAttempt {
    pub attempt: AttemptRef,
    pub error_code: String,
    pub status_code: Option<i64>,
    /// 供应商本身不可用(缺密钥、已删除),没有真正发往上游。
    pub skipped: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct ActiveRequest {
    pub request_id: String,
    pub client: String,
    pub route: String,
    pub route_profile_id: Option<String>,
    pub started_at: String,
    pub phase: RequestPhase,
    pub current: Option<AttemptRef>,
    pub abandoned: Vec<AbandonedAttempt>,
}

#[derive(Debug, Clone)]
struct Entry {
    request: ActiveRequest,
    attempt_started: Instant,
    /// 已脱敏的请求体,仅用于补记取消日志,请求结束即释放。
    raw_request: String,
}

/// 写日志时附带的尝试信息。没登记过的请求(测试、旧路径)全部为空。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttemptMeta {
    pub attempt_index: Option<i64>,
    pub provider_id: Option<String>,
    pub provider_name: Option<String>,
    pub model: Option<String>,
    pub attempt_latency_ms: Option<i64>,
    pub route_profile_id: Option<String>,
}

#[derive(Default)]
struct Registry {
    active: HashMap<String, Entry>,
    finished: VecDeque<Entry>,
}

static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
static REVISION: OnceLock<tokio::sync::watch::Sender<u64>> = OnceLock::new();

fn with_registry<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    let lock = REGISTRY.get_or_init(Default::default);
    f(&mut lock.lock().unwrap_or_else(|e| e.into_inner()))
}

fn revision() -> &'static tokio::sync::watch::Sender<u64> {
    REVISION.get_or_init(|| tokio::sync::watch::channel(0).0)
}

/// 登记表或请求日志有变化时通知订阅者(桌面端据此推送界面刷新)。
pub fn notify_changed() {
    revision().send_modify(|v| *v = v.wrapping_add(1));
}

pub fn subscribe() -> tokio::sync::watch::Receiver<u64> {
    revision().subscribe()
}

/// 当前正在处理的请求,按开始时间排序。
pub fn active_requests() -> Vec<ActiveRequest> {
    let mut list: Vec<ActiveRequest> =
        with_registry(|r| r.active.values().map(|e| e.request.clone()).collect());
    list.sort_by(|a, b| {
        a.started_at
            .cmp(&b.started_at)
            .then_with(|| a.request_id.cmp(&b.request_id))
    });
    list
}

fn update(request_id: &str, f: impl FnOnce(&mut Entry)) {
    with_registry(|r| {
        if let Some(entry) = r.active.get_mut(request_id) {
            f(entry);
        }
    });
    notify_changed();
}

pub fn set_raw_request(request_id: &str, raw: &str) {
    with_registry(|r| {
        if let Some(entry) = r.active.get_mut(request_id) {
            entry.raw_request = raw.to_string();
        }
    });
}

/// 记下实际选中的线路方案(兜底到别的协议方案时,以真正使用的为准)。
fn provider_hosts(provider: &crate::models::provider::Provider) -> Vec<String> {
    let mut hosts = Vec::new();
    for raw in [
        Some(provider.base_url.as_str()),
        provider.anthropic_base_url.as_deref(),
        provider.responses_base_url.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(url) = reqwest::Url::parse(raw.trim()) {
            if let Some(host) = url.host_str() {
                let host = host.to_ascii_lowercase();
                if !hosts.contains(&host) {
                    hosts.push(host);
                }
            }
        }
    }
    hosts
}

pub fn set_selection(request_id: &str, selection: &ProviderSelection) {
    update(request_id, |e| {
        e.request.route_profile_id =
            Some(selection.route_profile_id.clone()).filter(|id| !id.is_empty());
    });
}

// Report URLs only after the attempt order and provider have been resolved.
pub fn set_attempt_provider(request_id: &str, provider: &crate::models::provider::Provider) {
    muxlayer_network::ai::request_selection(
        request_id,
        &provider.id,
        &provider.name,
        &provider_hosts(provider),
    );
}

pub fn attempt_started(request_id: &str, index: i64, candidate: &ProviderCandidate) {
    muxlayer_network::ai::request_selection(
        request_id,
        &candidate.provider_id,
        &candidate.provider_name,
        &[],
    );
    muxlayer_network::ai::request_model(request_id, &candidate.model);
    update(request_id, |e| {
        e.attempt_started = Instant::now();
        e.request.phase = if e.request.abandoned.is_empty() {
            RequestPhase::Waiting
        } else {
            RequestPhase::Switching
        };
        e.request.current = Some(AttemptRef {
            index,
            provider_id: candidate.provider_id.clone(),
            provider_name: candidate.provider_name.clone(),
            model: candidate.model.clone(),
        });
    });
}

pub fn attempt_abandoned(
    request_id: &str,
    error_code: &str,
    status_code: Option<i64>,
    skipped: bool,
) {
    update(request_id, |e| {
        if let Some(attempt) = e.request.current.clone() {
            e.request.abandoned.push(AbandonedAttempt {
                attempt,
                error_code: error_code.to_string(),
                status_code,
                skipped,
            });
        }
    });
}

pub fn attempt_meta(request_id: &str) -> AttemptMeta {
    with_registry(|r| {
        let entry = r.active.get(request_id).or_else(|| {
            r.finished
                .iter()
                .rev()
                .find(|e| e.request.request_id == request_id)
        });
        let Some(entry) = entry else {
            return AttemptMeta::default();
        };
        let current = entry.request.current.as_ref();
        AttemptMeta {
            attempt_index: current.map(|c| c.index),
            provider_id: current.map(|c| c.provider_id.clone()),
            provider_name: current.map(|c| c.provider_name.clone()),
            model: current.map(|c| c.model.clone()),
            attempt_latency_ms: current.map(|_| entry.attempt_started.elapsed().as_millis() as i64),
            route_profile_id: entry.request.route_profile_id.clone(),
        }
    })
}

fn finish(request_id: &str) {
    muxlayer_network::ai::request_finished(request_id);
    with_registry(|r| {
        if let Some(mut entry) = r.active.remove(request_id) {
            entry.raw_request = String::new();
            r.finished.push_back(entry);
            while r.finished.len() > FINISHED_KEEP {
                r.finished.pop_front();
            }
        }
    });
    notify_changed();
}

/// 一条逻辑请求的生命周期。交给响应体([`RequestGuard::attach`])后随响应体结束;
/// 还没等到应答就被丢弃(客户端提前断开,axum 直接丢掉 handler)时补记一条取消。
pub struct RequestGuard {
    request_id: String,
    client: String,
    route: &'static str,
    started: Instant,
    db: DbPool,
    settled: bool,
}

pub fn begin(db: &DbPool, request_id: &str, client: &str, route: &'static str) -> RequestGuard {
    let request = ActiveRequest {
        request_id: request_id.to_string(),
        client: client.to_string(),
        route: route.to_string(),
        route_profile_id: None,
        started_at: chrono::Utc::now().to_rfc3339(),
        phase: RequestPhase::Selecting,
        current: None,
        abandoned: Vec::new(),
    };
    with_registry(|r| {
        r.active.insert(
            request_id.to_string(),
            Entry {
                request,
                attempt_started: Instant::now(),
                raw_request: String::new(),
            },
        )
    });
    notify_changed();
    muxlayer_network::ai::request_started(request_id, client, route);
    RequestGuard {
        request_id: request_id.to_string(),
        client: client.to_string(),
        route,
        started: Instant::now(),
        db: db.clone(),
        settled: false,
    }
}

impl RequestGuard {
    /// 跑完一条请求的处理过程。正常返回(无论成败)由处理过程自己记日志;只有整个
    /// future 被丢弃——客户端在等到应答之前就断开——才由 [`Drop`] 补记取消。
    pub async fn track<E>(
        self,
        handler: impl std::future::Future<Output = Result<Response, E>>,
    ) -> Result<Response, E> {
        match handler.await {
            Ok(response) => Ok(self.attach(response)),
            Err(err) => {
                self.settle();
                Err(err)
            }
        }
    }

    fn settle(mut self) {
        self.settled = true;
    }

    /// 上游已应答:把生命周期交给响应体,流完或断开才算结束。
    fn attach(mut self, response: Response) -> Response {
        self.settled = true;
        update(&self.request_id, |e| {
            e.request.phase = RequestPhase::Responding
        });
        let (parts, body) = response.into_parts();
        Response::from_parts(
            parts,
            Body::new(GuardedBody {
                inner: body,
                _guard: self,
            }),
        )
    }
}

impl Drop for RequestGuard {
    fn drop(&mut self) {
        if !self.settled && tokio::runtime::Handle::try_current().is_ok() {
            let raw_request = with_registry(|r| {
                r.active
                    .get(&self.request_id)
                    .map(|e| e.raw_request.clone())
                    .unwrap_or_default()
            });
            crate::gateway::routes::shared::log_request_error_full(
                &self.db,
                &self.client,
                self.route,
                &self.request_id,
                &raw_request,
                "",
                "",
                "",
                &crate::gateway::routes::shared::client_disconnected_error(),
                crate::gateway::routes::shared::CLIENT_DISCONNECTED_STATUS,
                self.started.elapsed().as_millis() as i64,
            );
        }
        finish(&self.request_id);
    }
}

struct GuardedBody {
    inner: Body,
    _guard: RequestGuard,
}

impl HttpBody for GuardedBody {
    type Data = bytes::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> DbPool {
        let manager = r2d2_sqlite::SqliteConnectionManager::memory();
        let pool = r2d2::Pool::builder().max_size(1).build(manager).unwrap();
        crate::storage::migrations::run_migrations(&pool.get().unwrap()).unwrap();
        pool
    }

    fn candidate(id: &str) -> ProviderCandidate {
        ProviderCandidate {
            provider_id: id.to_string(),
            provider_name: format!("name-{id}"),
            priority: 0,
            model: "m".to_string(),
            routing_conditions: None,
            in_cooldown: false,
            supports_vision: None,
            cooldown_seconds: 0,
            failover_on_status_codes: vec![],
            failover_on_error_keywords: vec![],
        }
    }

    fn find(id: &str) -> Option<ActiveRequest> {
        active_requests().into_iter().find(|r| r.request_id == id)
    }

    #[tokio::test]
    async fn tracks_actual_provider_through_switch_until_body_ends() {
        let guard = begin(&pool(), "act-1", "Codex", "/v1/responses");
        assert_eq!(find("act-1").unwrap().phase, RequestPhase::Selecting);
        attempt_started("act-1", 1, &candidate("a"));
        assert_eq!(find("act-1").unwrap().phase, RequestPhase::Waiting);
        attempt_abandoned("act-1", "UPSTREAM", Some(429), false);
        attempt_started("act-1", 2, &candidate("b"));
        let active = find("act-1").unwrap();
        assert_eq!(active.phase, RequestPhase::Switching);
        assert_eq!(active.current.unwrap().provider_id, "b");
        assert_eq!(active.abandoned[0].attempt.provider_id, "a");

        let response = guard.attach(Response::new(Body::from("x")));
        assert_eq!(find("act-1").unwrap().phase, RequestPhase::Responding);
        drop(response);
        assert!(find("act-1").is_none(), "响应体结束后不再算正在处理");
        // 流式日志在响应体结束之后才写,仍要能查到是哪次尝试。
        assert_eq!(attempt_meta("act-1").attempt_index, Some(2));
    }

    #[tokio::test]
    async fn concurrent_requests_report_each_actual_provider() {
        let db = pool();
        let g1 = begin(&db, "act-c1", "Codex", "/v1/responses");
        let g2 = begin(&db, "act-c2", "Codex", "/v1/responses");
        attempt_started("act-c1", 1, &candidate("a"));
        attempt_started("act-c2", 1, &candidate("b"));
        assert_eq!(find("act-c1").unwrap().current.unwrap().provider_id, "a");
        assert_eq!(find("act-c2").unwrap().current.unwrap().provider_id, "b");
        g1.settle();
        assert!(find("act-c1").is_none());
        assert!(find("act-c2").is_some());
        g2.settle();
    }

    #[test]
    fn unknown_request_has_empty_meta() {
        assert_eq!(attempt_meta("never-seen"), AttemptMeta::default());
    }
}
