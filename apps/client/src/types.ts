// Typed mirror of the desktop agent's command and event payloads. These are
// wire types, not UI state: no business decision reads translated text.

export type RemoteService = "terminal" | "files" | "desktop";
export type ShareService = "terminal" | "files" | "desktop" | "exit";
export type SharePurpose = "shared" | "personal";
export type SharedDirection = "granted_by_me" | "granted_to_me";

export interface MeshError {
  code: number;
  context?: string;
}

export type SshErrorKind =
  | "unknown_host_key"
  | "host_key_changed"
  | "auth_required"
  | "auth_failed"
  | "setup_required"
  | "conflict"
  | "connection_failed"
  | "permission_denied"
  | "remote_service_unavailable"
  | "protocol"
  | "cancelled"
  | "io";

export interface HostKeyPrompt {
  device_id: string;
  fingerprint: string;
  algorithm: string;
  changed: boolean;
}

export interface SshError {
  kind: SshErrorKind;
  message: string;
  host_key?: HostKeyPrompt;
}

export type AppError = MeshError | SshError;

export interface IdentitySummary {
  device_id: string;
  fingerprint: string;
  identity_public: string;
  noise_public: string;
  created_at_ms: number;
  store: string;
  profile: string;
}

export interface ControllerStatus {
  url: string;
  pinned_public_hex: string;
  fingerprint: string;
  error: MeshError | null;
}

export interface ControllerProbe {
  url: string;
  version: string;
  protocol: string;
  public_hex: string;
  fingerprint: string;
}

export type SshProfileState =
  | "not_configured"
  | "key_missing"
  | "host_key_missing"
  | "ready";

export interface SshProfileView {
  state: SshProfileState;
  configured: boolean;
  username: string | null;
  alias: string | null;
  alias_include: boolean;
  alias_installed: boolean;
  alias_error: string | null;
  host_key_fingerprint: string | null;
  key_present: boolean;
}

export interface SshRevokeOutcome {
  remote_key_removed: boolean;
  warning: string | null;
}

export interface DeviceView {
  network_id: string;
  network_name: string;
  device_id: string;
  display_name: string;
  role: string;
  is_local: boolean;
  connected: boolean;
  trusted: boolean;
  address_v4: string | null;
  address_v6: string | null;
  services: RemoteService[];
  personal: boolean;
  shared_direction: SharedDirection | null;
  shared_services: ShareService[];
  ssh: SshProfileView;
}

export interface NetworkView {
  network_id: string;
  name: string;
  role: string;
  joined_at_ms: number;
  members: DeviceView[];
}

export type SessionState =
  | "idle"
  | "connecting"
  | "connected"
  | "reconnecting"
  | "degraded"
  | "failed"
  | "disconnecting";

export interface RelayTicketStatus {
  relay_endpoint?: string;
  relay_wss_endpoint?: string | null;
  state: string;
  generation: number;
  expires_at_ms: number;
  remaining_ms: number;
  renew_at_ms: number;
  renewals: number;
  renewal_failures: number;
  last_renewal_at_ms?: number | null;
  registration: string;
  last_registration_at_ms?: number | null;
  last_error?: MeshError | null;
}

export interface AuthorizationStatus {
  epoch: number;
  lease_remaining_ms: number;
  lease_ttl_ms: number;
  updates: number;
  clock_skew_ms: number;
  last_update_ms: number;
  last_error?: MeshError | null;
}

export interface SessionView {
  state: SessionState;
  desired: boolean;
  network: string | null;
  peer: string | null;
  peer_name: string | null;
  role: string | null;
  health: string | null;
  path: string | null;
  underlay: string | null;
  endpoint: string | null;
  rtt_ms: number | null;
  local_ipv4: string | null;
  local_ipv6: string | null;
  peer_ipv4: string | null;
  peer_ipv6: string | null;
  tun: string | null;
  tx_bytes: number;
  rx_bytes: number;
  inbound_blocked: number;
  epoch: number;
  generation: number;
  rekeys_completed: number;
  rekey_failures: number;
  keepalive_timeouts: number;
  last_rekey_error: MeshError | null;
  path_generation: number;
  path_switches: number;
  direct_probes: number;
  send_failures: number;
  relay_ticket: RelayTicketStatus | null;
  authorization: AuthorizationStatus | null;
  last_error: MeshError | null;
  updated_at_ms: number;
}

export interface HelperStatus {
  socket: string;
  available: boolean;
  detail: string;
}

export interface DiscoveredPeer {
  device_id: string;
  display_name: string;
  identity_public: string;
  addresses: string[];
  network_ids: string[];
  last_seen_ms: number;
  known_member: boolean;
  trusted: boolean;
}

export interface DiscoveryView {
  available: boolean;
  detail: string;
  peers: DiscoveredPeer[];
}

export interface InboundRemotePolicy {
  allow_trusted: boolean;
  terminal: boolean;
  files: boolean;
  desktop: boolean;
}

export interface RemoteGrantView {
  device_id: string;
  display_name: string;
  service: RemoteService;
  granted_at_ms: number;
  expires_at_ms: number;
}

export interface DesktopSnapshot {
  identity: IdentitySummary;
  device_name: string;
  state_dir: string;
  config_path: string;
  controller: ControllerStatus | null;
  networks: NetworkView[];
  devices: DeviceView[];
  session: SessionView;
  discovery: DiscoveryView;
  onboarding_complete: boolean;
  inbound_remote: InboundRemotePolicy;
  helper: HelperStatus;
  auto_connect: boolean;
  stun_server: string | null;
  control_plane_proxy: ControlPlaneNetworkPolicy;
  remote_grants: RemoteGrantView[];
  personal_network_id: string | null;
  personal_pairing: { network_id: string; expires_at_ms: number } | null;
  exit_provider_enabled: boolean;
  exit_provider_full_tunnel: boolean;
  refreshed_at_ms: number;
}

export interface PersonalPairingCodeView {
  network_id: string;
  code: string;
  expires_at_ms: number;
}

export interface ShareCodeView {
  configured: boolean;
  code: string | null;
  created_at_ms: number;
}

export interface PendingShareView {
  request_id: string;
  requester_device_id: string;
  display_name: string;
  purpose: SharePurpose;
  requested_at_ms: number;
}

export interface ShareView {
  configured: boolean;
  code: string | null;
  created_at_ms: number;
  pending: PendingShareView[];
  error: MeshError | null;
}

export interface ShareProgressView {
  request_id: string;
  owner_device_id: string;
  owner_name: string;
  purpose: SharePurpose;
  status: string;
}

export interface ShareStatusView {
  request_id: string;
  status: string;
  purpose: SharePurpose;
  owner_name: string;
  network_id: string | null;
  services: ShareService[];
  reason: string | null;
}

export interface SharedDeviceView {
  network_id: string;
  device_id: string;
  display_name: string;
  direction: SharedDirection;
  services: ShareService[];
  granted_at_ms: number;
}

export type ControlPlaneNetworkPolicy =
  | { mode: "direct" }
  | { mode: "environment" }
  | { mode: "explicit"; url: string; no_proxy?: string | null };

export interface InviteView {
  network_id: string;
  code: string;
  expires_at_ms: number;
}

export interface JoinProgress {
  network_id: string;
  pending_id: string;
  status: string;
  network_name: string | null;
}

export interface MembersView {
  network_id: string;
  name: string;
  role: string;
  epoch: number;
  lease_ttl_ms: number;
  members: DeviceView[];
  revoked: string[];
  server_time_ms: number;
}

export interface PendingJoinView {
  pending_id: string;
  device_id: string;
  display_name: string;
  requested_at_ms: number;
}

export interface RemoteServiceStatus {
  address: string;
  ssh_listening: boolean;
  screen_sharing_listening: boolean;
  checked_at_ms: number;
}

export interface RemoteEntry {
  name: string;
  path: string;
  is_dir: boolean;
  is_symlink: boolean;
  size: number;
  modified_seconds: number | null;
  permissions: number | null;
}

export interface RemoteListing {
  path: string;
  entries: RemoteEntry[];
}

export interface LocalEntry {
  name: string;
  path: string;
  is_dir: boolean;
  is_symlink: boolean;
  size: number;
  modified_seconds: number | null;
  permissions: number | null;
}

export interface LocalListing {
  path: string;
  home: string;
  entries: LocalEntry[];
}

export type WindowKind = "terminal" | "files" | "main";

export interface WindowContext {
  kind: Exclude<WindowKind, "main">;
  deviceId: string;
  deviceName: string;
  sessionId: string | null;
}

export interface RemoteTerminalSession {
  id: string;
  name: string;
  attached: boolean;
}

export interface SftpOpenView {
  session_id: string;
  home: string;
}

export type TerminalEvent =
  | { type: "ready"; persistent: boolean }
  | {
      type: "reconnecting";
      attempt: number;
      delay_ms: number;
      reason: string;
    }
  | { type: "restored"; attempt: number; persistent: boolean }
  | { type: "input_dropped"; bytes: number }
  | { type: "input_uncertain"; bytes: number }
  | { type: "data"; stream: number; data: string }
  | { type: "heartbeat"; at_ms: number }
  | { type: "exit"; code: number }
  | { type: "closed"; reason: string }
  | { type: "error"; message: string };

export type TransferEvent =
  | { type: "progress"; transferred: number; total: number | null }
  | {
      type: "completed";
      transfer_id: string;
      sha256: string;
      size: number;
      local_path: string;
      remote_path: string;
    }
  | { type: "failed"; transfer_id: string; message: string }
  | { type: "cancelled"; transfer_id: string };

export interface NetworkInterfaceAddress {
  address: string;
  prefix_len: number;
  family: "v4" | "v6";
}

export interface NetworkInterface {
  name: string;
  kind: string;
  up: boolean;
  running: boolean;
  mtu: number | null;
  addresses: NetworkInterfaceAddress[];
}

export type RouteDestination =
  | { kind: "default" }
  | { kind: "prefix"; address: string; prefix_len: number }
  | { kind: "host"; address: string }
  | { kind: "unparsed"; display: string };

export interface NetworkRoute {
  destination: RouteDestination;
  gateway: string | null;
  interface: string;
  flags: string[];
  family: "v4" | "v6";
}

export interface DefaultRoute {
  family: "v4" | "v6";
  gateway: string | null;
  interface: string;
  flags: string[];
}

export interface DnsResolver {
  id: string;
  domains: string[];
  nameservers: string[];
  interface: string | null;
  reachable: boolean | null;
}

export interface ProxyEndpoint {
  host: string;
  port: number;
}

export interface SystemProxyConfig {
  http: ProxyEndpoint | null;
  https: ProxyEndpoint | null;
  socks: ProxyEndpoint | null;
  pac_url: string | null;
  bypass: string[];
  observed: boolean;
}

export interface ProxyEnvironment {
  http: ProxyEndpoint | null;
  https: ProxyEndpoint | null;
  all: ProxyEndpoint | null;
  all_scheme: string | null;
  no_proxy: string[];
  variables: string[];
}

export interface ProxyListener {
  pid: number;
  process: string;
  address: string;
  loopback: boolean;
}

export interface VpnProvider {
  id: string;
  name: string;
  installed: boolean;
  running: boolean;
  pids: number[];
  ownership: string;
  notes: string[];
}

export interface NetworkSnapshot {
  generation: number;
  observed_at_ms: number;
  platform: string;
  interfaces: NetworkInterface[];
  routes: NetworkRoute[];
  default_routes: DefaultRoute[];
  dns_resolvers: DnsResolver[];
  system_proxy: SystemProxyConfig;
  process_proxy: ProxyEnvironment;
  proxy_listeners: ProxyListener[];
  vpn_providers: VpnProvider[];
  mesh: {
    underlay_interface: string | null;
    controller_hosts: string[];
    control_plane_policy: string;
  } | null;
  limitations: string[];
}

export interface NetworkConflict {
  code: string;
  severity: "info" | "low" | "medium" | "high";
  confidence: "confirmed" | "observed" | "inferred";
  summary: string;
  evidence: string[];
  affected: string[];
  remedy: string;
  requires_authorization: boolean;
}

export interface ProxyProbe {
  protocol: "http_connect" | "socks5" | "shadowsocks";
  endpoint: ProxyEndpoint;
  target: { host: string; port: number };
  handshake:
    | "available"
    | "authentication_required"
    | "authentication_failed"
    | "unsupported"
    | "rejected"
    | "timeout"
    | "unreachable";
  tcp_reachable: boolean;
  tcp_connect_supported: boolean;
  udp_supported: boolean | null;
  latency_ms: number | null;
  detail: string;
  observed_at_ms: number;
}

export interface ProxyDiscoveryView {
  target: string;
  probes: ProxyProbe[];
  limitations: string[];
}

export type ProxyDecision =
  | { kind: "direct" }
  | { kind: "http_connect"; endpoint: ProxyEndpoint; source: "system" | "environment" }
  | { kind: "socks5"; endpoint: ProxyEndpoint; source: "system" | "environment" }
  | { kind: "pac_configured"; source: "system" | "environment" };

export type TraceOutcome =
  | { kind: "connected"; stage: "resolve" | "route" | "proxy" | "tcp"; latency_ms: number }
  | { kind: "failed"; stage: "resolve" | "route" | "proxy" | "tcp"; reason: string };

export interface ConnectionTrace {
  generation: number;
  target: string;
  resolved: string[];
  selected: string | null;
  route: { gateway: string | null; interface: string; detail: string } | null;
  egress_interface: string | null;
  proxy: ProxyDecision;
  outcome: TraceOutcome;
  limitations: string[];
  observed_at_ms: number;
}

export interface NetworkInspectorView {
  snapshot: NetworkSnapshot;
  conflicts: NetworkConflict[];
}

export type Page = "devices" | "voice" | "network" | "networks" | "exit" | "remote" | "publish" | "settings";

export type GatewayState =
  | "disabled"
  | "starting"
  | "running"
  | "recovering"
  | "stopping"
  | "failed";

export type GatewayOutboundKind = "http_connect" | "socks5" | "shadowsocks";

export type GatewayMode = "rule" | "global" | "direct";

export type GatewayRuleKind = "domain" | "domain_suffix" | "ip_cidr";

export type RuleTarget =
  | { kind: "direct" }
  | { kind: "reject" }
  | { kind: "default_exit" }
  | { kind: "outbound"; id: string };

export interface GatewayRuleConfig {
  id: string;
  kind: GatewayRuleKind;
  value: string;
  target: RuleTarget;
}

export interface GatewayOutboundConfig {
  id: string;
  label: string;
  kind: GatewayOutboundKind;
  endpoint: ProxyEndpoint;
  method?: string | null;
  secret_reference?: string | null;
  enabled: boolean;
  subscription_id?: string | null;
}

export interface GatewaySubscriptionConfig {
  id: string;
  name: string;
  source?: string | null;
  url_reference?: string | null;
  updated_at_ms: number;
}

export interface GatewayConfig {
  enabled: boolean;
  listen_port: number;
  default_outbound?: string | null;
  mode: GatewayMode;
  rules: GatewayRuleConfig[];
  default_target: RuleTarget;
  outbounds: GatewayOutboundConfig[];
  subscriptions: GatewaySubscriptionConfig[];
}

export type GatewaySelection =
  | { kind: "direct" }
  | { kind: "outbound"; id: string };

export interface InboundStatus {
  listen: string;
  accepted: number;
  rejected: number;
  active: number;
  http_tunnels: number;
  socks5_tunnels: number;
  udp_associations: number;
  udp_active: number;
  udp_datagrams: number;
  udp_rejected: number;
}

export interface GatewayStatus {
  state: GatewayState;
  detail: string;
  listen: string | null;
  generation: number;
  selected: GatewaySelection | null;
  counters: InboundStatus | null;
  error: MeshError | null;
  updated_at_ms: number;
}

export interface GatewayOutboundView {
  id: string;
  label: string;
  kind: GatewayOutboundKind;
  endpoint: ProxyEndpoint;
  method: string | null;
  enabled: boolean;
  is_default: boolean;
  state:
    | "discovered"
    | "verifying"
    | "available"
    | "degraded"
    | "unavailable"
    | "needs_authorization"
    | "unsupported";
  latency_ms: number | null;
  detail: string | null;
  subscription_id: string | null;
  has_credentials: boolean;
}

export interface GatewayRuleView {
  id: string;
  kind: GatewayRuleKind;
  value: string;
  target: RuleTarget;
  target_label: string;
  hits: number;
}

export interface GatewayDefaultRuleView {
  target: RuleTarget;
  target_label: string;
  hits: number;
}

export interface GatewaySubscriptionView {
  id: string;
  name: string;
  source: string | null;
  updated_at_ms: number;
  node_count: number;
  refreshable: boolean;
}

export interface GatewayProbe {
  outbound_id: string | null;
  kind: string;
  target: string;
  available: boolean;
  handshake:
    | "available"
    | "authentication_required"
    | "authentication_failed"
    | "unsupported"
    | "rejected"
    | "timeout"
    | "unreachable";
  tcp: boolean;
  udp: boolean | null;
  latency_ms: number | null;
  detail: string;
  checked_at_ms: number;
}

export interface GatewayView {
  config: GatewayConfig;
  status: GatewayStatus;
  outbounds: GatewayOutboundView[];
  rules: GatewayRuleView[];
  default_rule: GatewayDefaultRuleView;
  subscriptions: GatewaySubscriptionView[];
}

export interface SubscriptionNodePreview {
  label: string;
  kind: GatewayOutboundKind;
  endpoint: ProxyEndpoint;
  method: string | null;
  has_credentials: boolean;
}

export interface UnsupportedSubscriptionNode {
  name: string;
  reason: string;
  line: number | null;
}

export interface SubscriptionPreview {
  preview_id: string;
  source: string;
  format: string;
  nodes: SubscriptionNodePreview[];
  unsupported: UnsupportedSubscriptionNode[];
  bytes: number;
}

export interface SubscriptionApplyResult {
  view: GatewayView;
  valid: number;
  unsupported: number;
}

export type ConnectionProtocol = "http_connect" | "http" | "socks5" | "socks5_udp";

export type ConnectionStatus = "connecting" | "active" | "closed" | "failed" | "rejected";

export type FailureCategory =
  | "rule_rejected"
  | "dns_failure"
  | "proxy_authentication"
  | "proxy_rejected"
  | "proxy_unreachable"
  | "target_unreachable"
  | "upstream_timeout"
  | "outbound_unavailable"
  | "unsupported"
  | "handshake_failed"
  | "io_error"
  | "internal";

export interface ConnectionFailure {
  category: FailureCategory;
  code: string | null;
  message: string | null;
}

export interface ConnectionView {
  id: number;
  status: ConnectionStatus;
  protocol: ConnectionProtocol;
  network: "tcp" | "udp";
  target_host: string;
  target_port: number;
  resolved_ips: string[];
  source_ip: string;
  source_port: number;
  app_name: string | null;
  rule_id: string | null;
  rule_label: string | null;
  outbound_id: string | null;
  outbound_label: string | null;
  outbound_kind: string | null;
  upload_bytes: number;
  download_bytes: number;
  started_at_ms: number;
  updated_at_ms: number;
  ended_at_ms: number | null;
  duration_ms: number;
  detail: string | null;
  failure: ConnectionFailure | null;
  disconnectable: boolean;
}

export interface ConnectionFailureView {
  id: number;
  at_ms: number;
  protocol: ConnectionProtocol;
  target_host: string;
  target_port: number;
  app_name: string | null;
  rule_label: string | null;
  outbound_label: string | null;
  category: FailureCategory;
  code: string | null;
  message: string | null;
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

export interface ConnectionSnapshot {
  stats: ConnectionStats;
  connections: ConnectionView[];
  failures: ConnectionFailureView[];
  sampled_at_ms: number;
  limitations: string[];
}

export interface HttpsDebugSettings {
  enabled: boolean;
  authorized_hosts: string[];
  max_body_bytes: number;
}

export interface HeaderPair {
  name: string;
  value: string;
}

export interface ScriptRunView {
  module: string;
  script: string;
  stage: string;
  outcome: string;
  duration_ms: number;
  changed: string[];
  notes: string[];
  unsupported: string[];
  error: string | null;
}

export interface HttpRequestView {
  id: number;
  connection_id: number;
  method: string;
  url: string;
  host: string;
  status: number | null;
  duration_ms: number;
  started_at_ms: number;
  rule_label: string;
  outbound_label: string;
  modules: string[];
  request_headers: HeaderPair[];
  response_headers: HeaderPair[];
  request_body: string | null;
  response_body: string | null;
  request_body_truncated: boolean;
  body_redacted: boolean;
  notes: string[];
  scripts: ScriptRunView[];
  failure: string | null;
  failure_kind: string | null;
}

export interface HttpsDebugView {
  settings: HttpsDebugSettings;
  ca_present: boolean;
  ca_fingerprint: string | null;
  ca_created_at_ms: number | null;
  ca_cert_pem: string | null;
  captured_requests: number;
  dropped_requests: number;
  limitations: string[];
}

export interface ModuleEntryView {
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
  error: string | null;
}

export interface ModuleSetView {
  modules: ModuleEntryView[];
  active: number;
}

export interface ModuleScriptPreviewView {
  name: string;
  stage: string;
  supported: boolean;
  notes: string[];
}

export interface ModuleUnsupportedView {
  line: number;
  text: string;
  reason: string;
}

export interface ModulePreviewView {
  name: string;
  description: string | null;
  rule_lines: string[];
  requested_hosts: string[];
  unauthorized_hosts: string[];
  script_previews: ModuleScriptPreviewView[];
  external_resources: string[];
  unsupported: ModuleUnsupportedView[];
  effective: string[];
  preview_only: string[];
  rule_status: string;
  header_status: string;
  can_enable: boolean;
  blockers: string[];
  warnings: string[];
}

export type SystemProxyState =
  | "disabled"
  | "active"
  | "occupied"
  | "overridden"
  | "unsupported"
  | "failed";

export interface SystemProxyEndpointView {
  protocol: "http" | "https" | "socks";
  enabled: boolean;
  host: string;
  port: number;
}

export interface SystemProxyStatus {
  supported: boolean;
  state: SystemProxyState;
  owned: boolean;
  /** A journal is on disk (live takeover or unfinished exit). */
  pending_restore: boolean;
  /** A journal from a previous exit still needs an explicit retry. */
  recovery_pending: boolean;
  service: string | null;
  target: ProxyEndpoint | null;
  endpoints: SystemProxyEndpointView[];
  pac_enabled: boolean;
  auto_discovery_enabled: boolean;
  detail: string;
  error: MeshError | null;
}

export interface BuildIdentity {
  product_version: string;
  build_id: string;
  git_revision: string;
  git_short: string;
  source_state: "clean" | "dirty" | "unknown";
  profile: string;
  target: string;
}

export interface DiscoveredProxy {
  id: string;
  label: string;
  endpoint: ProxyEndpoint;
  sources: string[];
  protocols: string[];
  available: boolean;
  /** The listener answered with an authentication challenge. */
  requires_auth: boolean;
  latency_ms: number | null;
  detail: string;
  adopted_outbound: string | null;
  updated_at_ms: number;
}

export interface OutboundConflict {
  id: string;
  label: string;
  kind: GatewayOutboundKind;
  endpoint: string;
  has_credentials: boolean;
  from_subscription: boolean;
}

export interface GatewayDiscoveryView {
  generation: number;
  candidates: DiscoveredProxy[];
  detail: string;
  limitations: string[];
  updated_at_ms: number;
}

export type ExitNodeAvailability =
  | "advertised"
  | "data_plane_ready"
  | "unsupported_type"
  | "withdrawn"
  | "expired";

export interface ExitRoutePrefix {
  address: string;
  prefix_len: number;
}

export interface ExitEgress {
  kind?: string;
  interface?: string | null;
}

export interface ExitNodeCapabilities {
  ipv4: boolean;
  ipv6: boolean;
  tcp: boolean;
  udp: boolean;
  icmp: boolean;
  dns: boolean;
  egress: ExitEgress | null;
  data_plane_ready: boolean;
}

export interface ExitNodeAdvertisementBody {
  version: number;
  network_id: string;
  device_id: string;
  generation: number;
  issued_at_ms: number;
  expires_at_ms: number;
  display_name: string;
  capabilities: ExitNodeCapabilities;
  route_scope: { full_ipv4: boolean; full_ipv6: boolean; prefixes: ExitRoutePrefix[] };
  dns_servers: string[];
  mtu: number;
}

export interface ExitNodeAdvertisementView {
  egress_id: string;
  network_id: string;
  provider_device_id: string;
  advertisement: { body: ExitNodeAdvertisementBody };
  remote_type: string;
  availability: ExitNodeAvailability;
  received_at_ms: number;
  withdrawn: boolean;
  revocation?: unknown;
}

export type ExitApplicationStatus =
  | "pending"
  | "approved"
  | "denied"
  | "revoked"
  | "expired"
  | "withdrawn";

export interface ExitNodeApplicationView {
  application_id: string;
  network_id: string;
  egress_id: string;
  provider_device_id: string;
  consumer_device_id: string;
  status: ExitApplicationStatus;
  requested_at_ms: number;
  decided_at_ms?: number;
  generation: number;
  grant_id?: string;
  consumer_ipv4?: string;
  consumer_ipv6?: string;
  reason?: string;
}

export type ExitGrantStatus = "active" | "revoked" | "expired" | "withdrawn";

export interface ExitNodeGrantView {
  grant_id: string;
  application_id: string;
  network_id: string;
  egress_id: string;
  provider_device_id: string;
  consumer_device_id: string;
  generation: number;
  issued_at_ms: number;
  expires_at_ms: number;
  status: ExitGrantStatus;
  revoked_at_ms?: number;
  reason?: string;
}

export interface PhysicalEgressView {
  name: string;
  kind: string;
  ipv4?: string;
  gateway?: string;
  primary: boolean;
}

export interface ExitRoutePrefix {
  address: string;
  prefix_len: number;
}

export interface ExitStatusView {
  role: "provider" | "consumer";
  network_id: string;
  exit_node_device_id: string;
  grantee_device_id: string;
  grant_id: string;
  generation: number;
  expires_at_ms: number;
  tunnel_ifname: string;
  overlay_ipv4: string;
  egress_interface?: string;
  egress_gateway?: string;
  anchor: string;
  routes: ExitRoutePrefix[];
  activated_at_ms: number;
  forwarding_initial: boolean;
  forwarding_changed: boolean;
  full_tunnel?: boolean;
  ipv6_blocked?: boolean;
  dns_servers?: string[];
  exclude_routes?: ExitRoutePrefix[];
  default_route_interface?: string | null;
}

export interface ExitSessionView {
  state: string;
  detail: string;
  role?: string;
  grant_id?: string;
  tunnel_ifname?: string;
  expires_at_ms?: number;
  grant_generation?: number;
  error?: unknown;
}

export interface RemoteExitView {
  network_id: string;
  local_device_id: string;
  role: string;
  data_plane_supported: boolean;
  data_plane_state:
    | "helper_unavailable"
    | "trust_missing"
    | "pf_unavailable"
    | "blocked"
    | "ready"
    | "active_provider"
    | "active_consumer";
  data_plane_detail: string;
  physical_interfaces: PhysicalEgressView[];
  dns_servers: string[];
  helper_blocked: boolean;
  blocked_reason?: string | null;
  active_exit?: ExitStatusView;
  can_approve: boolean;
  nodes: ExitNodeAdvertisementView[];
  applications: ExitNodeApplicationView[];
  grants: ExitNodeGrantView[];
  server_time_ms: number;
  provider_enabled: boolean;
  provider_full_tunnel: boolean;
  session: ExitSessionView;
}

export interface ProcessView {
  pid: number;
  ppid: number;
  uid: number;
  user: string;
  name: string;
  command: string;
  status: string;
  cpu_percent: number;
  memory_bytes: number;
  killable: boolean;
  is_self: boolean;
}

export interface ProcessSnapshot {
  processes: ProcessView[];
  total: number;
  sampled_at_ms: number;
  limitations: string[];
}

export interface ProcessKillResult {
  pid: number;
  signal: string;
  detail: string;
}
