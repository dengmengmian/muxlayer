// Network Center API client. Rust commands exchange JSON strings so the
// profile/runtime models stay defined in one place (crates/muxlayer-network).
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { listen } from "@tauri-apps/api/event";
import { commands } from "./bindings";
import type { Result } from "./bindings";
import type { AppError } from "./api";
import type {
  AiCorrelationView,
  AppRestartResult,
  AppsView,
  ConnectOutcome,
  CoexistenceView,
  DiagnosticCheck,
  DnsLookupResult,
  DnsStateView,
  ExportView,
  GatewayProbe,
  HttpsDebugView,
  HttpRequestView,
  ImportPreviewView,
  InstalledApp,
  ModulePreviewView,
  ModuleSetView,
  NativeConfig,
  NetworkOverview,
  ObservationSnapshot,
  ProcessPageView,
  Profile,
  ProxyCenterView,
  ProxyNode,
  SubscriptionPlanView,
  SystemProxyStatus,
  TakeoverModeValue,
  TakeoverView,
  TerminateResult,
  TransparentCenterView,
  TransparentUninstallResult,
  TunCenterView,
  TunHostStatus,
  UnifiedConnectionsView,
} from "@/types/network";

function normalize(error: unknown): AppError {
  if (error && typeof error === "object" && "message" in error) {
    const e = error as Partial<AppError>;
    return {
      code: String(e.code ?? "UNKNOWN"),
      message: String(e.message ?? ""),
      detail: e.detail ?? undefined,
      suggestion: e.suggestion ?? undefined,
    };
  }
  if (typeof error === "string") return { code: "UNKNOWN", message: error };
  return { code: "UNKNOWN", message: "网络操作失败" };
}

function parse<T>(raw: string): T {
  try {
    return JSON.parse(raw) as T;
  } catch {
    throw { code: "PAYLOAD_INVALID", message: "网络服务返回了无法解析的数据" };
  }
}

async function unwrapRaw(
  promise: Promise<Result<string, unknown>>
): Promise<string> {
  const result = await promise;
  if (result.status === "ok") return result.data;
  throw normalize(result.error);
}

async function unwrapJson<T>(
  promise: Promise<Result<string, unknown>>
): Promise<T> {
  return parse<T>(await unwrapRaw(promise));
}

async function unwrapValue<T>(
  promise: Promise<Result<T, unknown>>
): Promise<T> {
  const result = await promise;
  if (result.status === "ok") return result.data;
  throw normalize(result.error);
}

export const networkApi = {
  diagnose: async (
    runId: string,
    progress: (item: DiagnosticCheck) => void,
    signal: AbortSignal
  ) => {
    const unlisten = await listen<{ id: string; check: DiagnosticCheck }>(
      "network://diagnosis",
      ({ payload }) => {
        if (!signal.aborted && payload.id === runId) progress(payload.check);
      },
      {
        target: {
          kind: "WebviewWindow",
          label: getCurrentWebviewWindow().label,
        },
      }
    );
    try {
      if (signal.aborted) return [];
      return await unwrapJson<DiagnosticCheck[]>(
        commands.networkDiagnose(runId)
      );
    } finally {
      unlisten();
    }
  },
  cancelDiagnosis: (runId: string) =>
    unwrapValue(commands.networkCancelDiagnosis(runId)),
  overview: () => unwrapJson<NetworkOverview>(commands.networkOverview()),
  proxyCenter: () => unwrapJson<ProxyCenterView>(commands.networkProxyCenter()),
  appsView: () => unwrapJson<AppsView>(commands.networkAppsView()),
  connectionsView: () =>
    unwrapJson<UnifiedConnectionsView>(commands.networkConnectionsView()),
  disconnectConnection: (id: number) =>
    unwrapValue(commands.networkDisconnectConnection(id)),
  disconnectAppConnections: (appKey: string) =>
    unwrapValue(commands.networkDisconnectAppConnections(appKey)),
  processesView: () =>
    unwrapJson<ProcessPageView>(commands.networkProcessesView()),
  observeNow: () =>
    unwrapJson<ObservationSnapshot>(commands.networkObserveNow()),
  startupWarnings: () => unwrapValue(commands.networkStartupWarnings()),
  getConfig: () => unwrapJson<NativeConfig>(commands.networkGetConfig()),
  getActiveProfile: () =>
    unwrapJson<Profile>(commands.networkGetActiveProfile()),
  saveProfile: (profile: Profile) =>
    unwrapJson<NativeConfig>(
      commands.networkSaveProfile(JSON.stringify(profile))
    ),
  upsertNode: (node: ProxyNode, secret?: string | null) =>
    unwrapJson<NativeConfig>(
      commands.networkUpsertNode(JSON.stringify(node), secret ?? null)
    ),
  createProfile: (name: string) =>
    unwrapJson<NativeConfig>(commands.networkCreateProfile(name)),
  deleteProfile: (id: string) =>
    unwrapJson<NativeConfig>(commands.networkDeleteProfile(id)),
  setActiveProfile: (id: string) =>
    unwrapJson<NativeConfig>(commands.networkSetActiveProfile(id)),
  exportConfig: () => unwrapJson<ExportView>(commands.networkExportConfig()),
  importConfig: (json: string) =>
    unwrapJson<NativeConfig>(commands.networkImportConfig(json)),
  importClashPreview: (yaml: string, name?: string, profileId?: string) =>
    unwrapJson<ImportPreviewView>(
      commands.networkImportClashPreview(yaml, name ?? null, profileId ?? null)
    ),
  importClashConfirm: (previewId: string) =>
    unwrapJson<NativeConfig>(commands.networkImportClashConfirm(previewId)),
  resolveImportInput: (input: string) =>
    unwrapJson<
      | { kind: "subscription"; url: string; name?: string | null }
      | { kind: "outline_dynamic"; url: string; name?: string | null }
      | { kind: "config_text"; format: string; text: string }
    >(commands.networkResolveImportInput(input)),
  outlinePreviewNew: (url: string, name?: string) =>
    unwrapJson<SubscriptionPlanView>(
      commands.networkOutlinePreviewNew(url, name ?? null)
    ),
  takePendingDeeplink: () =>
    unwrapValue<string | null>(commands.networkTakePendingDeeplink()),
  subscriptionPreviewNew: (url: string, name?: string) =>
    unwrapJson<SubscriptionPlanView>(
      commands.networkSubscriptionPreviewNew(url, name ?? null)
    ),
  subscriptionPreviewRefresh: (subscriptionId: string) =>
    unwrapJson<SubscriptionPlanView>(
      commands.networkSubscriptionPreviewRefresh(subscriptionId)
    ),
  subscriptionConfirm: (planId: string) =>
    unwrapJson<NativeConfig>(commands.networkSubscriptionConfirm(planId)),
  deleteSubscription: (subscriptionId: string) =>
    unwrapJson<NativeConfig>(
      commands.networkDeleteSubscription(subscriptionId)
    ),
  setConnected: (enabled: boolean, forceProxy = false) =>
    unwrapJson<ConnectOutcome>(
      commands.networkSetConnected(enabled, forceProxy)
    ),
  systemProxyStatus: () =>
    unwrapJson<SystemProxyStatus>(commands.networkSystemProxyStatus()),
  setSystemProxy: (enabled: boolean, force = false) =>
    unwrapJson<SystemProxyStatus>(
      commands.networkSetSystemProxy(enabled, force)
    ),
  transparentStatus: () =>
    unwrapJson<TransparentCenterView>(commands.networkTransparentStatus()),
  setTransparentEnabled: (enabled: boolean) =>
    unwrapJson<TransparentCenterView>(
      commands.networkSetTransparentEnabled(enabled)
    ),
  transparentUninstall: (confirm: boolean) =>
    unwrapJson<TransparentUninstallResult>(
      commands.networkTransparentUninstall(confirm)
    ),
  tunStatus: () => unwrapJson<TunCenterView>(commands.networkTunStatus()),
  tunCoexistence: () =>
    unwrapJson<CoexistenceView>(commands.networkTunCoexistence()),
  setTunEnabled: (enabled: boolean) =>
    unwrapJson<TunCenterView>(commands.networkSetTunEnabled(enabled)),
  takeoverView: () => unwrapJson<TakeoverView>(commands.networkTakeoverView()),
  applyTakeoverMode: (mode: TakeoverModeValue, force = false) =>
    unwrapJson<TakeoverView>(commands.networkApplyTakeoverMode(mode, force)),
  retryRecovery: () =>
    unwrapJson<TakeoverView>(commands.networkRetryRecovery()),
  installTunHelper: () =>
    unwrapJson<TunHostStatus>(commands.networkInstallTunHelper()),
  openExtensionSettings: () =>
    unwrapValue<null>(commands.networkOpenExtensionSettings()),
  probeNode: (nodeId: string) =>
    unwrapJson<GatewayProbe>(commands.networkProbeNode(nodeId)),
  probeAll: () => unwrapJson<unknown>(commands.networkProbeAll()),
  terminateProcess: (request: {
    pid: number;
    expected_started_at: string;
    expected_executable: string;
    signal: "term" | "kill";
  }) =>
    unwrapJson<TerminateResult>(
      commands.networkTerminateProcess(JSON.stringify(request))
    ),
  dnsLookup: (host: string) =>
    unwrapJson<DnsLookupResult>(commands.networkDnsLookup(host)),
  dnsState: () => unwrapJson<DnsStateView>(commands.networkDnsState()),
  clearDnsCache: () => unwrapValue(commands.networkClearDnsCache()),
  appLaunchEnv: (policyId: string) => commands.networkAppLaunchEnv(policyId),
  restartApp: (policyId: string) =>
    unwrapJson<AppRestartResult>(commands.networkRestartApp(policyId)),
  resetPolicyQuota: (policyId: string) =>
    unwrapJson<NativeConfig>(commands.networkResetPolicyQuota(policyId)),
  httpsDebugView: () =>
    unwrapJson<HttpsDebugView>(commands.networkHttpsDebugView()),
  httpsDebugGenerateCa: () =>
    unwrapJson<HttpsDebugView>(commands.networkHttpsDebugGenerateCa()),
  httpsDebugRemoveCa: () =>
    unwrapJson<HttpsDebugView>(commands.networkHttpsDebugRemoveCa()),
  httpsDebugRequests: () =>
    unwrapJson<HttpRequestView[]>(commands.networkHttpsDebugRequests()),
  httpsDebugClearCapture: () =>
    unwrapValue(commands.networkHttpsDebugClearCapture()),
  moduleView: () => unwrapJson<ModuleSetView>(commands.networkModuleView()),
  modulePreview: (text: string) =>
    unwrapJson<ModulePreviewView>(commands.networkModulePreview(text)),
  moduleImport: (text: string) =>
    unwrapJson<ModuleSetView>(commands.networkModuleImport(text)),
  moduleSetEnabled: (id: string, enabled: boolean) =>
    unwrapJson<ModuleSetView>(commands.networkModuleSetEnabled(id, enabled)),
  moduleRemove: (id: string) =>
    unwrapJson<ModuleSetView>(commands.networkModuleRemove(id)),
  aiView: () => unwrapJson<AiCorrelationView>(commands.networkAiView()),
  installedApps: () =>
    unwrapJson<InstalledApp[]>(commands.networkInstalledApps()),
  appIcon: (identityKey: string) =>
    unwrapValue<string | null>(commands.networkAppIcon(identityKey)),
};

export function errorText(error: unknown): string {
  const normalized = normalize(error);
  return normalized.detail
    ? `${normalized.message}（${normalized.detail}）`
    : normalized.message;
}
