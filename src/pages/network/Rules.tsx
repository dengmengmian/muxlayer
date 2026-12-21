import { useState } from "react";
import { Link } from "react-router-dom";
import {
  Button,
  Dialog,
  Field,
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

const loadProfile = () => networkApi.getActiveProfile();

interface RuleSetForm {
  id: string;
  name: string;
  kind: RuleSet["kind"];
  entries: string;
}

export function Rules() {
  const { t } = useI18n();
  const res = useResource(loadProfile, 5000);
  const submit = useSubmit();
  const [rulesDraft, setRulesDraft] = useState<Rule[] | null>(null);
  const [setForm, setSetForm] = useState<RuleSetForm | null>(null);
  const [aiDraft, setAiDraft] = useState<AiRoutingConfig | null>(null);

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
  const profile = res.data;
  const nodes = configNodes(profile.nodes);
  const groups = configGroups(profile.groups);
  const rules = rulesDraft ?? profile.rules;
  const ai = aiDraft ?? profile.ai_routing;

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

  return (
    <div className="flex flex-col gap-4">
      {res.error && <Notice tone="warn">{res.error}</Notice>}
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
        <RuleEditor
          rules={rules}
          onChange={setRulesDraft}
          nodes={nodes}
          groups={groups}
          ruleSets={profile.rule_sets}
          allowReorder
        />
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
                  {set.entries.length > 6 ? ` … (${set.entries.length})` : ""}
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
                  {group.members.length} members
                  {group.selected ? ` · selected ${group.selected}` : ""}
                </span>
              </div>
            ))}
          </div>
        )}
        <div>
          <Link to="/network/proxy" className="link text-[13px]">
            {t("net.proxy.groups")} →
          </Link>
        </div>
      </Panel>

      <Panel
        title={t("net.rules.ai_title")}
        hint="Agent 级路由当前仅保存与校验，不参与 M1 流量转发"
        actions={
          <>
            {aiDraft && (
              <Button kind="ghost" onClick={() => setAiDraft(null)}>
                {t("net.cancel")}
              </Button>
            )}
            <Button
              kind={aiDraft ? "primary" : "default"}
              busy={submit.busy}
              disabled={aiDraft === null}
              onClick={() => void saveAi()}
            >
              {t("net.save")}
            </Button>
          </>
        }
      >
        <div className="flex items-center gap-2">
          <Switch
            label={t("net.rules.ai_enable")}
            checked={ai.enabled}
            onChange={(checked) => updateAi({ enabled: checked })}
          />
          <span>{t("net.rules.ai_enable")}</span>
        </div>
        <p className="text-xs text-text-secondary">
          {t("net.rules.ai_enable_hint")}
        </p>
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
      </Panel>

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
