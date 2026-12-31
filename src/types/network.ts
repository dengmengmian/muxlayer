// Network Center wire types. These mirror the serde JSON produced by
// crates/muxlayer-network (field names are snake_case) and are parsed from the
// JSON-string command payloads in networkApi.ts.

export interface ConfigIssue {
  severity: "info" | "warning" | "blocking";
  code: string;
  field: string;
  message: string;
  related_id?: string | null;
}

export interface MeshError {
  code: string;
  context?: string | null;
}

export interface ProxyNode {
  id: string;
  label: string;
  protocol: string;
  host: string;
  port: number;
  method?: string | null;
  secret_ref?: string | null;
  tls_sni?: string | null;
  tls_insecure?: boolean;
  credential_fingerprint?: string | null;
  enabled: boolean;
  favorite: boolean;
  tags: string[];
  subscription_id?: string | null;
  source: string;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface Target {
  kind: "direct" | "reject" | "outbound" | "group";
  id?: string;
}

export interface Rule {
  id: string;
  kind: string;
  value: string;
  target: Target;
  no_resolve?: boolean;
  enabled: boolean;
}

export interface RuleSet {
  id: string;
  name: string;
  kind: "domain" | "ip_cidr";
  entries: string[];
  origin: string;
}

export interface ProxyGroup {
  id: string;
  name: string;
  group_type: "select" | "url_test" | "fallback" | "load_balance";
  members: string[];
  selected?: string | null;
  interval_seconds: number;
  timeout_ms: number;
  tolerance_ms: number;
  cooldown_seconds: number;
  enabled: boolean;
}

export interface DnsServer {
  id: string;
  name: string;
  protocol: "udp" | "tcp" | "doh" | "dot";
  address: string;
  via?: string | null;
}

export interface DnsConfig {
  hosts?: Record<string, string[]>;
  default_route:
    | { kind: "system" | "direct" }
    | { kind: "outbound"; id: string };
  servers: DnsServer[];
  split: { suffix: string; server_id: string }[];
  cache: boolean;
  cache_ttl_seconds: number;
  ipv4: boolean;
  ipv6: boolean;
  leak_policy: "fail_closed" | "allow_local_fallback";
  fake_ip: boolean;
}

export interface AppPolicy {
  id: string;
  identity_key: string;
  label: string;
  mode: "default" | "smart" | "direct" | "fixed" | "custom" | "block";
  target?: Target | null;
  rules: Rule[];
  route_after_rules?: Target | null;
  upload_limit_kbps?: number | null;
  download_limit_kbps?: number | null;
  max_connections?: number | null;
  quota_bytes?: number | null;
  quota_period?: "daily" | "monthly" | null;
  enabled: boolean;
  created_at_ms?: number;
  updated_at_ms?: number;
}

export interface Subscription {
  id: string;
  name: string;
  kind?: "clash" | "outline_dynamic";
  url_ref: string;
  source_label: string;
  enabled: boolean;
  auto_refresh: boolean;
  refresh_interval_hours: number;
  updated_at_ms: number;
  last_error?: string | null;
  usage?: SubscriptionUsage | null;
  unsupported_nodes?: number;
}

export interface SubscriptionUsage {
  upload_bytes: number;
  download_bytes: number;
  total_bytes: number;
  expire_at?: number | null;
}

export interface AiRoutingConfig {
  enabled: boolean;
  providers: { provider_id: string; host: string; target: Target }[];
  agents: { agent_id: string; target: Target }[];
}

export interface Profile {
  id: string;
  name: string;
  created_at_ms: number;
  updated_at_ms: number;
  revision: number;
  nodes: ProxyNode[];
  groups: ProxyGroup[];
  rules: Rule[];
  rule_sets: RuleSet[];
  app_policies: AppPolicy[];
  dns: DnsConfig;
  inbound: {
    mixed_port: number;
    allow_lan: boolean;
    lan_auth_ref?: string | null;
    system_proxy: boolean;
    auto_connect: boolean;
    local_on_launch?: boolean;
    tun_enabled: boolean;
    transparent_enabled?: boolean;
  };
  capture: {
    mitm_enabled: boolean;
    authorized_hosts: string[];
    excluded_hosts: string[];
    max_records: number;
    max_body_bytes: number;
  };
  coexistence?: {
    strategy: "auto" | "selective" | "exclusive";
    selective_capture?: string[];
  };
  runtime: {
    mode: "rule" | "global" | "direct";
    default_target: Target;
    probe_target: string;
    probe_interval_seconds: number;
    fallback_direct?: boolean;
    auto_select?: boolean;
    smart_defaults?: boolean;
    imported_match?: boolean;
  };
  subscriptions: Subscription[];
  ai_routing: AiRoutingConfig;
  import_issues: ConfigIssue[];
}

export interface NativeConfig {
  version: number;
  profiles: Profile[];
  active_profile?: string | null;
}

export interface GatewayStatus {
  state:
    | "disabled"
    | "starting"
    | "running"
    | "recovering"
    | "stopping"
    | "failed";
  detail: string;
  listen?: string | null;
  generation: number;
  selected?: Target | null;
  error?: MeshError | null;
  updated_at_ms: number;
}

export interface SystemProxyStatus {
  supported: boolean;
  state:
    | "disabled"
    | "active"
    | "occupied"
    | "overridden"
    | "unsupported"
    | "failed";
  owned: boolean;
  pending_restore: boolean;
  recovery_pending: boolean;
  service?: string | null;
  target?: { host: string; port: number } | null;
  endpoints: {
    protocol: string;
    enabled: boolean;
    host: string;
    port: number;
  }[];
  pac_enabled: boolean;
  auto_discovery_enabled: boolean;
  detail: string;
  error?: MeshError | null;
}

export interface AppIngressRuntimeView {
  id: string;
  app_key: string;
  label: string;
  listen?: string | null;
  accepted: number;
  rejected: number;
  active: number;
  transparent_accepted?: number;
  transparent_active?: number;
  max_connections: number;
  upload_limit_bps?: number | null;
  download_limit_bps?: number | null;
}

export interface ConnectionStats {
  active: number;
  total_connections: number;
  failed_connections: number;
  upload_bytes: number;
  download_bytes: number;
  upload_bytes_per_sec: number;
  download_bytes_per_sec: number;
}

export interface NetworkOverview {
  proxy_traffic?: { at_ms: number; down: number; up: number }[];
  profile_id: string;
  profile_name: string;
  revision: number;
  mode: string;
  default_target_label: string;
  gateway: GatewayStatus;
  connections: ConnectionStats;
  system_proxy: SystemProxyStatus;
  app_ingress_count: number;
  app_ingress_active: number;
  observed_connections: number;
  observed_processes: number;
  upload_bytes_per_sec: number;
  download_bytes_per_sec: number;
  blocking_issues: ConfigIssue[];
  warning_count: number;
  probe_target: string;
  dns_cache_entries: number;
}

export interface GatewayProbe {
  outbound_id?: string | null;
  kind: string;
  target: string;
  available: boolean;
  handshake: string;
  tcp: boolean;
  udp?: boolean | null;
  latency_ms?: number | null;
  detail: string;
  checked_at_ms: number;
}

export interface ProxyNodeView {
  health?: {
    down: boolean;
    latency_ms: number | null;
    reason?: string | null;
    checked_at_ms?: number;
  } | null;
  id: string;
  label: string;
  protocol: string;
  host: string;
  port: number;
  method?: string | null;
  tls_sni?: string | null;
  enabled: boolean;
  favorite: boolean;
  tags: string[];
  subscription_id?: string | null;
  source: string;
  has_secret: boolean;
  gateway_id?: string | null;
  probe?: GatewayProbe | null;
}

export interface SubscriptionView {
  id: string;
  name: string;
  kind?: "clash" | "outline_dynamic";
  source_label: string;
  enabled: boolean;
  auto_refresh: boolean;
  refresh_interval_hours: number;
  updated_at_ms: number;
  last_error?: string | null;
  usage?: SubscriptionUsage | null;
  node_count: number;
  available_count: number;
  unsupported_nodes: number;
}

export interface ProxyCenterView {
  recovery?: {
    state:
      | "checking"
      | "healthy"
      | "switched"
      | "fallback"
      | "blocked"
      | "direct"
      | "partial"
      | "unverified";
    node?: string | null;
    latency_ms?: number | null;
    candidates: number;
    unavailable: number;
    reason?: string | null;
  } | null;
  profile_id: string;
  profile_name: string;
  revision: number;
  mode: string;
  default_target: Target;
  default_target_label: string;
  nodes: ProxyNodeView[];
  groups: ProxyGroup[];
  subscriptions: SubscriptionView[];
  app_ingresses: AppIngressRuntimeView[];
  gateway: GatewayStatus;
  system_proxy: SystemProxyStatus;
  probe_target: string;
  probe_interval_seconds: number;
  import_issues: ConfigIssue[];
  blocking_issues: ConfigIssue[];
  last_probe_at_ms?: number | null;
}

export interface PolicyQuotaView {
  quota_bytes?: number | null;
  period?: "daily" | "monthly" | null;
  used_bytes: number;
  period_start_ms: number;
  exceeded: boolean;
}

export interface AppPolicyConnectionView {
  id: number;
  status: string;
  protocol: string;
  target_host: string;
  target_port: number;
  domain?: string | null;
  domain_evidence?: string | null;
  dns_path?: string | null;
  rule_label?: string | null;
  outbound_label?: string | null;
  outbound_kind?: string | null;
  app_name?: string | null;
  upload_bytes: number;
  download_bytes: number;
  started_at_ms: number;
  ended_at_ms?: number | null;
  duration_ms: number;
  failure_category?: string | null;
  failure_message?: string | null;
  disconnectable: boolean;
}

export interface AppPolicyView {
  id: string;
  identity_key: string;
  label: string;
  mode: string;
  target_label?: string | null;
  enabled: boolean;
  status: string;
  listen?: string | null;
  planned_listen?: string | null;
  accepted: number;
  active_connections: number;
  upload_limit_kbps?: number | null;
  download_limit_kbps?: number | null;
  max_connections?: number | null;
  quota: PolicyQuotaView;
  launch_env?: string | null;
  rules: Rule[];
  route_after_rules_label?: string | null;
  last_connection?: AppPolicyConnectionView | null;
  last_success?: AppPolicyConnectionView | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface ObservedAppSummary {
  active_exits?: string[];
  app_key: string;
  label: string;
  active_connections: number;
  connections: number;
  upload_bytes: number;
  download_bytes: number;
  pids: number[];
  controllable: boolean;
}

export interface ObservationCoverage {
  source: string;
  process_count: number;
  connection_count: number;
  active_processes_with_traffic: number;
  limitations: string[];
}

export interface AppsView {
  profile_id: string;
  policies: AppPolicyView[];
  observed_apps: ObservedAppSummary[];
  coverage: ObservationCoverage;
}

export interface GatewayConnection {
  id: number;
  status: string;
  protocol: string;
  network: string;
  target_host: string;
  target_port: number;
  domain?: string | null;
  domain_evidence?: string | null;
  dns_path?: string | null;
  resolved_ips: string[];
  source_ip: string;
  source_port: number;
  app_name?: string | null;
  process_name?: string | null;
  process_pid?: number | null;
  executable_path?: string | null;
  ingress: string;
  app_policy_id?: string | null;
  app_policy_label?: string | null;
  app_key?: string | null;
  rule_id?: string | null;
  rule_label?: string | null;
  outbound_id?: string | null;
  outbound_label?: string | null;
  outbound_kind?: string | null;
  upload_bytes: number;
  download_bytes: number;
  started_at_ms: number;
  updated_at_ms: number;
  ended_at_ms?: number | null;
  duration_ms: number;
  detail?: string | null;
  failure?: {
    category: string;
    code?: string | null;
    message?: string | null;
  } | null;
  disconnectable: boolean;
}

export interface ObservedConnection {
  id: string;
  origin: string;
  transport: string;
  family: string;
  local_addr: string;
  local_port: number;
  remote_addr: string;
  remote_port: number;
  pid?: number | null;
  process_name?: string | null;
  app_key?: string | null;
  app_label?: string | null;
  domain?: string | null;
  domain_evidence: string;
  state: string;
  interface?: string | null;
  ingress: string;
  rule_id?: string | null;
  rule_label?: string | null;
  outbound_id?: string | null;
  outbound_label?: string | null;
  outbound_kind?: string | null;
  upload_bytes: number;
  download_bytes: number;
  started_at_ms?: number | null;
  observed_at_ms: number;
  failure?: string | null;
  controllable: boolean;
  control_reason?: string | null;
  exit_verified: boolean;
  exit_label?: string | null;
}

export interface ProcessTrafficDelta {
  pid: number;
  name: string;
  upload_bytes: number;
  download_bytes: number;
  upload_bytes_per_sec: number;
  download_bytes_per_sec: number;
  upload_total: number;
  download_total: number;
}

export interface ObservationSnapshot {
  connections: ObservedConnection[];
  traffic: ProcessTrafficDelta[];
  coverage: ObservationCoverage;
  sampled_at_ms: number;
}

export interface UnifiedConnectionsView {
  gateway: {
    stats: ConnectionStats;
    connections: GatewayConnection[];
    failures: {
      id: number;
      at_ms: number;
      protocol: string;
      target_host: string;
      target_port: number;
      app_name?: string | null;
      ingress: string;
      rule_label?: string | null;
      outbound_label?: string | null;
      category: string;
      code?: string | null;
      message?: string | null;
    }[];
    sampled_at_ms: number;
    limitations: string[];
  };
  system: ObservationSnapshot;
  sampled_at_ms: number;
  limitations: string[];
}

export interface ProcessView {
  pid: number;
  ppid: number;
  uid: number;
  user: string;
  name: string;
  executable: string;
  command_redacted: string;
  status: string;
  cpu_percent: number;
  memory_bytes: number;
  started_at_text: string;
  started_at_ms?: number | null;
  elapsed_seconds: number;
  is_self: boolean;
  killable: boolean;
  protected_reason?: string | null;
}

export interface ProcessInventory {
  processes: ProcessView[];
  total: number;
  sampled_at_ms: number;
  self_uid: number;
  limitations: string[];
}

export interface ProcessPageView {
  inventory: ProcessInventory;
  traffic: ProcessTrafficDelta[];
  connection_counts: Record<string, number>;
  app_keys: Record<string, string>;
  app_labels: Record<string, string>;
  sampled_at_ms: number;
  limitations: string[];
}

export interface TerminateResult {
  pid: number;
  signal: "term" | "kill";
  signal_sent: boolean;
  exited: boolean;
  waited_ms: number;
  detail: string;
}

export interface AppRestartResult {
  policy_id: string;
  label: string;
  was_running: boolean;
  terminated: number;
  launched: boolean;
  pid?: number | null;
  executable: string;
}

export interface ImportPreviewView {
  preview_id?: string | null;
  can_confirm: boolean;
  secret_count: number;
  profile: Profile;
  report: {
    source: string;
    issues: ConfigIssue[];
    converted_nodes: number;
    converted_groups: number;
    converted_rules: number;
    unsupported_nodes: string[];
    unsupported_sections: string[];
  };
  blocking_issues: ConfigIssue[];
  detected_format?: string | null;
}

export interface SubscriptionPlanView {
  plan_id: string;
  can_confirm: boolean;
  summary: {
    subscription_id?: string | null;
    name: string;
    source_label: string;
    added: number;
    updated: number;
    removed: number;
    unchanged: number;
    unsupported_nodes?: number;
    added_nodes: {
      id: string;
      label: string;
      protocol: string;
      host: string;
      port: number;
    }[];
    updated_nodes: {
      id: string;
      label: string;
      protocol: string;
      host: string;
      port: number;
    }[];
    removed_nodes: {
      id: string;
      label: string;
      protocol: string;
      host: string;
      port: number;
    }[];
    issues: ConfigIssue[];
    blocking: boolean;
    usage?: SubscriptionUsage | null;
  };
  blocking_issues: ConfigIssue[];
}

export interface ConnectOutcome {
  status: GatewayStatus;
  system_proxy: SystemProxyStatus;
  warnings: string[];
}

export interface DnsLookupResult {
  host: string;
  addresses: string[];
  source: string;
  cached: boolean;
  duration_ms: number;
}

export interface DnsIngressStatsView {
  queries: number;
  fake_answers: number;
  direct_answers: number;
  forwarded: number;
  rejected: number;
  failures: number;
  fake_entries: number;
  evidence_entries: number;
}

export interface DnsDecisionView {
  at_ms: number;
  domain: string;
  qtype: number;
  app_key?: string | null;
  rule_id?: string | null;
  rule_label?: string | null;
  outbound_label?: string | null;
  outbound_kind?: string | null;
  path: string;
  rcode: number;
  cached: boolean;
  duration_ms: number;
}

export interface DnsStateView {
  config: DnsConfig;
  cache_entries: number;
  cache_hits: number;
  cache_misses: number;
  queries: number;
  ingress: DnsIngressStatsView;
  recent: DnsDecisionView[];
}

export interface HttpsDebugView {
  settings: {
    enabled: boolean;
    authorized_hosts: string[];
    max_body_bytes: number;
  };
  ca_present: boolean;
  ca_fingerprint?: string | null;
  ca_created_at_ms?: number | null;
  ca_cert_pem?: string | null;
  captured_requests: number;
  dropped_requests: number;
  limitations: string[];
}

export interface HttpRequestView {
  id: number;
  connection_id: number;
  method: string;
  url: string;
  host: string;
  status?: number | null;
  duration_ms: number;
  started_at_ms: number;
  rule_label: string;
  outbound_label: string;
  modules: string[];
  request_headers: { name: string; value: string }[];
  response_headers: { name: string; value: string }[];
  request_body?: string | null;
  response_body?: string | null;
  request_body_truncated: boolean;
  body_redacted: boolean;
  notes: string[];
  scripts: {
    module: string;
    script: string;
    stage: string;
    outcome: string;
    duration_ms: number;
    changed: string[];
    notes: string[];
    unsupported: string[];
    error?: string | null;
  }[];
  failure?: string | null;
  failure_kind?: string | null;
}

export interface ModuleCapabilities {
  id: string;
  name: string;
  enabled: boolean;
  active: boolean;
  hosts: string[];
  rules: number;
  scripts: number;
  unsupported: number;
  external_resources: string[];
  effective: string[];
  preview_only: string[];
  rule_status: string;
  header_status: string;
  error?: string | null;
}

export interface ModuleSetView {
  modules: ModuleCapabilities[];
  active: number;
}

export interface ModulePreviewView {
  name: string;
  description?: string | null;
  rule_lines: string[];
  requested_hosts: string[];
  unauthorized_hosts: string[];
  script_previews: {
    name: string;
    stage: string;
    supported: boolean;
    notes: string[];
  }[];
  external_resources: string[];
  unsupported: { line: number; text: string; reason: string }[];
  effective: string[];
  preview_only: string[];
  rule_status: string;
  header_status: string;
  can_enable: boolean;
  blockers: string[];
  warnings: string[];
}

export interface AiConnectionLink {
  connection_id: number;
  target_host: string;
  target_port: number;
  outbound_id?: string | null;
  outbound_label?: string | null;
  outbound_kind?: string | null;
  rule_id?: string | null;
  rule_label?: string | null;
  upload_bytes: number;
  download_bytes: number;
  status: string;
  active: boolean;
}

export interface AiCorrelation {
  routing_enabled?: boolean;
  model?: string | null;
  request_id: string;
  client: string;
  route: string;
  provider_id?: string | null;
  provider_name?: string | null;
  provider_hosts: string[];
  started_at_ms: number;
  ended_at_ms: number;
  connections: AiConnectionLink[];
  gateway_controlled: boolean;
  local_bypass: boolean;
  evidence: string;
  note: string;
}

export interface AiCorrelationView {
  enabled: boolean;
  ai_ingress_active: boolean;
  shim_url?: string | null;
  in_flight: {
    request_id: string;
    client: string;
    route: string;
    provider_id?: string | null;
    provider_name?: string | null;
    provider_hosts: string[];
    started_at_ms: number;
  }[];
  correlations: AiCorrelation[];
  limitations: string[];
}

export interface ExportView {
  json: string;
  secret_note: string;
}

export interface StartupWarningsView {
  warnings: string[];
}
export type AppPolicyMode = AppPolicy["mode"];
export type GroupType = ProxyGroup["group_type"];

export interface InstalledApp {
  identity_key: string;
  label: string;
  bundle_id?: string | null;
  path: string;
  bundle_path: string;
}

export interface TransparentBridgeInfo {
  socket_path: string;
  token_path: string;
  protocol_version: number;
}

export interface TransparentServiceStatus {
  platform_supported: boolean;
  enabled: boolean;
  bridge_running: boolean;
  gateway_ready: boolean;
  socket_path?: string | null;
  protocol_version: number;
  peer_requirement_configured: boolean;
  connected_clients: number;
  detail?: string | null;
  bridge?: TransparentBridgeInfo | null;
}

export interface TransparentHostStatus {
  ok?: boolean;
  error?: string;
  host_bundle_id?: string;
  extension_bundle_id?: string;
  embedded: boolean;
  host_entitlement: boolean;
  system_extension_install_entitlement?: boolean;
  activation_state: string;
  configured: boolean;
  enabled: boolean;
  connection_state: string;
  last_error?: string | null;
  embedded_version?: string | null;
  embedded_cdhash?: string | null;
  installed_found?: boolean;
  installed_version?: string | null;
  installed_cdhash?: string | null;
  installed_state?: string | null;
  installed_origin?: string | null;
  identity_match?: boolean;
  identity_state?: string | null;
}

export interface TransparentCenterView {
  service: TransparentServiceStatus;
  host: TransparentHostStatus;
  stop_warning?: unknown;
}

export interface TunStats {
  packets_in: number;
  packets_out: number;
  packets_invalid: number;
  packets_too_large: number;
  packets_unsupported: number;
  packets_dropped: number;
  rx_queue_full: number;
  tx_queue_full: number;
  tcp_connections_opened: number;
  tcp_connections_active: number;
  tcp_connections_closed: number;
  tcp_connections_rejected: number;
  tcp_connections_failed: number;
  tcp_bytes_uploaded: number;
  tcp_bytes_downloaded: number;
  udp_datagrams_in: number;
  udp_datagrams_out: number;
  udp_datagrams_dropped: number;
  udp_associations_opened: number;
  udp_associations_active: number;
  udp_associations_closed: number;
  udp_ports_active: number;
  icmp_errors_sent: number;
  icmp_echo_rejected: number;
}

export interface TunServiceStatus {
  platform_supported: boolean;
  enabled: boolean;
  bridge_running: boolean;
  gateway_ready: boolean;
  socket_path?: string | null;
  token_path?: string | null;
  protocol_version: number;
  connected_clients: number;
  stats?: TunStats | null;
  mode_state:
    | "disconnected"
    | "starting"
    | "connected"
    | "stopping"
    | "recovering"
    | "error"
    | "conflict";
  mode_detail?: string | null;
  detail?: string | null;
  bridge?: TransparentBridgeInfo | null;
}

export interface TunHostStatus {
  ok?: boolean;
  error?: string;
  provider?: string;
  simulated?: boolean;
  host_bundle_id?: string;
  extension_bundle_id?: string;
  embedded: boolean;
  host_entitlement: boolean;
  system_extension_install_entitlement?: boolean;
  activation_state: string;
  configured: boolean;
  enabled: boolean;
  connection_state: string;
  last_error?: string | null;
  ifname?: string | null;
  mtu?: number | null;
  journal_pending?: boolean;
  last_recovery?: string | null;
  addresses?: Array<{ address: string; prefix_len: number }>;
  tunnel_routes?: string[];
  bypass_routes?: string[];
  dns_servers?: string[];
  health_state?: string | null;
  health_detail?: string | null;
  health_consecutive_failures?: number | null;
  helper_state?: string | null;
  helper_bundled_present?: boolean | null;
  helper_installed_present?: boolean | null;
  helper_installable?: boolean | null;
  helper_detail?: string | null;
}

export interface CoexistenceEvidence {
  interface: string;
  family?: "v4" | "v6" | null;
  destination_prefix: string;
  scope: "global" | "interface_scoped" | "link_local";
  existing_next_hop?: string | null;
  planned_next_hop?: string | null;
  owner: "mux_layer" | "system" | "third_party" | "unknown";
  ownership_confidence: "confirmed" | "inferred" | "unknown";
  provider_hint?: string | null;
  conflict_type: string;
  coexist_condition?: string | null;
  user_action: string;
}

export interface CoexistenceFindingView {
  scenario: string;
  classification: "no_conflict" | "partial" | "explicit" | "unconfirmed";
  detail?: string | null;
  blocking: boolean;
  summary: string;
  evidence: CoexistenceEvidence[];
}

export interface CoexistencePhysicalEgress {
  family: "v4" | "v6";
  interface: string;
  gateway?: string | null;
}

export interface CoexistencePreservedRoute {
  interface: string;
  family: "v4" | "v6";
  destination: string;
  owner: CoexistenceEvidence["owner"];
  ownership_confidence: CoexistenceEvidence["ownership_confidence"];
  provider_hint?: string | null;
  scenario: string;
  reason: string;
}

export interface CoexistenceInterface {
  name: string;
  role: "loopback" | "physical" | "tunnel_like" | "virtual_other";
  up: boolean;
  running: boolean;
  mtu?: number | null;
  addresses: string[];
  owner: CoexistenceEvidence["owner"];
  ownership_confidence: CoexistenceEvidence["ownership_confidence"];
  provider_hint?: string | null;
  has_traffic_address: boolean;
}

export interface CoexistenceProvider {
  id: string;
  name: string;
  installed: boolean;
  running: boolean;
  pids: number[];
  notes: string[];
}

export interface CoexistenceDnsSuffix {
  suffix: string;
  servers: string[];
  interface?: string | null;
}

export interface CoexistenceDnsResolver {
  id: string;
  domains: string[];
  nameservers: string[];
  interface?: string | null;
  reachable?: boolean | null;
  role: "own" | "global" | "domain_scoped" | "interface_scoped";
  owner: CoexistenceEvidence["owner"];
  ownership_confidence: CoexistenceEvidence["ownership_confidence"];
}

export interface CoexistenceLocalProxy {
  process: string;
  pid: number;
  address: string;
  loopback: boolean;
}

export interface CoexistenceReconcileStatus {
  state: string;
  last_checked_at_ms: number;
  last_event?: string | null;
  checks: number;
}

export interface CoexistenceView {
  strategy: "auto" | "selective" | "exclusive";
  classification: CoexistenceFindingView["classification"];
  detail?: string | null;
  summary: string;
  observed_at_ms: number;
  inventory_generation: number;
  capture_routes: string[];
  physical_egress: CoexistencePhysicalEgress[];
  preserved_routes: CoexistencePreservedRoute[];
  interfaces: CoexistenceInterface[];
  detected_vpns: CoexistenceProvider[];
  local_proxies: CoexistenceLocalProxy[];
  preserved_dns: CoexistenceDnsSuffix[];
  dns_resolvers: CoexistenceDnsResolver[];
  fallback_system_dns: string[];
  findings: CoexistenceFindingView[];
  own: {
    interface?: string | null;
    journal_present: boolean;
    journal_pending: boolean;
    journal_stage?: string | null;
    routes: string[];
  };
  limitations: string[];
  reconcile: CoexistenceReconcileStatus;
}

export interface TunCenterView {
  service: TunServiceStatus;
  host: TunHostStatus;
  host_transitional: boolean;
}

export interface TransparentUninstallResult {
  removed: unknown;
  deactivated: unknown;
  host: TransparentHostStatus;
}

export type TakeoverModeValue =
  | "local_proxy"
  | "system_proxy"
  | "transparent"
  | "tun";

export type TakeoverActiveMode = TakeoverModeValue | "none";

export interface TakeoverModeCardView {
  available: boolean;
  state: string;
  detail?: string | null;
}

export interface TakeoverView {
  proxy_service: {
    running: boolean;
    state: string;
    listen?: string | null;
    auto_connect: boolean;
  };
  active_mode: TakeoverActiveMode;
  configured_mode: TakeoverModeValue;
  transitional: boolean;
  starting_mode?: TakeoverModeValue | null;
  modes: {
    local_proxy: TakeoverModeCardView;
    system_proxy: TakeoverModeCardView & {
      raw_state: string;
      supported: boolean;
    };
    transparent: TakeoverModeCardView & {
      requires_approval: boolean;
      identity_state?: string | null;
      installed_version?: string | null;
      embedded_version?: string | null;
    };
    tun: TakeoverModeCardView & {
      installable: boolean;
      helper_state: string;
      bundled_present: boolean;
      installed_present: boolean;
      simulated: boolean;
    };
  };
  recovery: {
    state:
      | "ready"
      | "recovering"
      | "done"
      | "failed"
      | "conflict"
      | "needs_action"
      | "idle";
    can_retry: boolean;
    detail?: string | null;
  };
}

export interface DiagnosticCheck {
  key:
    | "internet"
    | "dns"
    | "local"
    | "automatic"
    | "compatibility"
    | "node"
    | "access"
    | "rules";
  state: "normal" | "warning" | "error" | "skipped" | "unknown";
  reason: string;
  action?:
    | "dns"
    | "start"
    | "startup"
    | "proxy"
    | "connections"
    | "takeover"
    | "extensions"
    | "rules"
    | null;
  evidence: Record<string, unknown>;
}
