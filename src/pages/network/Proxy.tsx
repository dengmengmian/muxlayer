import { NetworkPager, pageItems, PAGE_SIZE } from "./NetworkPager";
import { useEffect, useRef, useState } from "react";
import { Link, useSearchParams } from "react-router-dom";
import jsQR from "jsqr";
import { CopyAction } from "@/components/common/CopyAction";
import {
  ExtensionSetup,
  extensionAction,
  extensionDeferred,
} from "./ExtensionSetup";
import { ProxyTraffic } from "./ProxyTraffic";
import { terminalCommand } from "./Settings";
import { LocalProxyPort, parsePort, PortConflict } from "./LocalProxyPort";
import {
  Check,
  ChevronRight,
  Ellipsis,
  Gauge,
  Star,
  Split,
  Network,
  Power,
  FileUp,
  FolderOpen,
  Plus,
  QrCode,
  Search,
} from "lucide-react";
import {
  LoadFailed,
  Menu,
  MenuItem,
  useConfirm,
  Dot,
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
  CoexistenceView,
  GroupType,
  ImportPreviewView,
  Profile,
  ProxyGroup,
  ProxyNode,
  Subscription,
  SubscriptionPlanView,
  TakeoverModeValue,
  TakeoverView,
  Target,
} from "@/types/network";
import {
  Empty,
  extensionStatus,
  formatBytes,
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

async function loadProxy(advanced: boolean) {
  const [center, profile, overview, takeover, details] = await Promise.all([
    networkApi.proxyCenter(),
    networkApi.getActiveProfile(),
    networkApi.overview(),
    networkApi.takeoverView(),
    advanced
      ? Promise.all([
          networkApi.transparentStatus(),
          networkApi.tunStatus(),
          networkApi.tunCoexistence(),
          networkApi.dnsState(),
        ])
      : null,
  ]);
  return {
    center,
    profile,
    overview,
    takeover,
    details,
    sampledAt: Date.now(),
  };
}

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

export function Proxy({ section }: { section: string }) {
  const { t } = useI18n();
  const localize = useLocalize();
  const res = useResource(() => loadProxy(section === "takeover"), 3500, [
    section,
  ]);
  const submit = useSubmit();
  const batchProbe = useSubmit();
  const singleProbe = useSubmit();
  const [setupView, setSetupView] = useState<TakeoverView | null>(null);
  const [confirmTakeover, setConfirmTakeover] = useState(false);
  const [portEditor, setPortEditor] = useState<{
    profile: Profile;
    value: string;
  } | null>(null);
  const [selectedMode, setSelectedMode] = useState<TakeoverModeValue | null>(
    null
  );
  const [serviceWarnings, setServiceWarnings] = useState<string[]>([]);
  const [searchParams] = useSearchParams();
  const [search, setSearch] = useState(() => searchParams.get("q") ?? "");
  const [ask, confirmDialog] = useConfirm();
  const [activeTab, setActiveTab] = useState(
    section === "groups" ? "groups" : "all"
  );
  const showGroups = activeTab === "groups";
  const pendingSource = useRef<string | null>(null);
  const [switching, setSwitching] = useState(false);
  const [groupPage, setGroupPage] = useState(1);
  const [subscriptionPage, setSubscriptionPage] = useState(1);
  const [nodePage, setNodePage] = useState(1);
  const [expandedPages, setExpandedPages] = useState<Record<string, number>>(
    {}
  );
  useEffect(() => setNodePage(1), [search]);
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
  const requested = searchParams.get("method");
  const requestModeHint =
    section === "takeover" &&
    (requested === "transparent" ||
      requested === "tun" ||
      requested === "system_proxy")
      ? requested
      : null;
  const [configured, setConfigured] = useState(backendConfigured);
  if (configured !== backendConfigured) {
    setConfigured(backendConfigured);
    setSelectedMode(
      configured === undefined
        ? requestModeHint
        : section === "proxy" && backendConfigured === "local_proxy"
          ? configured
          : null
    );
  }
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
  const { center, profile, overview, takeover, details } = res.data;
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
  const modeOrder: TakeoverModeValue[] = ["transparent", "system_proxy", "tun"];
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
    setSwitching(true);
    const ok = await submit.run(async () => {
      const next = await networkApi.applyTakeoverMode(mode, force);
      setServiceWarnings([]);
      setSelectedMode(
        section === "proxy" && mode === "local_proxy"
          ? activeAutoMode
          : next.configured_mode
      );
      notifyNetworkChanged();
      if (mode === "local_proxy" && next.active_mode !== "local_proxy") {
        toast("warning", t("net.home.releaseFailed"));
      } else if (
        mode === "local_proxy" &&
        next.proxy_service.running &&
        !next.transitional &&
        !["failed", "needs_action", "conflict"].includes(next.recovery.state)
      ) {
        toast("success", t("net.takeover.takeover_stopped_toast"));
      } else if (next.active_mode === mode && mode !== "local_proxy") {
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
    setSwitching(false);
    if (!ok) refresh();
    return ok;
  };
  const toggleProxyService = () => {
    const nextEnabled = !serviceRunning;
    void submit
      .run(async () => {
        const outcome = await networkApi.setConnected(nextEnabled, false);
        setServiceWarnings(outcome.warnings ?? []);
        notifyNetworkChanged();
        if (!outcome.warnings.length)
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
        setSelectedMode(next.configured_mode);
        notifyNetworkChanged();
        toast("success", t("net.proxy.recovery_retry_done"));
      })
      .then(() => refresh());
  };
  let mainAction: {
    mode: TakeoverModeValue;
    labelKey: string;
  } | null = null;
  let mainHint: string | null = null;
  if (selected === "local_proxy") {
    if (activeAutoMode) {
      mainAction = {
        mode: "local_proxy",
        labelKey: "net.takeover.action.stop_takeover_local",
      };
      mainHint = t("net.takeover.stop_switch_hint", {
        from: modeLabel(activeAutoMode),
      });
    } else {
      mainHint = t("net.takeover.local_ready_hint");
    }
  } else {
    const card = takeover.modes[selected];
    if (activeMode === selected) {
      mainAction = {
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
      mainAction = { mode: selected, labelKey };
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

  const isLocalOutline = (node: (typeof center.nodes)[number]) =>
    !node.subscription_id && node.source === "outline";
  const sources = new Map(center.subscriptions.map((s) => [s.id, s.name]));
  const sourceOf = (node: (typeof center.nodes)[number]) =>
    node.subscription_id
      ? "source:" + node.subscription_id
      : isLocalOutline(node)
        ? "outline"
        : "local";
  const sourceName = (node: (typeof center.nodes)[number]) =>
    node.subscription_id
      ? (sources.get(node.subscription_id) ?? t("net.tab.subscriptions"))
      : isLocalOutline(node)
        ? "Outline"
        : t("net.home.custom");
  const hasOutline = center.nodes.some(isLocalOutline);
  const tabs = [
    { id: "all", label: t("net.home.all") },
    { id: "favorite", label: t("net.proxy.favorite") },
  ];
  if (
    hasOutline ||
    center.subscriptions.length ||
    center.nodes.length > 1 ||
    profile.groups.length ||
    showGroups
  )
    tabs.push({ id: "groups", label: t("net.home.groups") });
  const filteredNodes = center.nodes.filter((node) => {
    if (activeTab === "favorite" && !node.favorite) return false;
    const q = search.trim().toLowerCase();
    if (showGroups || !q) return true;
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
  const grouped =
    activeTab === "all" &&
    !search.trim() &&
    (hasOutline || center.subscriptions.length > 0);
  const bySource = new Map<string, typeof sortedNodes>();
  if (grouped || showGroups) {
    for (const node of sortedNodes) {
      const key = sourceOf(node);
      const members = bySource.get(key);
      if (members) members.push(node);
      else bySource.set(key, [node]);
    }
  }
  const sourceGroups = Array.from(bySource, ([key, members]) => ({
    key,
    name: sourceName(members[0]),
    members,
  }));
  const pagedGroups = grouped
    ? sourceGroups.filter(
        ({ key, members }) =>
          expandedPages[key] > 0 && members.length > PAGE_SIZE
      )
    : [];
  const sourceByStrategy = new Map<string, (typeof sourceGroups)[number]>();
  const displayGroups = [
    ...sourceGroups.filter((source) => {
      if (source.key === "local") return false;
      const ids = new Set(source.members.map((node) => node.id));
      const strategy = profile.groups.find(
        (group) =>
          group.id.startsWith("auto_") &&
          group.name === source.name &&
          group.members.length === ids.size &&
          group.members.every((id) => ids.has(id))
      );
      if (!strategy) return true;
      sourceByStrategy.set(strategy.id, source);
      return false;
    }),
    ...profile.groups,
  ];
  const openMembers = (source: (typeof sourceGroups)[number]) => (
    <Button
      kind="ghost"
      onClick={() => {
        pendingSource.current = source.key;
        setActiveTab("all");
        setExpandedPages({ [source.key]: 1 });
        setSearch("");
        setNodePage(1);
      }}
    >
      {t("net.proxy.view_members", { count: source.members.length })}
    </Button>
  );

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
  const nodeMap = new Map(profile.nodes.map((n) => [n.id, n]));
  const manual = () => {
    setNodeError(null);
    setNodeForm(emptyNode());
  };
  const renderNode = (node: (typeof center.nodes)[number]) => {
    const full = nodeMap.get(node.id);
    const selected =
      defaultTarget.kind === "outbound" && defaultTarget.id === node.id;
    const inUse =
      !!node.gateway_id &&
      center.recovery?.node === node.gateway_id &&
      ["healthy", "switched", "partial"].includes(center.recovery.state);
    const health = node.health;
    const measured =
      health &&
      (health.down ||
        (health.checked_at_ms ?? 0) >= (node.probe?.checked_at_ms ?? 0))
        ? {
            available: !health.down && !health.reason,
            latency_ms: health.latency_ms,
            uncertain: !health.down && !!health.reason,
          }
        : node.probe;
    const disabled = submit.busy || !node.enabled || !full || selected;
    const choose = () => {
      if (!disabled) void setDefaultExit({ kind: "outbound", id: node.id });
    };
    return (
      <tr
        key={node.id}
        className={
          "border-t border-border " +
          (inUse || (selected && !center.recovery)
            ? "bg-success-soft"
            : disabled
              ? ""
              : "cursor-pointer hover:bg-hover")
        }
        onClick={(event) => {
          if (!(event.target as HTMLElement).closest("button,[role=menu]"))
            choose();
        }}
      >
        <td>
          {(inUse || selected) && (
            <Check className="mx-auto size-4 text-success" />
          )}
        </td>
        <td>
          <div className="flex items-center gap-2 pr-3">
            <button
              className="truncate py-3 text-left font-medium"
              title={node.label}
              aria-label={t("net.proxy.use_node") + " · " + node.label}
              disabled={disabled}
              onClick={choose}
            >
              {node.label}
            </button>
            {(selected || inUse) && (
              <Tag tone={inUse ? "live" : "neutral"}>
                {t(inUse && !selected ? "net.home.inUse" : "net.home.selected")}
              </Tag>
            )}
            {!node.enabled && <Tag>{t("net.disabled")}</Tag>}
          </div>
        </td>
        <td className="truncate pr-3 text-text-secondary">
          {sourceName(node)}
        </td>
        <td>
          <button
            aria-label={t("net.proxy.probe")}
            disabled={submit.busy || batchProbe.busy || singleProbe.busy}
            className="flex max-w-full items-center gap-1.5 truncate py-2 hover:underline"
            title={t("net.proxy.probe")}
            onClick={() =>
              void singleProbe
                .run(() => networkApi.probeNode(node.id))
                .then(refresh)
            }
          >
            {measured && (
              <Dot
                tone={
                  "uncertain" in measured && measured.uncertain
                    ? "wait"
                    : measured.available
                      ? "live"
                      : "bad"
                }
              />
            )}
            {!measured
              ? t("net.proxy.not_probed")
              : "uncertain" in measured && measured.uncertain
                ? t("net.recovery.unverified")
                : measured.available && measured.latency_ms != null
                  ? measured.latency_ms + " ms"
                  : t("net.proxy.unavailable")}
          </button>
        </td>
        <td>
          <div className="flex items-center gap-1">
            <Button
              kind="ghost"
              aria-label={t("net.proxy.favorite")}
              aria-pressed={node.favorite}
              disabled={!full || submit.busy}
              onClick={() => full && void toggleFavorite(full, !node.favorite)}
            >
              <Star
                className={
                  "size-4 " +
                  (node.favorite
                    ? "fill-current text-warning"
                    : "text-text-muted")
                }
              />
            </Button>
            <Menu
              label={node.label}
              trigger={(props) => (
                <Button {...props} kind="ghost" aria-label={t("net.home.more")}>
                  <Ellipsis className="size-4" />
                </Button>
              )}
            >
              {(close) => (
                <>
                  <MenuItem
                    disabled={!full}
                    onClick={() => {
                      close();
                      if (full) {
                        setNodeError(null);
                        setNodeForm(nodeToForm(full));
                      }
                    }}
                  >
                    {t("net.edit")}
                  </MenuItem>
                  {!node.subscription_id && (
                    <MenuItem
                      danger
                      disabled={submit.busy || !full}
                      onClick={() => {
                        close();
                        ask({
                          title: t("net.delete"),
                          body: t("net.home.delete", {
                            name: node.label,
                          }),
                          danger: true,
                          confirmLabel: t("net.delete"),
                          run: async () => {
                            await networkApi.saveProfile({
                              ...profile,
                              nodes: profile.nodes.filter(
                                (n) => n.id !== node.id
                              ),
                            });
                            refresh();
                          },
                        });
                      }}
                    >
                      {t("net.delete")}
                    </MenuItem>
                  )}
                </>
              )}
            </Menu>
          </div>
        </td>
      </tr>
    );
  };
  const nodeList =
    (section === "proxy" || section === "groups") &&
    !showGroups &&
    (center.nodes.length === 0 ? (
      <div className="flex flex-col items-center gap-3 rounded-xl border border-border p-8 text-center">
        <FolderOpen className="size-7 text-text-secondary" />
        <h2 className="text-sm font-semibold">{t("net.home.first")}</h2>
        <p className="text-[13px] text-text-secondary">{t("net.home.paste")}</p>
        <p className="text-xs text-text-muted">
          {t(
            !running &&
              defaultTarget.kind === "direct" &&
              !profile.rules.length &&
              !startModes.length
              ? "net.proxy.no_nodes_direct"
              : "net.proxy.no_nodes"
          )}
        </p>
        <div className="flex flex-wrap gap-2">
          <Button kind="primary" onClick={() => setImportOpen(true)}>
            {t("net.proxy.add_subscription")}
          </Button>
          <Button onClick={() => setImportOpen(true)}>
            {t("net.proxy.import")}
          </Button>
        </div>
        <Button kind="ghost" onClick={manual}>
          {t("net.home.manual")}
        </Button>
      </div>
    ) : (
      <>
        {sortedNodes.length === 0 ? (
          <Empty>{t("net.empty")}</Empty>
        ) : (
          <div
            key={nodePage}
            className="min-w-0 max-h-[max(280px,calc(100dvh-430px))] overflow-auto rounded-xl border border-border"
          >
            <table className="w-full table-fixed border-collapse text-left text-[13px]">
              <thead className="sticky top-0 z-[1] bg-card-secondary text-xs text-text-secondary">
                <tr>
                  <th className="w-10" />
                  <th className="py-2 font-medium">
                    {t("net.proxy.node_label")}
                  </th>
                  <th className="w-[25%] font-medium">
                    {t("net.home.source")}
                  </th>
                  <th className="w-[22%] font-medium">
                    {t("net.proxy.latency")}
                  </th>
                  <th className="w-[88px]" />
                </tr>
              </thead>
              {grouped ? (
                sourceGroups.map(({ key, name, members }) => {
                  const page = expandedPages[key] ?? 0;
                  const label = t("net.proxy.source_count", {
                    name,
                    count: members.length,
                  });
                  const setPage = (value: number) =>
                    setExpandedPages((prev) => ({ ...prev, [key]: value }));
                  return (
                    <tbody key={key}>
                      <tr
                        className="scroll-mt-10 border-t border-border bg-card-secondary/50"
                        ref={(row) => {
                          if (row && pendingSource.current === key) {
                            pendingSource.current = null;
                            row.scrollIntoView?.({ block: "start" });
                          }
                        }}
                      >
                        <th
                          scope="rowgroup"
                          colSpan={5}
                          className="font-medium"
                        >
                          {members.length === 1 ? (
                            <div className="py-2 pl-10">{label}</div>
                          ) : (
                            <button
                              type="button"
                              aria-expanded={page > 0}
                              onClick={() => {
                                if (!page) pendingSource.current = key;
                                setPage(page ? 0 : 1);
                              }}
                              className="flex w-full items-center gap-3 px-3 py-2 text-left hover:bg-hover"
                            >
                              <ChevronRight
                                aria-hidden
                                className={page ? "size-4 rotate-90" : "size-4"}
                              />
                              {label}
                            </button>
                          )}
                        </th>
                      </tr>
                      {members.length === 1
                        ? renderNode(members[0])
                        : page > 0 && pageItems(members, page).map(renderNode)}
                    </tbody>
                  );
                })
              ) : (
                <tbody>
                  {pageItems(sortedNodes, nodePage).map(renderNode)}
                </tbody>
              )}
            </table>
          </div>
        )}
        {(pagedGroups.length > 0 ||
          (!grouped && sortedNodes.length > PAGE_SIZE)) && (
          <div className="sticky bottom-0 z-[2] flex flex-wrap items-center justify-center gap-3 bg-card py-2">
            {grouped ? (
              pagedGroups.map(({ key, name, members }) => (
                <div key={key} className="flex items-center gap-2">
                  {pagedGroups.length > 1 && (
                    <span className="text-xs text-text-secondary">{name}</span>
                  )}
                  <NetworkPager
                    page={expandedPages[key]}
                    total={members.length}
                    onChange={(page) => {
                      pendingSource.current = key;
                      setExpandedPages((prev) => ({ ...prev, [key]: page }));
                    }}
                  />
                </div>
              ))
            ) : (
              <NetworkPager
                page={nodePage}
                total={sortedNodes.length}
                onChange={setNodePage}
              />
            )}
          </div>
        )}
      </>
    ));
  const groupList = showGroups && (
    <Panel
      title={t("net.list.title", {
        title: t("net.proxy.groups"),
        count: displayGroups.length,
      })}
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
      {displayGroups.length === 0 ? (
        <Empty>{t("net.proxy.no_groups")}</Empty>
      ) : (
        <div className="flex flex-col gap-2">
          {pageItems(displayGroups, groupPage).map((group) => {
            if ("key" in group) {
              const single =
                group.members.length === 1 ? group.members[0] : null;
              const current =
                single &&
                defaultTarget.kind === "outbound" &&
                defaultTarget.id === single.id;
              return (
                <div
                  key={group.key}
                  className="rounded-lg border border-border px-3 py-2"
                >
                  <div className="flex flex-wrap items-center gap-2 text-[13px]">
                    <span className="font-medium">{group.name}</span>
                    <Tag>{t("net.home.source")}</Tag>
                    {current && <Tag tone="live">{t("net.proxy.in_use")}</Tag>}
                    <span className="flex-1" />
                    {single && !current && single.enabled && (
                      <Button
                        kind="ghost"
                        disabled={submit.busy}
                        onClick={() =>
                          void setDefaultExit({
                            kind: "outbound",
                            id: single.id,
                          })
                        }
                      >
                        {t("net.proxy.use_node")}
                      </Button>
                    )}
                    {openMembers(group)}
                  </div>
                  {single && (
                    <div className="text-xs text-text-secondary">
                      {single.label}
                    </div>
                  )}
                </div>
              );
            }
            const source = sourceByStrategy.get(group.id);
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
                  {source && openMembers(source)}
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
                {source ? null : group.group_type === "select" ? (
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
      <NetworkPager
        page={groupPage}
        total={displayGroups.length}
        onChange={setGroupPage}
      />
    </Panel>
  );
  const subscriptionList = section === "subscriptions" && (
    <Panel
      title={t("net.list.title", {
        title: t("net.proxy.subscriptions"),
        count: center.subscriptions.length,
      })}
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
          {pageItems(
            [...center.subscriptions].sort(
              (a, b) => b.updated_at_ms - a.updated_at_ms
            ),
            subscriptionPage
          ).map((sub) => (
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
      <NetworkPager
        page={subscriptionPage}
        total={center.subscriptions.length}
        onChange={setSubscriptionPage}
      />
    </Panel>
  );
  const renderTakeover = () => {
    if (!details) return null;
    const [transparent, tun, coexistence, dns] = details;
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
        (tunHost.journal_pending === true &&
          tunService.mode_state !== "error"));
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
    const transparentLive = isTransparentLive(transparent);
    const transparentPermissionMissing =
      !transparentHost.embedded ||
      !transparentHost.host_entitlement ||
      !transparentHost.system_extension_install_entitlement;
    const extension = extensionStatus(transparentHost);
    const port = portEditor && parsePort(portEditor.value);
    const liveAddress = listen && !listen.endsWith(":0") ? listen : null;
    const savePort = async () => {
      if (!portEditor || port === null) return;
      const original = portEditor.profile;
      const ok = await submit.run(
        () =>
          networkApi.saveProfile({
            ...original,
            inbound: { ...original.inbound, mixed_port: port },
          }),
        t("net.save")
      );
      if (ok) {
        setPortEditor(null);
        notifyNetworkChanged();
      }
    };
    return (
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
                disabled={changing || res.busy}
                onClick={toggleProxyService}
              >
                {serviceRunning
                  ? t("net.takeover.service_stop")
                  : t("net.takeover.service_start")}
              </Button>
            </>
          }
        >
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-text-secondary">
              {t(
                liveAddress
                  ? "net.takeover.service_listen"
                  : "net.settings.port"
              )}
            </span>
            <span className="font-mono">
              {liveAddress ?? profile.inbound.mixed_port}
            </span>
            {liveAddress && (
              <CopyAction text={liveAddress} label={t("net.home.copy")} />
            )}
            <Button
              disabled={changing || submit.busy || !!res.error}
              onClick={() =>
                setPortEditor({
                  profile,
                  value: String(profile.inbound.mixed_port),
                })
              }
            >
              {t("net.settings.port_edit")}
            </Button>
          </div>
          <PortConflict
            port={profile.inbound.mixed_port}
            address={liveAddress}
          />
          <Dialog
            open={portEditor !== null}
            title={t("net.settings.port")}
            locked={submit.busy}
            onClose={() => setPortEditor(null)}
            footer={
              <>
                <Button
                  disabled={submit.busy}
                  onClick={() => setPortEditor(null)}
                >
                  {t("net.cancel")}
                </Button>
                <Button
                  kind="primary"
                  busy={submit.busy}
                  disabled={
                    changing ||
                    port === null ||
                    port === profile.inbound.mixed_port ||
                    portEditor?.profile.id !== profile.id
                  }
                  onClick={() => void savePort()}
                >
                  {t("net.save")}
                </Button>
              </>
            }
          >
            {portEditor && (
              <LocalProxyPort
                value={portEditor.value}
                onChange={(value) => setPortEditor({ ...portEditor, value })}
              />
            )}
          </Dialog>
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-text-secondary">
            <span className="min-w-0">
              {takeover.proxy_service.auto_connect
                ? t("net.takeover.auto_connect_on")
                : profile.inbound.local_on_launch
                  ? t("net.home.localOnlyHint")
                  : t("net.takeover.auto_connect_off")}
            </span>
            <Link to="/network/startup" className="link">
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
                              takeover.modes.transparent.installed_version ??
                              "?",
                            embedded:
                              takeover.modes.transparent.embedded_version ??
                              "?",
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
                              {t(
                                tunConflictGuidanceKey(tunService.mode_detail)
                              )}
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
              {activeAutoMode && !(mainAction?.mode === "local_proxy") && (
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
              <dd className="break-all font-mono">
                {tunHealthState || "idle"}
              </dd>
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
              extension.labelKey === "net.transparent.extension_outdated" && (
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
                    rx_bytes: formatBytes(
                      tunService.stats.tcp_bytes_downloaded
                    ),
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
                <option value="auto">
                  {t("net.coexistence.strategy.auto")}
                </option>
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
            <Notice tone="neutral">
              {t("net.coexistence.status.loading")}
            </Notice>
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
              {coexReconcile && coexReconcile.state !== "idle" && (
                <div
                  className="flex flex-col gap-0.5 text-xs leading-5"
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
                          {item.addresses.join(", ") ||
                            t("net.coexistence.none")}{" "}
                          · MTU {item.mtu ?? "-"}
                          {item.provider_hint
                            ? ` · ${item.provider_hint}`
                            : ""}{" "}
                          · {t(`net.coexistence.owner.${item.owner}`)}
                        </code>
                      ))}
                    </div>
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
                  {coexistence.preserved_dns.length > 0 && (
                    <div>
                      <div className="font-medium">
                        {t("net.coexistence.dns_title")}
                      </div>
                      {coexistence.preserved_dns.map((item) => (
                        <code
                          key={item.suffix}
                          className="block break-all font-mono text-[11px]"
                        >
                          {item.suffix} →{" "}
                          {item.servers.join(", ") || t("net.coexistence.none")}
                        </code>
                      ))}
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
                            : ""}{" "}
                          · {resolver.role}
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
            {t("net.proxy.app_ingress_link", {
              n: center.app_ingresses.length,
            })}{" "}
            →
          </Link>
        )}
      </>
    );
  };
  const smartUnavailable = [
    "unsupported_build",
    "unsupported",
    "permission_missing",
  ].includes(takeover.modes.transparent.state);
  const compatible = takeover.modes.system_proxy.supported;
  const preferSystem =
    compatible &&
    (smartUnavailable || takeover.modes.transparent.state !== "ready");
  const method =
    activeAutoMode ??
    (selected === "local_proxy" ||
    (selected === "transparent" && smartUnavailable)
      ? preferSystem
        ? "system_proxy"
        : "transparent"
      : selected);
  const startLocal =
    !serviceRunning &&
    !activeAutoMode &&
    smartUnavailable &&
    !compatible &&
    selectedMode == null &&
    (selected === "local_proxy" || selected === "transparent");
  const hint = (mode: TakeoverModeValue) =>
    t(
      mode === "tun"
        ? "net.home.tunHint"
        : mode === "system_proxy"
          ? "net.home.compat"
          : "net.home.smartHint"
    );
  const requestMode = (mode: TakeoverModeValue) => {
    const card = takeover.modes[mode];
    if (
      mode === "system_proxy" &&
      card.state === "conflict" &&
      takeover.modes.system_proxy.raw_state === "occupied"
    ) {
      setConfirmTakeover(true);
      return;
    }
    if (
      mode === "tun" &&
      takeover.modes.tun.installable &&
      ["not_installed", "version_mismatch", "unavailable"].includes(card.state)
    ) {
      ask({
        title: t("net.takeover.action.install_helper"),
        body: t("net.takeover.tun.not_installed_hint"),
        confirmLabel: t("net.takeover.action.install_helper"),
        run: installTunNetworkService,
      });
      return;
    }
    if (mode === "transparent" && extensionAction(card.state)) {
      setSetupView(takeover);
      if (card.state === "needs_approval") openExtensionSystemSettings();
      return;
    }
    if (!card.available || card.state === "simulated") {
      toast(
        "warning",
        card.detail
          ? localize(card.detail)
          : t(`net.takeover.state.${card.state}`)
      );
      return;
    }
    if (!activeAutoMode) {
      void performApply(mode);
      return;
    }
    ask({
      title: modeLabel(mode),
      body: (
        <>
          {mode === "system_proxy" ? t("net.home.systemConsent") : hint(mode)}
          <br />
          {t("net.home.switch")}
        </>
      ),
      confirmLabel: t("net.home.confirm"),
      run: async () => {
        await performApply(mode);
      },
    });
  };
  const startingLocal = takeover.proxy_service.state === "starting";
  const changing = startingLocal || switching || takeover.transitional;
  const listen =
    serviceRunning && !res.error ? takeover.proxy_service.listen : null;
  const command = terminalCommand(listen);
  const probe =
    defaultTarget.kind === "outbound"
      ? center.nodes.find((n) => n.id === defaultTarget.id)?.probe
      : null;
  const smartState =
    method === "transparent" && !activeAutoMode
      ? takeover.modes.transparent.state
      : "";
  const needsRestart = smartState === "reboot_required";
  const setupAction = extensionDeferred()
    ? undefined
    : extensionAction(smartState);
  const nodeHealth =
    listen && profile.runtime.mode !== "direct" ? center.recovery : null;
  const actual = nodeHealth?.node
    ? center.nodes.find((n) => n.gateway_id === nodeHealth.node)
    : null;
  const degraded =
    nodeHealth?.state === "fallback" || nodeHealth?.state === "blocked";
  const status = res.error
    ? t("net.load_failed")
    : startingLocal
      ? t("net.home.startingLocal")
      : needsRestart
        ? t("net.takeover.state.reboot_required")
        : setupAction && smartState === "needs_approval"
          ? t("net.home.wait")
          : changing
            ? t("net.home.busy")
            : !listen
              ? t("net.proxy.local_state", {
                  state: t(`net.state.${takeover.proxy_service.state}`),
                })
              : t(
                  activeAutoMode === "transparent"
                    ? "net.home.smartLive"
                    : activeAutoMode === "tun"
                      ? "net.home.tunLive"
                      : activeAutoMode === "system_proxy"
                        ? "net.home.system"
                        : "net.home.local"
                );
  return (
    <div className="flex w-full flex-col gap-4 [--color-success:var(--color-gateway)] [--color-success-soft:color-mix(in_srgb,var(--color-gateway)_5%,var(--color-card))]">
      {res.error && <Notice tone="warn">{res.error}</Notice>}
      {center.blocking_issues.length > 0 && (
        <IssueList issues={center.blocking_issues} />
      )}
      {confirmDialog}
      {setupView && (
        <ExtensionSetup view={setupView} onClose={() => setSetupView(null)} />
      )}
      {(section === "proxy" || section === "groups") && (
        <>
          <div className="grid gap-5 rounded-xl border border-border p-5 @min-[740px]/main:grid-cols-2">
            <div className="flex min-w-0 flex-col gap-2 @min-[740px]/main:border-r @min-[740px]/main:border-border @min-[740px]/main:pr-5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <h2
                  role="status"
                  className="flex items-center gap-2 text-base font-semibold"
                >
                  <Dot
                    tone={
                      res.error
                        ? "bad"
                        : degraded || setupAction || needsRestart
                          ? "warn"
                          : changing
                            ? "wait"
                            : listen
                              ? "live"
                              : "neutral"
                    }
                  />
                  {status}
                </h2>
                <Button
                  kind={activeAutoMode ? "default" : "primary"}
                  busy={changing || submit.busy}
                  disabled={!!res.error || needsRestart}
                  onClick={() =>
                    activeAutoMode
                      ? void performApply("local_proxy")
                      : startLocal
                        ? toggleProxyService()
                        : requestMode(method)
                  }
                >
                  <Power className="size-4" />
                  {t(
                    activeAutoMode
                      ? "net.home.off"
                      : startLocal
                        ? "net.home.startLocal"
                        : (setupAction ?? "net.home.on")
                  )}
                </Button>
              </div>
              {listen && !activeAutoMode && !setupAction && (
                <p className="text-xs text-text-secondary">
                  {t("net.recovery.local")}
                </p>
              )}
              {listen &&
                (profile.runtime.mode === "direct" ? (
                  <span>{t("net.mode.direct")}</span>
                ) : center.nodes.length === 0 &&
                  defaultTarget.kind === "direct" ? (
                  <span>{t("net.recovery.empty")}</span>
                ) : degraded ? (
                  <Notice tone="warn">
                    <strong>
                      {t(
                        nodeHealth.state === "fallback"
                          ? "net.recovery.fallback"
                          : "net.recovery.blocked"
                      )}
                    </strong>
                    {nodeHealth.state === "fallback" && (
                      <p>{t("net.recovery.restore")}</p>
                    )}
                  </Notice>
                ) : (
                  nodeHealth && (
                    <div className="flex flex-wrap items-center gap-2 text-[13px]">
                      {actual && (
                        <strong className="max-w-[60%] truncate">
                          {actual.label}
                        </strong>
                      )}
                      {nodeHealth.state === "direct" && (
                        <span>{t("net.rules.target_direct")}</span>
                      )}
                      {nodeHealth.latency_ms != null && (
                        <span>{nodeHealth.latency_ms} ms</span>
                      )}
                      {actual && (
                        <span className="text-xs text-text-secondary">
                          {t(`net.mode.${profile.runtime.mode}`)}
                        </span>
                      )}
                      {nodeHealth.state === "switched" && (
                        <Tag>{t("net.recovery.switched")}</Tag>
                      )}
                      {nodeHealth.state === "checking" && (
                        <span>{t("net.recovery.checking")}</span>
                      )}
                      {nodeHealth.state === "partial" && (
                        <span>{t("net.recovery.partial")}</span>
                      )}
                      {nodeHealth.state === "unverified" && (
                        <span>{t("net.recovery.unverified")}</span>
                      )}
                    </div>
                  )
                ))}
              {listen && activeAutoMode === "transparent" && !degraded && (
                <p className="text-xs text-text-secondary">
                  {t("net.recovery.appHint")}
                </p>
              )}
              {center.nodes.length > 0 && (
                <div className="flex min-w-0 items-center gap-2 text-[13px]">
                  <span className="shrink-0 text-xs text-text-secondary">
                    {t("net.proxy.default_exit_col")}
                  </span>
                  <div className="min-w-0 max-w-[60%]">
                    <TargetSelect
                      label={t("net.proxy.default_exit_col")}
                      value={defaultTarget}
                      nodes={nodes}
                      groups={groups}
                      allowReject={false}
                      onChange={(target) => void setDefaultExit(target)}
                    />
                  </div>
                  {defaultTarget.kind === "group" && (
                    <Tag>{t("net.home.groups")}</Tag>
                  )}
                  {!nodeHealth &&
                    probe?.available &&
                    probe.latency_ms != null && (
                      <span className="text-xs text-text-secondary">
                        {probe.latency_ms} ms
                      </span>
                    )}
                </div>
              )}
              {listen && command && (
                <div className="flex flex-wrap items-center gap-2 text-xs text-text-secondary">
                  <Link className="hover:underline" to="/network/startup">
                    {t("net.home.listener")}
                  </Link>

                  <span>{listen}</span>
                  <CopyAction
                    iconOnly
                    text={listen}
                    label={t("net.home.copy")}
                  />
                  <CopyAction text={command} label={t("net.home.terminal")} />
                </div>
              )}
            </div>
            {listen ? (
              <ProxyTraffic
                key={profile.id + ":" + overview.gateway.generation}
                overview={overview}
                at={res.data.sampledAt}
              />
            ) : (
              <div className="flex items-center justify-center text-xs text-text-secondary">
                {startingLocal &&
                profile.nodes.some((n) => n.enabled && n.secret_ref)
                  ? t("net.home.credentialHint")
                  : hint(method)}
              </div>
            )}
          </div>
          <div className="grid gap-3 @min-[620px]/main:grid-cols-2">
            <label className="flex min-w-0 items-center gap-2 rounded-lg border border-border px-3 py-2 text-[13px]">
              <Network className="size-4 shrink-0" />
              <span className="shrink-0">{t("net.home.method")}</span>
              <select
                className="ml-auto min-w-0 bg-transparent py-1.5 text-right font-medium"
                disabled={changing || !!res.error}
                aria-label={t("net.home.method")}
                value={method}
                onChange={(e) => {
                  const next = e.target.value as TakeoverModeValue;
                  if (activeAutoMode) requestMode(next);
                  else setSelectedMode(next);
                }}
              >
                {!smartUnavailable && (
                  <option value="transparent">{t("net.home.smart")}</option>
                )}
                {(compatible || method === "system_proxy") && (
                  <option value="system_proxy">
                    {modeLabel("system_proxy")}
                  </option>
                )}
                {smartUnavailable && !compatible && (
                  <option value="transparent" disabled>
                    {t("net.home.noSmart")}
                  </option>
                )}
                <option value="tun">{t("net.home.tun")}</option>
              </select>
            </label>
            <label className="flex min-w-0 items-center gap-2 rounded-lg border border-border px-3 py-2 text-[13px]">
              <Split className="size-4 shrink-0" />
              {t("net.proxy.mode_col")}
              <select
                className="ml-auto min-w-0 bg-transparent py-1.5 text-right font-medium"
                disabled={changing}
                aria-label={t("net.proxy.mode_col")}
                value={profile.runtime.mode}
                onChange={(e) =>
                  void saveRouting({
                    mode: e.target.value as Profile["runtime"]["mode"],
                  })
                }
              >
                {["rule", "global", "direct"].map((m) => (
                  <option key={m} value={m}>
                    {t(`net.mode.${m}`)}
                  </option>
                ))}
              </select>
            </label>
          </div>
          {(profile.runtime.mode === "direct" ||
            (listen && !activeAutoMode && method !== "transparent") ||
            smartUnavailable) && (
            <div className="text-xs text-text-secondary">
              {smartUnavailable && method !== "tun"
                ? t("net.home.unsupported")
                : listen && !activeAutoMode
                  ? hint(method)
                  : null}{" "}
              {profile.runtime.mode === "direct" && t("net.proxy.direct_mode")}
            </div>
          )}
          {!activeAutoMode && takeover.configured_mode !== "local_proxy" && (
            <span className="text-xs text-text-secondary">
              {t("net.takeover.selected")} {modeLabel(takeover.configured_mode)}{" "}
              · {t("net.home.disabled")}
            </span>
          )}
          {serviceWarnings.length > 0 && (
            <Notice tone="warn">
              {serviceWarnings.map(localize).join(" · ")}
            </Notice>
          )}
          {recovery.state !== "idle" && recoveryStatus}
          {(center.nodes.length > 0 || showGroups) && (
            <>
              <div className="flex flex-wrap items-center gap-2">
                <h2 className="mr-auto text-base font-semibold">
                  {t("net.list.title", {
                    title: t("net.proxy.nodes"),
                    count: center.nodes.length,
                  })}
                </h2>
                <Button
                  busy={batchProbe.busy}
                  disabled={!nodes.length || submit.busy || singleProbe.busy}
                  onClick={() =>
                    void batchProbe
                      .run(() => networkApi.probeAll())
                      .then(refresh)
                  }
                >
                  <Gauge className="size-4" />
                  {t("net.proxy.probe_all")}
                </Button>
                <Menu
                  label={t("net.add")}
                  trigger={(props) => (
                    <Button {...props} kind="primary">
                      <Plus className="size-4" />
                      {t("net.add")}
                    </Button>
                  )}
                >
                  {(close) => (
                    <>
                      {[
                        "net.proxy.add_subscription",
                        "net.proxy.import",
                        "net.home.manual",
                      ].map((k, i) => (
                        <MenuItem
                          key={k}
                          onClick={() => {
                            close();
                            if (i === 2) manual();
                            else setImportOpen(true);
                          }}
                        >
                          {t(k)}
                        </MenuItem>
                      ))}
                    </>
                  )}
                </Menu>
              </div>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex min-w-0 flex-wrap rounded-lg bg-card-secondary p-1">
                  {tabs.map(({ id, label }) => (
                    <button
                      key={id}
                      aria-pressed={activeTab === id}
                      className={
                        "max-w-full truncate rounded-md px-3 py-1 text-[13px] " +
                        (activeTab === id
                          ? "bg-card font-medium shadow-sm"
                          : "text-text-secondary hover:text-text-primary")
                      }
                      onClick={() => {
                        setActiveTab(id);
                        setNodePage(1);
                      }}
                    >
                      {label}
                    </button>
                  ))}
                </div>
                {!showGroups && (
                  <div className="relative">
                    <Search className="pointer-events-none absolute left-2 top-1/2 size-3.5 -translate-y-1/2 text-text-muted" />
                    <input
                      aria-label={t("net.search")}
                      className="form-input h-8 w-[210px] py-1 pl-7! text-xs"
                      placeholder={t("net.proxy.search_node")}
                      value={search}
                      onChange={(e) => setSearch(e.target.value)}
                    />
                  </div>
                )}
              </div>
            </>
          )}
          {nodeList}
          {groupList}
          <div className="flex flex-wrap items-center gap-3 text-xs text-text-secondary">
            {center.subscriptions.length === 1 && (
              <>
                <span className="max-w-[45%] truncate">
                  {center.subscriptions[0].name}
                </span>
                <Button
                  kind="ghost"
                  busy={submit.busy}
                  onClick={() =>
                    refreshSubscription(center.subscriptions[0].id)
                  }
                >
                  {t("net.proxy.update_subscription")}
                </Button>
              </>
            )}
            <Link className="link ml-auto" to="/network/subscriptions">
              {t("net.home.subs")}
            </Link>
            <Link className="link" to="/network/settings">
              {t("net.tab.settings")}
            </Link>
          </div>
        </>
      )}
      {subscriptionList}
      {details && (
        <section
          aria-label={t("net.home.advancedProxy")}
          className="flex flex-col gap-4"
        >
          {renderTakeover()}
        </section>
      )}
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
                  {pvProfile.runtime.mode === "rule" &&
                    !pvProfile.runtime.imported_match &&
                    (pvProfile.runtime.default_target.kind === "group" ||
                      pvProfile.runtime.default_target.kind === "outbound") &&
                    pvProfile.nodes.some((node) => node.enabled) && (
                      <div>{t("net.rules.proxy_split")}</div>
                    )}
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
