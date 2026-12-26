import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { Search } from "lucide-react";
import { CopyAction } from "@/components/common/CopyAction";
import {
  Button,
  Dialog,
  Field,
  Inspector,
  InspectorSection,
  LoadFailed,
  Loading,
  Notice,
  Segmented,
  Switch,
  Tag,
  type Tone,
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
    mode: "smart",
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
    networkApi.installedApps().catch(() => [] as InstalledApp[]),
    networkApi.processesView(),
    networkApi.transparentStatus(),
  ]).then(([view, profile, overview, installed, processes, transparent]) => ({
    view,
    profile,
    overview,
    installed,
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
  const submit = useSubmit();
  const [searchParams, setSearchParams] = useSearchParams();
  const linkedApp = searchParams.get("app");
  const [query, setQuery] = useState(() => searchParams.get("q") ?? "");
  const [filter, setFilter] = useState<
    "active" | "running" | "policies" | "all"
  >(linkedApp ? "all" : "active");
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
    const { view, profile, installed } = res.data;
    const map = new Map<string, CatalogEntry>();
    const ensure = (key: string, label: string): CatalogEntry => {
      let entry = map.get(key);
      if (!entry) {
        entry = { identityKey: key, label };
        map.set(key, entry);
      }
      return entry;
    };
    for (const app of installed) {
      const entry = ensure(app.identity_key, app.label);
      entry.installed = app;
      if (!entry.policy && !entry.observed) entry.label = app.label;
    }
    for (const observed of view.observed_apps) {
      const entry = ensure(observed.app_key, observed.label);
      entry.observed = observed;
      if (!entry.policy) entry.label = observed.label;
    }
    for (const policy of profile.app_policies) {
      const viewPolicy = view.policies.find((item) => item.id === policy.id);
      const entry = ensure(policy.identity_key, policy.label);
      entry.policy = policy;
      entry.policyView = viewPolicy;
      entry.label = policy.label;
    }
    return [...map.values()];
  }, [res.data]);

  const pickerEntries = useMemo(() => {
    if (!form) return [];
    const seen = new Set<string>();
    const installedList = res.data?.installed ?? [];
    const list: { key: string; label: string; kind: string; source: string }[] =
      [];
    for (const entry of catalog) {
      if (!entry.installed && !entry.observed) continue;
      const parsed = parseIdentity(entry.identityKey);
      seen.add(entry.identityKey);
      list.push({
        key: entry.identityKey,
        label: entry.label,
        kind: parsed.kind,
        source:
          entry.installed && entry.observed
            ? `${t("net.apps.tag_installed")} · ${t("net.apps.tag_observed")}`
            : entry.installed
              ? t("net.apps.tag_installed")
              : t("net.apps.tag_observed"),
      });
    }
    for (const item of installedList) {
      if (seen.has(item.identity_key)) continue;
      seen.add(item.identity_key);
      const parsed = parseIdentity(item.identity_key);
      list.push({
        key: item.identity_key,
        label: item.label,
        kind: parsed.kind,
        source: t("net.apps.tag_installed"),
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
  }, [catalog, form, pickerQuery, res.data?.installed, t]);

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
  const nodes = configNodes(profile.nodes);
  const groups = configGroups(profile.groups);
  const refresh = () => void res.refreshSilent();
  const running = overview.gateway.state === "running";

  const visible = catalog
    .filter((entry) => {
      if (linkedApp !== null && entry.identityKey !== linkedApp) return false;
      if (filter === "active") {
        return Boolean(entry.policy || entry.observed);
      }
      if (filter === "running") {
        return runningPidsOf(entry).length > 0;
      }
      if (filter === "policies") {
        return Boolean(entry.policy);
      }
      return Boolean(entry.policy || entry.observed || entry.installed);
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
    setForm(newPolicyForm());
  };

  const openEdit = (policy: AppPolicy) => {
    setFormError(null);
    setForm(policyToForm(policy));
  };

  const savePolicy = async () => {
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

  const quickModeChange = async (entry: CatalogEntry, mode: AppPolicyMode) => {
    if (mode === "fixed" || mode === "custom") {
      const existing = entry.policy;
      setFormError(null);
      setPickerQuery("");
      setForm(
        existing
          ? { ...policyToForm(existing), mode }
          : { ...newPolicyForm(entry.identityKey, entry.label), mode }
      );
      return;
    }
    const existing = entry.policy;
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
      target: null,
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
      setSelectedKey(entry.identityKey);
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

  return (
    <div className="mx-auto flex min-h-0 w-full flex-1 gap-0 [&>.inspector]:w-[42%] [&>.inspector]:min-w-[352px] [&>.inspector]:max-w-[560px]">
      <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-3">
        {res.error && <Notice tone="warn">{res.error}</Notice>}
        <details className="rounded-[10px] border border-border bg-card px-3.5 py-2.5 text-[13px]">
          <summary className="cursor-pointer select-none text-text-secondary">
            {transparentActive
              ? t("net.apps.scope_short_transparent")
              : t("net.apps.scope_short")}
          </summary>
          <div className="mt-2 flex flex-col gap-1.5 text-xs text-text-secondary">
            <p className="font-medium text-text-primary">
              {transparentActive
                ? t("net.apps.why_transparent_title")
                : t("net.apps.why_not_all")}
            </p>
            <p>
              {transparentActive
                ? t("net.apps.why_detail_transparent")
                : t("net.apps.why_detail")}
            </p>
          </div>
        </details>

        {linkedApp !== null && (
          <div className="flex items-center gap-2 text-xs">
            <span className="truncate rounded-md bg-selected px-2 py-1.5">
              {linkedApp}
            </span>
            <Button
              kind="ghost"
              onClick={() => {
                setSearchParams({}, { replace: true });
                setSelectedKey(null);
              }}
            >
              {t("net.filter.clear")}
            </Button>
          </div>
        )}
        <div className="flex flex-wrap items-center gap-2">
          <Segmented
            label={t("net.apps.filter_active")}
            value={filter}
            options={[
              ["active", t("net.apps.filter_active")],
              ["running", t("net.apps.filter_running")],
              ["policies", t("net.apps.filter_policies")],
              ["all", t("net.apps.filter_all")],
            ]}
            onChange={setFilter}
          />
          <div className="relative">
            <Search className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-text-muted" />
            <input
              aria-label={t("net.search")}
              className="form-input h-8 w-[240px] py-1 pl-7! text-xs"
              placeholder={t("net.apps.search_app")}
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
          </div>
          <span className="flex-1" />
          <Button onClick={openCreate}>{t("net.apps.add_policy")}</Button>
        </div>

        <section className="flex min-h-0 flex-1 flex-col rounded-[12px] border border-border bg-card">
          <div className="flex flex-none items-center gap-2 border-b border-border px-4 py-2.5">
            <h2 className="text-sm font-semibold">{t("net.apps.policies")}</h2>
            <span className="text-xs text-text-muted">
              {visible.length} / {catalog.length}
            </span>
            <span className="flex-1" />
            <span className="text-xs text-text-muted">
              {t("net.apps.mode_help")}
            </span>
          </div>
          {visible.length === 0 ? (
            <Empty>{t("net.apps.no_policies")}</Empty>
          ) : (
            <div className="surface-scroll min-h-0 flex-1 overflow-y-auto">
              <table
                className={cn(
                  "w-full border-collapse text-left text-[13px]",
                  selected
                    ? "@min-[941px]/main:[&_tr>*:nth-child(n+3)]:hidden"
                    : "min-w-[540px]"
                )}
              >
                <thead className="sticky top-0 z-[1] bg-card shadow-hairline">
                  <tr className="text-xs text-text-secondary">
                    <th className="px-4 py-2 font-medium">
                      {t("net.connections.app")}
                    </th>
                    <th className="px-2 py-2 font-medium">
                      {t("net.apps.select_policy")}
                    </th>
                    <th className="px-2 py-2 font-medium">
                      {t("net.apps.col.state")}
                    </th>
                    <th className="px-2 py-2 font-medium">
                      {t("net.apps.col.next")}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {visible.map((entry) => {
                    const status = statusOf(entry);
                    const next = nextStepOf(entry, status);
                    const connectionsTo = `/network/connections?app=${encodeURIComponent(entry.identityKey)}`;
                    return (
                      <tr
                        key={entry.identityKey}
                        className={`cursor-pointer border-t border-border align-middle hover:bg-hover ${
                          selectedKey === entry.identityKey ? "bg-selected" : ""
                        }`}
                        onClick={() => setSelectedKey(entry.identityKey)}
                      >
                        <td className="max-w-[240px] px-3 py-2">
                          <div className="flex items-center gap-2.5">
                            <AppIcon
                              identityKey={entry.identityKey}
                              label={entry.label}
                              size={26}
                            />
                            <div className="min-w-0">
                              <div className="truncate font-medium">
                                {entry.label}
                              </div>
                              <div
                                className="truncate font-mono text-[11px] text-text-muted"
                                title={entry.identityKey}
                              >
                                {entry.identityKey}
                              </div>
                            </div>
                          </div>
                        </td>
                        <td
                          className="w-[136px] px-2 py-2"
                          onClick={(event) => event.stopPropagation()}
                        >
                          <select
                            aria-label={t("net.apps.select_policy")}
                            className="form-input h-7 w-[128px] py-0.5 text-xs"
                            value={entry.policy?.mode ?? "default"}
                            disabled={submit.busy}
                            onChange={(event) =>
                              void quickModeChange(
                                entry,
                                event.target.value as AppPolicyMode
                              )
                            }
                          >
                            {MODES.map((mode) => (
                              <option key={mode} value={mode}>
                                {t(`net.apps.mode.${mode}`)}
                              </option>
                            ))}
                          </select>
                        </td>
                        <td className="max-w-[190px] px-2 py-2">
                          <Tag tone={status.tone}>
                            <span className="whitespace-normal [overflow-wrap:anywhere]">
                              {status.label}
                            </span>
                          </Tag>
                          {status.oldConnection && (
                            <div
                              className="mt-1 text-[11px] text-text-muted"
                              title={t("net.apps.status.old_connection_hint")}
                            >
                              {t("net.apps.status.old_connection", {
                                exit: connectionExit(status.oldConnection),
                              })}
                            </div>
                          )}
                        </td>
                        <td
                          className="min-w-[140px] px-2 py-2 text-xs"
                          onClick={(event) => event.stopPropagation()}
                        >
                          <div className="flex flex-col items-start gap-1">
                            {(status.kind === "failed" ||
                              status.kind === "waiting" ||
                              status.kind === "saved") && (
                              <span
                                className={cn(
                                  "text-text-secondary [overflow-wrap:anywhere]",
                                  status.kind === "failed" && "text-error"
                                )}
                              >
                                {next.hint}
                              </span>
                            )}
                            <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                              {next.action && next.onAction && (
                                <Button kind="ghost" onClick={next.onAction}>
                                  {next.action}
                                </Button>
                              )}
                              <Link
                                to={connectionsTo}
                                className="link text-xs"
                                onClick={(event) => event.stopPropagation()}
                              >
                                {t("net.apps.next.connections")} →
                              </Link>
                              <Link
                                to={`/network/processes?app=${encodeURIComponent(entry.identityKey)}`}
                                className="link text-xs"
                                onClick={(event) => event.stopPropagation()}
                              >
                                {t("net.tab.processes")} →
                              </Link>
                            </div>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </section>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-text-muted">
          <span>
            {view.coverage.source} · {view.coverage.process_count}{" "}
            {t("net.tab.processes")} · {view.coverage.connection_count}{" "}
            {t("net.tab.connections")}
          </span>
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
        <Inspector
          title={selected.label}
          subtitle={
            <span className="block truncate" title={selected.identityKey}>
              {selected.identityKey}
            </span>
          }
          actions={
            selected.policy ? (
              <Button kind="ghost" onClick={() => openEdit(selected.policy!)}>
                {t("net.edit")}
              </Button>
            ) : undefined
          }
          onClose={() => setSelectedKey(null)}
        >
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
                {selectedState?.kind === "two_way" && selectedState.connection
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
                ? (selected.policyView?.listen ??
                  selected.policyView?.planned_listen ??
                  "—")
                : "—"}
            </KeyValue>
            {!selected.policy &&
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
                {!transparentActive && (
                  <>
                    {(() => {
                      const pids = runningPidsOf(selected);
                      const listen =
                        selected.policyView?.listen ??
                        selected.policyView?.planned_listen ??
                        "—";
                      const port = listen.replace(/^.*:/, "");
                      return pids.length > 0 ? (
                        <Notice tone="warn">
                          {t("net.apps.guide_running", {
                            pids: pids.join(", "),
                            port,
                          })}
                        </Notice>
                      ) : (
                        <Notice tone="neutral">
                          {t("net.apps.guide_not_running", { port })}
                        </Notice>
                      );
                    })()}
                    <ol className="flex list-decimal flex-col gap-1 pl-4 text-xs text-text-secondary">
                      <li>
                        {t("net.apps.guide_step1", {
                          port: (
                            selected.policyView.listen ??
                            selected.policyView.planned_listen ??
                            "—"
                          ).replace(/^.*:/, ""),
                        })}
                      </li>
                      <li>{t("net.apps.guide_step2")}</li>
                    </ol>
                    <Notice tone="warn">{t("net.apps.guide_limit")}</Notice>
                  </>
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
                  setForm(newPolicyForm(selected.identityKey, selected.label));
                }}
              >
                {t("net.apps.add_policy")}
              </Button>
            </InspectorSection>
          )}
        </Inspector>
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
                      onChange={(event) => setPickerQuery(event.target.value)}
                    />
                  </div>
                </div>
                <div className="surface-scroll flex max-h-[140px] flex-col divide-y divide-border overflow-y-auto rounded-md border border-border">
                  {pickerEntries.length === 0 ? (
                    <div className="px-3 py-3 text-center text-xs text-text-muted">
                      {t("net.apps.no_match")}
                    </div>
                  ) : (
                    pickerEntries.slice(0, 80).map((item) => {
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
                          <span className="hidden max-w-[180px] truncate font-mono text-[10px] text-text-muted sm:inline">
                            {item.key}
                          </span>
                          <span className="text-[10px] text-text-muted">
                            {item.source}
                          </span>
                        </button>
                      );
                    })
                  )}
                </div>
              </div>
            )}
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
                  onChange={(e) => setForm({ ...form, label: e.target.value })}
                />
              )}
            </Field>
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
                  {MODES.map((mode) => (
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
