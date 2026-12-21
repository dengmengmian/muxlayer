import { useMemo, useState } from "react";
import { useSearchParams } from "react-router-dom";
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
import type {
  AppPolicy,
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
  ]).then(([view, profile, overview, installed]) => ({
    view,
    profile,
    overview,
    installed,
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
  const [searchParams] = useSearchParams();
  const [query, setQuery] = useState(() => searchParams.get("q") ?? "");
  const [filter, setFilter] = useState<"active" | "all">("active");
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [form, setForm] = useState<PolicyForm | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [pickerQuery, setPickerQuery] = useState("");
  const [pendingDelete, setPendingDelete] = useState<AppPolicyView | null>(
    null
  );
  useNetworkChanged(() => void res.refreshSilent());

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
  const { view, profile, overview } = res.data;
  const nodes = configNodes(profile.nodes);
  const groups = configGroups(profile.groups);
  const refresh = () => void res.refreshSilent();
  const running = overview.gateway.state === "running";

  const visible = catalog
    .filter((entry) => {
      if (filter === "active") {
        return Boolean(entry.policy || entry.observed);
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

  const statusOf = (entry: CatalogEntry): { tone: Tone; text: string } => {
    const policy = entry.policy;
    const policyView = entry.policyView;
    if (!policy || !policyView) {
      return { tone: "neutral", text: t("net.apps.status.not_set") };
    }
    if (!policy.enabled) {
      return { tone: "neutral", text: t("net.apps.status.disabled") };
    }
    if (policyView.quota.exceeded || policyView.status === "quota_exceeded") {
      return { tone: "bad", text: t("net.apps.status.quota_exceeded") };
    }
    if (!running) {
      return { tone: "neutral", text: t("net.apps.status.offline") };
    }
    if (policyView.status === "unavailable") {
      return { tone: "bad", text: t("net.apps.status.unavailable") };
    }
    if (policy.mode === "block") {
      return { tone: "wait", text: t("net.apps.status.blocking") };
    }
    if (policyView.status === "active" || policyView.active_connections > 0) {
      return {
        tone: "live",
        text: t("net.apps.status.controlled", {
          n: policyView.active_connections,
        }),
      };
    }
    return { tone: "wait", text: t("net.apps.status.ready") };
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
    <div className="mx-auto flex min-h-0 w-full max-w-[1120px] flex-1 gap-0">
      <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-3">
        {res.error && <Notice tone="warn">{res.error}</Notice>}
        <details className="rounded-[10px] border border-border bg-card px-3.5 py-2.5 text-[13px]">
          <summary className="cursor-pointer select-none text-text-secondary">
            {t("net.apps.scope_short")}
          </summary>
          <div className="mt-2 flex flex-col gap-1.5 text-xs text-text-secondary">
            <p className="font-medium text-text-primary">
              {t("net.apps.why_not_all")}
            </p>
            <p>{t("net.apps.why_detail")}</p>
          </div>
        </details>

        <div className="flex flex-wrap items-center gap-2">
          <Segmented
            label={t("net.apps.filter_active")}
            value={filter}
            options={[
              ["active", t("net.apps.filter_active")],
              ["all", t("net.apps.filter_all")],
            ]}
            onChange={setFilter}
          />
          <div className="relative">
            <Search className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-text-muted" />
            <input
              aria-label={t("net.search")}
              className="form-input h-8 w-[240px] py-1 pl-7 text-xs"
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
              <table className="w-full min-w-[760px] border-collapse text-left text-[13px]">
                <thead className="sticky top-0 z-[1] bg-card shadow-hairline">
                  <tr className="text-xs text-text-secondary">
                    <th className="px-4 py-2 font-medium">
                      {t("net.connections.app")}
                    </th>
                    <th className="px-2 py-2 font-medium">
                      {t("net.apps.select_policy")}
                    </th>
                    <th className="px-2 py-2 font-medium">
                      {t("net.apps.exit_label")}
                    </th>
                    <th className="px-2 py-2 font-medium">
                      {t("net.proxy.status")}
                    </th>
                    <th className="px-2 py-2 text-right font-medium">
                      {t("net.connections.bytes")}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {visible.map((entry) => {
                    const status = statusOf(entry);
                    const ingress =
                      entry.policyView?.listen ??
                      entry.policyView?.planned_listen;
                    const activeConns =
                      entry.policyView?.active_connections ??
                      entry.observed?.active_connections ??
                      0;
                    return (
                      <tr
                        key={entry.identityKey}
                        className={`cursor-pointer border-t border-border align-middle hover:bg-hover ${
                          selectedKey === entry.identityKey ? "bg-selected" : ""
                        }`}
                        onClick={() => setSelectedKey(entry.identityKey)}
                      >
                        <td className="max-w-[270px] px-4 py-2">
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
                          className="px-2 py-2"
                          onClick={(event) => event.stopPropagation()}
                        >
                          <select
                            aria-label={t("net.apps.select_policy")}
                            className="form-input h-7 max-w-[150px] py-0.5 text-xs"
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
                        <td className="max-w-[170px] truncate px-2 py-2 text-xs text-text-secondary">
                          {exitOf(entry)}
                          {ingress && entry.policy && (
                            <div className="font-mono text-[11px] text-text-muted">
                              {ingress}
                            </div>
                          )}
                        </td>
                        <td className="px-2 py-2">
                          <Tag tone={status.tone}>{status.text}</Tag>
                        </td>
                        <td className="px-2 py-2 text-right text-xs text-text-secondary">
                          {entry.observed ? (
                            <>
                              <div className="whitespace-nowrap">
                                ↑ {formatBytes(entry.observed.upload_bytes)} · ↓{" "}
                                {formatBytes(entry.observed.download_bytes)}
                              </div>
                              <div className="text-[11px] text-text-muted">
                                {t("net.apps.conn_count", {
                                  n: activeConns,
                                })}
                                {entry.policyView
                                  ? ` · ${t("net.apps.accepted", {
                                      n: entry.policyView.accepted,
                                    })}`
                                  : ""}
                              </div>
                            </>
                          ) : (
                            <span className="text-text-muted">
                              {entry.policyView
                                ? t("net.apps.accepted", {
                                    n: entry.policyView.accepted,
                                  })
                                : "—"}
                            </span>
                          )}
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
          subtitle={selected.identityKey}
          onClose={() => setSelectedKey(null)}
        >
          <InspectorSection title={t("net.apps.details")}>
            <div className="flex items-center gap-2.5">
              <AppIcon
                identityKey={selected.identityKey}
                label={selected.label}
                size={36}
              />
              <div className="min-w-0 flex-1">
                <div className="truncate font-medium">{selected.label}</div>
                <div className="font-mono text-[11px] text-text-muted [overflow-wrap:anywhere]">
                  {selected.identityKey}
                </div>
              </div>
              <Tag tone={statusOf(selected).tone}>
                {statusOf(selected).text}
              </Tag>
            </div>
            <KeyValue label={t("net.apps.exit_label")}>
              {exitOf(selected)}
            </KeyValue>
            <KeyValue label={t("net.apps.ingress")} mono>
              {selected.policy
                ? (selected.policyView?.listen ??
                  selected.policyView?.planned_listen ??
                  "—")
                : "—"}
            </KeyValue>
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

          {selected.policy && selected.policyView ? (
            <>
              <InspectorSection
                title={t("net.apps.select_policy")}
                action={
                  <div className="flex gap-1.5">
                    <Button
                      kind="ghost"
                      onClick={() => openEdit(selected.policy!)}
                    >
                      {t("net.edit")}
                    </Button>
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

              <InspectorSection title={t("net.apps.guide_title")}>
                {selected.policyView.launch_env && (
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
                )}
                <ol className="flex list-decimal flex-col gap-1 pl-4 text-xs text-text-secondary">
                  <li>
                    {t("net.apps.guide_step1", {
                      port:
                        selected.policyView.listen ??
                        selected.policyView.planned_listen ??
                        "—",
                    })}
                  </li>
                  <li>{t("net.apps.guide_step2")}</li>
                </ol>
                <Notice tone="warn">{t("net.apps.guide_limit")}</Notice>
              </InspectorSection>
            </>
          ) : (
            <InspectorSection title={t("net.apps.select_policy")}>
              <p className="text-xs text-text-secondary">
                {t("net.apps.status.not_set")}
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
                      className="form-input h-8 w-full py-1 pl-7 text-xs"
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
