import { useState } from "react";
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
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import type {
  GroupType,
  ImportPreviewView,
  Profile,
  ProxyGroup,
  ProxyNode,
  SubscriptionPlanView,
  Target,
} from "@/types/network";
import {
  Empty,
  formatBytes,
  formatTime,
  GatewayStateText,
  IssueList,
  newId,
  Panel,
  TargetSelect,
  useResource,
  useSubmit,
  configNodes,
  configGroups,
} from "./shared";

const PROTOCOLS = [
  "http_connect",
  "https_proxy",
  "socks5",
  "shadowsocks",
  "trojan",
] as const;

const PROTOCOL_TEXT: Record<string, string> = {
  http_connect: "HTTP CONNECT",
  https_proxy: "HTTPS PROXY",
  socks5: "SOCKS5",
  shadowsocks: "Shadowsocks",
  trojan: "Trojan",
};

const loadProxy = () =>
  Promise.all([networkApi.proxyCenter(), networkApi.getActiveProfile()]).then(
    ([center, profile]) => ({ center, profile })
  );

interface NodeForm {
  id: string;
  label: string;
  protocol: string;
  host: string;
  port: string;
  method: string;
  tls_sni: string;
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

export function Proxy() {
  const { t } = useI18n();
  const res = useResource(loadProxy, 4000);
  const submit = useSubmit();
  const [nodeForm, setNodeForm] = useState<NodeForm | null>(null);
  const [nodeError, setNodeError] = useState<string | null>(null);
  const [groupForm, setGroupForm] = useState<ProxyGroup | null>(null);
  const [groupError, setGroupError] = useState<string | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [yaml, setYaml] = useState("");
  const [importName, setImportName] = useState("");
  const [preview, setPreview] = useState<ImportPreviewView | null>(null);
  const [subOpen, setSubOpen] = useState(false);
  const [subUrl, setSubUrl] = useState("");
  const [subName, setSubName] = useState("");
  const [plan, setPlan] = useState<SubscriptionPlanView | null>(null);
  const [pendingDelete, setPendingDelete] = useState<{
    kind: "sub" | "profile";
    id: string;
    name: string;
  } | null>(null);

  const refresh = () => void res.refreshSilent();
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
  const { center, profile } = res.data;
  const nodes = configNodes(profile.nodes);
  const groups = configGroups(profile.groups);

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
      setNodeError("端口需为 1..=65535");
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
      setGroupError("策略组名称不能为空");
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

  const doPreviewClash = async () => {
    setPreview(null);
    try {
      const result = await networkApi.importClashPreview(
        yaml,
        importName || undefined
      );
      setPreview(result);
    } catch (reason) {
      setNodeError(null);
      void submit.run(() => Promise.reject(reason));
    }
  };

  const confirmClash = async () => {
    if (!preview?.preview_id) return;
    const ok = await submit.run(
      () => networkApi.importClashConfirm(preview.preview_id as string),
      t("net.proxy.import_confirm")
    );
    if (ok) {
      setImportOpen(false);
      setPreview(null);
      setYaml("");
      setImportName("");
      refresh();
    }
  };

  const previewSubscription = async (
    kind: "new" | "refresh",
    subscriptionId?: string
  ) => {
    try {
      const result =
        kind === "new"
          ? await networkApi.subscriptionPreviewNew(
              subUrl,
              subName || undefined
            )
          : await networkApi.subscriptionPreviewRefresh(
              subscriptionId as string
            );
      setPlan(result);
    } catch (reason) {
      void submit.run(() => Promise.reject(reason));
    }
  };

  const confirmSubscription = async () => {
    if (!plan) return;
    const ok = await submit.run(
      () => networkApi.subscriptionConfirm(plan.plan_id),
      t("net.save")
    );
    if (ok) {
      setPlan(null);
      setSubOpen(false);
      setSubUrl("");
      setSubName("");
      refresh();
    }
  };

  const confirmDelete = async () => {
    if (!pendingDelete) return;
    const ok = await submit.run(async () => {
      if (pendingDelete.kind === "sub") {
        await networkApi.deleteSubscription(pendingDelete.id);
      } else {
        await networkApi.deleteProfile(pendingDelete.id);
      }
    }, t("net.delete"));
    if (ok) {
      setPendingDelete(null);
      refresh();
    }
  };

  return (
    <div className="flex flex-col gap-4">
      {res.error && <Notice tone="warn">{res.error}</Notice>}
      {center.blocking_issues.length > 0 && (
        <Panel title={t("net.blocking_issues")}>
          <IssueList issues={center.blocking_issues} />
        </Panel>
      )}
      {center.import_issues.length > 0 && (
        <Panel title={t("net.warnings")}>
          <IssueList issues={center.import_issues} />
        </Panel>
      )}

      <Panel title={t("net.tab.proxy")}>
        <div className="flex flex-wrap items-end gap-x-5 gap-y-2">
          <label className="flex flex-col gap-1 text-xs text-text-secondary">
            {t("net.proxy.mode")}
            <select
              className="form-input h-8 py-1"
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
          <label className="flex flex-col gap-1 text-xs text-text-secondary">
            {t("net.proxy.default_exit")}
            <div className="w-[180px]">
              <TargetSelect
                label={t("net.proxy.default_exit")}
                value={profile.runtime.default_target}
                nodes={nodes}
                groups={groups}
                allowReject={false}
                onChange={(target: Target) =>
                  void saveRouting({ default_target: target })
                }
              />
            </div>
          </label>
          <div className="flex items-center gap-2 pb-1 text-[13px]">
            <Switch
              label={t("net.proxy.system_proxy_switch")}
              checked={center.system_proxy.owned}
              onChange={(checked) =>
                void submit
                  .run(() => networkApi.setSystemProxy(checked, false))
                  .then(() => refresh())
              }
            />
            <span>{t("net.proxy.system_proxy_switch")}</span>
          </div>
          <div className="flex items-center gap-2 pb-1 text-[13px]">
            <Switch
              label={t("net.proxy.app_proxy_switch")}
              checked={center.app_ingresses.length > 0}
              disabled
              onChange={() => {}}
            />
            <span>
              {t("net.proxy.app_proxy_switch")} {center.app_ingresses.length}
            </span>
          </div>
          <span className="flex-1" />
          <GatewayStateText gateway={center.gateway} />
        </div>
        {center.system_proxy.detail && (
          <p className="text-xs text-text-secondary">
            {center.system_proxy.detail}
          </p>
        )}
        {center.system_proxy.state === "occupied" && (
          <Notice
            tone="warn"
            action={
              <Button
                busy={submit.busy}
                onClick={() =>
                  void submit
                    .run(() => networkApi.setSystemProxy(true, true))
                    .then(() => refresh())
                }
              >
                {t("net.proxy.system_proxy_force")}
              </Button>
            }
          >
            {t("net.proxy.system_proxy_occupied")}
          </Notice>
        )}
        {center.app_ingresses.length > 0 && (
          <div className="flex flex-wrap gap-2 text-xs text-text-secondary">
            {center.app_ingresses.map((ingress) => (
              <span
                key={ingress.id}
                className="rounded-md bg-card-secondary px-2 py-1"
              >
                {ingress.label}: {ingress.listen ?? "—"} · {ingress.active}/
                {ingress.max_connections}
              </span>
            ))}
          </div>
        )}
      </Panel>

      <Panel
        title={t("net.proxy.nodes")}
        hint={`${t("net.overview.probe")} ${center.probe_target}`}
        actions={
          <>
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
              {t("net.proxy.add_node")}
            </Button>
            <Button kind="primary" onClick={() => setImportOpen(true)}>
              {t("net.proxy.import")}
            </Button>
          </>
        }
      >
        {center.nodes.length === 0 ? (
          <Empty>{t("net.proxy.no_nodes")}</Empty>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full min-w-[620px] border-collapse text-left text-[13px]">
              <thead>
                <tr className="text-xs text-text-secondary">
                  <th className="w-7 py-1.5" />
                  <th className="py-1.5 pr-3 font-medium">
                    {t("net.proxy.node_label")}
                  </th>
                  <th className="py-1.5 pr-3 font-medium">
                    {t("net.proxy.protocol")}
                  </th>
                  <th className="py-1.5 pr-3 font-medium">
                    {t("net.proxy.endpoint")}
                  </th>
                  <th className="py-1.5 pr-3 font-medium">
                    {t("net.proxy.status")}
                  </th>
                  <th className="py-1.5 pr-3 font-medium">
                    {t("net.proxy.latency")}
                  </th>
                  <th className="py-1.5 text-right font-medium" />
                </tr>
              </thead>
              <tbody>
                {center.nodes.map((node) => {
                  const full = profile.nodes.find((n) => n.id === node.id);
                  return (
                    <tr key={node.id} className="border-t border-border">
                      <td className="py-1.5">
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
                      <td className="max-w-[180px] truncate py-1.5 pr-3">
                        {node.label}
                        {node.tags.length > 0 && (
                          <span className="ml-1.5 text-xs text-text-muted">
                            {node.tags.join(", ")}
                          </span>
                        )}
                      </td>
                      <td className="py-1.5 pr-3">
                        <Tag tone="neutral">
                          {PROTOCOL_TEXT[node.protocol] ?? node.protocol}
                        </Tag>
                      </td>
                      <td className="max-w-[200px] truncate py-1.5 pr-3 font-mono text-xs">
                        {node.host}:{node.port}
                      </td>
                      <td className="py-1.5 pr-3">
                        {!node.enabled ? (
                          <Tag>{t("net.disabled")}</Tag>
                        ) : node.probe ? (
                          <Tag tone={node.probe.available ? "live" : "bad"}>
                            {node.probe.available
                              ? t("net.proxy.available")
                              : t("net.proxy.unavailable")}
                          </Tag>
                        ) : (
                          <Tag>{t("net.proxy.not_probed")}</Tag>
                        )}
                      </td>
                      <td className="py-1.5 pr-3 text-text-secondary">
                        {node.probe?.latency_ms != null
                          ? `${node.probe.latency_ms} ms`
                          : node.probe && !node.probe.available
                            ? node.probe.detail
                            : "—"}
                      </td>
                      <td className="py-1.5 text-right whitespace-nowrap">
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
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        {center.last_probe_at_ms && (
          <span className="text-xs text-text-muted">
            {t("net.overview.probe")} · {formatTime(center.last_probe_at_ms)}
          </span>
        )}
        <div className="flex flex-wrap gap-x-5 gap-y-1 text-xs text-text-secondary">
          {center.nodes.map((node) => {
            const p = node.probe;
            if (!p || !p.detail) return null;
            return (
              <span key={node.id}>
                {node.label}: {p.detail}
              </span>
            );
          })}
        </div>
      </Panel>

      <Panel
        title={t("net.proxy.groups")}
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
          <Empty>{t("net.empty")}</Empty>
        ) : (
          <div className="flex flex-col gap-2">
            {profile.groups.map((group) => (
              <div
                key={group.id}
                className="flex flex-wrap items-center gap-2 rounded-lg border border-border px-3 py-2 text-[13px]"
              >
                <span className="font-medium">{group.name}</span>
                <Tag>{t(`net.proxy.group.${group.group_type}`)}</Tag>
                {!group.enabled && <Tag>{t("net.disabled")}</Tag>}
                <span className="min-w-0 flex-1 truncate text-xs text-text-secondary">
                  {group.members
                    .map(
                      (id) =>
                        nodes.find((n) => n.id === id)?.label ??
                        profile.groups.find((g) => g.id === id)?.name ??
                        id
                    )
                    .join(" / ")}
                </span>
                <Button
                  kind="ghost"
                  onClick={() => {
                    setGroupError(null);
                    setGroupForm(group);
                  }}
                >
                  {t("net.edit")}
                </Button>
                <Button kind="ghost" onClick={() => void removeGroup(group.id)}>
                  {t("net.delete")}
                </Button>
              </div>
            ))}
          </div>
        )}
      </Panel>

      <Panel
        title={t("net.proxy.subscriptions")}
        actions={
          <Button
            onClick={() => {
              setPlan(null);
              setSubOpen(true);
            }}
          >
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
                  <div className="font-medium">{sub.name}</div>
                  <div className="text-xs text-text-secondary">
                    {sub.source_label} · {sub.node_count} {t("net.proxy.nodes")}{" "}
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
                    <div className="text-xs text-error">{sub.last_error}</div>
                  )}
                </div>
                <Button
                  busy={submit.busy}
                  onClick={() => void previewSubscription("refresh", sub.id)}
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

      {center.profile_id && (
        <div className="flex justify-end">
          <Button
            kind="ghost"
            onClick={() =>
              setPendingDelete({
                kind: "profile",
                id: center.profile_id,
                name: center.profile_name,
              })
            }
          >
            {t("net.settings.delete_profile")}
          </Button>
        </div>
      )}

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
              nodeForm.protocol === "trojan") && (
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
        open={importOpen}
        title={t("net.proxy.import_title")}
        wide
        onClose={() => !submit.busy && setImportOpen(false)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setImportOpen(false)}>
              {t("net.cancel")}
            </Button>
            <Button busy={submit.busy} onClick={() => void doPreviewClash()}>
              {t("net.proxy.import_preview")}
            </Button>
            <Button
              kind="primary"
              busy={submit.busy}
              disabled={!preview?.can_confirm}
              onClick={() => void confirmClash()}
            >
              {t("net.proxy.import_confirm")}
            </Button>
          </>
        }
      >
        <p className="text-xs text-text-secondary">
          {t("net.proxy.import_hint")}
        </p>
        <Field label={t("net.proxy.import_name")}>
          {({ id }) => (
            <input
              id={id}
              className="form-input"
              value={importName}
              onChange={(e) => setImportName(e.target.value)}
            />
          )}
        </Field>
        <textarea
          aria-label="Clash YAML"
          className="form-input min-h-[180px] font-mono text-xs"
          value={yaml}
          onChange={(e) => {
            setYaml(e.target.value);
            setPreview(null);
          }}
        />
        {preview && (
          <div className="flex flex-col gap-2">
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
            <IssueList issues={preview.report.issues} />
            <IssueList issues={preview.blocking_issues} />
          </div>
        )}
      </Dialog>

      <Dialog
        open={subOpen}
        title={t("net.proxy.add_subscription")}
        onClose={() => !submit.busy && setSubOpen(false)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setSubOpen(false)}>{t("net.cancel")}</Button>
            <Button
              kind="primary"
              busy={submit.busy}
              disabled={!subUrl.trim()}
              onClick={() => void previewSubscription("new")}
            >
              {t("net.proxy.import_preview")}
            </Button>
          </>
        }
      >
        <Field
          label={t("net.proxy.subscription_url")}
          hint="仅支持 http/https，凭据保存在系统密钥库"
        >
          {({ id }) => (
            <input
              id={id}
              className="form-input font-mono text-xs"
              value={subUrl}
              onChange={(e) => setSubUrl(e.target.value)}
            />
          )}
        </Field>
        <Field label={t("net.proxy.subscription_name")}>
          {({ id }) => (
            <input
              id={id}
              className="form-input"
              value={subName}
              onChange={(e) => setSubName(e.target.value)}
            />
          )}
        </Field>
      </Dialog>

      <Dialog
        open={plan !== null}
        title={t("net.proxy.confirm_subscription")}
        onClose={() => !submit.busy && setPlan(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setPlan(null)}>{t("net.cancel")}</Button>
            <Button
              kind="primary"
              busy={submit.busy}
              disabled={!plan?.can_confirm}
              onClick={() => void confirmSubscription()}
            >
              {t("net.confirm")}
            </Button>
          </>
        }
      >
        {plan && (
          <>
            <div className="text-[13px] font-medium">{plan.summary.name}</div>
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
            <IssueList issues={plan.summary.issues} />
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
