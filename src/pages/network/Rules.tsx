import { NetworkPager, pageItems } from "./NetworkPager";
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
  Tag,
} from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import type { Profile, Rule, RuleSet } from "@/types/network";
import {
  focusMatchedRule,
  configGroups,
  configNodes,
  Empty,
  newId,
  Panel,
  RuleEditor,
  TargetSelect,
  targetLabel,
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

function parseDestination(value: string, domainKind: string) {
  if (value === "localhost") return { kind: "domain", value };
  if (value.includes(":") || /^[\d.]+(?:\/.*)?$/.test(value)) {
    const [host, prefix, extra] = value.split("/");
    const ipv6 = host.includes(":");
    const bits = ipv6 ? 128 : 32;
    if (
      extra !== undefined ||
      (prefix !== undefined &&
        (!/^\d{1,3}$/.test(prefix) || Number(prefix) > bits))
    )
      return null;
    if (ipv6) {
      if (!/^[a-f0-9:.]+$/.test(host) || !URL.canParse("http://[" + host + "]"))
        return null;
    } else if (
      host.split(".").length !== 4 ||
      host
        .split(".")
        .some((part) => !/^(0|[1-9]\d{0,2})$/.test(part) || Number(part) > 255)
    )
      return null;
    return {
      kind: "ip_cidr",
      value: host + "/" + (prefix === undefined ? bits : Number(prefix)),
      no_resolve: true,
    };
  }
  if (
    value.length > 253 ||
    !value.includes(".") ||
    value
      .split(".")
      .some((part) => !/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(part))
  )
    return null;
  return { kind: domainKind, value };
}

const loadRules = () =>
  Promise.all([
    networkApi.getActiveProfile(),
    networkApi.connectionsView(),
  ]).then(([profile, connections]) => ({ profile, connections }));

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
  const [website, setWebsite] = useState<Rule | null>(null);
  const [invalid, setInvalid] = useState("");
  const [groupPage, setGroupPage] = useState(1);
  const [ruleSetPage, setRuleSetPage] = useState(1);
  const [page, setPage] = useState(1);
  const [advanced, setAdvanced] = useState(false);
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
  const rejectDefault = profile.runtime.default_target.kind === "reject";
  const proxyDefault =
    !rejectDefault &&
    profile.runtime.default_target.kind !== "direct" &&
    nodes.length > 0;
  const showDefaults =
    profile.runtime.mode === "rule" &&
    proxyDefault &&
    !profile.runtime.imported_match;
  const builtinRule = (id: string) =>
    profile.rules.find(
      (rule) => rule.enabled && rule.kind === "rule_set" && rule.value === id
    );
  const hasCustomDefaults = BUILTIN_SETS.some(
    (set) => (builtinRule(set.id)?.target.kind ?? "direct") !== "direct"
  );
  const defaultFocus =
    !!focusId &&
    [
      "smart_localhost",
      "smart_private",
      "smart_cn_domains",
      "smart_cn_cidr",
    ].includes(focusId) &&
    !rules.some((rule) => rule.id === focusId);
  const detailed = advanced || !!focusId || !!rulesDraft;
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

  return (
    <div className="mx-auto flex w-full max-w-[1120px] flex-col gap-4">
      <UnsavedGuard dirty={rulesDraft !== null} />
      {res.error && <Notice tone="warn">{res.error}</Notice>}

      {profile.runtime.mode !== "rule" && (
        <Notice
          tone="warn"
          action={
            <Button
              busy={submit.busy}
              onClick={() =>
                void persist({ runtime: { ...profile.runtime, mode: "rule" } })
              }
            >
              {t("net.mode.rule")}
            </Button>
          }
        >
          {t("net.rules.paused")}
        </Notice>
      )}
      <Panel
        title={t("net.rules.global")}
        actions={
          <>
            <Button
              kind="primary"
              disabled={!!rulesDraft || submit.busy}
              onClick={() => {
                setInvalid("");
                setWebsite({
                  id: newId("rule"),
                  kind: "domain_suffix",
                  value: "",
                  target: profile.runtime.default_target,
                  enabled: true,
                });
              }}
            >
              {t(detailed ? "net.rules.batchAdd" : "net.rules.add_rule")}
            </Button>
            {rulesDraft && (
              <>
                <Button kind="ghost" onClick={() => setRulesDraft(null)}>
                  {t("net.cancel")}
                </Button>
                <Button
                  kind="primary"
                  busy={submit.busy}
                  onClick={() => void saveRules()}
                >
                  {t("net.save")}
                </Button>
              </>
            )}
          </>
        }
      >
        {focusId &&
          focusId !== "__default__" &&
          !defaultFocus &&
          !rules.some((rule) => rule.id === focusId) && (
            <Notice tone="warn">
              {t("net.rules.missing", { id: focusId })}
            </Notice>
          )}
        {!focusId && (
          <button
            className="link self-start text-xs"
            disabled={!!rulesDraft}
            onClick={() => setAdvanced(!advanced)}
          >
            {t("net.rules.advanced")} {detailed ? "▾" : "▸"}
          </button>
        )}
        {!detailed ? (
          <div className="divide-y divide-border text-[13px]">
            {pageItems(rules, page).map((rule) => (
              <button
                key={rule.id}
                className="grid w-full grid-cols-[1fr_1fr_auto] gap-2 py-3 text-left hover:bg-hover"
                onClick={() => setAdvanced(true)}
              >
                <span className="truncate">
                  {rule.kind === "rule_set"
                    ? (ruleSetOptions.find((set) => set.id === rule.value)
                        ?.name ?? rule.value)
                    : rule.value}
                </span>
                <span className="truncate">
                  {targetLabel(rule.target, profile)}
                </span>
                <span className="text-xs text-text-muted">
                  {rule.enabled
                    ? t("net.rules.hits") + " " + (hits[rule.id] ?? 0)
                    : t("net.disabled")}{" "}
                  ›
                </span>
              </button>
            ))}
            <NetworkPager page={page} total={rules.length} onChange={setPage} />
          </div>
        ) : (
          <>
            <p className="text-xs text-text-secondary">
              {t("net.rules.priority_hint")}
            </p>
            <RuleEditor
              initialPage={page}
              focusId={focusId}
              rules={rules}
              onChange={setRulesDraft}
              nodes={nodes}
              groups={groups}
              ruleSets={ruleSetOptions}
              allowReorder
              hits={hits}
            />
          </>
        )}
        <div
          aria-current={defaultFocus ? "true" : undefined}
          ref={defaultFocus ? focusMatchedRule : undefined}
          tabIndex={defaultFocus ? -1 : undefined}
          className="flex items-center gap-3 rounded-md border-t border-border pt-3 aria-current:bg-selected aria-current:ring-1 aria-current:ring-accent"
        >
          {profile.runtime.mode === "rule" && (
            <p className="text-[13px] text-text-secondary">
              {rejectDefault
                ? t("net.rules.reject_default")
                : nodes.length === 0
                  ? t("net.rules.no_nodes")
                  : proxyDefault
                    ? profile.runtime.imported_match
                      ? t("net.rules.imported_match")
                      : hasCustomDefaults
                        ? t("net.rules.custom_desc")
                        : t("net.rules.smart_desc")
                    : t("net.rules.direct_default")}
            </p>
          )}
        </div>
        {showDefaults && (
          <div className="space-y-2">
            <p className="text-xs text-text-secondary">
              {t("net.rules.loopback")}
            </p>
            {BUILTIN_SETS.map((set) => {
              const override = builtinRule(set.id);
              return (
                <div key={set.id} className="flex items-center gap-2 text-xs">
                  <span className="w-28 font-medium">{t(set.nameKey)}</span>
                  <fieldset
                    className="w-[200px]"
                    disabled={!!rulesDraft || submit.busy}
                  >
                    <TargetSelect
                      label={t(set.nameKey)}
                      nodes={nodes}
                      groups={groups}
                      value={override?.target ?? { kind: "direct" }}
                      onChange={(target) => {
                        const next = override
                          ? profile.rules.map((rule) =>
                              rule.id === override.id
                                ? { ...rule, target }
                                : rule
                            )
                          : [
                              ...profile.rules,
                              {
                                id: newId("rule"),
                                kind: "rule_set",
                                value: set.id,
                                enabled: true,
                                no_resolve: set.kind === "ip_cidr",
                                target,
                              },
                            ];
                        void persist({ rules: next });
                      }}
                    />
                  </fieldset>
                </div>
              );
            })}
          </div>
        )}
        <div
          aria-current={focusId === "__default__" ? "true" : undefined}
          ref={focusId === "__default__" ? focusMatchedRule : undefined}
          tabIndex={focusId === "__default__" ? -1 : undefined}
          className="mt-1 flex scroll-m-4 flex-wrap items-center gap-2 rounded-md aria-current:bg-selected aria-current:ring-1 aria-current:ring-accent border-t border-border pt-3 text-xs text-text-secondary"
        >
          <span className="font-medium text-text-primary">
            {t("net.proxy.default_exit_col")}
          </span>
          <div className="w-[200px]">
            <TargetSelect
              label={t("net.proxy.default_exit_col")}
              value={profile.runtime.default_target}
              nodes={nodes}
              groups={groups}
              allowReject={rejectDefault}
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

      <Dialog
        title={t("net.rules.add_rule")}
        open={!!website}
        onClose={() => setWebsite(null)}
        locked={submit.busy}
        footer={
          <Button
            kind="primary"
            busy={submit.busy}
            disabled={!website?.value.replace(/[\s,，;；]/g, "")}
            onClick={async () => {
              if (!website) return;
              const values = website.value
                .trim()
                .toLowerCase()
                .split(/[\s,，;；]+/)
                .filter(Boolean);
              const additions: Rule[] = [];
              const seen = new Set<string>();
              for (const value of values) {
                const parsed = parseDestination(value, website.kind);
                if (!parsed) {
                  setInvalid(value);
                  return;
                }
                if (seen.has(parsed.value)) continue;
                seen.add(parsed.value);
                additions.push({
                  ...website,
                  ...parsed,
                  id: additions.length ? newId("rule") : website.id,
                });
              }
              if (
                additions.length &&
                (await persist({ rules: [...additions, ...profile.rules] }))
              ) {
                setPage(1);
                setWebsite(null);
              }
            }}
          >
            {t("net.save")}
          </Button>
        }
      >
        {website && (
          <>
            <label className="space-y-2 text-[13px]">
              {t("net.rules.domainName")}
              <textarea
                className="form-input min-h-[132px] font-mono text-xs"
                aria-label={t("net.rules.domainName")}
                rows={5}
                value={website.value}
                placeholder={"github.com\n192.168.1.10\n10.0.0.0/8"}
                onChange={(e) => {
                  setInvalid("");
                  setWebsite({ ...website, value: e.target.value });
                }}
              />
            </label>
            <p className="text-xs text-text-secondary">
              {t("net.rules.batchHint")}
            </p>
            {invalid && (
              <Notice tone="bad">
                {t("net.rules.domainError", { value: invalid })}
              </Notice>
            )}
            <label className="flex items-center gap-2 text-[13px]">
              <input
                type="checkbox"
                checked={website.kind === "domain_suffix"}
                onChange={(e) =>
                  setWebsite({
                    ...website,
                    kind: e.target.checked ? "domain_suffix" : "domain",
                  })
                }
              />
              {t("net.rules.subdomains")}
            </label>
            <label className="space-y-2 text-[13px]">
              {t("net.rules.line")}
              <TargetSelect
                label={t("net.rules.line")}
                value={website.target}
                nodes={nodes}
                groups={groups}
                onChange={(target) => setWebsite({ ...website, target })}
              />
            </label>
            <p className="text-xs text-text-secondary">
              {t("net.rules.first")}
            </p>
          </>
        )}
      </Dialog>
      <details className="space-y-3">
        <summary className="cursor-pointer text-[13px] font-medium">
          {t("net.rules.builtin_sets")} · {t("net.home.groups")}
        </summary>
        <p className="text-xs text-text-secondary">
          {t("net.rules.builtin_note")}
        </p>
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
              {pageItems(profile.rule_sets, ruleSetPage).map((set) => (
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
          <NetworkPager
            page={ruleSetPage}
            total={profile.rule_sets.length}
            onChange={setRuleSetPage}
          />
        </Panel>

        <Panel title={t("net.rules.groups")}>
          {profile.groups.length === 0 ? (
            <Empty>{t("net.empty")}</Empty>
          ) : (
            <div className="flex flex-col gap-1.5 text-[13px]">
              {pageItems(profile.groups, groupPage).map((group) => (
                <div
                  key={group.id}
                  className="flex flex-wrap items-center gap-2"
                >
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
          <NetworkPager
            page={groupPage}
            total={profile.groups.length}
            onChange={setGroupPage}
          />
        </Panel>
      </details>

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
