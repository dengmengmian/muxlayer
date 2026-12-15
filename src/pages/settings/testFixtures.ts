import type { GatewaySettings, GatewayStatus } from "@/lib/bindings";
import type { Client } from "@/store/clients";

/// 只给测试用的样例数据。
export const gatewaySettings = (
  over: Partial<GatewaySettings> = {}
): GatewaySettings =>
  ({
    host: "127.0.0.1",
    port: 9090,
    auto_start: true,
    log_retention_days: 30,
    body_filter_global: false,
    thinking_rectifier_global: false,
    error_mapper_global: false,
    health_probe_enabled: false,
    codex_compact_enabled: true,
    codex_compact_summary_max_tokens: 1500,
    request_body_limit_mb: 32,
    cost_alert_enabled: false,
    cost_alert_threshold: null,
    cost_budget_enabled: false,
    cost_budget_threshold: null,
    cost_budget_strategy: "notify_only",
    auto_compact_enabled: true,
    auto_compact_usage_percent: 85,
    wake_enabled: true,
    wake_request_control: true,
    wake_cooldown_seconds: 900,
    wake_keep_display_awake: false,
    outbound_proxy_enabled: false,
    outbound_proxy_url: null,
    ...over,
  }) as GatewaySettings;

export const gatewayStatus = (over: Partial<GatewayStatus> = {}) =>
  ({
    running: true,
    host: "127.0.0.1",
    port: 9090,
    started_at: null,
    ...over,
  }) as GatewayStatus;

export const client = (name: string, state: string) =>
  ({
    entry: { id: name, display_name: name },
    status: { client: name, state },
  }) as unknown as Client;
