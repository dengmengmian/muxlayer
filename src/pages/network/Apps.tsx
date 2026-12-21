import { useState } from "react";
import { CopyAction } from "@/components/common/CopyAction";
import {
  Button,
  Dialog,
  Field,
  LoadFailed,
  Loading,
  Notice,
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
  Profile,
  Target,
} from "@/types/network";
import {
  configGroups,
  configNodes,
  Empty,
  formatBytes,
  newId,
  Panel,
  RuleEditor,
  TargetSelect,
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
    mode: "default",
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

const STATUS_KEY: Record<string, string> = {
  configured: "net.apps.status.configured",
  active: "net.apps.status.active",
  disabled: "net.apps.status.disabled",
  unavailable: "net.apps.status.unavailable",
  quota_exceeded: "net.apps.status.quota_exceeded",
};

function statusTone(status: string): Tone {
  if (status === "active") return "live";
  if (status === "unavailable" || status === "quota_exceeded") return "bad";
  if (status === "configured") return "wait";
  return "neutral";
}

const loadApps = () =>
  Promise.all([networkApi.appsView(), networkApi.getActiveProfile()]).then(
    ([view, profile]) => ({ view, profile })
  );

function optionalNumber(value: string): number | null {
  const trimmed = value.trim();
  if (trimmed === "") return null;
  const num = Number(trimmed);
  return Number.isFinite(num) ? num : NaN;
}

export function Apps() {
  const { t } = useI18n();
  const res = useResource(loadApps, 3000);
  const submit = useSubmit();
  const [form, setForm] = useState<PolicyForm | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [pendingDelete, setPendingDelete] = useState<AppPolicyView | null>(
    null
  );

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
  const { view, profile } = res.data;
  const nodes = configNodes(profile.nodes);
  const groups = configGroups(profile.groups);
  const refresh = () => void res.refreshSilent();

  const openPolicy = (policy: AppPolicy) => {
    setFormError(null);
    setForm(policyToForm(policy));
  };

  const savePolicy = async () => {
    if (!form) return;
    setFormError(null);
    const identity = form.identityRest.trim();
    if (!identity) {
      setFormError("应用身份值不能为空");
      return;
    }
    if (form.label.trim() === "") {
      setFormError("显示名称不能为空");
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
      setFormError("限速、并发与配额必须是数字");
      return;
    }
    if (form.mode === "fixed" && !form.target) {
      setFormError("固定出口策略必须指定出口");
      return;
    }
    if (form.mode === "custom" && form.rules.length === 0 && !form.routeAfter) {
      setFormError("自定义分流策略至少需要一条规则或回退出口");
      return;
    }
    const policy: AppPolicy = {
      id: form.id,
      identity_key: `${form.identityKind}:${identity}`,
      label: form.label.trim(),
      mode: form.mode,
      target:
        form.mode === "fixed" || form.mode === "custom" ? form.target : null,
      rules: form.mode === "custom" ? form.rules : [],
      route_after_rules: form.mode === "custom" ? form.routeAfter : null,
      upload_limit_kbps: upload != null ? Math.round(upload) : null,
      download_limit_kbps: download != null ? Math.round(download) : null,
      max_connections:
        maxConnections != null ? Math.round(maxConnections) : null,
      quota_bytes: quotaMb != null ? Math.round(quotaMb * 1024 * 1024) : null,
      quota_period: quotaMb != null ? form.quotaPeriod : null,
      enabled: form.enabled,
      created_at_ms:
        profile.app_policies.find((p) => p.id === form.id)?.created_at_ms ?? 0,
      updated_at_ms: 0,
    };
    const exists = profile.app_policies.some((p) => p.id === policy.id);
    const next: Profile = {
      ...profile,
      app_policies: exists
        ? profile.app_policies.map((p) => (p.id === policy.id ? policy : p))
        : [...profile.app_policies, policy],
    };
    const ok = await submit.run(
      () => networkApi.saveProfile(next),
      t("net.save")
    );
    if (ok) {
      setForm(null);
      refresh();
    }
  };

  const removePolicy = async () => {
    if (!pendingDelete) return;
    const next: Profile = {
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
    <div className="flex flex-col gap-4">
      {res.error && <Notice tone="warn">{res.error}</Notice>}
      <Notice tone="wait">{t("net.apps.no_app_control_hint")}</Notice>

      <Panel
        title={t("net.apps.policies")}
        actions={
          <Button
            onClick={() => {
              setFormError(null);
              setForm(newPolicyForm());
            }}
          >
            {t("net.apps.add_policy")}
          </Button>
        }
      >
        {view.policies.length === 0 ? (
          <Empty>{t("net.apps.no_policies")}</Empty>
        ) : (
          <div className="grid grid-cols-[repeat(auto-fit,minmax(310px,1fr))] gap-3">
            {view.policies.map((policy) => {
              const full = profile.app_policies.find((p) => p.id === policy.id);
              const quota = policy.quota;
              return (
                <div
                  key={policy.id}
                  className="flex min-w-0 flex-col gap-2 rounded-[10px] border border-border p-3"
                >
                  <div className="flex items-center gap-2">
                    <span className="min-w-0 flex-1 truncate font-medium">
                      {policy.label}
                    </span>
                    <Tag tone={statusTone(policy.status)}>
                      {t(STATUS_KEY[policy.status] ?? policy.status)}
                    </Tag>
                  </div>
                  <div className="font-mono text-xs text-text-secondary [overflow-wrap:anywhere]">
                    {policy.identity_key}
                  </div>
                  <div className="flex flex-wrap gap-x-3 gap-y-1 text-xs text-text-secondary">
                    <span>{t(`net.apps.mode.${policy.mode}`)}</span>
                    {policy.target_label && (
                      <span>
                        {t("net.apps.target")}: {policy.target_label}
                      </span>
                    )}
                    {policy.listen && (
                      <span>
                        {t("net.apps.ingress")}:{" "}
                        <code className="font-mono">{policy.listen}</code>
                      </span>
                    )}
                    <span>
                      {t("net.apps.conn_count", {
                        n: policy.active_connections,
                      })}{" "}
                      · {policy.accepted} accepted
                    </span>
                  </div>
                  {(policy.upload_limit_kbps ||
                    policy.download_limit_kbps ||
                    policy.max_connections) && (
                    <div className="text-xs text-text-secondary">
                      {policy.upload_limit_kbps
                        ? `↑ ${policy.upload_limit_kbps} KB/s `
                        : ""}
                      {policy.download_limit_kbps
                        ? `↓ ${policy.download_limit_kbps} KB/s `
                        : ""}
                      {policy.max_connections
                        ? `max ${policy.max_connections}`
                        : ""}
                    </div>
                  )}
                  {quota.quota_bytes != null && (
                    <div className="flex flex-col gap-1">
                      <div className="text-xs text-text-secondary">
                        {t("net.apps.quota_used", {
                          used: formatBytes(quota.used_bytes),
                          total: formatBytes(quota.quota_bytes),
                        })}{" "}
                        ·{" "}
                        {quota.period === "monthly"
                          ? t("net.apps.quota_monthly")
                          : t("net.apps.quota_daily")}
                      </div>
                      <div className="h-1.5 overflow-hidden rounded-full bg-hover">
                        <div
                          className={
                            quota.exceeded
                              ? "h-full bg-error"
                              : "h-full bg-accent"
                          }
                          style={{
                            width: `${Math.min(100, (quota.used_bytes / quota.quota_bytes) * 100)}%`,
                          }}
                        />
                      </div>
                      {quota.exceeded && (
                        <Notice
                          tone="bad"
                          action={
                            <Button
                              busy={submit.busy}
                              onClick={() => resetQuota(policy.id)}
                            >
                              {t("net.apps.reset_quota")}
                            </Button>
                          }
                        >
                          {t("net.apps.quota_exceeded")}
                        </Notice>
                      )}
                    </div>
                  )}
                  {policy.launch_env && (
                    <div className="flex items-start gap-2">
                      <pre className="min-w-0 flex-1 overflow-x-auto rounded-md bg-card-secondary p-2 font-mono text-[11px] leading-4">
                        {policy.launch_env}
                      </pre>
                      <CopyAction
                        text={policy.launch_env}
                        label={t("net.settings.copy_env")}
                        iconOnly
                      />
                    </div>
                  )}
                  {policy.rules.length > 0 && (
                    <div className="text-xs text-text-secondary">
                      {policy.rules.map((rule) => rule.kind).join(", ")}
                      {policy.route_after_rules_label
                        ? ` → ${policy.route_after_rules_label}`
                        : ""}
                    </div>
                  )}
                  <div className="flex gap-2 pt-1">
                    <Button
                      disabled={!full}
                      onClick={() => full && openPolicy(full)}
                    >
                      {t("net.edit")}
                    </Button>
                    <Button
                      kind="ghost"
                      onClick={() => setPendingDelete(policy)}
                    >
                      {t("net.apps.delete_policy")}
                    </Button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </Panel>

      <Panel
        title={t("net.apps.observed")}
        hint={t("net.apps.not_in_scope_note")}
      >
        <div className="flex flex-col gap-1.5">
          {view.observed_apps.length === 0 ? (
            <Empty>{t("net.empty")}</Empty>
          ) : (
            view.observed_apps.map((app) => (
              <div
                key={app.app_key}
                className="flex flex-wrap items-center gap-2 rounded-lg border border-border px-3 py-2 text-[13px]"
              >
                <span className="min-w-0 flex-1">
                  <span className="font-medium">{app.label}</span>{" "}
                  <span className="font-mono text-xs text-text-secondary">
                    {app.app_key}
                  </span>
                  {app.pids.length > 0 && (
                    <span className="ml-2 text-xs text-text-muted">
                      PID {app.pids.join(", ")}
                    </span>
                  )}
                </span>
                <span className="text-xs text-text-secondary">
                  {app.active_connections} active · ↑{" "}
                  {formatBytes(app.upload_bytes)} · ↓{" "}
                  {formatBytes(app.download_bytes)}
                </span>
                <Button
                  onClick={() => {
                    setFormError(null);
                    setForm(newPolicyForm(app.app_key, app.label));
                  }}
                >
                  {t("net.apps.pin_from_observed")}
                </Button>
              </div>
            ))
          )}
        </div>
        <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-text-muted">
          <span>{view.coverage.source}</span>
          <span>
            {view.coverage.process_count} processes ·{" "}
            {view.coverage.connection_count} connections
          </span>
        </div>
        {view.coverage.limitations.length > 0 && (
          <div className="flex flex-col gap-1 text-xs text-text-muted">
            {view.coverage.limitations.map((item, i) => (
              <span key={i}>· {item}</span>
            ))}
          </div>
        )}
      </Panel>

      <Dialog
        open={form !== null}
        title={t("net.apps.policies")}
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
            <Field label={t("net.apps.identity_value")}>
              {({ id }) => (
                <div className="flex min-w-0 flex-1 gap-2">
                  <input
                    id={id}
                    className="form-input min-w-0 flex-1"
                    placeholder="com.example.app 或 /Applications/App.app/Contents/MacOS/App"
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
            <Field label={t("net.apps.mode")}>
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
              <Field
                label={
                  form.mode === "fixed"
                    ? t("net.apps.target")
                    : t("net.apps.target")
                }
              >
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
                    showProcessName={false}
                  />
                </div>
                <Field
                  label={t("net.rules.target")}
                  hint="规则未命中时的回退出口；留空则继承全局规则"
                >
                  {() => (
                    <div className="flex min-w-0 flex-1 items-center gap-2">
                      <input
                        type="checkbox"
                        aria-label="使用回退出口"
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
            <div className="grid grid-cols-2 gap-3">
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
            <div className="flex items-center gap-2">
              <Switch
                label={t("net.apps.status.active")}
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
