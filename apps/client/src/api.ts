import { Channel, invoke } from "@tauri-apps/api/core";
import type { VoiceOperation, VoiceResponse } from "./voice";
import type { ProcessKillResult, ProcessSnapshot } from "./types";
import type {
  ControllerProbe,
  ControlPlaneNetworkPolicy,
  DesktopSnapshot,
  DeviceView,
  InboundRemotePolicy,
  InviteView,
  JoinProgress,
  LocalListing,
  MembersView,
  NetworkInspectorView,
  NetworkView,
  MeshError,
  PendingJoinView,
  ProxyDiscoveryView,
  RemoteListing,
  RemoteService,
  RemoteServiceStatus,
  SftpOpenView,
  SshError,
  SshProfileView,
  SshRevokeOutcome,
  TerminalEvent,
  ConnectionTrace,
  ConnectionSnapshot,
  GatewayProbe,
  GatewayView,
  GatewayDiscoveryView,
  GatewayMode,
  GatewayRuleKind,
  HttpsDebugSettings,
  HttpsDebugView,
  HttpRequestView,
  ModulePreviewView,
  ModuleSetView,
  OutboundConflict,
  RuleTarget,
  SubscriptionPreview,
  SubscriptionApplyResult,
  SystemProxyStatus,
  BuildIdentity,
  WindowContext,
  RemoteExitView,
  PersonalPairingCodeView,
  ShareCodeView,
  ShareProgressView,
  ShareStatusView,
  ShareService,
  ShareView,
  SharedDeviceView,
} from "./types";

export type AppError = MeshError | SshError;

export function isSshError(error: unknown): error is SshError {
  return (
    typeof error === "object" &&
    error !== null &&
    typeof (error as { kind?: unknown }).kind === "string" &&
    typeof (error as { message?: unknown }).message === "string"
  );
}

export function isMeshError(error: unknown): error is MeshError {
  return (
    typeof error === "object" &&
    error !== null &&
    typeof (error as { code?: unknown }).code === "number"
  );
}

export const api = {
  voiceRoom: (networkId: string, operation: VoiceOperation) =>
    invoke<VoiceResponse>("voice_room", { request: { network_id: networkId, operation } }),
  snapshot: () => invoke<DesktopSnapshot>("desktop_snapshot"),
  buildIdentity: () => invoke<BuildIdentity>("build_identity"),
  setDeviceName: (name: string) => invoke<void>("set_device_name", { name }),
  ensureDefaultController: () => invoke<boolean>("ensure_default_controller"),
  createPersonalGroup: (allowExit: boolean) =>
    invoke<NetworkView>("create_personal_group", { allowExit }),
  setNetworkPersonal: (networkId: string, personal: boolean) =>
    invoke<void>("set_network_personal", { networkId, personal }),
  beginPersonalPairing: (networkId: string, allowExit: boolean) =>
    invoke<PersonalPairingCodeView>("begin_personal_pairing", { networkId, allowExit }),
  cancelPersonalPairing: () => invoke<void>("cancel_personal_pairing"),
  joinPersonalStatus: (networkId: string, pendingId: string) =>
    invoke<JoinProgress>("join_personal_status", { networkId, pendingId }),
  probePeerServices: (deviceId: string) =>
    invoke<RemoteServiceStatus>("probe_peer_services", { deviceId }),
  shareView: () => invoke<ShareView>("share_view"),
  shareSetCode: (purpose: import("./types").SharePurpose, networkId?: string | null) =>
    invoke<ShareCodeView>("share_set_code", { purpose, networkId: networkId ?? null }),
  shareClearCode: (purpose?: import("./types").SharePurpose) =>
    invoke<ShareCodeView>("share_clear_code", { purpose: purpose ?? null }),
  shareRequest: (code: string) => invoke<ShareProgressView>("share_request", { code }),
  shareStatus: (requestId: string) =>
    invoke<ShareStatusView>("share_status", { requestId }),
  shareApprove: (requestId: string, services: ShareService[]) =>
    invoke<ShareStatusView>("share_approve", { requestId, services }),
  shareReject: (requestId: string) => invoke<void>("share_reject", { requestId }),
  shareRevoke: (deviceId: string) => invoke<void>("share_revoke", { deviceId }),
  sharedDevices: () => invoke<SharedDeviceView[]>("shared_devices"),
  probeController: (url: string) => invoke<ControllerProbe>("probe_controller", { url }),
  setController: (url: string, pinnedPublicHex: string) =>
    invoke<void>("set_controller", { url, pinnedPublicHex }),
  setAutoConnect: (enabled: boolean) => invoke<void>("set_auto_connect", { enabled }),
  setStunServer: (server: string | null) => invoke<void>("set_stun_server", { server }),
  setControlPlaneProxy: (policy: ControlPlaneNetworkPolicy) =>
    invoke<void>("set_control_plane_proxy", { policy }),
  inspectNetwork: () => invoke<NetworkInspectorView>("inspect_network"),
  traceConnection: (target: string, proxyMode: "direct" | "environment" | "system") =>
    invoke<ConnectionTrace>("trace_connection", { target, proxyMode }),
  discoverLocalProxies: (target: string | null) =>
    invoke<ProxyDiscoveryView>("discover_local_proxies", { target }),
  gatewayView: () => invoke<GatewayView>("gateway_view"),
  gatewaySetEnabled: (enabled: boolean) =>
    invoke<GatewayView>("gateway_set_enabled", { enabled }),
  gatewaySetListenPort: (port: number) =>
    invoke<GatewayView>("gateway_set_listen_port", { port }),
  gatewaySetDefault: (id: string | null) =>
    invoke<GatewayView>("gateway_set_default", { id }),
  gatewaySetOutboundEnabled: (id: string, enabled: boolean) =>
    invoke<GatewayView>("gateway_set_outbound_enabled", { id, enabled }),
  gatewayOutboundConflict: (
    protocol: "http_connect" | "socks5" | "shadowsocks",
    host: string,
    port: number,
  ) =>
    invoke<OutboundConflict | null>("gateway_outbound_conflict", {
      protocol,
      host,
      port,
    }),
  gatewayAddProxy: (
    label: string,
    protocol: "http_connect" | "socks5",
    host: string,
    port: number,
    username: string | null,
    password: string | null,
  ) =>
    invoke<GatewayView>("gateway_add_proxy", {
      label,
      protocol,
      host,
      port,
      username,
      password,
    }),
  gatewayAddShadowsocks: (
    label: string,
    host: string,
    port: number,
    method: string,
    password: string,
  ) =>
    invoke<GatewayView>("gateway_add_shadowsocks", {
      label,
      host,
      port,
      method,
      password,
    }),
  gatewayImportAccessKey: (link: string, label: string | null) =>
    invoke<GatewayView>("gateway_import_access_key", { link, label }),
  gatewayImportNode: (link: string, label: string | null) =>
    invoke<GatewayView>("gateway_import_node", { link, label }),
  gatewaySetMode: (mode: GatewayMode) =>
    invoke<GatewayView>("gateway_set_mode", { mode }),
  gatewayAddRule: (kind: GatewayRuleKind, value: string, target: RuleTarget) =>
    invoke<GatewayView>("gateway_add_rule", { kind, value, target }),
  gatewayUpdateRule: (
    id: string,
    kind: GatewayRuleKind,
    value: string,
    target: RuleTarget,
  ) =>
    invoke<GatewayView>("gateway_update_rule", { id, kind, value, target }),
  gatewayDeleteRule: (id: string) =>
    invoke<GatewayView>("gateway_delete_rule", { id }),
  gatewayMoveRule: (id: string, up: boolean) =>
    invoke<GatewayView>("gateway_move_rule", { id, up }),
  gatewaySetDefaultTarget: (target: RuleTarget) =>
    invoke<GatewayView>("gateway_set_default_target", { target }),
  gatewayPreviewSubscription: (url: string | null, text: string | null) =>
    invoke<SubscriptionPreview>("gateway_preview_subscription", { url, text }),
  gatewayApplySubscription: (
    previewId: string,
    name: string,
    subscriptionId: string | null,
  ) =>
    invoke<SubscriptionApplyResult>("gateway_apply_subscription", {
      previewId,
      name,
      subscriptionId,
    }),
  gatewayRefreshSubscription: (id: string) =>
    invoke<SubscriptionApplyResult>("gateway_refresh_subscription", { id }),
  gatewayDeleteSubscription: (id: string) =>
    invoke<GatewayView>("gateway_delete_subscription", { id }),
  gatewayConnections: () =>
    invoke<ConnectionSnapshot>("gateway_connections"),
  gatewayDisconnectConnection: (id: number) =>
    invoke<boolean>("gateway_disconnect_connection", { id }),
  systemProcesses: () => invoke<ProcessSnapshot>("system_processes"),
  systemKillProcess: (pid: number, force: boolean) =>
    invoke<ProcessKillResult>("system_kill_process", { pid, force }),
  httpsDebugView: () => invoke<HttpsDebugView>("https_debug_view"),
  httpsDebugSetSettings: (settings: HttpsDebugSettings) =>
    invoke<HttpsDebugView>("https_debug_set_settings", { settings }),
  httpsDebugGenerateCa: () => invoke<HttpsDebugView>("https_debug_generate_ca"),
  httpsDebugRemoveCa: () => invoke<HttpsDebugView>("https_debug_remove_ca"),
  httpsDebugRequests: () =>
    invoke<HttpRequestView[]>("https_debug_requests"),
  httpsDebugClearCapture: () => invoke<number>("https_debug_clear_capture"),
  moduleView: () => invoke<ModuleSetView>("module_view"),
  modulePreview: (text: string) =>
    invoke<ModulePreviewView>("module_preview", { text }),
  moduleImport: (text: string) => invoke<ModuleSetView>("module_import", { text }),
  moduleSetEnabled: (id: string, enabled: boolean) =>
    invoke<ModuleSetView>("module_set_enabled", { id, enabled }),
  moduleRemove: (id: string) => invoke<ModuleSetView>("module_remove", { id }),
  systemProxyStatus: () =>
    invoke<SystemProxyStatus>("system_proxy_status"),
  systemProxySet: (enabled: boolean, force: boolean) =>
    invoke<SystemProxyStatus>("system_proxy_set", { enabled, force }),
  gatewayRemoveOutbound: (id: string) =>
    invoke<GatewayView>("gateway_remove_outbound", { id }),
  gatewayProbeOutbound: (id: string | null, target: string | null) =>
    invoke<GatewayProbe>("gateway_probe_outbound", { id, target }),
  gatewayDiscovery: () => invoke<GatewayDiscoveryView>("gateway_discovery"),
  gatewayAdoptDiscovered: (candidateId: string, protocol: string) =>
    invoke<GatewayView>("gateway_adopt_discovered", { candidateId, protocol }),
  exitNodeView: (networkId: string) =>
    invoke<RemoteExitView>("exit_node_view", { networkId }),
  exitProviderSet: (networkId: string, enabled: boolean) =>
    invoke<RemoteExitView>("exit_provider_set", { networkId, enabled }),
  exitProviderModeSet: (networkId: string, fullTunnel: boolean) =>
    invoke<RemoteExitView>("exit_provider_mode_set", { networkId, fullTunnel }),
  exitSessionEnable: (networkId: string, egressId: string | null) =>
    invoke<RemoteExitView>("exit_session_enable", { networkId, egressId }),
  exitNodePublish: (
    networkId: string,
    display: string,
    scope: string | null,
    egress: string | null,
  ) =>
    invoke<RemoteExitView>("exit_node_publish", { networkId, display, scope, egress }),
  exitSessionStart: (networkId: string, grantId: string | null) =>
    invoke<RemoteExitView>("exit_session_start", { networkId, grantId }),
  exitSessionStop: (networkId: string) =>
    invoke<RemoteExitView>("exit_session_stop", { networkId }),
  exitNodeWithdraw: (networkId: string, egressId: string, reason: string | null) =>
    invoke<RemoteExitView>("exit_node_withdraw", { networkId, egressId, reason }),
  exitNodeRequest: (
    networkId: string,
    egressId: string,
    consumerIpv4: string | null,
    consumerIpv6: string | null,
  ) =>
    invoke<RemoteExitView>("exit_node_request", {
      networkId,
      egressId,
      consumerIpv4,
      consumerIpv6,
    }),
  exitNodeApprove: (networkId: string, applicationId: string, ttlMs: number | null) =>
    invoke<RemoteExitView>("exit_node_approve", { networkId, applicationId, ttlMs }),
  exitNodeDeny: (networkId: string, applicationId: string, reason: string | null) =>
    invoke<RemoteExitView>("exit_node_deny", { networkId, applicationId, reason }),
  exitNodeRevoke: (networkId: string, grantId: string, reason: string | null) =>
    invoke<RemoteExitView>("exit_node_revoke", { networkId, grantId, reason }),
  completeOnboarding: () => invoke<void>("complete_onboarding"),
  setInboundRemote: (policy: InboundRemotePolicy) =>
    invoke<void>("set_inbound_remote", { policy }),
  createNetwork: (name: string) => invoke<NetworkView>("create_network", { name }),
  createInvite: (networkId: string) => invoke<InviteView>("create_invite", { networkId }),
  requestJoin: (inviteCode: string) => invoke<JoinProgress>("request_join", { inviteCode }),
  joinStatus: (networkId: string, pendingId: string) =>
    invoke<JoinProgress>("join_status", { networkId, pendingId }),
  pendingJoins: (networkId: string) =>
    invoke<PendingJoinView[]>("pending_joins", { networkId }),
  approveJoin: (networkId: string, pendingId: string) =>
    invoke<void>("approve_join", { networkId, pendingId }),
  rejectJoin: (networkId: string, pendingId: string) =>
    invoke<void>("reject_join", { networkId, pendingId }),
  members: (networkId: string) => invoke<MembersView>("members_view", { networkId }),
  revokeDevice: (networkId: string, deviceId: string) =>
    invoke<void>("revoke_device", { networkId, deviceId }),
  leaveNetwork: (networkId: string) => invoke<void>("leave_network", { networkId }),
  refreshDirectory: () => invoke<void>("refresh_directory"),
  connect: (networkId: string, deviceId: string) =>
    invoke<void>("connect_device", { networkId, deviceId }),
  disconnect: () => invoke<void>("disconnect_device"),
  trustDevice: (deviceId: string) => invoke<void>("trust_device", { deviceId }),
  untrustDevice: (deviceId: string) => invoke<void>("untrust_device", { deviceId }),
  grantRemote: (deviceId: string, service: RemoteService, ttlSeconds: number) =>
    invoke<void>("grant_remote", { deviceId, service, ttlSeconds }),
  revokeRemote: (deviceId: string, service: RemoteService) =>
    invoke<void>("revoke_remote", { deviceId, service }),
  remoteStatus: (deviceId: string) =>
    invoke<RemoteServiceStatus>("remote_service_status", { deviceId }),
  openScreenSharing: (deviceId: string) =>
    invoke<string>("open_screen_sharing", { deviceId }),
  openSharingSettings: () => invoke<void>("open_sharing_settings"),
  trustSshHost: (deviceId: string, fingerprint: string, acceptChanged: boolean) =>
    invoke<void>("trust_ssh_host", { deviceId, fingerprint, acceptChanged }),
  sshSetup: (
    deviceId: string,
    username: string,
    password: string | null,
    hostKeyFingerprint: string | null,
    acceptChanged: boolean,
    installAlias: boolean,
  ) =>
    invoke<SshProfileView>("ssh_setup", {
      deviceId,
      username,
      password,
      hostKeyFingerprint,
      acceptChanged,
      installAlias,
    }),
  sshRevoke: (deviceId: string) =>
    invoke<SshRevokeOutcome>("ssh_revoke", { deviceId }),
  setSshAliasEnabled: (deviceId: string, enabled: boolean) =>
    invoke<void>("set_ssh_alias_enabled", { deviceId, enabled }),
  openTerminal: (
    deviceId: string,
    cols: number,
    rows: number,
    sessionId: string | undefined,
    onEvent: Channel<TerminalEvent>,
  ) =>
    invoke<string>("open_terminal", {
      deviceId,
      cols,
      rows,
      sessionId: sessionId ?? null,
      onEvent,
    }),
  terminalWrite: (sessionId: string, dataBase64: string) =>
    invoke<void>("terminal_write", { sessionId, dataBase64 }),
  terminalResize: (sessionId: string, cols: number, rows: number) =>
    invoke<void>("terminal_resize", { sessionId, cols, rows }),
  terminalAck: (sessionId: string, bytes: number, stage: "received" | "parsed") =>
    invoke<void>("terminal_ack", { sessionId, bytes, stage }),
  terminalDiagNote: (sessionId: string, message: string) =>
    invoke<void>("terminal_diag_note", { sessionId, message }),
  terminalDiagEvent: (sessionId: string, event: string, value: number, detail: string) =>
    invoke<void>("terminal_diag_event", { sessionId, event, value, detail }),
  terminalClose: (sessionId: string) => invoke<void>("terminal_close", { sessionId }),
  terminalEndRemote: (sessionId: string) =>
    invoke<void>("terminal_end_remote", { sessionId }),
  listRemoteSessions: (deviceId: string) =>
    invoke<import("./types").RemoteTerminalSession[]>("list_remote_sessions", { deviceId }),
  endRemoteSessionById: (deviceId: string, sessionId: string) =>
    invoke<void>("end_remote_session_by_id", { deviceId, sessionId }),
  openTerminalWindow: (deviceId: string, deviceName: string, sessionId: string) =>
    invoke<void>("open_terminal_window", { deviceId, deviceName, sessionId }),
  openFilesWindow: (deviceId: string, deviceName: string) =>
    invoke<void>("open_files_window", { deviceId, deviceName }),
  windowContext: () => invoke<WindowContext>("window_context"),
  registerWindowSession: (sessionId: string) =>
    invoke<void>("register_window_session", { sessionId }),
  openSftp: (deviceId: string) => invoke<SftpOpenView>("open_sftp", { deviceId }),
  localList: (path?: string | null) =>
    invoke<LocalListing>("local_list", { path: path ?? null }),
  localMkdir: (path: string) => invoke<void>("local_mkdir", { path }),
  localRename: (from: string, to: string) =>
    invoke<void>("local_rename", { from, to }),
  localTrash: (path: string) => invoke<string>("local_trash", { path }),
  sftpList: (sessionId: string, path: string) =>
    invoke<RemoteListing>("sftp_list", { sessionId, path }),
  sftpMkdir: (sessionId: string, path: string) =>
    invoke<void>("sftp_mkdir", { sessionId, path }),
  sftpRemove: (sessionId: string, path: string, isDir: boolean) =>
    invoke<void>("sftp_remove", { sessionId, path, isDir }),
  sftpRename: (sessionId: string, from: string, to: string) =>
    invoke<void>("sftp_rename", { sessionId, from, to }),
  sftpDownload: (
    sessionId: string,
    remote: string,
    local: string,
    overwrite: boolean,
  ) => invoke<string>("sftp_download", { sessionId, remote, local, overwrite }),
  sftpUpload: (
    sessionId: string,
    local: string,
    remote: string,
    overwrite: boolean,
  ) => invoke<string>("sftp_upload", { sessionId, local, remote, overwrite }),
  sftpCancel: (transferId: string) => invoke<boolean>("sftp_cancel", { transferId }),
  sftpClose: (sessionId: string) => invoke<void>("sftp_close", { sessionId }),
};

export function deviceKey(device: DeviceView): string {
  return `${device.network_id}:${device.device_id}`;
}
