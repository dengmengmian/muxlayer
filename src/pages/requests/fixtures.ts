// 测试用的造数工具，只给 *.test 文件引用。
import type {
  RequestAttempt,
  RequestLogDetail,
  RequestSummary,
  RequestTrace,
} from "@/lib/bindings";

export function request(
  id: string,
  patch: Partial<RequestSummary> = {}
): RequestSummary {
  return {
    log_id: `log-${id}`,
    request_id: id,
    timestamp: "2026-12-15T01:02:03Z",
    client: "Codex",
    route: "/v1/responses",
    route_profile_id: "p1",
    outcome: "succeeded",
    failure_kind: null,
    provider: "A",
    provider_id: "a",
    model: `model-${id}`,
    status_code: 200,
    latency_ms: 1200,
    attempts: 1,
    abandoned_providers: [],
    input_tokens: 1000,
    output_tokens: 200,
    cache_read_tokens: null,
    cache_write_tokens: null,
    cost: 0.5,
    error_code: null,
    error_message: null,
    source: "gateway",
    session_id: null,
    ...patch,
  };
}

export function attempt(
  id: string,
  patch: Partial<RequestAttempt> = {}
): RequestAttempt {
  return {
    log_id: id,
    index: 0,
    provider: "A",
    provider_id: "a",
    model: "m",
    status_code: 200,
    latency_ms: 900,
    failure_kind: null,
    error_code: null,
    error_message: null,
    finished_at: "2026-12-15T01:02:03Z",
    input_tokens: 1000,
    output_tokens: 200,
    cache_read_tokens: null,
    cache_write_tokens: null,
    cost: 0.5,
    cost_basis: null,
    ...patch,
  };
}

export function trace(
  summary: RequestSummary,
  patch: Partial<RequestTrace> = {}
): RequestTrace {
  return {
    summary,
    attempts: [attempt(summary.log_id)],
    internal_calls: [],
    ...patch,
  };
}

export function logDetail(
  id: string,
  patch: Partial<RequestLogDetail> = {}
): RequestLogDetail {
  return {
    id,
    request_id: "r1",
    timestamp: "2026-12-15T01:02:03Z",
    client: "Codex",
    provider: "A",
    model: "m",
    route: "/v1/responses",
    status_code: 200,
    latency_ms: 900,
    input_tokens: null,
    output_tokens: null,
    cost: null,
    cache_write_tokens: null,
    cache_read_tokens: null,
    raw_request: null,
    converted_request: null,
    raw_response: null,
    converted_response: null,
    sse_events: null,
    tool_calls: null,
    error_message: null,
    trace_json: null,
    source: "gateway",
    session_id: null,
    external_id: null,
    ...patch,
  };
}
