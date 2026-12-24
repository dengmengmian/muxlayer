import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router-dom";
import {
  Button,
  Dialog,
  Field,
  UnsavedGuard,
  LoadFailed,
  Loading,
  Notice,
  Switch,
  Tag,
} from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import type {
  AiRoutingConfig,
  Profile,
  Rule,
  RuleSet,
  Target,
} from "@/types/network";
import {
  focusMatchedRule,
  configGroups,
  configNodes,
  Empty,
  newId,
  Panel,
  RuleEditor,
  TargetSelect,
  useResource,
  useSubmit,
} from "./shared";

const BUILTIN_SETS: { id: string; nameKey: string; kind: RuleSet["kind"] }[] = [
  {
    id: "builtin_cn_domains",
    nameKey: "net.rules.builtin_cn_domains",
    kind: "domain",
  },
  {
    id: "builtin_cn_cidr",
    nameKey: "net.rules.builtin_cn_cidr",
    kind: "ip_cidr",
  },
  {
    id: "builtin_private_cidr",
    nameKey: "net.rules.builtin_private_cidr",
    kind: "ip_cidr",
  },
];

const loadRules = () =>
  Promise.all([
    networkApi.getActiveProfile(),
    networkApi.connectionsView(),
  ]).then(([profile, connections]) => ({ profile, connections }));

function smartRules(): Rule[] {
  return [
    {
      id: "smart_private",
      kind: "rule_set",
      value: "builtin_private_cidr",
      target: { kind: "direct" },
      enabled: true,
    },
    {
      id: "smart_cn_domains",
      kind: "rule_set",
      value: "builtin_cn_domains",
      target: { kind: "direct" },
      enabled: true,
    },
    {
      id: "smart_cn_cidr",
      kind: "rule_set",
      value: "builtin_cn_cidr",
      target: { kind: "direct" },
      enabled: true,
    },
  ];
}

interface RuleSetForm {
  id: string;
  name: string;
  kind: RuleSet["kind"];
  entries: string;
}

export function Rules() {
  const { t } = useI18n();
  const [searchParams] = useSearchParams();
  const res = useResource(loadRules, 4000);
  const submit = useSubmit();
  const [rulesDraft, setRulesDraft] = useState<Rule[] | null>(null);
  const [setForm, setSetForm] = useState<RuleSetForm | null>(null);
  const [aiDraft, setAiDraft] = useState<AiRoutingConfig | null>(null);
  const [smartOpen, setSmartOpen] = useState(false);
  const [smartExit, setSmartExit] = useState<Target>({ kind: "direct" });
  const focusId = searchParams.get("focus");

  const hits = useMemo(() => {
    const counts: Record<string, number> = {};
    const connections = res.data?.connections.gateway.connections ?? [];
    for (const conn of connections) {
      if (conn.rule_id) {
        counts[conn.rule_id] = (counts[conn.rule_id] ?? 0) + 1;
      }
    }
    return counts;
  }, [res.data]);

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
  const profile = res.data.profile;
  const nodes = configNodes(profile.nodes);
  const groups = configGroups(profile.groups);
  const rules = rulesDraft ?? profile.rules;
  const ai = aiDraft ?? profile.ai_routing;
  const smartActive =
    profile.runtime.mode === "rule" &&
    profile.runtime.default_target.kind !== "direct" &&
    profile.rules.some(
      (rule) =>
        rule.kind === "rule_set" &&
        rule.value === "builtin_cn_domains" &&
        rule.target.kind === "direct" &&
        rule.enabled
    );
  const ruleSetOptions: RuleSet[] = [
    ...BUILTIN_SETS.map((set) => ({
      id: set.id,
      name: t(set.nameKey),
      kind: set.kind,
      entries: [],
      origin: "builtin",
    })),
    ...profile.rule_sets,
  ];

  const persist = async (patch: Partial<Profile>, success?: string) => {
    const ok = await submit.run(
      () => networkApi.saveProfile({ ...profile, ...patch }),
      success ?? t("net.save")
    );
    if (ok) {
      void res.refreshSilent();
    }
    return ok;
  };

  const saveRules = async () => {
    if (await persist({ rules }, t("net.save"))) setRulesDraft(null);
  };

  const saveRuleSet = async () => {
    if (!setForm) return;
    const name = setForm.name.trim();
    if (!name) return;
    const entries = setForm.entries
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean);
    const set: RuleSet = {
      id: setForm.id,
      name,
      kind: setForm.kind,
      entries,
      origin: "manual",
    };
    const exists = profile.rule_sets.some((item) => item.id === set.id);
    const next = exists
      ? profile.rule_sets.map((item) => (item.id === set.id ? set : item))
      : [...profile.rule_sets, set];
    if (await persist({ rule_sets: next })) setSetForm(null);
  };

  const removeRuleSet = (id: string) =>
    void persist(
      { rule_sets: profile.rule_sets.filter((item) => item.id !== id) },
      t("net.delete")
    );

  const saveAi = async () => {
    if (await persist({ ai_routing: ai }, t("net.save"))) setAiDraft(null);
  };

  const updateAi = (patch: Partial<AiRoutingConfig>) =>
    setAiDraft({ ...ai, ...patch });

  const openSmart = () => {
    const current = profile.runtime.default_target;
    setSmartExit(
      current.kind === "outbound" || current.kind === "group"
        ? current
        : nodes[0]
          ? { kind: "outbound", id: nodes[0].id }
          : groups[0]
            ? { kind: "group", id: groups[0].id }
            : { kind: "direct" }
    );
    setSmartOpen(true);
  };

  const applySmart = async () => {
    if (smartExit.kind !== "outbound" && smartExit.kind !== "group") {
      void submit.run(() =>
        Promise.reject(new Error(t("net.proxy.smart_need_exit")))
      );
      return;
    }
    const ok = await persist(
      {
        rules: smartRules(),
        runtime: {
          ...profile.runtime,
          mode: "rule",
          default_target: smartExit,
        },
      },
      t("net.save")
    );
    if (ok) {
      setRulesDraft(null);
      setSmartOpen(false);
    }
  };

  return (
    <div className="mx-auto flex w-full max-w-[1120px] flex-col gap-4">
      <UnsavedGuard dirty={rulesDraft !== null || aiDraft !== null} />
      {res.error && <Notice tone="warn">{res.error}</Notice>}

      <section className="flex flex-wrap items-center gap-3 rounded-[12px] border border-border bg-card px-4 py-3">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <h2 className="text-sm font-semibold">
              {t("net.rules.smart_title")}
            </h2>
            {smartActive && (
              <Tag tone="live">{t("net.rules.smart_active")}</Tag>
            )}
          </div>
          <p className="text-xs text-text-secondary">
            {t("net.rules.smart_desc")}
          </p>
        </div>
        <Button onClick={openSmart}>{t("net.proxy.smart_apply")}</Button>
      </section>

      <Panel
        title={t("net.rules.global")}
        hint={t("net.rules.priority_hint")}
        actions={
          <>
            {rulesDraft && (
              <Button kind="ghost" onClick={() => setRulesDraft(null)}>
                {t("net.cancel")}
              </Button>
            )}
            <Button
              kind={rulesDraft ? "primary" : "default"}
              busy={submit.busy}
              disabled={rulesDraft === null}
              onClick={() => void saveRules()}
            >
              {t("net.save")}
            </Button>
          </>
        }
      >
        {focusId &&
          focusId !== "__default__" &&
          !rules.some((rule) => rule.id === focusId) && (
            <Notice tone="warn">
              {t("net.rules.missing", { id: focusId })}
            </Notice>
          )}
        <RuleEditor
          focusId={focusId}
          rules={rules}
          onChange={setRulesDraft}
          nodes={nodes}
          groups={groups}
          ruleSets={ruleSetOptions}
          allowReorder
          hits={hits}
        />
        <div
          aria-current={focusId === "__default__" ? "true" : undefined}
          ref={focusId === "__default__" ? focusMatchedRule : undefined}
          tabIndex={focusId === "__default__" ? -1 : undefined}
          className="mt-1 flex scroll-m-4 flex-wrap items-center gap-2 rounded-md aria-current:bg-selected aria-current:ring-1 aria-current:ring-accent border-t border-border pt-3 text-xs text-text-secondary"
        >
          <span className="font-medium text-text-primary">
            {t("net.rules.default_rule")}
          </span>
          <div className="w-[200px]">
            <TargetSelect
              label={t("net.proxy.default_exit_col")}
              value={profile.runtime.default_target}
              nodes={nodes}
              groups={groups}
              allowReject={false}
              onChange={(target) =>
                void persist(
                  {
                    runtime: { ...profile.runtime, default_target: target },
                  },
                  t("net.save")
                )
              }
            />
          </div>
          <span className="text-text-muted">
            {t("net.rules.hits")} {hits.__default__ ?? 0}
            {" · "}
            {t("net.rules.hits_hint", {
              n: res.data.connections.gateway.connections.length,
            })}
          </span>
        </div>
      </Panel>

      <Panel
        title={t("net.rules.builtin_sets")}
        hint={t("net.rules.builtin_note")}
      >
        <div className="flex flex-col gap-1.5">
          {BUILTIN_SETS.map((set) => (
            <div
              key={set.id}
              className="flex flex-wrap items-center gap-2 rounded-lg border border-border px-3 py-1.5 text-[13px]"
            >
              <span className="font-medium">{t(set.nameKey)}</span>
              <Tag>{set.kind === "domain" ? "DOMAIN" : "IP-CIDR"}</Tag>
              <Tag tone="live">{t("net.rules.builtin_tag")}</Tag>
              <span className="min-w-0 flex-1 truncate font-mono text-[11px] text-text-muted">
                {set.id}
              </span>
            </div>
          ))}
        </div>
      </Panel>

      <Panel
        title={t("net.rules.sets")}
        actions={
          <Button
            onClick={() =>
              setSetForm({
                id: newId("rs"),
                name: "",
                kind: "domain",
                entries: "",
              })
            }
          >
            {t("net.rules.add_set")}
          </Button>
        }
      >
        {profile.rule_sets.length === 0 ? (
          <Empty>{t("net.empty")}</Empty>
        ) : (
          <div className="flex flex-col gap-2">
            {profile.rule_sets.map((set) => (
              <div
                key={set.id}
                className="flex flex-wrap items-center gap-2 rounded-lg border border-border px-3 py-2 text-[13px]"
              >
                <span className="font-medium">{set.name}</span>
                <Tag>{set.kind === "domain" ? "DOMAIN" : "IP-CIDR"}</Tag>
                <Tag>{set.origin}</Tag>
                <span className="min-w-0 flex-1 truncate text-xs text-text-secondary">
                  {set.entries.slice(0, 6).join(", ")}
                  {set.entries.length > 6
                    ? ` … (${t("net.rules.entries", { n: set.entries.length })})`
                    : ""}
                </span>
                <Button
                  kind="ghost"
                  onClick={() =>
                    setSetForm({
                      id: set.id,
                      name: set.name,
                      kind: set.kind,
                      entries: set.entries.join("\n"),
                    })
                  }
                >
                  {t("net.edit")}
                </Button>
                <Button kind="ghost" onClick={() => removeRuleSet(set.id)}>
                  {t("net.delete")}
                </Button>
              </div>
            ))}
          </div>
        )}
      </Panel>

      <Panel title={t("net.rules.groups")}>
        {profile.groups.length === 0 ? (
          <Empty>{t("net.empty")}</Empty>
        ) : (
          <div className="flex flex-col gap-1.5 text-[13px]">
            {profile.groups.map((group) => (
              <div key={group.id} className="flex flex-wrap items-center gap-2">
                <span className="font-medium">{group.name}</span>
                <Tag>{t(`net.proxy.group.${group.group_type}`)}</Tag>
                <span className="min-w-0 flex-1 truncate text-xs text-text-secondary">
                  {group.members.length} · {group.selected ?? "—"}
                </span>
              </div>
            ))}
          </div>
        )}
        <div>
          <Link to="/network/groups" className="link text-[13px]">
            {t("net.proxy.groups")} →
          </Link>
        </div>
      </Panel>

      <details className="rounded-[12px] border border-border bg-card px-4 py-3">
        <summary className="flex cursor-pointer flex-wrap items-center gap-2 text-sm font-semibold">
          {t("net.rules.ai_collapse")}
          <span className="text-xs font-normal text-text-secondary">
            {ai.enabled ? t("net.ai.enabled") : t("net.ai.disabled")}
          </span>
        </summary>
        <div className="mt-3 flex flex-col gap-3">
          <div className="flex flex-wrap items-center gap-2">
            <Switch
              label={t("net.rules.ai_enable")}
              checked={ai.enabled}
              onChange={(checked) => updateAi({ enabled: checked })}
            />
            <span className="text-[13px]">{t("net.rules.ai_enable")}</span>
            <span className="flex-1" />
            {aiDraft && (
              <Button kind="ghost" onClick={() => setAiDraft(null)}>
                {t("net.cancel")}
              </Button>
            )}
            <Button
              busy={submit.busy}
              disabled={aiDraft === null}
              onClick={() => void saveAi()}
            >
              {t("net.save")}
            </Button>
          </div>
          <p className="text-xs text-text-secondary">
            {t("net.rules.ai_enable_hint")}
          </p>
          <Notice tone="warn">{t("net.rules.ai_agent_note")}</Notice>
          <div className="flex flex-col gap-2">
            {ai.providers.map((route, index) => (
              <div
                key={index}
                className="grid grid-cols-[minmax(100px,150px)_minmax(140px,1fr)_minmax(130px,180px)_auto] items-center gap-2"
              >
                <input
                  aria-label={t("net.rules.ai_provider")}
                  className="form-input h-8 py-1 font-mono text-xs"
                  placeholder="provider_id"
                  value={route.provider_id}
                  onChange={(e) =>
                    updateAi({
                      providers: ai.providers.map((item, i) =>
                        i === index
                          ? { ...item, provider_id: e.target.value }
                          : item
                      ),
                    })
                  }
                />
                <input
                  aria-label={t("net.rules.ai_host")}
                  className="form-input h-8 py-1 font-mono text-xs"
                  placeholder="api.example.com"
                  value={route.host}
                  onChange={(e) =>
                    updateAi({
                      providers: ai.providers.map((item, i) =>
                        i === index ? { ...item, host: e.target.value } : item
                      ),
                    })
                  }
                />
                <TargetSelect
                  label={t("net.rules.target")}
                  value={route.target}
                  nodes={nodes}
                  groups={groups}
                  onChange={(target: Target) =>
                    updateAi({
                      providers: ai.providers.map((item, i) =>
                        i === index ? { ...item, target } : item
                      ),
                    })
                  }
                />
                <Button
                  kind="ghost"
                  onClick={() =>
                    updateAi({
                      providers: ai.providers.filter((_, i) => i !== index),
                    })
                  }
                >
                  {t("net.delete")}
                </Button>
              </div>
            ))}
            <div>
              <Button
                onClick={() =>
                  updateAi({
                    providers: [
                      ...ai.providers,
                      { provider_id: "", host: "", target: { kind: "direct" } },
                    ],
                  })
                }
              >
                {t("net.rules.ai_add")}
              </Button>
            </div>
          </div>
        </div>
      </details>

      <Dialog
        open={smartOpen}
        title={t("net.rules.smart_dialog_title")}
        onClose={() => setSmartOpen(false)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setSmartOpen(false)}>
              {t("net.cancel")}
            </Button>
            <Button
              kind="primary"
              busy={submit.busy}
              disabled={
                smartExit.kind !== "outbound" && smartExit.kind !== "group"
              }
              onClick={() => void applySmart()}
            >
              {t("net.rules.smart_apply")}
            </Button>
          </>
        }
      >
        <p className="text-xs text-text-secondary">
          {t("net.rules.smart_replace_rules")}
        </p>
        <Field label={t("net.rules.smart_choose_exit")}>
          {() => (
            <div className="min-w-0 flex-1">
              <TargetSelect
                label={t("net.rules.smart_choose_exit")}
                value={smartExit}
                nodes={nodes}
                groups={groups}
                onChange={setSmartExit}
              />
            </div>
          )}
        </Field>
        {smartExit.kind === "direct" && (
          <Notice tone="warn">{t("net.proxy.smart_need_exit")}</Notice>
        )}
      </Dialog>

      <Dialog
        open={setForm !== null}
        title={t("net.rules.sets")}
        onClose={() => !submit.busy && setSetForm(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setSetForm(null)}>{t("net.cancel")}</Button>
            <Button
              kind="primary"
              busy={submit.busy}
              onClick={() => void saveRuleSet()}
            >
              {t("net.save")}
            </Button>
          </>
        }
      >
        {setForm && (
          <>
            <Field label={t("net.proxy.node_label")}>
              {({ id }) => (
                <input
                  id={id}
                  className="form-input"
                  value={setForm.name}
                  onChange={(e) =>
                    setSetForm({ ...setForm, name: e.target.value })
                  }
                />
              )}
            </Field>
            <Field label={t("net.rules.kind")}>
              {({ id }) => (
                <select
                  id={id}
                  className="form-input"
                  value={setForm.kind}
                  onChange={(e) =>
                    setSetForm({
                      ...setForm,
                      kind: e.target.value as RuleSet["kind"],
                    })
                  }
                >
                  <option value="domain">DOMAIN-SUFFIX</option>
                  <option value="ip_cidr">IP-CIDR</option>
                </select>
              )}
            </Field>
            <Field label={t("net.rules.rule_set_entries")}>
              {({ id }) => (
                <textarea
                  id={id}
                  className="form-input min-h-[140px] font-mono text-xs"
                  value={setForm.entries}
                  onChange={(e) =>
                    setSetForm({ ...setForm, entries: e.target.value })
                  }
                />
              )}
            </Field>
          </>
        )}
      </Dialog>
    </div>
  );
}
