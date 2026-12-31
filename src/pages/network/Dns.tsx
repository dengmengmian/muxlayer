import { NetworkPager, pageItems } from "./NetworkPager";
import { Link } from "react-router-dom";
import { useRef, useState } from "react";
import {
  Button,
  Field,
  UnsavedGuard,
  LoadFailed,
  Loading,
  Notice,
  Switch,
  Tag,
} from "@/components/ui";
import { errorText, networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import type {
  DnsConfig,
  DnsLookupResult,
  DnsServer,
  Profile,
} from "@/types/network";
import {
  Empty,
  formatTime,
  newId,
  Panel,
  useResource,
  useSubmit,
} from "./shared";

const loadDns = () =>
  Promise.all([networkApi.dnsState(), networkApi.getActiveProfile()]).then(
    ([state, profile]) => ({ state, profile })
  );

const PROTOCOLS: DnsServer["protocol"][] = ["udp", "tcp", "dot", "doh"];

export function Dns({ lookupOnly }: { lookupOnly: boolean }) {
  const { t } = useI18n();
  const res = useResource(loadDns, 3000);
  const submit = useSubmit();
  const [draft, setDraft] = useState<DnsConfig | null>(null);
  const [page, setPage] = useState(1);
  const [host, setHost] = useState("");
  const lookupId = useRef(0);
  const [lookupError, setLookupError] = useState<string | null>(null);
  const [lookup, setLookup] = useState<DnsLookupResult | null>(null);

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
  const { state, profile } = res.data;
  const config = draft ?? state.config;

  const update = (patch: Partial<DnsConfig>) =>
    setDraft({ ...config, ...patch });
  const updateServer = (index: number, patch: Partial<DnsServer>) =>
    update({
      servers: config.servers.map((server, i) =>
        i === index ? { ...server, ...patch } : server
      ),
    });
  const updateSplit = (
    index: number,
    patch: { suffix?: string; server_id?: string }
  ) =>
    update({
      split: config.split.map((rule, i) =>
        i === index ? { ...rule, ...patch } : rule
      ),
    });

  const save = async () => {
    const next: Profile = { ...profile, dns: config };
    const ok = await submit.run(
      () => networkApi.saveProfile(next),
      t("net.save")
    );
    if (ok) {
      setDraft(null);
      void res.refreshSilent();
    }
  };

  const resetLookup = () => {
    lookupId.current++;
    setLookup(null);
    setLookupError(null);
  };

  const runLookup = async () => {
    if (!host.trim()) return;
    resetLookup();
    const id = lookupId.current;
    try {
      const result = await networkApi.dnsLookup(host.trim());
      if (id !== lookupId.current) return;
      setLookup(result);
      void res.refreshSilent();
    } catch (reason) {
      if (id === lookupId.current) setLookupError(errorText(reason));
    }
  };

  return (
    <div className="flex flex-col gap-4">
      <UnsavedGuard dirty={draft !== null} />
      {res.error && <Notice tone="warn">{res.error}</Notice>}
      {lookupOnly ? (
        <>
          <div className="grid grid-cols-[repeat(auto-fit,minmax(300px,1fr))] gap-4">
            <Panel
              title={t("net.dns.title")}
              hint={t("net.dns.cache_stats", {
                hits: state.cache_hits,
                misses: state.cache_misses,
                entries: state.cache_entries,
              })}
              actions={
                <>
                  <Link className="link text-xs" to="/network/dns">
                    {t("net.tab.dns")} <span aria-hidden>→</span>
                  </Link>
                  <Button
                    kind="ghost"
                    busy={submit.busy}
                    onClick={() =>
                      void submit
                        .run(
                          () => networkApi.clearDnsCache(),
                          t("net.dns.clear_cache")
                        )
                        .then(() => res.refreshSilent())
                    }
                  >
                    {t("net.dns.clear_cache")}
                  </Button>
                </>
              }
            >
              <div className="flex flex-col gap-1 text-xs text-text-secondary">
                <span>
                  {t("net.dns.ingress_stats", {
                    queries: state.ingress.queries,
                    fake: state.ingress.fake_answers,
                    direct: state.ingress.direct_answers,
                    forwarded: state.ingress.forwarded,
                    rejected: state.ingress.rejected,
                    failures: state.ingress.failures,
                  })}
                </span>
                <span>
                  {t("net.dns.fake_entries", {
                    fake: state.ingress.fake_entries,
                    evidence: state.ingress.evidence_entries,
                  })}
                </span>
                <span>{state.queries} queries</span>
              </div>
              <Notice tone="neutral">{t("net.dns.doh_boundary")}</Notice>
            </Panel>
            <Panel title={t("net.dns.lookup")}>
              <div className="flex items-center gap-2">
                <input
                  aria-label={t("net.dns.host")}
                  className="form-input h-8 py-1"
                  placeholder="example.com"
                  value={host}
                  onChange={(e) => {
                    resetLookup();
                    setHost(e.target.value);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void runLookup();
                  }}
                />
                <Button
                  busy={submit.busy}
                  disabled={!host.trim()}
                  onClick={() => void runLookup()}
                >
                  {t("net.dns.lookup")}
                </Button>
              </div>
              {lookupError && <Notice tone="bad">{lookupError}</Notice>}
              {lookup && (
                <div className="flex flex-col gap-1 rounded-lg bg-card-secondary p-2 text-[13px]">
                  <div className="flex items-center gap-2">
                    <Tag tone={lookup.addresses.length > 0 ? "live" : "bad"}>
                      {lookup.addresses.length > 0
                        ? t("net.proxy.available")
                        : t("net.proxy.unavailable")}
                    </Tag>
                    <span className="font-mono text-xs">
                      {lookup.source}
                      {lookup.cached ? " · cached" : ""} · {lookup.duration_ms}{" "}
                      ms
                    </span>
                  </div>
                  <div className="font-mono text-xs [overflow-wrap:anywhere]">
                    {lookup.addresses.length > 0
                      ? lookup.addresses.join(", ")
                      : "—"}
                  </div>
                </div>
              )}
            </Panel>
          </div>

          <Panel title={t("net.dns.recent")}>
            {state.recent.length === 0 ? (
              <Empty>{t("net.dns.recent_empty")}</Empty>
            ) : (
              <div className="flex flex-col divide-y divide-border">
                {pageItems(
                  [...state.recent].sort((a, b) => b.at_ms - a.at_ms),
                  page
                ).map((item, index) => (
                  <div
                    key={`${item.at_ms}-${index}`}
                    className="flex flex-wrap items-center gap-x-3 gap-y-1 py-1.5 text-xs"
                  >
                    <span className="tabular-nums text-text-muted">
                      {formatTime(item.at_ms)}
                    </span>
                    <span className="min-w-[160px] font-mono">
                      {item.domain}
                    </span>
                    <Tag tone={item.rcode === 0 ? "live" : "bad"}>
                      rcode {item.rcode}
                    </Tag>
                    <span className="text-text-secondary">
                      {t(`net.dns.recent_path.${item.path}`, item.path)}
                    </span>
                    <span className="min-w-0 flex-1 truncate text-text-secondary">
                      {item.rule_label ?? "—"} → {item.outbound_label ?? "—"}
                    </span>
                    <span className="font-mono text-text-muted">
                      {item.duration_ms} ms{item.cached ? " · cache" : ""}
                    </span>
                  </div>
                ))}
              </div>
            )}
            <NetworkPager
              page={page}
              total={state.recent.length}
              onChange={setPage}
            />
          </Panel>
        </>
      ) : (
        <Panel
          title={t("net.tab.dns")}
          hint={t("net.dns.outbound_unsupported")}
          actions={
            <>
              <Link className="link text-xs" to="/network/lookup">
                {t("net.tab.lookup")} <span aria-hidden>→</span>
              </Link>
              {draft && (
                <Button kind="ghost" onClick={() => setDraft(null)}>
                  {t("net.cancel")}
                </Button>
              )}
              <Button
                kind={draft ? "primary" : "default"}
                busy={submit.busy}
                disabled={!draft}
                onClick={() => void save()}
              >
                {t("net.save")}
              </Button>
            </>
          }
        >
          <Field label={t("net.dns.route")}>
            {({ id }) => (
              <select
                id={id}
                className="form-input"
                value={config.default_route.kind}
                onChange={(e) =>
                  update({
                    default_route:
                      e.target.value === "direct"
                        ? { kind: "direct" }
                        : { kind: "system" },
                  })
                }
              >
                <option value="system">{t("net.dns.route_system")}</option>
                <option value="direct">{t("net.dns.route_direct")}</option>
              </select>
            )}
          </Field>
          <div className="flex flex-wrap gap-x-4 gap-y-2">
            <label className="flex items-center gap-2">
              <Switch
                label={t("net.dns.cache")}
                checked={config.cache}
                onChange={(checked) => update({ cache: checked })}
              />
              {t("net.dns.cache")}
            </label>
            <label className="flex items-center gap-2">
              <Switch
                label={t("net.dns.ipv4")}
                checked={config.ipv4}
                onChange={(checked) => update({ ipv4: checked })}
              />
              {t("net.dns.ipv4")}
            </label>
            <label className="flex items-center gap-2">
              <Switch
                label={t("net.dns.ipv6")}
                checked={config.ipv6}
                onChange={(checked) => update({ ipv6: checked })}
              />
              {t("net.dns.ipv6")}
            </label>
            <label className="flex items-center gap-2">
              <Switch
                label={t("net.dns.fake_ip")}
                checked={config.fake_ip}
                onChange={(checked) => update({ fake_ip: checked })}
              />
              {t("net.dns.fake_ip")}
            </label>
          </div>
          <p className="text-xs text-text-secondary">
            {t("net.dns.fake_ip_hint")}
          </p>
          <Field label={t("net.dns.ttl")}>
            {({ id }) => (
              <input
                id={id}
                className="form-input w-[120px]"
                inputMode="numeric"
                value={String(config.cache_ttl_seconds)}
                onChange={(e) =>
                  update({ cache_ttl_seconds: Number(e.target.value) || 0 })
                }
              />
            )}
          </Field>
          <Field label={t("net.dns.leak")}>
            {({ id }) => (
              <select
                id={id}
                className="form-input"
                value={config.leak_policy}
                onChange={(e) =>
                  update({
                    leak_policy: e.target.value as DnsConfig["leak_policy"],
                  })
                }
              >
                <option value="fail_closed">
                  {t("net.dns.leak_fail_closed")}
                </option>
                <option value="allow_local_fallback">
                  {t("net.dns.leak_fallback")}
                </option>
              </select>
            )}
          </Field>

          <div className="flex flex-col gap-2 border-t border-border pt-3">
            <div className="flex items-center gap-2">
              <h3 className="flex-1 text-sm font-semibold">
                {t("net.dns.servers")}
              </h3>
              <Button
                onClick={() =>
                  update({
                    servers: [
                      ...config.servers,
                      {
                        id: newId("dns"),
                        name: "",
                        protocol: "udp",
                        address: "",
                        via: null,
                      },
                    ],
                  })
                }
              >
                {t("net.dns.add_server")}
              </Button>
            </div>
            {config.servers.length === 0 ? (
              <Empty>{t("net.empty")}</Empty>
            ) : (
              config.servers.map((server, index) => (
                <div
                  key={server.id}
                  className="grid grid-cols-[minmax(90px,130px)_90px_minmax(160px,1fr)_auto] items-center gap-2"
                >
                  <input
                    aria-label={t("net.proxy.node_label")}
                    className="form-input h-8 py-1"
                    value={server.name}
                    onChange={(e) =>
                      updateServer(index, { name: e.target.value })
                    }
                  />
                  <select
                    aria-label={t("net.proxy.protocol")}
                    className="form-input h-8 py-1"
                    value={server.protocol}
                    onChange={(e) =>
                      updateServer(index, {
                        protocol: e.target.value as DnsServer["protocol"],
                      })
                    }
                  >
                    {PROTOCOLS.map((protocol) => (
                      <option key={protocol} value={protocol}>
                        {protocol.toUpperCase()}
                      </option>
                    ))}
                  </select>
                  <input
                    aria-label={t("net.proxy.endpoint")}
                    className="form-input h-8 py-1 font-mono text-xs"
                    placeholder={
                      server.protocol === "doh" ? "https://..." : "1.1.1.1:53"
                    }
                    value={server.address}
                    onChange={(e) =>
                      updateServer(index, { address: e.target.value })
                    }
                  />
                  <Button
                    kind="ghost"
                    onClick={() =>
                      update({
                        servers: config.servers.filter((_, i) => i !== index),
                      })
                    }
                  >
                    {t("net.delete")}
                  </Button>
                </div>
              ))
            )}
          </div>

          <div className="flex flex-col gap-2 border-t border-border pt-3">
            <div className="flex items-center gap-2">
              <h3 className="flex-1 text-sm font-semibold">
                {t("net.dns.split")}
              </h3>
              <Button
                disabled={config.servers.length === 0}
                onClick={() =>
                  update({
                    split: [
                      ...config.split,
                      { suffix: "", server_id: config.servers[0]?.id ?? "" },
                    ],
                  })
                }
              >
                {t("net.dns.add_split")}
              </Button>
            </div>
            <p className="text-xs text-text-secondary">
              {t("net.dns.split_hint")}
            </p>
            {config.split.map((rule, index) => (
              <div
                key={index}
                className="grid grid-cols-[minmax(140px,1fr)_minmax(120px,180px)_auto] items-center gap-2"
              >
                <input
                  aria-label={t("net.connections.domain")}
                  className="form-input h-8 py-1 font-mono text-xs"
                  placeholder="corp.example"
                  value={rule.suffix}
                  onChange={(e) =>
                    updateSplit(index, { suffix: e.target.value })
                  }
                />
                <select
                  aria-label={t("net.dns.servers")}
                  className="form-input h-8 py-1"
                  value={rule.server_id}
                  onChange={(e) =>
                    updateSplit(index, { server_id: e.target.value })
                  }
                >
                  {config.servers.map((server) => (
                    <option key={server.id} value={server.id}>
                      {server.name || server.address || server.id}
                    </option>
                  ))}
                </select>
                <Button
                  kind="ghost"
                  onClick={() =>
                    update({
                      split: config.split.filter((_, i) => i !== index),
                    })
                  }
                >
                  {t("net.delete")}
                </Button>
              </div>
            ))}
          </div>
        </Panel>
      )}
    </div>
  );
}
