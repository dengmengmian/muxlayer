import { useEffect, useRef, useState } from "react";
import { Link, useSearchParams } from "react-router-dom";
import jsQR from "jsqr";
import { FileUp, FolderOpen, Plus, QrCode, Search } from "lucide-react";
import {
  LoadFailed,
  Loading,
  Notice,
  Switch,
  Tag,
  Button,
  Dialog,
  Field,
} from "@/components/ui";
import { toast } from "@/components/common/Toast";
import { errorText, networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import type {
  CoexistenceEvidence,
  CoexistencePreservedRoute,
  CoexistenceView,
  GroupType,
  ImportPreviewView,
  Profile,
  ProxyGroup,
  ProxyNode,
  Subscription,
  SubscriptionPlanView,
  TakeoverModeValue,
  Target,
} from "@/types/network";
import {
  Empty,
  extensionStatus,
  formatBytes,
  formatRate,
  formatTime,
  isTransparentLive,
  IssueList,
  newId,
  notifyNetworkChanged,
  Panel,
  ruleKindLabel,
  TargetSelect,
  takeoverModes,
  useLocalize,
  useNetworkChanged,
  useResource,
  useSubmit,
} from "./shared";

const PROTOCOLS = [
  "http_connect",
  "https_proxy",
  "socks5",
  "shadowsocks",
  "trojan",
  "any_tls",
] as const;

const PROTOCOL_TEXT: Record<string, string> = {
  http_connect: "HTTP CONNECT",
  https_proxy: "HTTPS PROXY",
  socks5: "SOCKS5",
  shadowsocks: "Shadowsocks",
  trojan: "Trojan",
  any_tls: "AnyTLS",
};

const FORMAT_TEXT: Record<string, string> = {
  clash_yaml: "Clash YAML",
  uri_list: "节点链接订阅",
  base64_uri_list: "Base64 节点订阅",
  subscription_url: "订阅链接",
  outline_access_key: "Outline Access Key",
  outline_json: "Outline JSON 配置",
  outline_yaml: "Outline YAML 配置",
  ss_uri: "Shadowsocks 节点链接",
};

const TLS_PROTOCOLS = new Set(["https_proxy", "trojan", "any_tls"]);

const loadProxy = () =>
  Promise.all([
    networkApi.proxyCenter(),
    networkApi.getActiveProfile(),
    networkApi.overview(),
    networkApi.transparentStatus(),
    networkApi.tunStatus(),
    networkApi.tunCoexistence(),
    networkApi.takeoverView(),
    networkApi.dnsState(),
  ]).then(
    ([
      center,
      profile,
      overview,
      transparent,
      tun,
      coexistence,
      takeover,
      dns,
    ]) => ({
      center,
      profile,
      overview,
      transparent,
      tun,
      coexistence,
      takeover,
      dns,
    })
  );

interface NodeForm {
  id: string;
  label: string;
  protocol: string;
  host: string;
  port: string;
  method: string;
  tls_sni: string;
  tls_insecure: boolean;
  secret: string;
  enabled: boolean;
  favorite: boolean;
}

function emptyNode(): NodeForm {
  return {
    id: "",
    label: "",
    protocol: "socks5",
    host: "",
    port: "1080",
    method: "",
    tls_sni: "",
    tls_insecure: false,
    secret: "",
    enabled: true,
    favorite: false,
  };
}

function nodeToForm(node: ProxyNode): NodeForm {
  return {
    id: node.id,
    label: node.label,
    protocol: node.protocol,
    host: node.host,
    port: String(node.port),
    method: node.method ?? "",
    tls_sni: node.tls_sni ?? "",
    tls_insecure: Boolean(node.tls_insecure),
    secret: "",
    enabled: node.enabled,
    favorite: node.favorite,
  };
}

function formToNode(form: NodeForm, existing?: ProxyNode): ProxyNode {
  return {
    id: form.id,
    label: form.label.trim(),
    protocol: form.protocol as ProxyNode["protocol"],
    host: form.host.trim(),
    port: Number(form.port),
    method: form.method.trim() ? form.method.trim() : null,
    secret_ref: existing?.secret_ref ?? null,
    tls_sni: form.tls_sni.trim() ? form.tls_sni.trim() : null,
    tls_insecure: TLS_PROTOCOLS.has(form.protocol) ? form.tls_insecure : false,
    credential_fingerprint: existing?.credential_fingerprint ?? null,
    enabled: form.enabled,
    favorite: form.favorite,
    tags: existing?.tags ?? [],
    subscription_id: existing?.subscription_id ?? null,
    source: existing?.source ?? "manual",
    created_at_ms: existing?.created_at_ms ?? 0,
    updated_at_ms: existing?.updated_at_ms ?? 0,
  };
}

function tunConflictGuidanceKey(detail?: string | null): string {
  if (!detail) return "";
  if (detail.includes("partial_conflict")) return "net.tun.conflict.partial";
  if (detail.includes("unconfirmed_conflict"))
    return "net.tun.conflict.unconfirmed";
  if (detail.includes("reconcile_conflict"))
    return "net.tun.conflict.reconcile";
  if (
    detail.includes("explicit_conflict") ||
    detail.includes("external_default_route") ||
    detail.includes("conflicting_routes") ||
    detail.includes("third_party_vpn")
  ) {
    return "net.tun.conflict.explicit";
  }
  return "";
}

export function coexistenceStatus(coexistence?: CoexistenceView): {
  tone: "live" | "warn" | "bad" | "neutral";
  key: "loading" | "safe" | "partial" | "explicit" | "unconfirmed";
  blocking: number;
} {
  if (!coexistence) return { tone: "neutral", key: "loading", blocking: 0 };
  if (coexistence.classification === "no_conflict") {
    return { tone: "live", key: "safe", blocking: 0 };
  }
  return {
    tone: coexistence.classification === "explicit" ? "bad" : "warn",
    key: coexistence.classification,
    blocking: coexistence.findings.filter((finding) => finding.blocking).length,
  };
}

export function coexistenceScenarioKey(scenario: string): string {
  const known = [
    "third_party_global_tun",
    "tailscale_exit_node",
    "split_default_takeover",
    "capture_range_overlap",
    "address_range_overlap",
    "fake_ip_address_overlap",
    "own_residual_transaction",
    "own_journal_unreadable",
    "unknown_route_ownership",
    "routing_table_unreadable",
    "interface_table_unreadable",
    "dns_table_unreadable",
    "no_physical_default_for_family",
    "physical_default_unknown",
    "exclusive_mode_third_party_routes",
    "idle_system_utun",
    "ipv6_scoped_default",
    "dns_suffix_preserved",
    "lan_private_preserved",
    "mesh_routes_preserved",
    "meshvia_routes_preserved",
    "enterprise_split_vpn_preserved",
    "dns_resolver_overlap",
    "no_third_party_network",
  ];
  return known.includes(scenario)
    ? `net.coexistence.scenario.${scenario}`
    : "net.coexistence.scenario.other";
}

function evidenceLine(
  evidence: CoexistenceEvidence,
  t: (key: string, vars?: Record<string, string | number>) => string
): string {
  const parts: string[] = [];
  if (evidence.interface) parts.push(evidence.interface);
  if (evidence.family) parts.push(evidence.family === "v4" ? "IPv4" : "IPv6");
  if (evidence.destination_prefix) parts.push(evidence.destination_prefix);
  parts.push(t(`net.coexistence.scope.${evidence.scope}`));
  if (evidence.existing_next_hop) {
    parts.push(
      `${t("net.coexistence.ev.existing")}: ${evidence.existing_next_hop}`
    );
  }
  if (evidence.planned_next_hop) {
    parts.push(
      `${t("net.coexistence.ev.planned")}: ${evidence.planned_next_hop}`
    );
  }
  const confidence = t(`net.coexistence.ev.${evidence.ownership_confidence}`);
  parts.push(
    `${t("net.coexistence.ev.owner")}: ${t(
      `net.coexistence.owner.${evidence.owner}`
    )} (${confidence})`
  );
  if (evidence.provider_hint) {
    parts.push(`${t("net.coexistence.ev.hint")}: ${evidence.provider_hint}`);
  }
  return parts.join(" · ");
}

export function preservedRouteGroups(
  routes: CoexistencePreservedRoute[],
  splitVpnLabel: string
): {
  lan: CoexistencePreservedRoute[];
  tunnels: {
    key: string;
    title: string;
    routes: CoexistencePreservedRoute[];
  }[];
} {
  const lan = routes.filter(
    (route) => route.scenario === "lan_private_preserved"
  );
  const groups = new Map<string, CoexistencePreservedRoute[]>();
  for (const route of routes) {
    if (route.scenario === "lan_private_preserved") continue;
    const key = `${route.scenario}:${route.provider_hint ?? ""}`;
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key)!.push(route);
  }
  const titleFor = (route: CoexistencePreservedRoute): string => {
    if (route.scenario === "mesh_routes_preserved") return "Tailscale Mesh";
    if (route.scenario === "meshvia_routes_preserved") return "MeshVia";
    const hint = route.provider_hint;
    if (!hint) return splitVpnLabel;
    if (hint === "tailscale") return "Tailscale";
    if (hint === "meshvia") return "MeshVia";
    if (hint === "clash") return "Clash / Mihomo";
    return `${splitVpnLabel} · ${hint}`;
  };
  const tunnels = [...groups.entries()].map(([key, list]) => ({
    key,
    title: titleFor(list[0]),
    routes: list,
  }));
  return { lan, tunnels };
}

export function Proxy({ section }: { section: string }) {
  const { t } = useI18n();
  const localize = useLocalize();
  const res = useResource(loadProxy, 3500);
  const submit = useSubmit();
  const [confirmTakeover, setConfirmTakeover] = useState(false);
  const [selectedMode, setSelectedMode] = useState<TakeoverModeValue | null>(
    null
  );
  const [serviceWarnings, setServiceWarnings] = useState<string[]>([]);
  const lastConfigured = useRef<TakeoverModeValue | null>(null);
  const [searchParams] = useSearchParams();
  const [search, setSearch] = useState(() => searchParams.get("q") ?? "");
  const NODE_WINDOW_STEP = 100;
  const [visibleNodeLimit, setVisibleNodeLimit] = useState(NODE_WINDOW_STEP);
  useEffect(() => {
    setVisibleNodeLimit(NODE_WINDOW_STEP);
  }, [search]);
  const [nodeForm, setNodeForm] = useState<NodeForm | null>(null);
  const [nodeError, setNodeError] = useState<string | null>(null);
  const [groupForm, setGroupForm] = useState<ProxyGroup | null>(null);
  const [groupError, setGroupError] = useState<string | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [importText, setImportText] = useState("");
  const [importName, setImportName] = useState("");
  const [importLoaded, setImportLoaded] = useState<string | null>(null);
  const fileName = importLoaded?.replace(/\.[^.]+$/, "") || undefined;
  const [preview, setPreview] = useState<ImportPreviewView | null>(null);
  const [importError, setImportError] = useState<string | null>(null);
  const [importBusy, setImportBusy] = useState(false);
  const importSequence = useRef(0);
  const editorRef = useRef<HTMLTextAreaElement>(null);
  const [plan, setPlan] = useState<SubscriptionPlanView | null>(null);
  const [showAllPlanIssues, setShowAllPlanIssues] = useState(false);
  const [pendingDelete, setPendingDelete] = useState<{
    kind: "sub";
    id: string;
    name: string;
  } | null>(null);
  const [subRename, setSubRename] = useState<{
    id: string;
    name: string;
  } | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const qrRef = useRef<HTMLInputElement>(null);

  // A closed or edited draft must never receive an older file or preview.
  const editImport = () => {
    importSequence.current++;
    setImportBusy(false);
    setImportError(null);
    setPreview(null);
    setPlan(null);
    setShowAllPlanIssues(false);
  };

  const clearImport = () => {
    editImport();
    setImportText("");
    setImportName("");
    setImportLoaded(null);
    editorRef.current?.focus();
  };

  const closeImport = () => {
    clearImport();
    setImportOpen(false);
  };

  const previewImport = async (
    raw: string,
    name?: string,
    fallbackName?: string
  ) => {
    if (!raw.trim()) return;
    const seq = ++importSequence.current;
    setImportBusy(true);
    setImportError(null);
    try {
      const resolved = await networkApi.resolveImportInput(raw);
      if (seq !== importSequence.current) return;
      if (resolved.kind === "config_text") {
        const result = await networkApi.importClashPreview(
          resolved.text,
          name || fallbackName
        );
        if (seq === importSequence.current) setPreview(result);
      } else {
        const load =
          resolved.kind === "outline_dynamic"
            ? networkApi.outlinePreviewNew
            : networkApi.subscriptionPreviewNew;
        const result = await load(
          resolved.url,
          name || resolved.name || fallbackName
        );
        if (seq === importSequence.current) setPlan(result);
      }
    } catch (reason) {
      if (seq === importSequence.current) setImportError(errorText(reason));
    } finally {
      if (seq === importSequence.current) setImportBusy(false);
    }
  };

  useEffect(() => {
    if (importOpen && !preview && !plan) editorRef.current?.focus();
  }, [importOpen, preview, plan]);

  // Deep links share the same preview and confirmation as pasted content.
  useEffect(() => {
    const sequence = importSequence;
    let cancelled = false;
    const openRaw = (raw: string) => {
      if (cancelled) return;
      clearImport();
      setImportOpen(true);
      setImportText(raw);
      void previewImport(raw);
    };
    const onWindowEvent = (event: Event) => {
      const raw = (event as CustomEvent<string>).detail;
      if (typeof raw === "string" && raw.trim()) void openRaw(raw);
    };
    window.addEventListener("muxlayer-deeplink", onWindowEvent);
    const stored = sessionStorage.getItem("muxlayer.pendingDeeplink");
    const globalPending = (
      window as unknown as { __muxlayerPendingDeeplink?: string }
    ).__muxlayerPendingDeeplink;
    if (stored) {
      sessionStorage.removeItem("muxlayer.pendingDeeplink");
      void openRaw(stored);
    } else if (globalPending) {
      (
        window as unknown as { __muxlayerPendingDeeplink?: string }
      ).__muxlayerPendingDeeplink = undefined;
      void openRaw(globalPending);
    }
    void networkApi
      .takePendingDeeplink()
      .then((raw) => {
        if (raw) void openRaw(raw);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      sequence.current++;
      window.removeEventListener("muxlayer-deeplink", onWindowEvent);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const refresh = () => void res.refreshSilent();
  useNetworkChanged(() => void res.refreshSilent());
  const backendConfigured = res.data?.takeover?.configured_mode;
  useEffect(() => {
    if (!backendConfigured) return;
    if (lastConfigured.current !== backendConfigured) {
      lastConfigured.current = backendConfigured;
      setSelectedMode(backendConfigured);
    }
  }, [backendConfigured]);
  if (res.loading && !res.data) return <Loading />;
  if (!res.data)
    return (
      <LoadFailed
        title={t("net.load_failed")}
        message={res.error ?? ""}
        busy={res.busy}
        onRetry={() => void res.refresh()}
      />
    );
  const {
    center,
    profile,
    overview,
    transparent,
    tun,
    coexistence,
    takeover,
    dns,
  } = res.data;
  const transparentService = transparent.service;
  const transparentHost = transparent.host;
  const tunService = tun.service;
  const tunHost = tun.host;
  const tunLive =
    tunService.enabled &&
    tunService.bridge_running &&
    tunService.mode_state === "connected" &&
    tunHost.connection_state === "connected";
  const tunPermissionMissing =
    !tunHost.embedded ||
    !tunHost.host_entitlement ||
    !tunHost.system_extension_install_entitlement;
  const tunSimulated = tunHost.simulated === true;
  const tunRecoveryDetail =
    typeof tunHost.last_recovery === "string" &&
    tunHost.last_recovery.trim().length > 0
      ? tunHost.last_recovery.trim()
      : null;
  const tunHealthState =
    typeof tunHost.health_state === "string" ? tunHost.health_state : "";
  const tunHealthDetail =
    typeof tunHost.health_detail === "string"
      ? tunHost.health_detail.trim()
      : "";
  const tunHealthFailures =
    typeof tunHost.health_consecutive_failures === "number"
      ? tunHost.health_consecutive_failures
      : 0;
  const tunHealthConflict = tunHealthState === "recovery_conflict";
  const tunHealthRecovering = tunHealthState === "recovering";
  const tunHealthFailed = tunHealthState === "recovery_failed";
  const tunHealthRecovered = tunHealthState === "recovered";
  const tunHealthAnomaly = tunHealthState === "health_anomaly";
  const tunHealthExternal = tunHealthState === "external_outage";
  const tunHealthThirdParty = tunHealthState === "third_party_change";
  const tunRecoveryConflict =
    tunHealthConflict ||
    (tunRecoveryDetail !== null &&
      (tunRecoveryDetail.startsWith("cleanup_conflicts=") ||
        tunRecoveryDetail.startsWith("recovery_conflicts=")));
  const tunRecovering =
    !tunSimulated &&
    !tunHealthFailed &&
    !tunRecoveryConflict &&
    (tunHealthRecovering ||
      tunService.mode_state === "recovering" ||
      (tunHost.journal_pending === true && tunService.mode_state !== "error"));
  const tunRecoveryCompleted =
    tunHealthRecovered ||
    (tunRecoveryDetail !== null &&
      (tunRecoveryDetail.startsWith("cleanup: removed=") ||
        tunRecoveryDetail.startsWith("recovered: removed=")));
  const tunRecoveryFailed =
    !tunSimulated &&
    !tunRecovering &&
    !tunRecoveryConflict &&
    (tunHealthFailed ||
      tunService.mode_state === "error" ||
      (tunHost.journal_pending === true && !tunRecoveryCompleted));
  const coexStatus = coexistenceStatus(coexistence);
  const coexBlocking =
    coexistence?.findings.filter((finding) => finding.blocking) ?? [];
  const coexPreserved = preservedRouteGroups(
    coexistence?.preserved_routes ?? [],
    t("net.coexistence.preserved.split_vpn")
  );
  const coexRunningVpns =
    coexistence?.detected_vpns.filter((provider) => provider.running) ?? [];
  const coexIdleNames = (
    coexistence?.findings.find(
      (finding) => finding.scenario === "idle_system_utun"
    )?.evidence ?? []
  )
    .map((evidence) => evidence.interface)
    .filter((name) => name.length > 0);
  const coexReconcile = coexistence?.reconcile;
  const coexStrategy = profile.coexistence?.strategy ?? "auto";
  const coexStrategyHint =
    coexStrategy === "exclusive"
      ? "net.coexistence.strategy_hint.exclusive"
      : "net.coexistence.strategy_hint.auto";
  const coexRoutesText = (routes: CoexistencePreservedRoute[]): string => {
    const examples = routes.slice(0, 4).map((route) => route.destination);
    return (
      examples.join(", ") + (routes.length > 4 ? ` +${routes.length - 4}` : "")
    );
  };
  const transparentLive = isTransparentLive(transparent);
  const transparentPermissionMissing =
    !transparentHost.embedded ||
    !transparentHost.host_entitlement ||
    !transparentHost.system_extension_install_entitlement;
  const extension = extensionStatus(transparentHost);
  const modeLabel = (mode: TakeoverModeValue) => t(`net.takeover.mode.${mode}`);
  const selected = selectedMode ?? takeover.configured_mode;
  const activeMode = takeover.active_mode;
  const activeAutoMode: TakeoverModeValue | null =
    activeMode === "system_proxy" ||
    activeMode === "transparent" ||
    activeMode === "tun"
      ? activeMode
      : null;
  const serviceRunning = takeover.proxy_service.running;
  const modeOrder: TakeoverModeValue[] = [
    "transparent",
    "system_proxy",
    "tun",
    "local_proxy",
  ];
  const modeCardTag = (
    mode: TakeoverModeValue
  ): {
    tone: "live" | "warn" | "bad" | "neutral" | "wait";
    label: string;
  } => {
    const state = takeover.modes[mode].state;
    if (takeover.starting_mode === mode || state === "starting") {
      return { tone: "wait", label: t("net.takeover.starting") };
    }
    if (activeMode === mode) {
      return {
        tone: "live",
        label:
          mode === "local_proxy" ? t("net.enabled") : t("net.takeover.active"),
      };
    }
    if (state === "recovering" || state === "stopping") {
      return { tone: "wait", label: t(`net.takeover.state.${state}`) };
    }
    if (state === "conflict" || state === "error") {
      return {
        tone: "bad",
        label: t(`net.takeover.state.${state}`),
      };
    }
    if (
      state === "needs_approval" ||
      state === "outdated" ||
      state === "version_mismatch" ||
      state === "permission_missing"
    ) {
      return {
        tone: "warn",
        label: t(`net.takeover.state.${state}`),
      };
    }
    if (state === "simulated") {
      return { tone: "warn", label: t("net.proxy.simulation") };
    }
    if (state === "service_stopped") {
      return {
        tone: "neutral",
        label: t("net.takeover.state.ready"),
      };
    }
    return {
      tone: "neutral",
      label: t(`net.takeover.state.${state}`),
    };
  };
  const recovery = takeover.recovery;
  const recoveryStateLabel = t(`net.takeover.recovery_state.${recovery.state}`);
  const recoveryTone: "live" | "warn" | "bad" | "neutral" | "wait" =
    recovery.state === "ready"
      ? "live"
      : recovery.state === "recovering"
        ? "wait"
        : recovery.state === "failed" || recovery.state === "needs_action"
          ? "bad"
          : recovery.state === "conflict"
            ? "warn"
            : "neutral";
  const recoveryDetail = recovery.detail?.trim()
    ? localize(recovery.detail.trim())
    : t(`net.takeover.recovery_detail.${recovery.state}`);
  const performApply = async (
    mode: TakeoverModeValue,
    force = false
  ): Promise<boolean> => {
    const ok = await submit.run(async () => {
      const next = await networkApi.applyTakeoverMode(mode, force);
      setServiceWarnings([]);
      setSelectedMode(next.configured_mode);
      lastConfigured.current = next.configured_mode;
      notifyNetworkChanged();
      if (mode === "local_proxy") {
        toast("success", t("net.takeover.takeover_stopped_toast"));
      } else if (next.active_mode === mode) {
        toast(
          "success",
          t("net.takeover.applied_toast", { mod: modeLabel(mode) })
        );
      } else {
        toast(
          "warning",
          t("net.takeover.starting_toast", { mod: modeLabel(mode) })
        );
      }
    });
    refresh();
    return ok;
  };
  const toggleProxyService = () => {
    const nextEnabled = !serviceRunning;
    void submit
      .run(async () => {
        const outcome = await networkApi.setConnected(nextEnabled, false);
        setServiceWarnings(outcome.warnings ?? []);
        notifyNetworkChanged();
        toast(
          "success",
          nextEnabled
            ? t("net.takeover.service_started")
            : t("net.takeover.service_stopped_toast")
        );
      })
      .then(() => refresh());
  };
  const installTunNetworkService = () => {
    void submit
      .run(async () => {
        await networkApi.installTunHelper();
        notifyNetworkChanged();
        toast("success", t("net.takeover.tun.install_success"));
      })
      .then(() => refresh());
  };
  const openExtensionSystemSettings = () => {
    void submit.run(() => networkApi.openExtensionSettings());
  };
  const retryNetworkRecovery = () => {
    void submit
      .run(async () => {
        const next = await networkApi.retryRecovery();
        lastConfigured.current = next.configured_mode;
        setSelectedMode(next.configured_mode);
        notifyNetworkChanged();
        toast("success", t("net.proxy.recovery_retry_done"));
      })
      .then(() => refresh());
  };
  let mainAction:
    | {
        kind: "apply";
        mode: TakeoverModeValue;
        labelKey: string;
      }
    | { kind: "service-start"; labelKey: string }
    | null = null;
  let mainHint: string | null = null;
  if (selected === "local_proxy") {
    if (activeAutoMode) {
      mainAction = {
        kind: "apply",
        mode: "local_proxy",
        labelKey: "net.takeover.action.stop_takeover_local",
      };
      mainHint = t("net.takeover.stop_switch_hint", {
        from: modeLabel(activeAutoMode),
      });
    } else if (!serviceRunning) {
      mainAction = {
        kind: "service-start",
        labelKey: "net.takeover.action.start_local",
      };
      mainHint = t("net.takeover.local_ready_hint");
    } else {
      mainHint = t("net.takeover.local_ready_hint");
    }
  } else {
    const card = takeover.modes[selected];
    if (activeMode === selected) {
      mainAction = {
        kind: "apply",
        mode: "local_proxy",
        labelKey: "net.takeover.action.stop_takeover",
      };
      mainHint = t("net.takeover.stop_switch_hint", {
        from: modeLabel(selected),
      });
    } else if (!card.available) {
      mainAction = null;
      mainHint =
        selected === "transparent" && card.state === "needs_approval"
          ? null
          : selected === "tun" &&
              ["not_installed", "version_mismatch", "unavailable"].includes(
                card.state
              )
            ? null
            : selected === "system_proxy" && card.state === "conflict"
              ? null
              : t("net.takeover.selected_unavailable");
    } else {
      let labelKey = activeAutoMode
        ? "net.takeover.action.switch"
        : "net.takeover.action.enable";
      if (selected === "transparent" && card.state === "not_installed") {
        labelKey = "net.takeover.action.install_extension";
      } else if (selected === "transparent" && card.state === "outdated") {
        labelKey = "net.takeover.action.update_extension";
      } else if (
        (selected === "system_proxy" || selected === "tun") &&
        card.state === "error"
      ) {
        labelKey = "net.takeover.action.retry";
      }
      mainAction = { kind: "apply", mode: selected, labelKey };
      if (activeAutoMode) {
        mainHint = t("net.takeover.switch_hint", {
          from: modeLabel(activeAutoMode),
          to: modeLabel(selected),
        });
      }
    }
  }
  const performMainAction = () => {
    if (!mainAction) return;
    if (mainAction.kind === "service-start") {
      void submit
        .run(async () => {
          const outcome = await networkApi.setConnected(true, false);
          setServiceWarnings(outcome.warnings ?? []);
          notifyNetworkChanged();
          toast("success", t("net.takeover.local_started_toast"));
        })
        .then(() => refresh());
      return;
    }
    void performApply(mainAction.mode, false);
  };
  const nodes = profile.nodes
    .filter((node) => node.enabled)
    .map((node) => ({ id: node.id, label: node.label }));
  const groups = profile.groups
    .filter((group) => group.enabled)
    .map((group) => ({ id: group.id, name: group.name }));
  const running = center.gateway.state === "running";
  const mutateProfile = async (next: Profile, success?: string) => {
    const ok = await submit.run(() => networkApi.saveProfile(next), success);
    if (ok) refresh();
    return ok;
  };

  const saveNode = async () => {
    if (!nodeForm) return;
    setNodeError(null);
    const existing = profile.nodes.find((n) => n.id === nodeForm.id);
    const node = formToNode(nodeForm, existing);
    if (!Number.isInteger(node.port) || node.port < 1 || node.port > 65535) {
      setNodeError(t("net.validation.port"));
      return;
    }
    if (!node.label || !node.host) {
      setNodeError(t("net.validation.required"));
      return;
    }
    const ok = await submit.run(
      () =>
        networkApi.upsertNode(
          node,
          nodeForm.secret === "" ? null : nodeForm.secret
        ),
      t("net.save")
    );
    if (ok) {
      setNodeForm(null);
      refresh();
    }
  };

  const saveGroup = async () => {
    if (!groupForm) return;
    setGroupError(null);
    if (groupForm.name.trim() === "") {
      setGroupError(t("net.validation.group_name"));
      return;
    }
    const exists = profile.groups.some((g) => g.id === groupForm.id);
    const nextGroups = exists
      ? profile.groups.map((g) => (g.id === groupForm.id ? groupForm : g))
      : [...profile.groups, groupForm];
    const ok = await mutateProfile(
      { ...profile, groups: nextGroups },
      t("net.save")
    );
    if (ok) setGroupForm(null);
  };

  const saveRouting = (patch: Partial<Profile["runtime"]>) =>
    mutateProfile(
      { ...profile, runtime: { ...profile.runtime, ...patch } },
      t("net.save")
    );

  const saveCoexistenceStrategy = (strategy: "auto" | "exclusive") =>
    mutateProfile(
      {
        ...profile,
        coexistence: {
          ...(profile.coexistence ?? { strategy: "auto" }),
          strategy,
        },
      },
      t("net.save")
    );

  const setDefaultExit = (target: Target) =>
    saveRouting({ default_target: target });

  const selectGroupMember = (group: ProxyGroup, member: string) =>
    mutateProfile(
      {
        ...profile,
        groups: profile.groups.map((item) =>
          item.id === group.id ? { ...item, selected: member } : item
        ),
      },
      t("net.save")
    );

  const toggleFavorite = (node: ProxyNode, favorite: boolean) =>
    mutateProfile({
      ...profile,
      nodes: profile.nodes.map((n) =>
        n.id === node.id ? { ...n, favorite } : n
      ),
    });

  const removeGroup = (id: string) =>
    mutateProfile(
      { ...profile, groups: profile.groups.filter((g) => g.id !== id) },
      t("net.delete")
    );

  const readQr = async (file: File) => {
    const objectUrl = URL.createObjectURL(file);
    try {
      const image = new Image();
      await new Promise<void>((resolve, reject) => {
        image.onload = () => resolve();
        image.onerror = () =>
          reject(new Error(t("net.proxy.import_qr_failed")));
        image.src = objectUrl;
      });
      const canvas = document.createElement("canvas");
      const scale = Math.min(
        1,
        2048 / Math.max(image.naturalWidth, image.naturalHeight)
      );
      canvas.width = Math.round(image.naturalWidth * scale);
      canvas.height = Math.round(image.naturalHeight * scale);
      const context = canvas.getContext("2d");
      if (!context) throw new Error(t("net.proxy.import_qr_failed"));
      context.drawImage(image, 0, 0, canvas.width, canvas.height);
      const pixels = context.getImageData(0, 0, canvas.width, canvas.height);
      const code = jsQR(pixels.data, pixels.width, pixels.height);
      if (!code?.data?.trim()) {
        throw new Error(t("net.proxy.import_qr_failed"));
      }
      return code.data;
    } finally {
      URL.revokeObjectURL(objectUrl);
    }
  };

  const loadImportFile = async (file: File, qr: boolean) => {
    const seq = ++importSequence.current;
    setImportError(null);
    setImportBusy(true);
    try {
      if (!qr && file.size > 3 * 1024 * 1024) {
        setImportError(t("net.proxy.import_too_large"));
        return;
      }
      const content = qr ? await readQr(file) : await file.text();
      if (seq !== importSequence.current) return;
      if (!content.trim()) {
        setImportError(t("net.proxy.import_empty"));
        return;
      }
      setImportText(content);
      setImportLoaded(file.name);
    } catch {
      if (seq === importSequence.current) {
        setImportError(
          t(qr ? "net.proxy.import_qr_failed" : "net.proxy.import_read_failed")
        );
      }
    } finally {
      if (seq === importSequence.current) setImportBusy(false);
    }
  };

  const refreshSubscription = (id: string) => {
    const seq = ++importSequence.current;
    return submit.run(async () => {
      const result = await networkApi.subscriptionPreviewRefresh(id);
      if (seq === importSequence.current) setPlan(result);
    });
  };

  const confirmImport = async () => {
    const id = plan?.plan_id ?? preview?.preview_id;
    if (!id || !(plan ?? preview)?.can_confirm) return;
    const ok = await submit.run(
      () =>
        plan
          ? networkApi.subscriptionConfirm(id)
          : networkApi.importClashConfirm(id),
      t(
        importOpen
          ? "net.proxy.import_success"
          : "net.proxy.subscription_updated"
      )
    );
    if (ok) {
      closeImport();
      refresh();
    }
  };

  const updateSubscription = (
    id: string,
    patch: Partial<Subscription>,
    success?: string
  ) =>
    mutateProfile(
      {
        ...profile,
        subscriptions: profile.subscriptions.map((sub) =>
          sub.id === id ? { ...sub, ...patch } : sub
        ),
      },
      success ?? t("net.save")
    );

  const saveSubscriptionRename = async () => {
    if (!subRename) return;
    const name = subRename.name.trim();
    if (!name) return;
    const ok = await updateSubscription(subRename.id, { name });
    if (ok) setSubRename(null);
  };

  const confirmDelete = async () => {
    if (!pendingDelete) return;
    const ok = await submit.run(
      () => networkApi.deleteSubscription(pendingDelete.id),
      t("net.delete")
    );
    if (ok) {
      setPendingDelete(null);
      refresh();
    }
  };

  const filteredNodes = center.nodes.filter((node) => {
    const q = search.trim().toLowerCase();
    if (!q) return true;
    return [
      node.label,
      node.protocol,
      node.host,
      String(node.port),
      ...node.tags,
    ].some((part) => part.toLowerCase().includes(q));
  });
  const defaultTarget = profile.runtime.default_target;
  const sortedNodes = [...filteredNodes].sort((left, right) => {
    if (defaultTarget.kind === "outbound" && left.id !== right.id) {
      if (left.id === defaultTarget.id) return -1;
      if (right.id === defaultTarget.id) return 1;
    }
    if (left.favorite !== right.favorite) return left.favorite ? -1 : 1;
    if (left.enabled !== right.enabled) return left.enabled ? -1 : 1;
    return left.label.localeCompare(right.label);
  });
  const visibleNodes = sortedNodes.slice(0, visibleNodeLimit);

  const startModes = takeoverModes(profile.inbound, t);
  const recoveryStatus = (
    <div className="flex flex-wrap items-center gap-2 border-t border-border/60 pt-3 text-xs">
      <span className="text-text-secondary">
        {t("net.proxy.recovery_protection")}
      </span>
      <Tag tone={recoveryTone}>{recoveryStateLabel}</Tag>
      <span className="min-w-0 flex-1 text-text-muted">{recoveryDetail}</span>
      {recovery.can_retry && (
        <Button kind="ghost" busy={submit.busy} onClick={retryNetworkRecovery}>
          {t("net.proxy.recovery_retry")}
        </Button>
      )}
    </div>
  );
  const nodeList =
    section === "proxy" &&
    (center.nodes.length === 0 ? (
      <div className="flex flex-col items-center gap-3 rounded-xl border border-border px-5 py-9 text-center">
        <FolderOpen className="size-8 text-text-secondary" aria-hidden />
        <h2 className="text-sm font-semibold">{t("net.proxy.import_title")}</h2>
        <p className="text-[13px] text-text-secondary">
          {t(
            !running &&
              defaultTarget.kind === "direct" &&
              !profile.rules.length &&
              !startModes.length
              ? "net.proxy.no_nodes_direct"
              : "net.proxy.no_nodes"
          )}
        </p>
        <div className="flex flex-wrap justify-center gap-2">
          <Button kind="primary" onClick={() => setImportOpen(true)}>
            {t("net.proxy.import")}
          </Button>
          <Button
            onClick={() => {
              setNodeError(null);
              setNodeForm(emptyNode());
            }}
          >
            <Plus className="size-4" />
            {t("net.proxy.add_node")}
          </Button>
        </div>
      </div>
    ) : (
      <Panel
        title={`${t("net.proxy.nodes")} (${center.nodes.length})`}
        actions={
          <>
            <div className="relative">
              <Search className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-text-muted" />
              <input
                aria-label={t("net.search")}
                className="form-input h-8 w-[154px] py-1 pl-7! text-xs"
                placeholder={t("net.proxy.search_node")}
                value={search}
                onChange={(event) => setSearch(event.target.value)}
              />
            </div>
            <Button
              busy={submit.busy}
              disabled={profile.nodes.length === 0}
              onClick={() =>
                void submit
                  .run(() => networkApi.probeAll())
                  .then(() => refresh())
              }
            >
              {t("net.proxy.probe_all")}
            </Button>

            <Button
              onClick={() => {
                setNodeError(null);
                setNodeForm(emptyNode());
              }}
            >
              <Plus className="h-3.5 w-3.5" />
              {t("net.proxy.add_node")}
            </Button>

            <Button kind="primary" onClick={() => setImportOpen(true)}>
              {t("net.proxy.import")}
            </Button>
          </>
        }
      >
        {sortedNodes.length === 0 ? (
          <Empty>{t("net.empty")}</Empty>
        ) : (
          <div className="surface-scroll max-h-[max(290px,calc(100dvh-400px))] overflow-auto rounded-md border border-border">
            <table className="w-full min-w-[565px] border-collapse text-left text-[13px]">
              <thead className="sticky top-0 z-[1] bg-card shadow-hairline">
                <tr className="text-xs text-text-secondary">
                  <th className="w-7 px-2.5 py-1.5" />
                  <th className="px-2.5 py-1.5 font-medium">
                    {t("net.proxy.node_label")}
                  </th>
                  <th className="hidden px-2.5 py-1.5 font-medium @min-[1120px]/main:table-cell">
                    {t("net.proxy.protocol")}
                  </th>
                  <th className="px-2.5 py-1.5 font-medium">
                    {t("net.proxy.endpoint")}
                  </th>
                  <th className="px-2.5 py-1.5 font-medium">
                    {t("net.proxy.latency")}
                  </th>
                  <th className="px-2.5 py-1.5 text-right font-medium" />
                </tr>
              </thead>
              <tbody>
                {visibleNodes.map((node) => {
                  const full = profile.nodes.find((n) => n.id === node.id);
                  const inUse =
                    profile.runtime.default_target.kind === "outbound" &&
                    profile.runtime.default_target.id === node.id;
                  return (
                    <tr
                      key={node.id}
                      className={
                        inUse
                          ? "border-t border-border bg-selected"
                          : "border-t border-border hover:bg-hover"
                      }
                    >
                      <td className="px-2.5 py-1.5">
                        <button
                          type="button"
                          aria-label={t("net.proxy.favorite")}
                          aria-pressed={node.favorite}
                          className="link text-base"
                          onClick={() =>
                            full && void toggleFavorite(full, !node.favorite)
                          }
                        >
                          {node.favorite ? "★" : "☆"}
                        </button>
                      </td>
                      <td className="max-w-[160px] px-2.5 py-1.5 min-[1100px]:max-w-[190px]">
                        <div className="flex min-w-0 items-center gap-1.5">
                          <span className="truncate font-medium">
                            {node.label}
                          </span>
                          {inUse && (
                            <Tag tone="live">{t("net.proxy.in_use")}</Tag>
                          )}
                          {!node.enabled && <Tag>{t("net.disabled")}</Tag>}
                        </div>
                        {(node.tags.length > 0 || node.subscription_id) && (
                          <div className="truncate text-[11px] text-text-muted">
                            {node.tags.join(", ")}
                            {node.subscription_id
                              ? ` · ${t("net.proxy.subscription_tag")}`
                              : ""}
                          </div>
                        )}
                      </td>
                      <td className="hidden px-2.5 py-1.5 @min-[1120px]/main:table-cell">
                        <Tag tone="neutral">
                          {PROTOCOL_TEXT[node.protocol] ?? node.protocol}
                        </Tag>
                      </td>
                      <td className="max-w-[130px] truncate px-2.5 py-1.5 font-mono text-xs min-[1100px]:max-w-[160px]">
                        {node.host}:{node.port}
                      </td>
                      <td className="max-w-[150px] px-2.5 py-1.5 text-xs min-[1100px]:max-w-[210px]">
                        {node.probe ? (
                          <span className="flex min-w-0 items-center gap-1.5">
                            <Tag tone={node.probe.available ? "live" : "bad"}>
                              {node.probe.available
                                ? t("net.proxy.available")
                                : t("net.proxy.unavailable")}
                            </Tag>
                            <span
                              className="min-w-0 max-w-[85px] truncate text-text-secondary min-[1100px]:max-w-[120px]"
                              title={localize(node.probe.detail)}
                            >
                              {node.probe.available &&
                              node.probe.latency_ms != null
                                ? `${node.probe.latency_ms} ms`
                                : localize(node.probe.detail)}
                            </span>
                          </span>
                        ) : (
                          <span className="text-text-muted">
                            {t("net.proxy.not_probed")}
                          </span>
                        )}
                      </td>
                      <td className="px-2.5 py-1.5 text-right align-middle">
                        <div className="flex flex-wrap justify-end gap-1 @min-[1180px]/main:flex-nowrap">
                          <Button
                            kind="ghost"
                            disabled={
                              submit.busy || !node.enabled || !full || inUse
                            }
                            onClick={() =>
                              void setDefaultExit({
                                kind: "outbound",
                                id: node.id,
                              })
                            }
                          >
                            {t("net.proxy.use_node")}
                          </Button>
                          <Button
                            kind="ghost"
                            busy={submit.busy}
                            onClick={() =>
                              void submit
                                .run(() => networkApi.probeNode(node.id))
                                .then(() => refresh())
                            }
                          >
                            {t("net.proxy.probe")}
                          </Button>
                          <Button
                            kind="ghost"
                            disabled={!full}
                            onClick={() => {
                              if (!full) return;
                              setNodeError(null);
                              setNodeForm(nodeToForm(full));
                            }}
                          >
                            {t("net.edit")}
                          </Button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        {sortedNodes.length > visibleNodes.length && (
          <div className="flex justify-center">
            <Button
              onClick={() =>
                setVisibleNodeLimit((limit) => limit + NODE_WINDOW_STEP)
              }
            >
              {t("net.list.show_more", {
                shown: visibleNodes.length,
                total: sortedNodes.length,
              })}
            </Button>
          </div>
        )}
        {center.last_probe_at_ms && (
          <span className="text-xs text-text-muted">
            {t("net.overview.probe")} {center.probe_target} ·{" "}
            {formatTime(center.last_probe_at_ms)}
          </span>
        )}
      </Panel>
    ));
  const groupList = section === "groups" && (
    <Panel
      title={`${t("net.proxy.groups")} (${profile.groups.length})`}
      actions={
        <Button
          onClick={() => {
            setGroupError(null);
            setGroupForm({
              id: newId("group"),
              name: "",
              group_type: "select",
              members: [],
              selected: null,
              interval_seconds: 300,
              timeout_ms: 4000,
              tolerance_ms: 50,
              cooldown_seconds: 60,
              enabled: true,
            });
          }}
        >
          {t("net.add")}
        </Button>
      }
    >
      {profile.groups.length === 0 ? (
        <Empty>{t("net.proxy.no_groups")}</Empty>
      ) : (
        <div className="flex flex-col gap-2">
          {profile.groups.map((group) => {
            const inUse =
              profile.runtime.default_target.kind === "group" &&
              profile.runtime.default_target.id === group.id;
            const memberLabel = (id: string) =>
              nodes.find((n) => n.id === id)?.label ??
              profile.groups.find((g) => g.id === id)?.name ??
              (id === "direct" ? "DIRECT" : id);
            return (
              <div
                key={group.id}
                className="flex flex-col gap-1.5 rounded-lg border border-border px-3 py-2"
              >
                <div className="flex flex-wrap items-center gap-2 text-[13px]">
                  <span className="font-medium">{group.name}</span>
                  <Tag>{t(`net.proxy.group.${group.group_type}`)}</Tag>
                  {inUse && <Tag tone="live">{t("net.proxy.in_use")}</Tag>}
                  {!group.enabled && <Tag>{t("net.disabled")}</Tag>}
                  <span className="flex-1" />
                  {!inUse && group.enabled && (
                    <Button
                      kind="ghost"
                      onClick={() =>
                        void setDefaultExit({ kind: "group", id: group.id })
                      }
                    >
                      {t("net.proxy.use_node")}
                    </Button>
                  )}
                  <Button
                    kind="ghost"
                    onClick={() => {
                      setGroupError(null);
                      setGroupForm(group);
                    }}
                  >
                    {t("net.edit")}
                  </Button>
                  <Button
                    kind="ghost"
                    onClick={() => void removeGroup(group.id)}
                  >
                    {t("net.delete")}
                  </Button>
                </div>
                {group.group_type === "select" ? (
                  <div className="flex flex-wrap gap-1.5">
                    {group.members.map((member) => (
                      <button
                        key={member}
                        type="button"
                        aria-pressed={group.selected === member}
                        onClick={() => void selectGroupMember(group, member)}
                        className={
                          group.selected === member
                            ? "rounded-md bg-accent px-2 py-0.5 text-xs text-on-accent"
                            : "rounded-md bg-card-secondary px-2 py-0.5 text-xs text-text-secondary hover:text-text-primary"
                        }
                      >
                        {memberLabel(member)}
                      </button>
                    ))}
                  </div>
                ) : (
                  <div className="truncate text-xs text-text-secondary">
                    {group.members.map(memberLabel).join(" / ")}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </Panel>
  );
  const subscriptionList = section === "subscriptions" && (
    <Panel
      title={`${t("net.proxy.subscriptions")} (${center.subscriptions.length})`}
      hint={t("net.proxy.subscriptions_hint")}
      actions={
        <Button disabled={submit.busy} onClick={() => setImportOpen(true)}>
          {t("net.proxy.add_subscription")}
        </Button>
      }
    >
      {center.subscriptions.length === 0 ? (
        <Empty>{t("net.empty")}</Empty>
      ) : (
        <div className="flex flex-col gap-2">
          {center.subscriptions.map((sub) => (
            <div
              key={sub.id}
              className="flex flex-wrap items-center gap-2 rounded-lg border border-border px-3 py-2"
            >
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2 font-medium">
                  <span className="truncate">{sub.name}</span>
                  {sub.kind === "outline_dynamic" && (
                    <Tag>{t("net.proxy.outline_dynamic")}</Tag>
                  )}
                  {!sub.enabled && <Tag>{t("net.disabled")}</Tag>}
                </div>
                <div className="text-xs text-text-secondary">
                  {sub.source_label} · {sub.node_count} {t("net.proxy.nodes")} ·{" "}
                  {t("net.proxy.subscription_available", {
                    n: sub.available_count,
                  })}
                  {sub.unsupported_nodes > 0
                    ? ` · ${t("net.proxy.subscription_unsupported", {
                        n: sub.unsupported_nodes,
                      })}`
                    : ""}{" "}
                  · {formatTime(sub.updated_at_ms)}
                </div>
                {sub.usage && (
                  <div className="text-xs text-text-muted">
                    {t("net.proxy.subscription_usage", {
                      used: formatBytes(
                        sub.usage.upload_bytes + sub.usage.download_bytes
                      ),
                      total: formatBytes(sub.usage.total_bytes),
                    })}
                    {sub.usage.expire_at
                      ? " · " +
                        t("net.proxy.subscription_expire", {
                          time: formatTime(sub.usage.expire_at * 1000),
                        })
                      : ""}
                  </div>
                )}
                {sub.last_error && (
                  <div className="text-xs text-error">
                    {localize(sub.last_error)}
                  </div>
                )}
                <div className="mt-1 flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-text-secondary">
                  <label className="flex items-center gap-1.5">
                    <Switch
                      label={t("net.proxy.subscription_enabled")}
                      checked={sub.enabled}
                      disabled={submit.busy}
                      onChange={(checked) =>
                        void updateSubscription(sub.id, { enabled: checked })
                      }
                    />
                    {t("net.proxy.subscription_enabled")}
                  </label>
                  <label className="flex items-center gap-1.5">
                    <Switch
                      label={t("net.proxy.subscription_auto_refresh")}
                      checked={sub.auto_refresh}
                      disabled={submit.busy}
                      onChange={(checked) =>
                        void updateSubscription(sub.id, {
                          auto_refresh: checked,
                        })
                      }
                    />
                    {t("net.proxy.subscription_auto_refresh")}
                  </label>
                  <select
                    aria-label={t("net.proxy.subscription_interval")}
                    className="rounded border border-border bg-card px-1 py-0.5 text-[11px]"
                    value={sub.refresh_interval_hours}
                    disabled={submit.busy}
                    onChange={(e) =>
                      void updateSubscription(sub.id, {
                        refresh_interval_hours: Number(e.target.value),
                      })
                    }
                  >
                    {[6, 12, 24, 48, 72].map((hours) => (
                      <option key={hours} value={hours}>
                        {t("net.proxy.subscription_interval_value", {
                          hours,
                        })}
                      </option>
                    ))}
                  </select>
                </div>
              </div>
              <Button
                kind="ghost"
                disabled={submit.busy}
                onClick={() => setSubRename({ id: sub.id, name: sub.name })}
              >
                {t("net.rename")}
              </Button>
              <Button
                busy={submit.busy}
                onClick={() => void refreshSubscription(sub.id)}
              >
                {t("net.proxy.update_subscription")}
              </Button>
              <Button
                kind="ghost"
                onClick={() =>
                  setPendingDelete({
                    kind: "sub",
                    id: sub.id,
                    name: sub.name,
                  })
                }
              >
                {t("net.delete")}
              </Button>
            </div>
          ))}
        </div>
      )}
    </Panel>
  );
  const takeoverSection = section === "takeover" && (
    <>
      <Panel
        title={t("net.takeover.service_title")}
        actions={
          <>
            <Tag tone={serviceRunning ? "live" : "neutral"}>
              {serviceRunning
                ? t("net.takeover.service_running")
                : t("net.takeover.service_stopped")}
            </Tag>
            <Button
              data-testid="proxy-service-toggle"
              kind={serviceRunning ? "default" : "primary"}
              busy={submit.busy}
              disabled={takeover.transitional || res.busy}
              onClick={toggleProxyService}
            >
              {serviceRunning
                ? t("net.takeover.service_stop")
                : t("net.takeover.service_start")}
            </Button>
          </>
        }
      >
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-text-secondary">
          <span className="font-mono">
            {takeover.proxy_service.listen
              ? `${t("net.takeover.service_listen")} ${takeover.proxy_service.listen}`
              : t("net.proxy.local_only")}
          </span>
          <span className="min-w-0">
            {takeover.proxy_service.auto_connect
              ? t("net.takeover.auto_connect_on")
              : t("net.takeover.auto_connect_off")}
          </span>
          <Link to="/network/settings" className="link">
            {t("net.takeover.auto_connect_manage")} →
          </Link>
        </div>
        <p className="text-xs leading-5 text-text-secondary">
          {t("net.takeover.service_scope_local")}
        </p>
        <p className="text-xs leading-5 text-text-secondary">
          {serviceRunning
            ? t("net.takeover.service_note_stop")
            : t("net.takeover.service_note_local")}
        </p>
        {takeover.transitional && (
          <Notice tone="warn">{t("net.takeover.transitional")}</Notice>
        )}
        {serviceWarnings.length > 0 && (
          <Notice tone="warn">
            {serviceWarnings.map(localize).join(" · ")}
          </Notice>
        )}
        {!serviceRunning && takeover.configured_mode !== "local_proxy" && (
          <Notice tone="neutral">{t("net.takeover.configured_only")}</Notice>
        )}
      </Panel>

      <Panel title={t("net.takeover.selection_title")}>
        <p className="text-xs leading-5 text-text-secondary">
          {t("net.takeover.selection_hint")}
        </p>
        <div
          className="grid gap-2"
          role="radiogroup"
          aria-label={t("net.takeover.selection_title")}
        >
          {modeOrder.map((mode) => {
            const card = takeover.modes[mode];
            const tagInfo = modeCardTag(mode);
            const isSelected = selected === mode;
            const isActive = activeMode === mode;
            const isStarting =
              takeover.starting_mode === mode || card.state === "starting";
            return (
              <div
                key={mode}
                onClick={(event) => {
                  if (submit.busy) return;
                  const target = event.target as HTMLElement;
                  if (target.closest("button,a,select,summary")) return;
                  setSelectedMode(mode);
                }}
                className={
                  "cursor-pointer rounded-lg border px-3 py-2.5 transition-colors " +
                  (isSelected
                    ? "border-accent bg-selected/40 ring-1 ring-accent/30"
                    : "border-border hover:border-border-strong")
                }
              >
                <div className="flex flex-wrap items-center gap-2">
                  <input
                    id={`takeover-mode-${mode}`}
                    type="radio"
                    name="takeover-mode"
                    className="size-4 accent-accent"
                    aria-label={modeLabel(mode)}
                    checked={isSelected}
                    disabled={submit.busy}
                    onChange={() => setSelectedMode(mode)}
                  />
                  <label
                    htmlFor={`takeover-mode-${mode}`}
                    className="cursor-pointer text-sm font-medium"
                  >
                    {modeLabel(mode)}
                  </label>
                  {mode === "transparent" && (
                    <span className="rounded-full bg-accent/10 px-2 py-0.5 text-[11px] font-medium text-accent">
                      {t("net.takeover.recommended")}
                    </span>
                  )}
                  {isSelected && !isActive && !isStarting && (
                    <Tag>{t("net.takeover.selected")}</Tag>
                  )}
                  <span className="ml-auto">
                    <Tag tone={tagInfo.tone}>{tagInfo.label}</Tag>
                  </span>
                </div>
                <p className="mt-1 pl-6 text-xs leading-5 text-text-secondary">
                  {t(`net.takeover.mode.${mode}_desc`)}
                </p>
                {isSelected && mode === "transparent" && (
                  <div className="mt-2 flex flex-col gap-1.5 pl-6">
                    {card.state === "needs_approval" && (
                      <Notice
                        tone="warn"
                        action={
                          <div className="flex flex-wrap gap-1.5">
                            <Button
                              kind="ghost"
                              disabled={submit.busy}
                              onClick={(event) => {
                                event.stopPropagation();
                                openExtensionSystemSettings();
                              }}
                            >
                              {t("net.takeover.action.open_settings")}
                            </Button>
                            <Button
                              kind="ghost"
                              disabled={submit.busy}
                              onClick={(event) => {
                                event.stopPropagation();
                                refresh();
                              }}
                            >
                              {t("net.takeover.action.retry_detection")}
                            </Button>
                          </div>
                        }
                      >
                        {t("net.takeover.transparent.needs_approval_hint")}
                      </Notice>
                    )}
                    {card.state === "outdated" && (
                      <Notice tone="warn">
                        {t("net.takeover.transparent.outdated_action_hint", {
                          installed:
                            takeover.modes.transparent.installed_version ?? "?",
                          embedded:
                            takeover.modes.transparent.embedded_version ?? "?",
                        })}
                      </Notice>
                    )}
                    {card.state === "not_installed" && (
                      <p className="text-xs leading-5 text-text-secondary">
                        {t("net.takeover.transparent.not_installed_hint")}
                      </p>
                    )}
                    {card.state === "permission_missing" && (
                      <p className="text-xs leading-5 text-text-secondary">
                        {t("net.takeover.transparent.permission_hint")}
                      </p>
                    )}
                    {card.state === "unsupported_build" && (
                      <p className="text-xs leading-5 text-text-secondary">
                        {t("net.takeover.transparent.unsupported_build_hint")}
                      </p>
                    )}
                    {card.state === "error" && (
                      <Notice tone="bad">
                        {card.detail
                          ? localize(card.detail)
                          : t("net.takeover.transparent.error_hint")}
                      </Notice>
                    )}
                  </div>
                )}
                {isSelected && mode === "system_proxy" && (
                  <div className="mt-2 flex flex-col gap-1.5 pl-6">
                    {card.state === "conflict" && (
                      <Notice
                        tone="warn"
                        action={
                          takeover.modes.system_proxy.raw_state ===
                          "occupied" ? (
                            <Button
                              kind="default"
                              disabled={submit.busy}
                              onClick={(event) => {
                                event.stopPropagation();
                                setConfirmTakeover(true);
                              }}
                            >
                              {t("net.takeover.action.force_system")}
                            </Button>
                          ) : undefined
                        }
                      >
                        {card.detail
                          ? localize(card.detail)
                          : t("net.takeover.state.conflict")}
                      </Notice>
                    )}
                    {card.state === "error" && (
                      <Notice tone="bad">
                        {card.detail
                          ? localize(card.detail)
                          : t("net.takeover.state.error")}
                      </Notice>
                    )}
                  </div>
                )}
                {isSelected && mode === "tun" && (
                  <div className="mt-2 flex flex-col gap-1.5 pl-6">
                    {card.state === "not_installed" && (
                      <Notice
                        tone="warn"
                        action={
                          takeover.modes.tun.installable ? (
                            <Button
                              kind="primary"
                              busy={submit.busy}
                              onClick={(event) => {
                                event.stopPropagation();
                                installTunNetworkService();
                              }}
                            >
                              {t("net.takeover.action.install_helper")}
                            </Button>
                          ) : undefined
                        }
                      >
                        {t("net.takeover.tun.not_installed_hint")}
                      </Notice>
                    )}
                    {card.state === "version_mismatch" && (
                      <Notice
                        tone="warn"
                        action={
                          takeover.modes.tun.installable ? (
                            <Button
                              kind="primary"
                              busy={submit.busy}
                              onClick={(event) => {
                                event.stopPropagation();
                                installTunNetworkService();
                              }}
                            >
                              {t("net.takeover.action.reinstall_helper")}
                            </Button>
                          ) : undefined
                        }
                      >
                        {t("net.takeover.tun.version_mismatch_hint")}
                      </Notice>
                    )}
                    {card.state === "unavailable" && (
                      <Notice
                        tone="warn"
                        action={
                          takeover.modes.tun.installable ? (
                            <Button
                              kind="primary"
                              busy={submit.busy}
                              onClick={(event) => {
                                event.stopPropagation();
                                installTunNetworkService();
                              }}
                            >
                              {t(
                                takeover.modes.tun.installed_present
                                  ? "net.takeover.action.repair_helper"
                                  : "net.takeover.action.install_helper"
                              )}
                            </Button>
                          ) : undefined
                        }
                      >
                        {t("net.takeover.tun.unavailable_hint")}
                      </Notice>
                    )}
                    {(card.state === "conflict" ||
                      (takeover.modes.tun.simulated &&
                        tunService.mode_state === "conflict")) && (
                      <>
                        <Notice tone="bad">{t("net.tun.conflict")}</Notice>
                        {tunConflictGuidanceKey(tunService.mode_detail) && (
                          <p className="text-xs leading-5 text-text-secondary">
                            {t(tunConflictGuidanceKey(tunService.mode_detail))}
                          </p>
                        )}
                      </>
                    )}
                    {card.state === "error" && (
                      <Notice tone="bad">
                        {card.detail
                          ? localize(card.detail)
                          : t("net.takeover.state.error")}
                      </Notice>
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
        <div className="mt-2 flex flex-wrap items-center justify-between gap-3 border-t border-border/60 pt-3">
          <span className="min-w-0 flex-1 text-xs leading-5 text-text-secondary">
            {mainHint ?? ""}
          </span>
          <div className="flex items-center gap-2">
            {activeAutoMode &&
              !(
                mainAction?.kind === "apply" &&
                mainAction.mode === "local_proxy"
              ) && (
                <Button
                  kind="ghost"
                  busy={submit.busy}
                  onClick={() => void performApply("local_proxy")}
                >
                  {t("net.takeover.action.stop_takeover")}
                </Button>
              )}
            {mainAction && (
              <Button
                data-testid="takeover-main-action"
                kind="primary"
                busy={submit.busy}
                onClick={performMainAction}
              >
                {t(mainAction.labelKey)}
              </Button>
            )}
          </div>
        </div>
      </Panel>

      <Panel
        title={t("net.takeover.recovery_title")}
        actions={
          <>
            <Tag tone={recoveryTone}>{recoveryStateLabel}</Tag>
            <Button
              kind="ghost"
              disabled={submit.busy}
              onClick={() => refresh()}
            >
              {t("net.takeover.recovery_check")}
            </Button>
            {recovery.can_retry && (
              <Button busy={submit.busy} onClick={retryNetworkRecovery}>
                {t("net.proxy.recovery_retry")}
              </Button>
            )}
          </>
        }
      >
        <p className="text-xs leading-5 text-text-secondary">
          {recoveryDetail}
        </p>
      </Panel>

      <details
        className="rounded-xl border border-border bg-card px-4 py-3 text-xs leading-5 text-text-secondary"
        data-testid="takeover-advanced-details"
      >
        <summary className="cursor-pointer font-medium text-text-primary">
          {t("net.takeover.advanced_title")}
        </summary>
        <p className="mt-1">{t("net.takeover.advanced_summary")}</p>
        <div
          className="mt-2 flex flex-wrap items-center gap-2"
          data-testid="transparent-extension-status"
        >
          <span>{t("net.transparent.extension_title")}</span>
          <Tag tone={extension.tone}>
            {transparentService.platform_supported
              ? t(extension.labelKey)
              : t("net.sysproxy.state.unsupported")}
          </Tag>
          {transparentService.platform_supported && extension.ready && (
            <span>{t("net.transparent.extension_status_normal")}</span>
          )}
          <Link to="/network/extensions" className="link ml-auto">
            {t("net.transparent.advanced_management")}
          </Link>
        </div>
        <dl className="mt-2 grid gap-1">
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_host_bundle")}</dt>
            <dd className="break-all font-mono">
              {transparentHost.host_bundle_id ||
                t("net.takeover.advanced_none")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_ext_bundle")}</dt>
            <dd className="break-all font-mono">
              {transparentHost.extension_bundle_id ||
                t("net.takeover.advanced_none")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_versions")}</dt>
            <dd className="font-mono">
              {transparentHost.installed_version || "-"} /{" "}
              {transparentHost.embedded_version || "-"}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_identity")}</dt>
            <dd className="font-mono">
              {transparentHost.identity_state || "-"}
              {transparentHost.installed_found === false
                ? " · not_installed"
                : ""}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_clients")}</dt>
            <dd className="font-mono">
              {transparentService.connected_clients}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_socket")}</dt>
            <dd className="break-all font-mono">
              {transparentService.bridge?.socket_path ||
                transparentService.socket_path ||
                t("net.takeover.advanced_none")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_helper")}</dt>
            <dd className="break-all font-mono">
              {t("net.takeover.advanced_helper_detail", {
                state: takeover.modes.tun.helper_state,
                bundled: takeover.modes.tun.bundled_present
                  ? t("net.takeover.advanced_yes")
                  : t("net.takeover.advanced_no"),
                installed: takeover.modes.tun.installed_present
                  ? t("net.takeover.advanced_yes")
                  : t("net.takeover.advanced_no"),
                installable: takeover.modes.tun.installable
                  ? t("net.takeover.advanced_yes")
                  : t("net.takeover.advanced_no"),
              })}
              {tunHost.helper_detail ? ` · ${tunHost.helper_detail}` : ""}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_dns_fakeip")}</dt>
            <dd className="font-mono">
              {t("net.takeover.advanced_dns_summary", {
                mode: profile.dns.fake_ip
                  ? t("net.takeover.advanced_dns_mode_on")
                  : t("net.takeover.advanced_dns_mode_off"),
                queries: dns.ingress.queries,
              })}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_ifname")}</dt>
            <dd className="font-mono">
              {tunHost.ifname
                ? `${tunHost.ifname} / ${tunHost.mtu ?? "-"}`
                : t("net.takeover.advanced_none")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_routes")}</dt>
            <dd className="break-all font-mono">
              {tunHost.tunnel_routes && tunHost.tunnel_routes.length > 0
                ? tunHost.tunnel_routes.join(", ")
                : t("net.takeover.advanced_none")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_dns_servers")}</dt>
            <dd className="break-all font-mono">
              {tunHost.dns_servers && tunHost.dns_servers.length > 0
                ? tunHost.dns_servers.join(", ")
                : t("net.takeover.advanced_none")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_journal")}</dt>
            <dd className="break-all font-mono">
              {tunHost.journal_pending ? "pending" : "clear"}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt>{t("net.takeover.advanced_watchdog")}</dt>
            <dd className="break-all font-mono">{tunHealthState || "idle"}</dd>
          </div>
        </dl>
        <div className="mt-2 flex flex-wrap gap-3">
          <Link to="/network/extensions" className="link">
            {t("net.takeover.advanced_extensions_link")} →
          </Link>
          <Link to="/network/diagnostics" className="link">
            {t("net.takeover.advanced_diagnostics_link")} →
          </Link>
        </div>
        <div className="mt-3 flex flex-col gap-2 border-t border-border/60 pt-2">
          {transparentService.platform_supported &&
            transparentHost.identity_match === false &&
            transparentHost.installed_found && (
              <Notice tone="warn">
                {t("net.transparent.extension_outdated_hint", {
                  installed: transparentHost.installed_version ?? "?",
                  embedded: transparentHost.embedded_version ?? "?",
                })}
              </Notice>
            )}
          {transparentService.enabled &&
            !transparentLive &&
            !transparentPermissionMissing && (
              <Notice tone="warn">
                {t("net.transparent.waiting_host", {
                  activation: transparentHost.activation_state,
                  connection: transparentHost.connection_state,
                })}
              </Notice>
            )}
          {transparentLive && (
            <p>
              {t("net.transparent.dns_summary", {
                mode: profile.dns.fake_ip
                  ? t("net.transparent.dns_mode_fake")
                  : t("net.transparent.dns_mode_direct"),
                queries: dns.ingress.queries,
              })}
            </p>
          )}
          {transparentService.platform_supported &&
          !transparentPermissionMissing &&
          !transparentService.gateway_ready &&
          !transparentService.enabled ? (
            <p>{t("net.proxy.need_gateway")}</p>
          ) : null}
          {tunSimulated && (
            <Notice tone="warn">{t("net.tun.simulated")}</Notice>
          )}
          {!tunSimulated && tunService.enabled && !tunLive && (
            <>
              {tunService.mode_state ===
              "conflict" ? null : tunPermissionMissing ? null : (
                <Notice tone="warn">
                  {t("net.tun.waiting_host", {
                    activation: tunHost.activation_state,
                    connection: tunHost.connection_state,
                  })}
                </Notice>
              )}
            </>
          )}
          <p>{t("net.transparent.tun_hint")}</p>
          {tunLive && <p>{t("net.tun.active_hint")}</p>}
          {!tunSimulated && tunRecoveryConflict ? (
            <Notice tone="bad">
              {t("net.tun.recovery.conflict", {
                detail: tunHealthDetail || tunRecoveryDetail || "",
              })}
            </Notice>
          ) : !tunSimulated && tunRecovering ? (
            <Notice tone="warn">{t("net.tun.recovery.recovering")}</Notice>
          ) : !tunSimulated && tunRecoveryFailed ? (
            <Notice tone="bad">
              {t("net.tun.recovery.failed", {
                detail:
                  tunHealthDetail ||
                  tunService.mode_detail ||
                  tunRecoveryDetail ||
                  "",
              })}
            </Notice>
          ) : !tunSimulated && tunRecoveryCompleted ? (
            <Notice tone="neutral">
              {t("net.tun.recovery.completed", {
                detail: tunHealthDetail || tunRecoveryDetail || "",
              })}
            </Notice>
          ) : !tunSimulated && tunHealthAnomaly ? (
            <Notice tone="bad">
              {t("net.tun.health.anomaly", {
                failures: tunHealthFailures,
                detail: tunHealthDetail,
              })}
            </Notice>
          ) : !tunSimulated && tunHealthExternal ? (
            <Notice tone="warn">
              {t("net.tun.health.external_outage", {
                detail: tunHealthDetail,
              })}
            </Notice>
          ) : !tunSimulated && tunHealthThirdParty ? (
            <Notice tone="warn">
              {t("net.tun.health.third_party_change", {
                detail: tunHealthDetail,
              })}
            </Notice>
          ) : null}
          {!tunSimulated && tunLive && tunService.stats && (
            <dl className="mt-1 grid gap-0.5">
              <div>
                {t("net.tun.stats_traffic", {
                  rx_packets: tunService.stats.packets_in,
                  rx_bytes: formatBytes(tunService.stats.tcp_bytes_downloaded),
                  tx_packets: tunService.stats.packets_out,
                  tx_bytes: formatBytes(tunService.stats.tcp_bytes_uploaded),
                })}
              </div>
              <div>
                {t("net.tun.stats_flows", {
                  tcp_active: tunService.stats.tcp_connections_active,
                  tcp_opened: tunService.stats.tcp_connections_opened,
                  udp_active: tunService.stats.udp_associations_active,
                  udp_opened: tunService.stats.udp_associations_opened,
                  dropped:
                    tunService.stats.packets_invalid +
                    tunService.stats.packets_dropped,
                })}
              </div>
            </dl>
          )}
        </div>
      </details>
      <Panel
        title={t("net.coexistence.title")}
        actions={
          <Tag tone={coexStatus.tone}>
            {t(`net.coexistence.status.${coexStatus.key}`)}
          </Tag>
        }
      >
        <div className="flex flex-wrap items-end gap-2">
          <label className="flex min-w-0 flex-col gap-0.5 text-xs text-text-secondary">
            {t("net.coexistence.strategy")}
            <select
              aria-label={t("net.coexistence.strategy")}
              className="form-input h-8 py-1 text-[13px] text-text-primary"
              value={coexStrategy}
              disabled={submit.busy}
              onChange={(event) =>
                void saveCoexistenceStrategy(
                  event.target.value as "auto" | "exclusive"
                )
              }
            >
              <option value="auto">{t("net.coexistence.strategy.auto")}</option>
              <option value="exclusive">
                {t("net.coexistence.strategy.exclusive")}
              </option>
            </select>
          </label>
          <p className="min-w-0 flex-1 text-xs leading-5 text-text-secondary">
            {t(coexStrategyHint)}
          </p>
        </div>
        {!coexistence ? (
          <Notice tone="neutral">{t("net.coexistence.status.loading")}</Notice>
        ) : (
          <>
            {coexBlocking.length > 0 ? (
              <Notice tone="bad">
                {t(`net.coexistence.status.${coexStatus.key}`)}
              </Notice>
            ) : (
              <p
                className="text-xs leading-5 text-text-secondary"
                data-testid="coexistence-summary"
              >
                {coexistence.preserved_routes.length +
                  coexistence.preserved_dns.length >
                0
                  ? t("net.coexistence.summary.safe", {
                      capture: coexistence.capture_routes.length
                        ? coexistence.capture_routes.join(", ")
                        : t("net.coexistence.none"),
                      routes: coexistence.preserved_routes.length,
                      dns: coexistence.preserved_dns.length,
                    })
                  : t("net.coexistence.summary.clean")}
              </p>
            )}
            {coexBlocking.length > 0 && (
              <div
                className="flex flex-col gap-1.5"
                data-testid="coexistence-conflicts"
              >
                <div className="text-xs font-medium text-text-secondary">
                  {t("net.coexistence.conflicts_title")}
                </div>
                {coexBlocking.map((finding, index) => (
                  <div
                    key={`${finding.scenario}-${index}`}
                    className="rounded-lg border border-border bg-card-secondary px-3 py-2"
                  >
                    <div className="text-[13px] font-medium">
                      {t(coexistenceScenarioKey(finding.scenario))}
                    </div>
                    <div className="mt-1 flex flex-col gap-0.5">
                      {finding.evidence.map((evidence, evidenceIndex) => (
                        <code
                          key={evidenceIndex}
                          className="block break-all font-mono text-[11px] leading-4 text-text-secondary"
                        >
                          {evidenceLine(evidence, t)}
                        </code>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            )}
            <div className="grid gap-1.5 text-xs leading-5">
              <div className="flex flex-wrap gap-x-2 gap-y-1">
                <span className="text-text-secondary">
                  {t("net.coexistence.capture")}
                </span>
                {coexistence.capture_routes.length ? (
                  coexistence.capture_routes.map((route) => (
                    <code
                      key={route}
                      className="rounded bg-card-secondary px-1.5 py-0.5 font-mono text-[11px]"
                    >
                      {route}
                    </code>
                  ))
                ) : (
                  <span>{t("net.coexistence.none")}</span>
                )}
              </div>
              <div className="flex flex-wrap gap-x-2 gap-y-1">
                <span className="text-text-secondary">
                  {t("net.coexistence.egress")}
                </span>
                {coexistence.physical_egress.length ? (
                  coexistence.physical_egress.map((egress) => (
                    <code
                      key={`${egress.family}-${egress.interface}`}
                      className="rounded bg-card-secondary px-1.5 py-0.5 font-mono text-[11px]"
                    >
                      {egress.family === "v4" ? "IPv4" : "IPv6"}{" "}
                      {egress.interface}
                      {egress.gateway ? ` → ${egress.gateway}` : ""}
                    </code>
                  ))
                ) : (
                  <span>{t("net.coexistence.none")}</span>
                )}
              </div>
            </div>
            <div className="flex flex-col gap-1.5 border-t border-border pt-2 text-xs leading-5">
              <div className="font-medium text-text-secondary">
                {t("net.coexistence.preserved_title")}
              </div>
              {coexistence.preserved_routes.length === 0 && (
                <p className="text-text-secondary">
                  {t("net.coexistence.preserved.none")}
                </p>
              )}
              {coexPreserved.lan.length > 0 && (
                <div className="flex flex-col gap-0.5">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-medium">
                      {t("net.coexistence.preserved.lan")}
                    </span>
                    <Tag tone="neutral">
                      {t("net.coexistence.owner.system")}
                    </Tag>
                    <span className="break-all text-text-secondary">
                      {t("net.coexistence.preserved.routes_count", {
                        count: coexPreserved.lan.length,
                        examples: coexRoutesText(coexPreserved.lan),
                      })}
                    </span>
                  </div>
                  <p className="text-text-secondary">
                    {t("net.coexistence.preserved.lan_hint")}
                  </p>
                </div>
              )}
              {coexPreserved.tunnels.map((group) => (
                <div key={group.key} className="flex flex-col gap-0.5">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-medium">{group.title}</span>
                    <Tag tone="neutral">
                      {t(`net.coexistence.owner.${group.routes[0].owner}`)}
                    </Tag>
                    <span className="break-all text-text-secondary">
                      {t("net.coexistence.preserved.routes_count", {
                        count: group.routes.length,
                        examples: coexRoutesText(group.routes),
                      })}
                    </span>
                  </div>
                  <p className="text-text-secondary">
                    {t("net.coexistence.preserved.tunnel_hint")}
                  </p>
                </div>
              ))}
            </div>
            <div className="flex flex-col gap-1 border-t border-border pt-2 text-xs leading-5">
              <div className="font-medium text-text-secondary">
                {t("net.coexistence.vpn_title")}
              </div>
              {coexRunningVpns.length === 0 ? (
                <p className="text-text-secondary">
                  {t("net.coexistence.vpn_none")}
                </p>
              ) : (
                <div className="flex flex-wrap gap-1.5">
                  {coexRunningVpns.map((provider) => (
                    <span
                      key={provider.id}
                      className="inline-flex items-center gap-1.5 rounded bg-card-secondary px-2 py-0.5"
                    >
                      {provider.name}
                      <span className="text-text-secondary">
                        · {t("net.coexistence.vpn_detect_only")}
                      </span>
                    </span>
                  ))}
                </div>
              )}
              {coexistence.local_proxies.length > 0 && (
                <div className="flex flex-col gap-0.5">
                  <span className="font-medium text-text-secondary">
                    {t("net.coexistence.local_proxies")}
                  </span>
                  <p className="break-all text-text-secondary">
                    {t("net.coexistence.local_proxies_hint", {
                      list: coexistence.local_proxies
                        .map((proxy) => `${proxy.address} (${proxy.process})`)
                        .join(", "),
                    })}
                  </p>
                </div>
              )}
              <div className="flex flex-col gap-0.5">
                <span className="font-medium text-text-secondary">
                  {t("net.coexistence.dns_title")}
                </span>
                {coexistence.preserved_dns.length === 0 ? (
                  <p className="text-text-secondary">
                    {t("net.coexistence.dns_none")}
                  </p>
                ) : (
                  <div className="flex flex-wrap gap-1.5">
                    {coexistence.preserved_dns.map((item) => (
                      <code
                        key={`${item.suffix}-${item.servers.join(",")}`}
                        className="break-all rounded bg-card-secondary px-1.5 py-0.5 font-mono text-[11px]"
                      >
                        {item.suffix} →{" "}
                        {item.servers.join(", ") || t("net.coexistence.none")}
                      </code>
                    ))}
                  </div>
                )}
                <p className="text-text-secondary">
                  {t("net.coexistence.dns_hint")}
                </p>
              </div>
              {coexIdleNames.length > 0 && (
                <div className="flex flex-col gap-0.5">
                  <span className="font-medium text-text-secondary">
                    {t("net.coexistence.idle_title")}
                  </span>
                  <p className="break-all text-text-secondary">
                    {t("net.coexistence.idle_hint", {
                      names: coexIdleNames.join(", "),
                    })}
                  </p>
                </div>
              )}
              {coexReconcile && coexReconcile.state !== "idle" && (
                <div
                  className="flex flex-col gap-0.5"
                  data-testid="coexistence-reconcile"
                >
                  <span className="font-medium text-text-secondary">
                    {t("net.coexistence.reconcile", {
                      state: t(
                        `net.coexistence.reconcile.state.${coexReconcile.state}`
                      ),
                    })}
                  </span>
                  {coexReconcile.last_event && (
                    <span className="break-all text-text-secondary">
                      {t("net.coexistence.reconcile.event", {
                        event: coexReconcile.last_event,
                      })}
                    </span>
                  )}
                </div>
              )}
            </div>
            <details className="text-xs leading-5 text-text-secondary">
              <summary className="cursor-pointer">
                {t("net.coexistence.advanced")}
              </summary>
              <div className="mt-1.5 flex flex-col gap-2">
                <div>
                  <div className="font-medium">
                    {t("net.coexistence.adv.interfaces")}
                  </div>
                  <div className="flex flex-col gap-0.5">
                    {coexistence.interfaces.map((item) => (
                      <code
                        key={item.name}
                        className="block break-all font-mono text-[11px]"
                      >
                        {item.name} ·{" "}
                        {item.addresses.join(", ") || t("net.coexistence.none")}{" "}
                        · MTU {item.mtu ?? "-"}
                        {item.provider_hint
                          ? ` · ${item.provider_hint}`
                          : ""} · {t(`net.coexistence.owner.${item.owner}`)}
                      </code>
                    ))}
                  </div>
                </div>
                {coexistence.preserved_routes.length > 0 && (
                  <div>
                    <div className="font-medium">
                      {t("net.coexistence.adv.routes")}
                    </div>
                    <div className="flex flex-col gap-0.5">
                      {coexistence.preserved_routes.map((route) => (
                        <code
                          key={`${route.interface}-${route.destination}`}
                          className="block break-all font-mono text-[11px]"
                        >
                          {route.destination} → {route.interface} ·{" "}
                          {t(coexistenceScenarioKey(route.scenario))}
                        </code>
                      ))}
                    </div>
                  </div>
                )}
                <div>
                  <div className="font-medium">
                    {t("net.coexistence.adv.dns")}
                  </div>
                  <div className="flex flex-col gap-0.5">
                    {coexistence.dns_resolvers.map((resolver, index) => (
                      <code
                        key={`${resolver.id}-${index}`}
                        className="block break-all font-mono text-[11px]"
                      >
                        #{resolver.id} {resolver.domains.join(", ") || "*"} →{" "}
                        {resolver.nameservers.join(", ")}
                        {resolver.interface
                          ? ` · ${resolver.interface}`
                          : ""} · {resolver.role}
                      </code>
                    ))}
                  </div>
                  {coexistence.fallback_system_dns.length > 0 && (
                    <code className="mt-0.5 block break-all font-mono text-[11px]">
                      {t("net.coexistence.adv.fallback_dns")}:{" "}
                      {coexistence.fallback_system_dns.join(", ")}
                    </code>
                  )}
                </div>
                <div>
                  <div className="font-medium">
                    {t("net.coexistence.adv.own")}
                  </div>
                  {coexistence.own.journal_stage === "unreadable" ? (
                    <code className="block font-mono text-[11px]">
                      {t("net.coexistence.adv.own_unknown")}
                    </code>
                  ) : coexistence.own.interface ||
                    coexistence.own.journal_present ||
                    coexistence.own.journal_pending ? (
                    <code className="block break-all font-mono text-[11px]">
                      {t("net.coexistence.adv.journal", {
                        ifname: coexistence.own.interface ?? "-",
                        stage: coexistence.own.journal_stage ?? "-",
                        pending: coexistence.own.journal_pending
                          ? "true"
                          : "false",
                      })}
                      {coexistence.own.routes.length > 0
                        ? ` · ${coexistence.own.routes.join(", ")}`
                        : ""}
                    </code>
                  ) : (
                    <code className="block font-mono text-[11px]">
                      {t("net.coexistence.adv.own_none")}
                    </code>
                  )}
                </div>
                {coexistence.limitations.length > 0 && (
                  <div>
                    <div className="font-medium">
                      {t("net.coexistence.adv.limitations")}
                    </div>
                    {coexistence.limitations.map((item, index) => (
                      <code
                        key={index}
                        className="block break-all font-mono text-[11px]"
                      >
                        {item}
                      </code>
                    ))}
                  </div>
                )}
                <div>
                  <div className="font-medium">
                    {t("net.coexistence.adv.summary")}
                  </div>
                  <code className="block break-all font-mono text-[11px]">
                    {coexistence.summary}
                  </code>
                </div>
              </div>
            </details>
          </>
        )}
      </Panel>
      {center.app_ingresses.length > 0 && (
        <Link to="/network/apps" className="link self-start text-xs">
          {t("net.proxy.app_ingress_link", { n: center.app_ingresses.length })}{" "}
          →
        </Link>
      )}
    </>
  );
  return (
    <div className="flex w-full flex-col gap-4">
      {res.error && <Notice tone="warn">{res.error}</Notice>}
      {center.blocking_issues.length > 0 && (
        <IssueList issues={center.blocking_issues} />
      )}
      {section === "proxy" && (
        <div className="grid items-start gap-5 @min-[930px]/main:grid-cols-[minmax(0,1fr)_272px] @min-[1200px]/main:grid-cols-[minmax(0,1fr)_308px]">
          <div className="flex min-w-0 flex-col gap-4">
            <div className="grid grid-cols-2 gap-4">
              <label className="flex min-w-0 flex-col gap-0.5 text-xs text-text-secondary">
                {t("net.proxy.mode_col")}
                <select
                  className="form-input h-8 py-1 text-[13px] text-text-primary"
                  value={profile.runtime.mode}
                  onChange={(event) =>
                    void saveRouting({
                      mode: event.target.value as Profile["runtime"]["mode"],
                    })
                  }
                >
                  <option value="rule">{t("net.mode.rule")}</option>
                  <option value="global">{t("net.mode.global")}</option>
                  <option value="direct">{t("net.mode.direct")}</option>
                </select>
              </label>
              <label className="flex min-w-0 flex-col gap-0.5 text-xs text-text-secondary">
                {t("net.proxy.default_exit_col")}
                <div className="min-w-0">
                  <TargetSelect
                    label={t("net.proxy.default_exit_col")}
                    value={profile.runtime.default_target}
                    nodes={nodes}
                    groups={groups}
                    allowReject={false}
                    onChange={(target: Target) => void setDefaultExit(target)}
                  />
                </div>
              </label>
            </div>
            {profile.runtime.mode === "direct" && (
              <Notice tone="neutral">{t("net.proxy.direct_mode")}</Notice>
            )}
            {nodeList}
            <div className="flex flex-wrap justify-between gap-2 text-xs">
              <Link to="/network/rules" className="link">
                {t("net.tab.rules")} →
              </Link>
              <Link to="/network/settings" className="link">
                {t("net.proxy.manage_profiles")} →
              </Link>
            </div>
          </div>
          <div className="grid min-w-0 gap-4 @max-[930px]/main:grid-cols-2">
            <Panel
              title={t("net.proxy.scope")}
              actions={
                <Link className="link text-xs" to="/network/takeover">
                  {t("net.proxy.manage")} →
                </Link>
              }
            >
              <dl className="divide-y divide-border text-[13px]">
                <div className="flex items-center justify-between gap-2 py-2.5">
                  <dt>{t("net.takeover.selection_title")}</dt>
                  <dd>
                    <Tag tone={activeAutoMode ? "live" : "neutral"}>
                      {activeMode === "none"
                        ? t("net.proxy.recovery_protection_state.idle")
                        : modeLabel(activeMode)}
                    </Tag>
                  </dd>
                </div>
                <div className="flex items-center justify-between gap-2 py-2.5">
                  <dt>{t("net.takeover.selected")}</dt>
                  <dd>{modeLabel(takeover.configured_mode)}</dd>
                </div>
                <div className="flex items-center justify-between gap-2 py-2.5">
                  <dt>{t("net.coexistence.title")}</dt>
                  <dd>
                    <Tag tone={coexStatus.tone}>
                      {t(`net.coexistence.status.${coexStatus.key}`)}
                    </Tag>
                  </dd>
                </div>
              </dl>
              <p className="rounded-lg bg-card-secondary px-3 py-2 text-xs leading-5 text-text-secondary">
                {running
                  ? takeover.proxy_service.listen
                  : t("net.proxy.local_only")}
              </p>
              {recovery.state !== "idle" && recoveryStatus}
            </Panel>
            <Panel
              title={t("net.proxy.system_traffic")}
              actions={
                <Link to="/network/connections" className="link text-xs">
                  {t("net.proxy.view_connections")} →
                </Link>
              }
            >
              <div className="flex flex-wrap justify-between gap-2 font-medium tabular-nums">
                <span>↑ {formatRate(overview.upload_bytes_per_sec)}</span>
                <span>↓ {formatRate(overview.download_bytes_per_sec)}</span>
              </div>
              <p className="text-xs leading-5 text-text-secondary">
                {t("net.proxy.observation_hint")}
              </p>
              {running && (
                <div className="flex flex-col gap-1 border-t border-border pt-3 text-xs text-text-secondary">
                  <span>{t("net.proxy.live_traffic")}</span>
                  <span>
                    ↑ {formatRate(overview.connections.upload_bytes_per_sec)} ·
                    ↓ {formatRate(overview.connections.download_bytes_per_sec)}
                  </span>
                  <span>
                    ↑ {formatBytes(overview.connections.upload_bytes)} · ↓{" "}
                    {formatBytes(overview.connections.download_bytes)}
                  </span>
                </div>
              )}
            </Panel>
          </div>
        </div>
      )}
      {groupList}
      {subscriptionList}
      {takeoverSection}
      <Dialog
        open={confirmTakeover}
        title={t("net.proxy.system_proxy_force")}
        onClose={() => setConfirmTakeover(false)}
        locked={submit.busy}
        footer={
          <>
            <Button
              disabled={submit.busy}
              onClick={() => setConfirmTakeover(false)}
            >
              {t("net.cancel")}
            </Button>
            <Button
              kind="primary"
              busy={submit.busy}
              disabled={submit.busy}
              onClick={async () => {
                const ok = await performApply("system_proxy", true);
                if (ok) setConfirmTakeover(false);
              }}
            >
              {t("net.proxy.force_confirm")}
            </Button>
          </>
        }
      >
        <p>{localize(center.system_proxy.detail)}</p>
        <p>{t("net.proxy.force_description")}</p>
      </Dialog>
      <Dialog
        open={subRename !== null}
        title={t("net.proxy.rename_subscription")}
        onClose={() => !submit.busy && setSubRename(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setSubRename(null)}>
              {t("net.cancel")}
            </Button>
            <Button
              kind="primary"
              busy={submit.busy}
              disabled={!subRename?.name.trim()}
              onClick={() => void saveSubscriptionRename()}
            >
              {t("net.save")}
            </Button>
          </>
        }
      >
        {subRename && (
          <Field label={t("net.proxy.subscription_name")}>
            {({ id }) => (
              <input
                id={id}
                className="form-input"
                value={subRename.name}
                onChange={(e) =>
                  setSubRename({ ...subRename, name: e.target.value })
                }
              />
            )}
          </Field>
        )}
      </Dialog>

      <Dialog
        open={nodeForm !== null}
        title={nodeForm?.id ? t("net.edit") : t("net.proxy.add_node")}
        onClose={() => setNodeForm(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setNodeForm(null)}>{t("net.cancel")}</Button>
            <Button
              kind="primary"
              busy={submit.busy}
              onClick={() => void saveNode()}
            >
              {t("net.save")}
            </Button>
          </>
        }
      >
        {nodeForm && (
          <>
            <Field label={t("net.proxy.node_label")}>
              {({ id }) => (
                <input
                  id={id}
                  className="form-input"
                  value={nodeForm.label}
                  onChange={(e) =>
                    setNodeForm({ ...nodeForm, label: e.target.value })
                  }
                />
              )}
            </Field>
            <Field label={t("net.proxy.protocol")}>
              {({ id }) => (
                <select
                  id={id}
                  className="form-input"
                  value={nodeForm.protocol}
                  onChange={(e) =>
                    setNodeForm({ ...nodeForm, protocol: e.target.value })
                  }
                >
                  {PROTOCOLS.map((p) => (
                    <option key={p} value={p}>
                      {PROTOCOL_TEXT[p]}
                    </option>
                  ))}
                </select>
              )}
            </Field>
            <Field label={t("net.proxy.node_host")}>
              {({ id }) => (
                <input
                  id={id}
                  className="form-input"
                  value={nodeForm.host}
                  onChange={(e) =>
                    setNodeForm({ ...nodeForm, host: e.target.value })
                  }
                />
              )}
            </Field>
            <Field label={t("net.proxy.node_port")}>
              {({ id }) => (
                <input
                  id={id}
                  className="form-input"
                  inputMode="numeric"
                  value={nodeForm.port}
                  onChange={(e) =>
                    setNodeForm({ ...nodeForm, port: e.target.value })
                  }
                />
              )}
            </Field>
            {nodeForm.protocol === "shadowsocks" && (
              <Field label={t("net.proxy.node_method")}>
                {({ id }) => (
                  <input
                    id={id}
                    className="form-input"
                    placeholder="aes-256-gcm"
                    value={nodeForm.method}
                    onChange={(e) =>
                      setNodeForm({ ...nodeForm, method: e.target.value })
                    }
                  />
                )}
              </Field>
            )}
            {(nodeForm.protocol === "https_proxy" ||
              nodeForm.protocol === "trojan" ||
              nodeForm.protocol === "any_tls") && (
              <>
                <Field label={t("net.proxy.node_sni")}>
                  {({ id }) => (
                    <input
                      id={id}
                      className="form-input"
                      value={nodeForm.tls_sni}
                      onChange={(e) =>
                        setNodeForm({ ...nodeForm, tls_sni: e.target.value })
                      }
                    />
                  )}
                </Field>
                <label className="flex items-center gap-2 text-xs">
                  <Switch
                    label={t("net.proxy.node_skip_verify")}
                    checked={nodeForm.tls_insecure}
                    onChange={(checked) =>
                      setNodeForm({ ...nodeForm, tls_insecure: checked })
                    }
                  />
                  {t("net.proxy.node_skip_verify")}
                </label>
              </>
            )}
            <Field
              label={t("net.proxy.node_secret")}
              hint={
                nodeForm.id
                  ? t("net.proxy.node_secret_keep")
                  : t("net.proxy.node_secret_hint")
              }
            >
              {({ id }) => (
                <input
                  id={id}
                  type="password"
                  className="form-input"
                  autoComplete="off"
                  value={nodeForm.secret}
                  onChange={(e) =>
                    setNodeForm({ ...nodeForm, secret: e.target.value })
                  }
                />
              )}
            </Field>
            <div className="flex items-center gap-6">
              <label className="flex items-center gap-2">
                <Switch
                  label={t("net.proxy.node_enabled")}
                  checked={nodeForm.enabled}
                  onChange={(checked) =>
                    setNodeForm({ ...nodeForm, enabled: checked })
                  }
                />
                {t("net.enabled")}
              </label>
              <label className="flex items-center gap-2">
                <Switch
                  label={t("net.proxy.favorite")}
                  checked={nodeForm.favorite}
                  onChange={(checked) =>
                    setNodeForm({ ...nodeForm, favorite: checked })
                  }
                />
                {t("net.proxy.favorite")}
              </label>
            </div>
            {nodeError && <Notice tone="bad">{nodeError}</Notice>}
          </>
        )}
      </Dialog>

      <Dialog
        open={groupForm !== null}
        title={t("net.rules.group_edit")}
        onClose={() => setGroupForm(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setGroupForm(null)}>
              {t("net.cancel")}
            </Button>
            <Button
              kind="primary"
              busy={submit.busy}
              onClick={() => void saveGroup()}
            >
              {t("net.save")}
            </Button>
          </>
        }
      >
        {groupForm && (
          <>
            <Field label={t("net.proxy.group_name")}>
              {({ id }) => (
                <input
                  id={id}
                  className="form-input"
                  value={groupForm.name}
                  onChange={(e) =>
                    setGroupForm({ ...groupForm, name: e.target.value })
                  }
                />
              )}
            </Field>
            <Field label={t("net.proxy.group_type")}>
              {({ id }) => (
                <select
                  id={id}
                  className="form-input"
                  value={groupForm.group_type}
                  onChange={(e) =>
                    setGroupForm({
                      ...groupForm,
                      group_type: e.target.value as GroupType,
                    })
                  }
                >
                  {(
                    ["select", "url_test", "fallback", "load_balance"] as const
                  ).map((type) => (
                    <option key={type} value={type}>
                      {t(`net.proxy.group.${type}`)}
                    </option>
                  ))}
                </select>
              )}
            </Field>
            <div className="flex flex-col gap-1.5 text-[13px]">
              <span className="text-text-secondary">
                {t("net.proxy.group_members")}
              </span>
              <div className="flex max-h-[180px] flex-wrap gap-x-3 gap-y-1.5 overflow-y-auto rounded-md border border-border p-2">
                {[
                  ...nodes,
                  ...profile.groups
                    .filter((g) => g.id !== groupForm.id)
                    .map((g) => ({ id: g.id, label: g.name })),
                ].map((member) => (
                  <label key={member.id} className="flex items-center gap-1.5">
                    <input
                      type="checkbox"
                      checked={groupForm.members.includes(member.id)}
                      onChange={(e) =>
                        setGroupForm({
                          ...groupForm,
                          members: e.target.checked
                            ? [...groupForm.members, member.id]
                            : groupForm.members.filter((m) => m !== member.id),
                        })
                      }
                    />
                    {member.label}
                  </label>
                ))}
              </div>
            </div>
            {groupForm.group_type === "select" && (
              <Field label={t("net.proxy.group_selected")}>
                {({ id }) => (
                  <select
                    id={id}
                    className="form-input"
                    value={groupForm.selected ?? ""}
                    onChange={(e) =>
                      setGroupForm({
                        ...groupForm,
                        selected: e.target.value || null,
                      })
                    }
                  >
                    <option value="">—</option>
                    {groupForm.members.map((member) => (
                      <option key={member} value={member}>
                        {nodes.find((n) => n.id === member)?.label ??
                          profile.groups.find((g) => g.id === member)?.name ??
                          member}
                      </option>
                    ))}
                  </select>
                )}
              </Field>
            )}
            {groupError && <Notice tone="bad">{groupError}</Notice>}
          </>
        )}
      </Dialog>

      <Dialog
        open={importOpen || plan !== null}
        title={
          plan
            ? t(
                importOpen
                  ? "net.proxy.subscription_preview"
                  : "net.proxy.confirm_subscription"
              )
            : t(preview ? "net.proxy.config_preview" : "net.proxy.import_title")
        }
        wide={!!preview}
        onClose={closeImport}
        locked={submit.busy}
        footer={
          <>
            {importOpen && (preview || plan) && (
              <Button
                kind="ghost"
                className="mr-auto"
                autoFocus
                disabled={submit.busy}
                onClick={editImport}
              >
                {t("net.proxy.import_back")}
              </Button>
            )}
            <Button disabled={submit.busy} onClick={closeImport}>
              {t("net.cancel")}
            </Button>
            {preview || plan ? (
              <Button
                kind="primary"
                busy={submit.busy}
                disabled={
                  !(plan ?? preview)?.can_confirm ||
                  !(plan?.plan_id ?? preview?.preview_id)
                }
                onClick={() => void confirmImport()}
              >
                {t(importOpen ? "net.proxy.import_confirm" : "net.confirm")}
              </Button>
            ) : (
              <Button
                kind="primary"
                busy={importBusy}
                disabled={!importText.trim()}
                onClick={() =>
                  void previewImport(importText, importName.trim(), fileName)
                }
              >
                {t("net.proxy.import_preview")}
              </Button>
            )}
          </>
        }
      >
        {!preview && !plan && (
          <>
            <div className="shrink-0 overflow-hidden rounded-lg border border-border-strong focus-within:border-accent">
              <textarea
                ref={editorRef}
                aria-label={t("net.proxy.import_input_label")}
                aria-invalid={!!importError}
                spellCheck={false}
                autoCorrect="off"
                autoCapitalize="none"
                autoComplete="off"
                rows={6}
                className="block min-h-28 w-full resize-y bg-transparent px-3 py-2.5 font-mono text-[13px] leading-5 text-text-primary outline-none! placeholder:font-sans placeholder:text-text-muted"
                placeholder={t("net.proxy.import_placeholder")}
                value={importText}
                onChange={(e) => {
                  editImport();
                  setImportText(e.target.value);
                  setImportLoaded(null);
                }}
              />
              <div className="flex flex-wrap items-center gap-1 border-t border-border bg-card-secondary px-1.5 py-1">
                <input
                  ref={fileRef}
                  type="file"
                  accept=".yaml,.yml,.json,.txt,.conf,.list"
                  className="hidden"
                  onChange={(event) => {
                    const file = event.target.files?.[0];
                    event.target.value = "";
                    if (file) void loadImportFile(file, false);
                  }}
                />
                <input
                  ref={qrRef}
                  type="file"
                  accept="image/*"
                  className="hidden"
                  onChange={(event) => {
                    const file = event.target.files?.[0];
                    event.target.value = "";
                    if (file) void loadImportFile(file, true);
                  }}
                />
                <Button
                  kind="ghost"
                  disabled={importBusy}
                  onClick={() => fileRef.current?.click()}
                >
                  <FileUp aria-hidden className="size-3.5" />
                  {t("net.proxy.import_file")}
                </Button>
                <Button
                  kind="ghost"
                  disabled={importBusy}
                  onClick={() => qrRef.current?.click()}
                >
                  <QrCode aria-hidden className="size-3.5" />
                  {t("net.proxy.import_qr")}
                </Button>
                {importLoaded && (
                  <span
                    className="min-w-0 flex-1 truncate px-1 text-xs text-text-secondary"
                    title={importLoaded}
                  >
                    {t("net.proxy.import_loaded", { name: importLoaded })}
                  </span>
                )}
                {importText && (
                  <Button
                    kind="ghost"
                    className="ml-auto"
                    onClick={clearImport}
                  >
                    {t("net.proxy.import_clear")}
                  </Button>
                )}
              </div>
            </div>
            {importError && <Notice tone="bad">{localize(importError)}</Notice>}
            <label className="flex items-center gap-3 text-[13px] text-text-secondary">
              <span className="shrink-0">{t("net.proxy.import_name")}</span>
              <input
                className="form-input"
                value={importName}
                autoComplete="off"
                placeholder={t("net.proxy.import_auto_name")}
                onChange={(e) => {
                  editImport();
                  setImportName(e.target.value);
                }}
              />
            </label>
            <details className="text-xs leading-5 text-text-secondary">
              <summary className="w-fit cursor-pointer hover:text-text-primary">
                {t("net.proxy.import_formats")}
              </summary>
              <p className="mt-1">{t("net.proxy.import_hint")}</p>
            </details>
          </>
        )}
        {preview && (
          <div className="flex flex-wrap items-center gap-2 text-xs">
            <span className="max-w-full truncate text-sm font-medium">
              {preview.profile.name}
            </span>
            <Tag>
              {t("net.proxy.import_detected", {
                format:
                  FORMAT_TEXT[preview.detected_format ?? ""] ??
                  preview.detected_format ??
                  preview.report.source,
              })}
            </Tag>
          </div>
        )}
        {preview &&
          (() => {
            const pvProfile = preview.profile;
            const nodeLabel = (id?: string | null) =>
              pvProfile.nodes.find((node) => node.id === id)?.label ??
              id ??
              "—";
            const groupName = (id?: string | null) =>
              pvProfile.groups.find((group) => group.id === id)?.name ??
              id ??
              "—";
            const targetText = (target: Target | null | undefined) => {
              if (!target) return "—";
              if (target.kind === "direct") return t("net.rules.target_direct");
              if (target.kind === "reject") return t("net.rules.target_reject");
              return target.kind === "outbound"
                ? nodeLabel(target.id)
                : groupName(target.id);
            };
            const ruleSetText = (id: string) => {
              if (id === "builtin_cn_domains") {
                return t("net.proxy.builtin_set.builtin_cn_domains");
              }
              if (id === "builtin_cn_cidr") {
                return t("net.proxy.builtin_set.builtin_cn_cidr");
              }
              if (id === "builtin_private_cidr") {
                return t("net.proxy.builtin_set.builtin_private_cidr");
              }
              return (
                pvProfile.rule_sets.find((set) => set.id === id)?.name ?? id
              );
            };
            const issueKey = (issue: {
              code: string;
              field: string;
              message: string;
            }) => `${issue.code}:${issue.field}:${issue.message}`;
            const seenIssues = new Set<string>();
            const blockingIssues: typeof preview.report.issues = [];
            for (const issue of [
              ...preview.blocking_issues,
              ...preview.report.issues,
            ]) {
              if (issue.severity !== "blocking") continue;
              const key = issueKey(issue);
              if (seenIssues.has(key)) continue;
              seenIssues.add(key);
              blockingIssues.push(issue);
            }
            const warnings = preview.report.issues.filter(
              (issue) => issue.severity === "warning"
            );
            const behaviorNotes = preview.report.issues.filter(
              (issue) =>
                issue.severity === "info" && issue.code !== "metadata_only"
            );
            const metadataNotes = preview.report.issues.filter(
              (issue) =>
                issue.severity === "info" && issue.code === "metadata_only"
            );
            const unsupportedSections = preview.report.unsupported_sections;
            return (
              <div className="flex flex-col gap-2.5">
                <div className="text-[13px]">
                  {t("net.proxy.import_converted", {
                    nodes: preview.report.converted_nodes,
                    groups: preview.report.converted_groups,
                    rules: preview.report.converted_rules,
                  })}
                  {" · "}
                  {t("net.proxy.node_secret")} {preview.secret_count}
                </div>
                {preview.report.unsupported_nodes.length > 0 && (
                  <Notice tone="warn">
                    {t("net.proxy.import_unsupported")}:{" "}
                    {preview.report.unsupported_nodes.join(", ")}
                  </Notice>
                )}
                {!preview.can_confirm && (
                  <Notice tone="bad">{t("net.proxy.import_cannot")}</Notice>
                )}

                <div className="border-t border-border pt-1.5 text-text-secondary">
                  {t("net.proxy.import_default_exit", {
                    exit: targetText(pvProfile.runtime.default_target),
                  })}
                </div>
                {blockingIssues.length > 0 && (
                  <div className="flex flex-col gap-1.5">
                    <div className="text-xs font-medium">
                      {t("net.proxy.import_blocking_count", {
                        n: blockingIssues.length,
                      })}
                    </div>
                    <IssueList issues={blockingIssues} />
                  </div>
                )}
                {warnings.length > 0 && (
                  <div className="flex flex-col gap-1.5">
                    <div className="text-xs font-medium">
                      {t("net.proxy.import_warn_count", {
                        n: warnings.length,
                      })}
                    </div>
                    <IssueList issues={warnings} />
                  </div>
                )}
                <details className="rounded-lg border border-border px-3 py-2 text-xs">
                  <summary className="cursor-pointer font-medium">
                    {t("net.proxy.import_effective_nodes", {
                      n: pvProfile.nodes.length,
                    })}
                  </summary>
                  {pvProfile.nodes.length === 0 ? (
                    <span className="text-text-muted">—</span>
                  ) : (
                    <ul className="mt-2 flex flex-col gap-1 [overflow-wrap:anywhere]">
                      {pvProfile.nodes.map((node) => (
                        <li
                          key={node.id}
                          className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5"
                        >
                          <span className="font-medium">{node.label}</span>
                          <span className="font-mono text-[11px] text-text-secondary">
                            {PROTOCOL_TEXT[node.protocol] ?? node.protocol} ·{" "}
                            {node.host}:{node.port}
                          </span>
                          {!node.enabled && <Tag>{t("net.disabled")}</Tag>}
                        </li>
                      ))}
                    </ul>
                  )}
                </details>

                <details className="rounded-lg border border-border px-3 py-2 text-xs">
                  <summary className="cursor-pointer font-medium">
                    {t("net.proxy.import_effective_groups", {
                      n: pvProfile.groups.length,
                    })}
                  </summary>
                  {pvProfile.groups.length === 0 ? (
                    <span className="text-text-muted">—</span>
                  ) : (
                    <ul className="mt-2 flex flex-col gap-1 [overflow-wrap:anywhere]">
                      {pvProfile.groups.map((group) => (
                        <li key={group.id} className="flex flex-col gap-0.5">
                          <span>
                            <span className="font-medium">{group.name}</span>
                            {" · "}
                            {t(`net.proxy.group.${group.group_type}`)}
                            {group.selected && (
                              <span className="text-text-secondary">
                                {" · "}
                                {t("net.proxy.import_group_selected", {
                                  name:
                                    nodeLabel(group.selected) === group.selected
                                      ? groupName(group.selected)
                                      : nodeLabel(group.selected),
                                })}
                              </span>
                            )}
                          </span>
                          <span className="text-[11px] text-text-secondary">
                            {t("net.proxy.import_group_members", {
                              members: group.members
                                .map((member) =>
                                  pvProfile.nodes.some((n) => n.id === member)
                                    ? nodeLabel(member)
                                    : groupName(member)
                                )
                                .join(", "),
                            })}
                          </span>
                        </li>
                      ))}
                    </ul>
                  )}
                </details>

                <details className="rounded-lg border border-border px-3 py-2 text-xs">
                  <summary className="cursor-pointer font-medium">
                    {t("net.proxy.import_effective_rules", {
                      n: pvProfile.rules.length,
                    })}
                  </summary>
                  {pvProfile.rules.length === 0 ? (
                    <span className="text-text-muted">
                      {t("net.proxy.import_no_rules", {
                        exit: targetText(pvProfile.runtime.default_target),
                      })}
                    </span>
                  ) : (
                    <ul className="mt-2 flex flex-col gap-1 [overflow-wrap:anywhere]">
                      {pvProfile.rules.map((rule) => (
                        <li
                          key={rule.id}
                          className="flex flex-wrap items-baseline gap-x-1.5 gap-y-0.5"
                        >
                          <span className="font-mono text-[11px] text-text-secondary">
                            {ruleKindLabel(rule.kind)}
                          </span>
                          <span className="min-w-0 [overflow-wrap:anywhere]">
                            {rule.kind === "rule_set"
                              ? ruleSetText(rule.value)
                              : rule.value}
                          </span>
                          <span className="text-text-muted">→</span>
                          <span>{targetText(rule.target)}</span>
                          {!rule.enabled && <Tag>{t("net.disabled")}</Tag>}
                        </li>
                      ))}
                    </ul>
                  )}
                </details>

                {unsupportedSections.length > 0 && (
                  <div className="flex flex-col gap-1 text-xs">
                    <div className="font-medium">
                      {t("net.proxy.import_unsupported_sections", {
                        n: unsupportedSections.length,
                      })}
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      {unsupportedSections.map((section) => (
                        <code
                          key={section}
                          className="rounded bg-card-secondary px-1.5 py-0.5 font-mono text-[11px] text-text-secondary"
                        >
                          {section}
                        </code>
                      ))}
                    </div>
                  </div>
                )}

                {behaviorNotes.length > 0 && (
                  <div className="flex flex-col gap-1.5">
                    <div className="text-xs font-medium">
                      {t("net.proxy.import_behavior_notes", {
                        n: behaviorNotes.length,
                      })}
                    </div>
                    <IssueList issues={behaviorNotes} />
                  </div>
                )}
                {metadataNotes.length > 0 && (
                  <div className="flex flex-col gap-1.5">
                    <div className="text-xs font-medium">
                      {t("net.proxy.import_metadata_notes", {
                        n: metadataNotes.length,
                      })}
                    </div>
                    <IssueList issues={metadataNotes} />
                  </div>
                )}
              </div>
            );
          })()}
        {plan && (
          <>
            <div className="text-[13px] font-medium">{plan.summary.name}</div>
            <div className="text-xs text-text-secondary">
              {plan.summary.source_label}
            </div>
            <div className="text-[13px]">
              {t("net.proxy.subscription_diff", {
                added: plan.summary.added,
                updated: plan.summary.updated,
                removed: plan.summary.removed,
                unchanged: plan.summary.unchanged,
              })}
            </div>
            {plan.blocking_issues.length > 0 && (
              <Notice tone="bad">{t("net.proxy.import_cannot")}</Notice>
            )}
            {(() => {
              const notes = plan.summary.issues.filter(
                (issue) => issue.severity !== "blocking"
              );
              const visible = showAllPlanIssues ? notes : notes.slice(0, 3);
              const hidden = notes.length - visible.length;
              return (
                <>
                  <IssueList issues={visible} />
                  {hidden > 0 && (
                    <Button onClick={() => setShowAllPlanIssues(true)}>
                      {t("net.proxy.show_all_issues", { n: notes.length })}
                    </Button>
                  )}
                  {showAllPlanIssues && notes.length > 3 && (
                    <Button onClick={() => setShowAllPlanIssues(false)}>
                      {t("net.proxy.hide_issues")}
                    </Button>
                  )}
                </>
              );
            })()}
            <IssueList issues={plan.blocking_issues} />
          </>
        )}
      </Dialog>

      <Dialog
        open={pendingDelete !== null}
        title={t("net.delete")}
        onClose={() => !submit.busy && setPendingDelete(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setPendingDelete(null)}>
              {t("net.cancel")}
            </Button>
            <Button
              kind="danger-solid"
              busy={submit.busy}
              onClick={() => void confirmDelete()}
            >
              {t("net.delete")}
            </Button>
          </>
        }
      >
        <p>{pendingDelete?.name}</p>
      </Dialog>
    </div>
  );
}
