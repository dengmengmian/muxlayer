import { NetworkPager, pageItems } from "./NetworkPager";
import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { NetworkDrawer } from "./NetworkDrawer";
import { Search, ChevronRight } from "lucide-react";
import { CopyAction } from "@/components/common/CopyAction";
import { toast } from "@/components/common/Toast";
import {
  Button,
  Dialog,
  Field,
  InspectorSection,
  LoadFailed,
  Loading,
  Notice,
  Segmented,
  Switch,
  Tag,
  type Tone,
  useConfirm,
} from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type {
  AppPolicy,
  AppPolicyConnectionView,
  AppPolicyMode,
  AppPolicyView,
  InstalledApp,
  ObservedAppSummary,
  Target,
} from "@/types/network";
import {
  AppIcon,
  configGroups,
  configNodes,
  Empty,
  formatBytes,
  formatRate,
  targetKey,
  targetFromKey,
  formatTime,
  isTransparentLive,
  KeyValue,
  newId,
  RuleEditor,
  targetLabel,
  TargetSelect,
  useLocalize,
  useNetworkChanged,
  useResource,
  useSubmit,
} from "./shared";

const MODES: AppPolicyMode[] = [
  "default",
  "smart",
  "direct",
  "fixed",
  "custom",
  "block",
];

const IDENTITY_KINDS = ["bundle", "path", "name", "launch"] as const;

function parseIdentity(key: string): { kind: string; rest: string } {
  const [kind, ...rest] = key.split(":");
  return { kind, rest: rest.join(":") };
}

interface PolicyForm {
  id: string;
  identityKind: string;
  identityRest: string;
  label: string;
  mode: AppPolicyMode;
  target: Target | null;
  rules: AppPolicy["rules"];
  routeAfter: Target | null;
  upload: string;
  download: string;
  maxConnections: string;
  quotaMb: string;
  quotaPeriod: "daily" | "monthly";
  enabled: boolean;
}

function newPolicyForm(identityKey = "", label = ""): PolicyForm {
  const parsed = identityKey
    ? parseIdentity(identityKey)
    : { kind: "bundle", rest: "" };
  return {
    id: newId("app"),
    identityKind: parsed.kind,
    identityRest: parsed.rest,
    label,
    mode: "fixed",
    target: null,
    rules: [],
    routeAfter: null,
    upload: "",
    download: "",
    maxConnections: "",
    quotaMb: "",
    quotaPeriod: "daily",
    enabled: true,
  };
}

function policyToForm(policy: AppPolicy): PolicyForm {
  const parsed = parseIdentity(policy.identity_key);
  return {
    id: policy.id,
    identityKind: parsed.kind,
    identityRest: parsed.rest,
    label: policy.label,
    mode: policy.mode,
    target: policy.target ?? null,
    rules: policy.rules,
    routeAfter: policy.route_after_rules ?? null,
    upload: policy.upload_limit_kbps ? String(policy.upload_limit_kbps) : "",
    download: policy.download_limit_kbps
      ? String(policy.download_limit_kbps)
      : "",
    maxConnections: policy.max_connections
      ? String(policy.max_connections)
      : "",
    quotaMb: policy.quota_bytes
      ? String(Math.round((policy.quota_bytes / (1024 * 1024)) * 100) / 100)
      : "",
    quotaPeriod: policy.quota_period ?? "daily",
    enabled: policy.enabled,
  };
}

function optionalNumber(value: string): number | null {
  const trimmed = value.trim();
  if (trimmed === "") return null;
  const num = Number(trimmed);
  return Number.isFinite(num) ? num : NaN;
}

const loadApps = () =>
  Promise.all([
    networkApi.appsView(),
    networkApi.getActiveProfile(),
    networkApi.overview(),
    networkApi.processesView(),
    networkApi.transparentStatus(),
  ]).then(([view, profile, overview, processes, transparent]) => ({
    view,
    profile,
    overview,
    processes,
    transparent,
  }));

interface CatalogEntry {
  identityKey: string;
  label: string;
  observed?: ObservedAppSummary;
  policyView?: AppPolicyView;
  policy?: AppPolicy;
  installed?: InstalledApp;
}

export function Apps() {
  const { t } = useI18n();
  const localize = useLocalize();
  const res = useResource(loadApps, 3000);
  const installed = useResource(networkApi.installedApps, 60000);
  const submit = useSubmit();
  const [ask, confirmation] = useConfirm();
  const [focusedApp, focusApp] = useState<string | null>(null);
  const [searchParams, setSearchParams] = useSearchParams();
  const linkedApp = searchParams.get("app");
  const [page, setPage] = useState(1);
  const [pickerPage, setPickerPage] = useState(1);
  const [query, setQuery] = useState(() => searchParams.get("q") ?? "");
  const [filter, setFilter] = useState<"active" | "policies" | "all">(
    linkedApp ? "all" : "active"
  );
  const [selectedKey, setSelectedKey] = useState<string | null>(linkedApp);
  const [form, setForm] = useState<PolicyForm | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [pickerQuery, setPickerQuery] = useState("");
  const [pendingDelete, setPendingDelete] = useState<AppPolicyView | null>(
    null
  );
  useNetworkChanged(() => void res.refreshSilent());
  const transparentActive = Boolean(
    res.data && isTransparentLive(res.data.transparent)
  );

  const catalog = useMemo<CatalogEntry[]>(() => {
    if (!res.data) return [];
    const { view, profile } = res.data;
    const map = new Map<string, CatalogEntry>();
    const ensure = (key: string, label: string): CatalogEntry => {
      let entry = map.get(key);
      if (!entry) {
        entry = { identityKey: key, label };
        map.set(key, entry);
      }
      return entry;
    };
    for (const app of installed.data ?? []) {
      const entry = ensure(app.identity_key, app.label);
      entry.installed = app;
      if (!entry.policy && !entry.observed) entry.label = app.label;
    }
    for (const observed of view.observed_apps) {
      const entry = ensure(observed.app_key, observed.label);
      entry.observed = observed;
      if (!entry.policy) entry.label = observed.label;
    }
    const byId = new Map(view.policies.map((item) => [item.id, item]));
    for (const [pid, key] of Object.entries(res.data.processes.app_keys)) {
      const label = res.data.processes.app_labels[pid];
      if (label && key.startsWith("bundle:")) ensure(key, label);
    }
    for (const policy of profile.app_policies) {
      const viewPolicy = byId.get(policy.id);
      const entry = ensure(policy.identity_key, policy.label);
      entry.policy = policy;
      entry.policyView = viewPolicy;
      entry.label = policy.label;
    }
    return [...map.values()];
  }, [res.data, installed.data]);

  const pickerEntries = useMemo(() => {
    if (!form) return [];
    const list: { key: string; label: string; kind: string; source: string }[] =
      [];
    for (const entry of catalog) {
      if (entry.policy) continue;
      const parsed = parseIdentity(entry.identityKey);

      list.push({
        key: entry.identityKey,
        label: entry.label,
        kind: parsed.kind,
        source:
          entry.installed && entry.observed
            ? `${t("net.apps.tag_installed")} · ${t("net.apps.tag_observed")}`
            : entry.installed
              ? t("net.apps.tag_installed")
              : entry.observed
                ? t("net.apps.tag_observed")
                : t("net.apps.filter_running"),
      });
    }
    const q = pickerQuery.trim().toLowerCase();
    return list
      .filter(
        (item) =>
          !q ||
          item.label.toLowerCase().includes(q) ||
          item.key.toLowerCase().includes(q)
      )
      .sort((left, right) =>
        left.label.toLowerCase().localeCompare(right.label.toLowerCase())
      );
  }, [catalog, form, pickerQuery, t]);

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
  const { view, profile, overview, processes } = res.data;
  const proxy = overview.system_proxy;
  const shared = proxy.state === "active" && proxy.owned;
  const conflict = proxy.state === "overridden" || proxy.state === "occupied";
  const proxyAddresses = [
    ...new Set(
      proxy.endpoints
        .filter(
          (endpoint) => endpoint.enabled && endpoint.host && endpoint.port
        )
        .map((endpoint) => `${endpoint.host}:${endpoint.port}`)
    ),
  ].join(", ");
  const sharedHint = conflict
    ? t(
        proxy.state === "overridden"
          ? "net.apps.overridden"
          : "net.apps.occupied"
      ) + (proxyAddresses ? " " + proxyAddresses : "")
    : t("net.apps.shared", { address: overview.gateway.listen ?? "—" });
  const nodes = configNodes(profile.nodes);
  const groups = configGroups(profile.groups);
  const refresh = () => void res.refreshSilent();
  const running = overview.gateway.state === "running";

  const active = (entry: CatalogEntry) =>
    !!(
      entry.observed?.active_exits?.length ||
      entry.observed?.active_connections ||
      entry.policyView?.active_connections ||
      entry.policyView?.last_connection?.status === "active"
    );
  const visible = catalog
    .filter((entry) => {
      if (linkedApp !== null && entry.identityKey !== linkedApp) return false;
      if (filter === "active") {
        return (
          active(entry) &&
          (entry.identityKey.startsWith("bundle:") ||
            !!entry.policy ||
            !!entry.installed ||
            entry.identityKey.includes(".app/"))
        );
      }
      if (filter === "policies") {
        return Boolean(entry.policy);
      }
      return true;
    })
    .filter((entry) => {
      const q = query.trim().toLowerCase();
      if (!q) return true;
      return (
        entry.label.toLowerCase().includes(q) ||
        entry.identityKey.toLowerCase().includes(q)
      );
    })
    .sort((left, right) => {
      const leftWeight =
        (left.policy ? 4 : 0) +
        (left.policy?.enabled && running ? 2 : 0) +
        (left.observed && left.observed.active_connections > 0 ? 1 : 0);
      const rightWeight =
        (right.policy ? 4 : 0) +
        (right.policy?.enabled && running ? 2 : 0) +
        (right.observed && right.observed.active_connections > 0 ? 1 : 0);
      if (leftWeight !== rightWeight) return rightWeight - leftWeight;
      const leftBytes =
        (left.observed?.upload_bytes ?? 0) +
        (left.observed?.download_bytes ?? 0);
      const rightBytes =
        (right.observed?.upload_bytes ?? 0) +
        (right.observed?.download_bytes ?? 0);
      if (leftBytes !== rightBytes) return rightBytes - leftBytes;
      return left.label.localeCompare(right.label);
    });

  const selected = selectedKey
    ? (catalog.find((entry) => entry.identityKey === selectedKey) ?? null)
    : null;

  type PolicyStateKind =
    | "none"
    | "system"
    | "saved"
    | "unsupported"
    | "blocked"
    | "two_way"
    | "failed"
    | "waiting";

  const connectionExit = (conn: AppPolicyConnectionView) => {
    if (conn.outbound_label) return conn.outbound_label;
    if (conn.outbound_kind === "direct") return t("net.rules.target_direct");
    if (conn.outbound_kind === "reject") return t("net.rules.target_reject");
    return conn.outbound_kind ?? t("net.unknown");
  };

  const hasTwoWayTraffic = (conn: AppPolicyConnectionView) =>
    (conn.status === "active" || conn.status === "closed") &&
    conn.upload_bytes > 0 &&
    conn.download_bytes > 0;

  /// State comes from real gateway connections. A connection opened before
  /// the policy was last saved verifies neither the new policy nor its exit.
  const statusOf = (
    entry: CatalogEntry
  ): {
    tone: Tone;
    label: string;
    kind: PolicyStateKind;
    connection: AppPolicyConnectionView | null;
    oldConnection: AppPolicyConnectionView | null;
  } => {
    const policy = entry.policy;
    const policyView = entry.policyView;
    if (!policy || !policyView) {
      if (entry.observed?.active_exits?.length) {
        return {
          tone: "live",
          kind: "two_way",
          label: entry.observed.active_exits
            .map((exit) =>
              exit === "DIRECT" ? t("net.rules.target_direct") : exit
            )
            .join(" · "),
          connection: null,
          oldConnection: null,
        };
      }
      if (entry.observed && entry.observed.connections > 0) {
        return {
          tone: "neutral",
          label: t("net.apps.status.system_route"),
          kind: "system",
          connection: null,
          oldConnection: null,
        };
      }
      return {
        tone: "neutral",
        label: t("net.apps.status.not_included"),
        kind: "none",
        connection: null,
        oldConnection: null,
      };
    }
    if (!policy.enabled) {
      return {
        tone: "neutral",
        label: t("net.apps.status.disabled"),
        kind: "saved",
        connection: null,
        oldConnection: null,
      };
    }
    if (policyView.quota.exceeded || policyView.status === "quota_exceeded") {
      return {
        tone: "bad",
        label: t("net.apps.status.quota_exceeded"),
        kind: "failed",
        connection: null,
        oldConnection: null,
      };
    }
    if (policyView.status === "unavailable") {
      return {
        tone: "bad",
        label: t("net.apps.status.unsupported"),
        kind: "unsupported",
        connection: null,
        oldConnection: null,
      };
    }
    const last = policyView.last_connection ?? null;
    const savedAt = policy.updated_at_ms ?? policyView.updated_at_ms ?? 0;
    const fresh = last && last.started_at_ms >= savedAt ? last : null;
    const previous =
      !fresh && last?.status === "active" && hasTwoWayTraffic(last)
        ? last
        : null;
    if (
      policy.mode === "block" &&
      fresh?.status === "rejected" &&
      fresh.failure_category === "rule_rejected"
    ) {
      return {
        tone: "live",
        label: t("net.apps.status.block_verified"),
        kind: "blocked",
        connection: fresh,
        oldConnection: null,
      };
    }
    if (fresh && (fresh.status === "failed" || fresh.status === "rejected")) {
      return {
        tone: "bad",
        label: t("net.apps.status.failed"),
        kind: "failed",
        connection: fresh,
        oldConnection: null,
      };
    }
    if (fresh && (fresh.status === "active" || fresh.status === "closed")) {
      if (!hasTwoWayTraffic(fresh)) {
        return {
          tone: "wait",
          label: t("net.apps.status.no_exchange"),
          kind: "waiting",
          connection: fresh,
          oldConnection: null,
        };
      }
      return {
        tone: policy.mode === "block" ? "bad" : "live",
        label:
          policy.mode === "block"
            ? t("net.apps.status.block_missed")
            : t("net.apps.status.verified", { exit: connectionExit(fresh) }),
        kind: "two_way",
        connection: fresh,
        oldConnection: null,
      };
    }
    if (!running) {
      return {
        tone: "wait",
        label: t("net.apps.status.saved"),
        kind: "saved",
        connection: null,
        oldConnection: previous,
      };
    }
    return {
      tone: "wait",
      label: t("net.apps.status.waiting"),
      kind: "waiting",
      connection: null,
      oldConnection: previous,
    };
  };

  const nextStepOf = (
    entry: CatalogEntry,
    state: ReturnType<typeof statusOf>
  ): { hint: string; action?: string; onAction?: () => void } => {
    const policyView = entry.policyView;
    const listen = policyView?.listen ?? policyView?.planned_listen ?? "—";
    const openInspector = () => setSelectedKey(entry.identityKey);
    switch (state.kind) {
      case "system":
        return {
          hint: t("net.apps.status.system_route_hint"),
          action: t("net.apps.next.view_settings"),
          onAction: openInspector,
        };
      case "none":
        return {
          hint: t("net.apps.next.no_policy_hint"),
          action: t("net.apps.next.view_settings"),
          onAction: openInspector,
        };
      case "unsupported":
        return {
          hint: t("net.apps.status.unsupported"),
          action: t("net.apps.next.edit_identity"),
          onAction: entry.policy
            ? () => openEdit(entry.policy!)
            : openInspector,
        };
      case "blocked":
        return { hint: t("net.apps.status.block_verified") };
      case "two_way":
        return { hint: t("net.apps.next.done") };
      case "waiting":
        if (state.connection) return { hint: t("net.apps.next.check_bytes") };
        break;
      case "failed":
        return {
          hint: localize(
            state.connection?.failure_message ??
              state.connection?.failure_category ??
              t("net.apps.status.failed")
          ),
          action: t("net.apps.next.check_failure"),
          onAction: openInspector,
        };
      default:
        break;
    }
    const policy = entry.policy;
    if (policy && !policy.enabled) {
      return {
        hint: t("net.apps.next.enable_policy"),
        action: t("net.edit"),
        onAction: () => openEdit(policy),
      };
    }
    if (state.kind === "saved") {
      return { hint: t("net.apps.next.connect_first") };
    }
    if (!transparentActive && (shared || conflict)) {
      return {
        hint: t(conflict ? "net.apps.check_proxy" : "net.apps.shared_wait"),
      };
    }
    const pids = runningPidsOf(entry);
    if (pids.length > 0) {
      return {
        hint: t("net.apps.next.running_restart"),
        action: t("net.apps.next.view_settings"),
        onAction: openInspector,
      };
    }
    return {
      hint: t("net.apps.next.launch_and_request", { port: listen }),
      action: t("net.apps.next.view_launch"),
      onAction: openInspector,
    };
  };

  const exitOf = (entry: CatalogEntry): string => {
    const policy = entry.policy;
    if (!policy) {
      return `${overview.default_target_label} · ${t(`net.mode.${overview.mode === "global" ? "global" : overview.mode === "direct" ? "direct" : "rule"}`)}`;
    }
    switch (policy.mode) {
      case "default":
        return overview.default_target_label;
      case "smart":
        return t("net.apps.smart_exit", {
          exit: overview.default_target_label,
        });
      case "direct":
        return "DIRECT";
      case "fixed":
        return targetLabel(policy.target, profile) || "—";
      case "block":
        return "REJECT";
      case "custom": {
        const count = t("net.rules.entries", { n: policy.rules.length });
        return policy.route_after_rules
          ? `${targetLabel(policy.route_after_rules, profile)} · ${count}`
          : `${t("net.rules.global")} · ${count}`;
      }
    }
  };

  const selectedState = selected ? statusOf(selected) : null;
  const selectedPids = selected ? runningPidsOf(selected) : [];
  const selectedPort = (
    selected?.policyView?.listen ??
    selected?.policyView?.planned_listen ??
    "—"
  ).replace(/^.*:/, "");
  const latest = selectedState?.connection;
  const success = selected?.policyView?.last_success;
  const earlierTraffic =
    selectedState?.kind === "failed" &&
    latest &&
    success &&
    hasTwoWayTraffic(success) &&
    success.started_at_ms >=
      (selected?.policy?.updated_at_ms ??
        selected?.policyView?.updated_at_ms ??
        0) &&
    (success.started_at_ms < latest.started_at_ms ||
      (success.started_at_ms === latest.started_at_ms &&
        success.id < latest.id))
      ? success
      : null;
  const globalPort =
    overview.gateway.listen?.replace(/^.*:/, "") ||
    String(profile.inbound.mixed_port || "auto");

  /// Observed connections plus the live process inventory: an app can be
  /// running without a current socket, and launching a second instance would
  /// be wrong, so match installed executable/bundle paths as well.
  function runningPidsOf(entry: CatalogEntry): number[] {
    const pids = new Set<number>(entry.observed?.pids ?? []);
    const exePath = entry.installed?.path;
    const bundlePath = entry.installed?.bundle_path;
    const pathIdentity = entry.identityKey.startsWith("path:")
      ? entry.identityKey.slice("path:".length)
      : null;
    for (const proc of processes.inventory.processes) {
      if (proc.pid <= 1) continue;
      const executable = proc.executable;
      if (exePath && executable === exePath) pids.add(proc.pid);
      else if (
        bundlePath &&
        (executable === bundlePath || executable.startsWith(`${bundlePath}/`))
      ) {
        pids.add(proc.pid);
      } else if (pathIdentity && executable === pathIdentity) {
        pids.add(proc.pid);
      }
    }
    return [...pids].sort((left, right) => left - right);
  }

  const openCreate = () => {
    setFormError(null);
    setPickerQuery("");
    setPickerPage(1);
    setForm(newPolicyForm());
  };

  const openEdit = (policy: AppPolicy) => {
    setFormError(null);
    setForm(policyToForm(policy));
  };

  const confirmReplacement = (reset: boolean, run: () => Promise<void>) => {
    const title = t(reset ? "net.apps.reset" : "net.home.confirm");
    ask({
      title,
      confirmLabel: title,
      body: t(reset ? "net.apps.resetHint" : "net.apps.changeHint"),
      danger: true,
      run,
    });
  };
  const savePolicy = async (confirmed = false) => {
    if (!form) return;
    setFormError(null);
    const identity = form.identityRest.trim();
    if (!identity) {
      setFormError(t("net.validation.app_identity"));
      return;
    }
    if (form.label.trim() === "") {
      setFormError(t("net.validation.app_label"));
      return;
    }
    const upload = optionalNumber(form.upload);
    const download = optionalNumber(form.download);
    const maxConnections = optionalNumber(form.maxConnections);
    const quotaMb = optionalNumber(form.quotaMb);
    if (
      [upload, download, maxConnections, quotaMb].some(
        (value) => typeof value === "number" && Number.isNaN(value)
      )
    ) {
      setFormError(t("net.validation.app_numbers"));
      return;
    }
    if (form.mode === "fixed" && !form.target) {
      setFormError(t("net.validation.app_fixed"));
      return;
    }
    if (form.mode === "custom" && form.rules.length === 0 && !form.routeAfter) {
      setFormError(t("net.validation.app_custom"));
      return;
    }
    const identityKey = `${form.identityKind}:${identity}`;
    const existingFull = profile.app_policies.find((p) => p.id === form.id);
    if (
      !confirmed &&
      existingFull &&
      (form.mode === "default" ||
        (existingFull.mode === "custom" && form.mode !== "custom"))
    ) {
      confirmReplacement(form.mode === "default", () => savePolicy(true));
      return;
    }
    const policy: AppPolicy | null =
      form.mode === "default"
        ? null
        : {
            id: form.id,
            identity_key: identityKey,
            label: form.label.trim(),
            mode: form.mode,
            target:
              form.mode === "fixed" || form.mode === "custom"
                ? form.target
                : null,
            rules: form.mode === "custom" ? form.rules : [],
            route_after_rules: form.mode === "custom" ? form.routeAfter : null,
            upload_limit_kbps: upload != null ? Math.round(upload) : null,
            download_limit_kbps: download != null ? Math.round(download) : null,
            max_connections:
              maxConnections != null ? Math.round(maxConnections) : null,
            quota_bytes:
              quotaMb != null ? Math.round(quotaMb * 1024 * 1024) : null,
            quota_period: quotaMb != null ? form.quotaPeriod : null,
            enabled: form.enabled,
            created_at_ms: existingFull?.created_at_ms ?? 0,
            updated_at_ms: 0,
          };
    const exists = profile.app_policies.some((p) => p.id === form.id);
    const nextPolicies =
      form.mode === "default"
        ? exists
          ? profile.app_policies.filter((p) => p.id !== form.id)
          : profile.app_policies
        : exists
          ? profile.app_policies.map((p) => (p.id === form.id ? policy! : p))
          : [...profile.app_policies, policy!];
    const ok = await submit.run(
      () => networkApi.saveProfile({ ...profile, app_policies: nextPolicies }),
      t("net.save")
    );
    if (ok) {
      setForm(null);
      refresh();
    }
  };

  const quickModeChange = async (
    entry: CatalogEntry,
    mode: AppPolicyMode,
    target: Target | null = null,
    confirmed = false
  ) => {
    if ((mode === "fixed" && !target) || mode === "custom") {
      const existing = entry.policy;
      setFormError(null);
      setPickerQuery("");
      setPickerPage(1);
      setForm(
        existing
          ? { ...policyToForm(existing), mode }
          : { ...newPolicyForm(entry.identityKey, entry.label), mode }
      );
      return;
    }
    const existing = entry.policy;
    if (
      !confirmed &&
      existing &&
      (mode === "default" || existing.mode === "custom")
    ) {
      confirmReplacement(mode === "default", () =>
        quickModeChange(entry, mode, target, true)
      );
      return;
    }
    if (mode === "default") {
      if (!existing) return;
      const ok = await submit.run(
        () =>
          networkApi.saveProfile({
            ...profile,
            app_policies: profile.app_policies.filter(
              (p) => p.id !== existing.id
            ),
          }),
        t("net.save")
      );
      if (ok) refresh();
      return;
    }
    const id = existing?.id ?? newId("app");
    const next: AppPolicy = {
      id,
      identity_key: entry.identityKey,
      label: entry.label,
      mode,
      target,
      rules: [],
      route_after_rules: null,
      upload_limit_kbps: existing?.upload_limit_kbps ?? null,
      download_limit_kbps: existing?.download_limit_kbps ?? null,
      max_connections: existing?.max_connections ?? null,
      quota_bytes: existing?.quota_bytes ?? null,
      quota_period: existing?.quota_period ?? null,
      enabled: true,
      created_at_ms: existing?.created_at_ms ?? 0,
      updated_at_ms: 0,
    };
    const nextPolicies = existing
      ? profile.app_policies.map((p) => (p.id === id ? next : p))
      : [...profile.app_policies, next];
    const ok = await submit.run(
      () => networkApi.saveProfile({ ...profile, app_policies: nextPolicies }),
      t("net.save")
    );
    if (ok) {
      refresh();
    }
  };

  const removePolicy = async () => {
    if (!pendingDelete) return;
    const next = {
      ...profile,
      app_policies: profile.app_policies.filter(
        (p) => p.id !== pendingDelete.id
      ),
    };
    const ok = await submit.run(
      () => networkApi.saveProfile(next),
      t("net.delete")
    );
    if (ok) {
      setPendingDelete(null);
      refresh();
    }
  };

  const resetQuota = (policyId: string) =>
    void submit
      .run(
        () => networkApi.resetPolicyQuota(policyId),
        t("net.apps.reset_quota")
      )
      .then(() => refresh());

  const rates = new Map<string, { up: number; down: number }>();
  for (const sample of processes.traffic) {
    const key = processes.app_keys[sample.pid];
    if (!key) continue;
    const value = rates.get(key) ?? { up: 0, down: 0 };
    value.up += sample.upload_bytes_per_sec;
    value.down += sample.download_bytes_per_sec;
    rates.set(key, value);
  }
  const rateOf = (entry: CatalogEntry) => {
    const r = rates.get(entry.identityKey);
    return r ? "↑ " + formatRate(r.up) + " · ↓ " + formatRate(r.down) : "—";
  };
  const policyPicker = (entry: CatalogEntry) => {
    const policy = entry.policy;
    const target =
      policy?.mode === "fixed" && policy.target
        ? targetKey(policy.target)
        : null;
    const fullList =
      nodes.length + groups.length <= 100 || focusedApp === entry.identityKey;
    const value = target?.includes(":") ? target : (policy?.mode ?? "default");
    const matchingNodes = fullList
      ? nodes
      : nodes.filter((n) => value === "outbound:" + n.id);
    const matchingGroups = fullList
      ? groups
      : groups.filter((n) => value === "group:" + n.id);
    const unavailable = target?.startsWith("outbound:")
      ? !matchingNodes.some((n) => n.id === policy?.target?.id)
      : target?.startsWith("group:") &&
        !matchingGroups.some((g) => g.id === policy?.target?.id);
    return (
      <select
        aria-label={t("net.apps.select_policy")}
        onFocus={() => focusApp(entry.identityKey)}
        onPointerDown={() => focusApp(entry.identityKey)}
        onBlur={() => focusApp(null)}
        className="form-input h-8 min-w-0 py-1 text-[13px]"
        value={value}
        disabled={submit.busy}
        onChange={(e) => {
          const v = e.target.value;
          if (v === "more") {
            if (policy) openEdit(policy);
            else setForm(newPolicyForm(entry.identityKey, entry.label));
            return;
          }
          if (v.includes(":"))
            void quickModeChange(entry, "fixed", targetFromKey(v));
          else void quickModeChange(entry, v as AppPolicyMode);
        }}
      >
        {unavailable && (
          <option value={value} disabled>
            {t("net.apps.targetUnavailable")}
          </option>
        )}
        {MODES.filter(
          (mode) =>
            mode === "default" ||
            mode === "direct" ||
            mode === "block" ||
            mode === value
        ).map((mode) => (
          <option key={mode} value={mode}>
            {t(`net.apps.mode.${mode}`)}
          </option>
        ))}
        {nodes.length > 0 && (
          <optgroup label={t("net.proxy.nodes")}>
            {matchingNodes.map((n) => (
              <option key={n.id} value={"outbound:" + n.id}>
                {n.label}
              </option>
            ))}
          </optgroup>
        )}
        {groups.length > 0 && (
          <optgroup label={t("net.home.groups")}>
            {matchingGroups.map((n) => (
              <option key={n.id} value={"group:" + n.id}>
                {n.name}
              </option>
            ))}
          </optgroup>
        )}
        <option value="more">{t("net.apps.more")}…</option>
      </select>
    );
  };
  return (
    <div className="mx-auto flex min-h-0 w-full flex-1">
      {confirmation}
      <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-3">
        {res.error && <Notice tone="warn">{res.error}</Notice>}
        {installed.error && (
          <Notice tone="warn">{t("net.apps.pickError")}</Notice>
        )}
        <div className="flex items-center justify-between gap-2">
          <h2 className="text-base font-semibold">{t("net.apps.policies")}</h2>
          <Button kind="primary" onClick={openCreate}>
            <span aria-hidden>＋</span>
            {t("net.apps.add_policy")}
          </Button>
        </div>
        {!transparentActive && (
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-card-secondary px-3 py-2 text-xs text-text-secondary">
            {shared || conflict ? sharedHint : t("net.apps.scope_short")}
            <Link
              className="link"
              to={
                conflict
                  ? "/network/takeover"
                  : "/network/takeover?method=transparent"
              }
            >
              {t(conflict ? "net.tab.takeover" : "net.apps.toSmart")} →
            </Link>
          </div>
        )}
        {linkedApp !== null && (
          <Button
            kind="ghost"
            className="self-start"
            onClick={() => {
              setSearchParams({}, { replace: true });
              setSelectedKey(null);
            }}
          >
            {t("net.filter.clear")}
          </Button>
        )}
        <div className="flex flex-wrap items-center justify-between gap-2">
          <Segmented
            label={t("net.apps.filter_active")}
            value={filter}
            options={[
              ["active", t("net.apps.filter_active")],
              ["policies", t("net.apps.filter_policies")],
              ["all", t("net.apps.filter_all")],
            ]}
            onChange={(v) => {
              setFilter(v);
              setPage(1);
            }}
          />
          <div className="relative">
            <Search className="pointer-events-none absolute left-2 top-1/2 size-3.5 -translate-y-1/2 text-text-muted" />
            <input
              aria-label={t("net.search")}
              className="form-input h-8 w-[220px] py-1 pl-7! text-xs"
              placeholder={t("net.apps.search_app")}
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                setPage(1);
              }}
            />
          </div>
        </div>
        <section
          key={page}
          className="surface-scroll min-h-0 overflow-auto rounded-xl border border-border bg-card"
        >
          {!visible.length ? (
            <Empty>{t("net.empty")}</Empty>
          ) : (
            <table className="w-full min-w-[580px] table-fixed border-collapse text-left text-[13px]">
              <thead className="sticky top-0 z-[1] bg-card-secondary text-xs text-text-secondary">
                <tr>
                  {[
                    "net.connections.app",
                    "net.apps.select_policy",
                    "net.apps.path",
                    "net.apps.rates",
                  ].map((k) => (
                    <th className="px-3 py-2 font-medium" key={k}>
                      {t(k)}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {pageItems(visible, page).map((entry) => {
                  const state = statusOf(entry);
                  const next = nextStepOf(entry, state);
                  const current = active(entry);
                  return (
                    <tr
                      key={entry.identityKey}
                      className="cursor-pointer border-t border-border hover:bg-hover"
                      onClick={() => setSelectedKey(entry.identityKey)}
                    >
                      <td className="px-3 py-3">
                        <button
                          className="flex w-full items-center gap-2 text-left"
                          title={entry.label}
                        >
                          <AppIcon
                            identityKey={entry.identityKey}
                            label={entry.label}
                            size={26}
                          />
                          <span className="truncate font-medium">
                            {entry.label}
                          </span>
                        </button>
                      </td>
                      <td className="px-2" onClick={(e) => e.stopPropagation()}>
                        {policyPicker(entry)}
                      </td>
                      <td className="px-3 py-2 text-xs">
                        <div
                          className={cn(
                            "truncate",
                            state.tone === "bad" && "text-error"
                          )}
                          title={
                            state.kind === "system"
                              ? t("net.apps.status.system_route_hint")
                              : state.label
                          }
                        >
                          {!current && state.kind === "system"
                            ? t("net.apps.noConnection")
                            : state.label}
                        </div>
                        {state.oldConnection && (
                          <span>
                            {t("net.apps.status.old_connection", {
                              exit: connectionExit(state.oldConnection),
                            })}
                          </span>
                        )}
                        {state.kind === "failed" && next.action && (
                          <button
                            className="link block"
                            onClick={next.onAction}
                          >
                            {next.action}
                          </button>
                        )}
                        {state.kind === "waiting" && (
                          <div
                            className="truncate text-text-secondary"
                            title={next.hint}
                          >
                            {next.hint}
                          </div>
                        )}
                      </td>
                      <td className="px-3 text-xs tabular-nums text-text-secondary">
                        <div className="flex items-center justify-between gap-1">
                          <span>{rateOf(entry)}</span>
                          <ChevronRight className="size-4 shrink-0" />
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </section>
        <NetworkPager page={page} total={visible.length} onChange={setPage} />
        <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-text-muted">
          <Link className="link" to="/network/processes">
            {t("net.home.processes")} →
          </Link>
          {view.coverage.limitations.length > 0 && (
            <details>
              <summary className="cursor-pointer">
                {t("net.limitations")} ({view.coverage.limitations.length})
              </summary>
              <ul className="mt-1 flex flex-col gap-0.5">
                {view.coverage.limitations.map((item, index) => (
                  <li key={index}>· {localize(item)}</li>
                ))}
              </ul>
            </details>
          )}
        </div>
      </div>

      {selected && (
        <NetworkDrawer
          title={selected.label}
          close={() => setSelectedKey(null)}
        >
          <aside aria-label={selected.label} className="flex flex-col gap-4">
            <div className="flex items-center gap-2">
              <AppIcon
                label={selected.label}
                identityKey={selected.identityKey}
                size={32}
              />
              <div className="min-w-0 flex-1">{policyPicker(selected)}</div>
              {selected.policy && (
                <Button onClick={() => openEdit(selected.policy!)}>
                  {t("net.edit")}
                </Button>
              )}
            </div>
            {!transparentActive && !shared && !conflict && selected.policy && (
              <Notice tone="neutral">
                {t("net.apps.inactive")}{" "}
                <Link
                  className="link"
                  to="/network/takeover?method=transparent"
                >
                  {t("net.apps.toSmart")}
                </Link>
              </Notice>
            )}
            <KeyValue label={t("net.apps.speed")}>{rateOf(selected)}</KeyValue>
            <details className="text-xs text-text-secondary">
              <summary className="cursor-pointer">
                {t("net.tab.processes")}
              </summary>
              {selected.identityKey} · PID{" "}
              {runningPidsOf(selected).join(", ") || "—"}
            </details>
            <InspectorSection title={t("net.apps.details")}>
              <div className="grid min-w-0 grid-cols-2 gap-3 rounded-lg bg-card-secondary p-3 text-[13px]">
                <div className="min-w-0 [overflow-wrap:anywhere]">
                  <p className="mb-1 text-xs text-text-secondary">
                    {t("net.apps.planned_title")}
                  </p>
                  {exitOf(selected)}
                </div>
                <div className="min-w-0 [overflow-wrap:anywhere]">
                  <p className="mb-1 text-xs text-text-secondary">
                    {t("net.apps.actual")}
                  </p>
                  {selectedState?.kind === "two_way" &&
                  !selectedState.connection
                    ? selectedState.label
                    : selectedState?.kind === "two_way" &&
                        selectedState.connection
                      ? connectionExit(selectedState.connection)
                      : selectedState?.oldConnection
                        ? connectionExit(selectedState.oldConnection)
                        : t("net.apps.no_evidence")}
                </div>
              </div>
              {selectedState && (
                <div className="flex flex-wrap items-center gap-2">
                  <Tag tone={selectedState.tone}>
                    <span className="whitespace-normal [overflow-wrap:anywhere]">
                      {selectedState.label}
                    </span>
                  </Tag>
                  <span className="text-xs leading-5 text-text-secondary">
                    {nextStepOf(selected, selectedState).hint}
                  </span>
                </div>
              )}
              <div className="flex flex-wrap gap-3 text-xs">
                <Link
                  className="link"
                  to={`/network/connections?app=${encodeURIComponent(selected.identityKey)}`}
                >
                  {t("net.apps.next.connections")} →
                </Link>
                <Link
                  className="link"
                  to={`/network/processes?app=${encodeURIComponent(selected.identityKey)}`}
                >
                  {t("net.tab.processes")} →
                </Link>
                <Link className="link" to="/network/takeover">
                  {t("net.tab.takeover")} →
                </Link>
              </div>
              <KeyValue label={t("net.apps.ingress")} mono>
                {selected.policy
                  ? shared || conflict
                    ? (overview.gateway.listen ?? "—")
                    : (selected.policyView?.listen ??
                      selected.policyView?.planned_listen ??
                      "—")
                  : "—"}
              </KeyValue>
              {!selected.policy &&
                !selected.observed?.active_exits?.length &&
                selected.observed &&
                selected.observed.connections > 0 && (
                  <Notice tone="neutral">
                    {t("net.apps.system_route_note")}
                  </Notice>
                )}
              {(selected.policyView?.active_connections ?? 0) > 0 &&
                selected.policy && (
                  <div>
                    <Button
                      kind="ghost"
                      busy={submit.busy}
                      onClick={() =>
                        void submit
                          .run(
                            () =>
                              networkApi.disconnectAppConnections(
                                selected.policy!.identity_key
                              ),
                            t("net.apps.disconnect_all_done")
                          )
                          .then((ok) => {
                            if (ok) refresh();
                          })
                      }
                    >
                      {t("net.apps.disconnect_all")}
                    </Button>
                  </div>
                )}
              <KeyValue label={t("net.connections.bytes")}>
                ↑ {formatBytes(selected.observed?.upload_bytes ?? 0)} · ↓{" "}
                {formatBytes(selected.observed?.download_bytes ?? 0)}
              </KeyValue>
              <KeyValue label={t("net.processes.connections")}>
                {t("net.apps.conn_count", {
                  n:
                    selected.policyView?.active_connections ??
                    selected.observed?.active_connections ??
                    0,
                })}
                {selected.policyView
                  ? ` · ${t("net.apps.accepted", {
                      n: selected.policyView.accepted,
                    })}`
                  : ""}
              </KeyValue>
            </InspectorSection>

            {selectedState?.connection && (
              <InspectorSection title={t("net.apps.verified_title")}>
                {selectedState.kind === "two_way" && (
                  <KeyValue label={t("net.apps.exit_label")}>
                    {connectionExit(selectedState.connection)}
                  </KeyValue>
                )}
                <KeyValue label={t("net.connections.target")} mono>
                  {selectedState.connection.domain ??
                    selectedState.connection.target_host}
                  :{selectedState.connection.target_port}
                </KeyValue>
                <KeyValue label={t("net.connections.rule")}>
                  {selectedState.connection.rule_label ?? "—"}
                </KeyValue>
                <KeyValue label={t("net.connections.state")}>
                  {t(
                    `net.connections.status.${selectedState.connection.status}`,
                    selectedState.connection.status
                  )}
                  {" · "}
                  {formatTime(selectedState.connection.started_at_ms)}
                </KeyValue>
                <KeyValue label={t("net.connections.bytes")}>
                  ↑ {formatBytes(selectedState.connection.upload_bytes)} · ↓{" "}
                  {formatBytes(selectedState.connection.download_bytes)}
                </KeyValue>
                {selectedState.connection.failure_category && (
                  <Notice tone="bad">
                    {localize(
                      selectedState.connection.failure_message ??
                        selectedState.connection.failure_category
                    )}
                  </Notice>
                )}
              </InspectorSection>
            )}

            {earlierTraffic && (
              <KeyValue label={t("net.apps.earlier_traffic")}>
                {connectionExit(earlierTraffic)} ·{" "}
                {formatTime(earlierTraffic.started_at_ms)}
              </KeyValue>
            )}

            {selectedState?.oldConnection && (
              <InspectorSection title={t("net.apps.verified_title")}>
                <KeyValue label={t("net.apps.exit_label")}>
                  {connectionExit(selectedState.oldConnection)}
                </KeyValue>
                <KeyValue label={t("net.connections.target")} mono>
                  {selectedState.oldConnection.domain ??
                    selectedState.oldConnection.target_host}
                  :{selectedState.oldConnection.target_port}
                </KeyValue>
                <Notice tone="neutral">
                  {t("net.apps.connection_before_policy")}
                </Notice>
              </InspectorSection>
            )}

            {selected.policy && selected.policyView ? (
              <>
                <InspectorSection
                  title={t("net.apps.select_policy")}
                  action={
                    <div className="flex gap-1.5">
                      <Button
                        kind="ghost"
                        onClick={() =>
                          setPendingDelete(selected.policyView ?? null)
                        }
                      >
                        {t("net.delete")}
                      </Button>
                    </div>
                  }
                >
                  <div className="text-[13px] font-medium">
                    {t(`net.apps.mode.${selected.policy.mode}`)}
                  </div>
                  <p className="text-xs text-text-secondary">
                    {t(`net.apps.desc.${selected.policy.mode}`)}
                  </p>
                  {selected.policyView.quota.quota_bytes != null && (
                    <div className="flex flex-col gap-1">
                      <div className="flex flex-wrap items-center gap-2 text-xs text-text-secondary">
                        <span>
                          {t("net.apps.quota_progress", {
                            used: formatBytes(
                              selected.policyView.quota.used_bytes
                            ),
                            total: formatBytes(
                              selected.policyView.quota.quota_bytes
                            ),
                          })}
                        </span>
                        {(selected.policyView.quota.exceeded ||
                          selected.policyView.status === "quota_exceeded") && (
                          <Button
                            busy={submit.busy}
                            onClick={() => resetQuota(selected.policy!.id)}
                          >
                            {t("net.apps.reset_quota")}
                          </Button>
                        )}
                      </div>
                      <div className="h-1.5 overflow-hidden rounded-full bg-hover">
                        <div
                          className={
                            selected.policyView.quota.exceeded
                              ? "h-full bg-error"
                              : "h-full bg-accent"
                          }
                          style={{
                            width: `${Math.min(100, (selected.policyView.quota.used_bytes / selected.policyView.quota.quota_bytes) * 100)}%`,
                          }}
                        />
                      </div>
                    </div>
                  )}
                  {(selected.policyView.upload_limit_kbps ||
                    selected.policyView.download_limit_kbps ||
                    selected.policyView.max_connections) && (
                    <div className="text-xs text-text-secondary">
                      {selected.policyView.upload_limit_kbps
                        ? `↑ ${selected.policyView.upload_limit_kbps} KB/s `
                        : ""}
                      {selected.policyView.download_limit_kbps
                        ? `↓ ${selected.policyView.download_limit_kbps} KB/s `
                        : ""}
                      {selected.policyView.max_connections
                        ? `${t("net.apps.max_connections")} ${selected.policyView.max_connections}`
                        : ""}
                    </div>
                  )}
                </InspectorSection>

                <InspectorSection
                  title={
                    transparentActive
                      ? t("net.apps.guide_title_transparent")
                      : shared || conflict
                        ? t("net.apps.ingress")
                        : t("net.apps.guide_title")
                  }
                >
                  {transparentActive ? (
                    <>
                      <p className="text-xs text-text-secondary">
                        {t("net.apps.guide_body_transparent", {
                          mode: t(
                            `net.apps.mode.${selected.policy?.mode ?? "default"}`
                          ),
                        })}
                      </p>
                      <Notice tone="neutral">
                        {t("net.apps.guide_limit_transparent")}
                      </Notice>
                    </>
                  ) : shared || conflict ? (
                    <Notice tone={conflict ? "warn" : "neutral"}>
                      {sharedHint}
                    </Notice>
                  ) : selected.policyView.launch_env ? (
                    <div className="flex items-start gap-2">
                      <pre className="min-w-0 flex-1 overflow-x-auto rounded-md bg-card-secondary p-2 font-mono text-[11px] leading-4">
                        {selected.policyView.launch_env}
                      </pre>
                      <CopyAction
                        text={selected.policyView.launch_env}
                        label={t("net.settings.copy_env")}
                        iconOnly
                      />
                    </div>
                  ) : (
                    <Notice tone="neutral">
                      {t("net.apps.guide_env_missing")}
                    </Notice>
                  )}
                  {!transparentActive && !shared && !conflict && (
                    <>
                      {selectedPids.length > 0 ? (
                        <Notice tone="warn">
                          {t("net.apps.guide_running", {
                            pids: selectedPids.join(", "),
                            port: selectedPort,
                          })}
                        </Notice>
                      ) : (
                        <Notice tone="neutral">
                          {t("net.apps.guide_not_running", {
                            port: selectedPort,
                          })}
                        </Notice>
                      )}
                      <ol className="flex list-decimal flex-col gap-1 pl-4 text-xs text-text-secondary">
                        <li>
                          {t("net.apps.guide_step1", {
                            port: selectedPort,
                          })}
                        </li>
                        <li>{t("net.apps.guide_step2")}</li>
                      </ol>
                      <Notice tone="warn">{t("net.apps.guide_limit")}</Notice>
                    </>
                  )}
                  {!transparentActive &&
                    selectedPids.length > 0 &&
                    selected.policy?.enabled &&
                    (selected.identityKey.startsWith("bundle:") ||
                      selected.identityKey.startsWith("path:")) && (
                      <div>
                        <Button
                          onClick={() => {
                            const policy = selected.policy;
                            if (!policy) return;
                            ask({
                              title: t("net.apps.restart_confirm_title", {
                                app: selected.label,
                              }),
                              confirmLabel: t(
                                "net.apps.restart_confirm_action"
                              ),
                              danger: true,
                              body: t("net.apps.restart_confirm_body", {
                                app: selected.label,
                                pids: selectedPids.join(", "),
                              }),
                              run: async () => {
                                await networkApi.restartApp(policy.id);
                                toast(
                                  "success",
                                  t("net.apps.restart_done", {
                                    app: selected.label,
                                  })
                                );
                                void res.refreshSilent();
                              },
                            });
                          }}
                        >
                          {t("net.apps.restart_app")}
                        </Button>
                      </div>
                    )}
                </InspectorSection>
              </>
            ) : (
              <InspectorSection title={t("net.apps.no_policy_title")}>
                <p className="text-xs text-text-secondary">
                  {t("net.apps.no_policy_body", { port: globalPort })}
                </p>
                <Button
                  kind="primary"
                  onClick={() => {
                    setFormError(null);
                    setPickerQuery("");
                    setPickerPage(1);
                    setForm(
                      newPolicyForm(selected.identityKey, selected.label)
                    );
                  }}
                >
                  {t("net.apps.add_policy")}
                </Button>
              </InspectorSection>
            )}
          </aside>
        </NetworkDrawer>
      )}

      <Dialog
        open={form !== null}
        title={
          form?.id &&
          profile.app_policies.some((policy) => policy.id === form.id)
            ? t("net.edit")
            : t("net.apps.add_policy")
        }
        wide
        onClose={() => !submit.busy && setForm(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setForm(null)}>{t("net.cancel")}</Button>
            <Button
              kind="primary"
              busy={submit.busy}
              onClick={() => void savePolicy()}
            >
              {t("net.save")}
            </Button>
          </>
        }
      >
        {form && (
          <>
            {!profile.app_policies.some((policy) => policy.id === form.id) && (
              <div className="flex flex-col gap-2">
                <div className="flex items-center gap-2">
                  <span className="text-[13px] text-text-secondary">
                    {t("net.apps.pick_app")}
                  </span>
                  <div className="relative min-w-0 flex-1">
                    <Search className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-text-muted" />
                    <input
                      aria-label={t("net.apps.pick_search")}
                      className="form-input h-8 w-full py-1 pl-7! text-xs"
                      placeholder={t("net.apps.pick_search")}
                      value={pickerQuery}
                      onChange={(event) => {
                        setPickerQuery(event.target.value);
                        setPickerPage(1);
                      }}
                    />
                  </div>
                </div>
                <div
                  key={pickerPage}
                  className="surface-scroll flex max-h-[140px] flex-col divide-y divide-border overflow-y-auto rounded-md border border-border"
                >
                  {pickerEntries.length === 0 ? (
                    <div className="px-3 py-3 text-center text-xs text-text-muted">
                      {t("net.apps.no_match")}
                    </div>
                  ) : (
                    pageItems(pickerEntries, pickerPage).map((item) => {
                      const parsed = parseIdentity(item.key);
                      const current =
                        form.identityRest === parsed.rest &&
                        form.identityKind === parsed.kind;
                      return (
                        <button
                          key={item.key}
                          type="button"
                          onClick={() =>
                            setForm({
                              ...form,
                              identityKind: parsed.kind,
                              identityRest: parsed.rest,
                              label: item.label,
                            })
                          }
                          className={`flex items-center gap-2 px-2.5 py-1.5 text-left text-xs hover:bg-hover ${
                            current ? "bg-selected" : ""
                          }`}
                        >
                          <AppIcon
                            identityKey={item.key}
                            label={item.label}
                            size={20}
                          />
                          <span className="min-w-0 flex-1 truncate font-medium">
                            {item.label}
                          </span>
                          <span className="text-[10px] text-text-muted">
                            {item.source}
                          </span>
                        </button>
                      );
                    })
                  )}
                </div>
                <NetworkPager
                  page={pickerPage}
                  total={pickerEntries.length}
                  onChange={setPickerPage}
                />
              </div>
            )}
            <details className="space-y-2 text-[13px]">
              <summary className="cursor-pointer">
                {t("net.apps.identity_more")}
              </summary>{" "}
              <Field
                label={t("net.apps.identity")}
                hint={t("net.apps.identity_hint")}
              >
                {({ id }) => (
                  <select
                    id={id}
                    className="form-input w-[130px]"
                    value={form.identityKind}
                    onChange={(e) =>
                      setForm({ ...form, identityKind: e.target.value })
                    }
                  >
                    {IDENTITY_KINDS.map((kind) => (
                      <option key={kind} value={kind}>
                        {kind}:
                      </option>
                    ))}
                  </select>
                )}
              </Field>
              <Field
                label={t("net.apps.identity_value")}
                hint={
                  form.identityKind === "name"
                    ? t("net.apps.identity_weak")
                    : undefined
                }
              >
                {({ id }) => (
                  <div className="flex min-w-0 flex-1 gap-2">
                    <input
                      id={id}
                      className="form-input min-w-0 flex-1 font-mono text-xs"
                      placeholder="com.example.app / /Applications/App.app/..."
                      value={form.identityRest}
                      onChange={(e) =>
                        setForm({ ...form, identityRest: e.target.value })
                      }
                    />
                  </div>
                )}
              </Field>
              <Field label={t("net.apps.label")}>
                {({ id }) => (
                  <input
                    id={id}
                    className="form-input"
                    value={form.label}
                    onChange={(e) =>
                      setForm({ ...form, label: e.target.value })
                    }
                  />
                )}
              </Field>
            </details>{" "}
            <Field
              label={t("net.apps.mode")}
              hint={t(`net.apps.desc.${form.mode}`)}
            >
              {({ id }) => (
                <select
                  id={id}
                  className="form-input"
                  value={form.mode}
                  onChange={(e) =>
                    setForm({ ...form, mode: e.target.value as AppPolicyMode })
                  }
                >
                  {MODES.filter(
                    (mode) => mode !== "smart" || form.mode === "smart"
                  ).map((mode) => (
                    <option key={mode} value={mode}>
                      {t(`net.apps.mode.${mode}`)}
                    </option>
                  ))}
                </select>
              )}
            </Field>
            {(form.mode === "fixed" || form.mode === "custom") && (
              <Field label={t("net.apps.target")}>
                {() => (
                  <div className="min-w-0 flex-1">
                    <TargetSelect
                      label={t("net.apps.target")}
                      value={form.target}
                      nodes={nodes}
                      groups={groups}
                      allowReject={form.mode === "custom"}
                      placeholder={t("net.apps.target_placeholder")}
                      onChange={(target) => setForm({ ...form, target })}
                    />
                  </div>
                )}
              </Field>
            )}
            {form.mode === "custom" && (
              <>
                <div className="flex flex-col gap-1.5">
                  <span className="text-text-secondary">
                    {t("net.apps.rules")}
                  </span>
                  <RuleEditor
                    rules={form.rules}
                    onChange={(rules) => setForm({ ...form, rules })}
                    nodes={nodes}
                    groups={groups}
                    ruleSets={profile.rule_sets}
                  />
                </div>
                <Field
                  label={t("net.rules.target")}
                  hint={t("net.rules.default_rule")}
                >
                  {() => (
                    <div className="flex min-w-0 flex-1 items-center gap-2">
                      <input
                        type="checkbox"
                        aria-label={t("net.rules.target")}
                        checked={form.routeAfter !== null}
                        onChange={(e) =>
                          setForm({
                            ...form,
                            routeAfter: e.target.checked
                              ? { kind: "direct" }
                              : null,
                          })
                        }
                      />
                      <div className="min-w-0 flex-1">
                        <TargetSelect
                          label={t("net.rules.target")}
                          value={form.routeAfter}
                          nodes={nodes}
                          groups={groups}
                          onChange={(target) =>
                            setForm({ ...form, routeAfter: target })
                          }
                        />
                      </div>
                    </div>
                  )}
                </Field>
              </>
            )}
            <details className="rounded-md border border-border px-3 py-2">
              <summary className="cursor-pointer text-xs text-text-secondary">
                {t("net.apps.limits_advanced")}
              </summary>
              <div className="mt-2 grid grid-cols-2 gap-3">
                <Field label={t("net.apps.upload_limit")}>
                  {({ id }) => (
                    <input
                      id={id}
                      className="form-input"
                      inputMode="numeric"
                      value={form.upload}
                      onChange={(e) =>
                        setForm({ ...form, upload: e.target.value })
                      }
                    />
                  )}
                </Field>
                <Field label={t("net.apps.download_limit")}>
                  {({ id }) => (
                    <input
                      id={id}
                      className="form-input"
                      inputMode="numeric"
                      value={form.download}
                      onChange={(e) =>
                        setForm({ ...form, download: e.target.value })
                      }
                    />
                  )}
                </Field>
                <Field label={t("net.apps.max_connections")}>
                  {({ id }) => (
                    <input
                      id={id}
                      className="form-input"
                      inputMode="numeric"
                      value={form.maxConnections}
                      onChange={(e) =>
                        setForm({ ...form, maxConnections: e.target.value })
                      }
                    />
                  )}
                </Field>
                <Field label={t("net.apps.quota")}>
                  {({ id }) => (
                    <input
                      id={id}
                      className="form-input"
                      inputMode="decimal"
                      value={form.quotaMb}
                      onChange={(e) =>
                        setForm({ ...form, quotaMb: e.target.value })
                      }
                    />
                  )}
                </Field>
                <Field label={t("net.apps.quota_period")}>
                  {({ id }) => (
                    <select
                      id={id}
                      className="form-input"
                      value={form.quotaPeriod}
                      onChange={(e) =>
                        setForm({
                          ...form,
                          quotaPeriod: e.target.value as "daily" | "monthly",
                        })
                      }
                    >
                      <option value="daily">{t("net.apps.quota_daily")}</option>
                      <option value="monthly">
                        {t("net.apps.quota_monthly")}
                      </option>
                    </select>
                  )}
                </Field>
              </div>
            </details>
            <div className="flex items-center gap-2">
              <Switch
                label={t("net.enabled")}
                checked={form.enabled}
                onChange={(checked) => setForm({ ...form, enabled: checked })}
              />
              <span>{t("net.enabled")}</span>
            </div>
            {formError && <Notice tone="bad">{formError}</Notice>}
          </>
        )}
      </Dialog>

      <Dialog
        open={pendingDelete !== null}
        title={t("net.apps.delete_policy")}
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
              onClick={() => void removePolicy()}
            >
              {t("net.delete")}
            </Button>
          </>
        }
      >
        <p>{pendingDelete?.label}</p>
      </Dialog>
    </div>
  );
}
