import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { Menu, MenuItem } from "@/components/ui";
import { BrandMark, ToolLogo } from "@/components/ui/ToolLogo";
import { useI18n } from "@/lib/i18n";
import type {
  ActiveRequest,
  LineMember,
  RequestPage,
  RequestSummary,
} from "@/lib/bindings";
import { isConnected, lineProtocolOf, type Client } from "@/store/clients";
import { cn } from "@/lib/utils";
import { isDown, memberViews, type LineGroup } from "./model";
import { useLineText } from "./useLineText";
import type { LineActions } from "./useLineActions";
import { median } from "./Today";

interface Props {
  groups: LineGroup[];
  clients: Client[];
  today: RequestPage | null;
  running: boolean;
  actions: LineActions;
  now: number;
  onOpen: (protocol: string) => void;
  onClient: (id: string) => void;
}

const paths: Record<string, string> = {
  openai_responses: "/v1/responses",
  anthropic_messages: "/v1/messages",
  openai_chat_completions: "/v1/chat/completions",
};

export function RouteFlow({
  groups,
  clients,
  today,
  running,
  actions,
  now,
  onOpen,
  onClient,
}: Props) {
  const { t } = useI18n();
  const { protocol, lineName, member: describe } = useLineText();
  const [highlight, setHighlight] = useState<number | null>(null);
  const [reducedMotion, setReducedMotion] = useState(
    () =>
      window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false
  );
  useEffect(() => {
    const media = window.matchMedia?.("(prefers-reduced-motion: reduce)");
    if (!media) return;
    const update = () => setReducedMotion(media.matches);
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);
  const rows = useMemo(
    () =>
      groups.flatMap((group) => {
        const linked = clients.filter(
          (c) =>
            isConnected(c.status) && lineProtocolOf(c.entry) === group.protocol
        );
        const tools: (Client | null)[] = linked.length ? linked : [null];
        return tools.map((client, toolIndex) => {
          const match = (r: { client: string | null }) => {
            if (!client) return true;
            const name = r.client?.split("/", 1)[0].toLowerCase();
            return (
              name === client.entry.id ||
              name === client.entry.display_name.toLowerCase() ||
              (client.entry.id === "codex" && name === "codex_exec") ||
              (client.entry.id === "codeleveler" && name === "leveler")
            );
          };
          const requests =
            today && today.items.length === today.total
              ? today.items.filter(
                  (r) =>
                    match(r) &&
                    (r.route_profile_id
                      ? group.plans.some(
                          (p) => p.profile.id === r.route_profile_id
                        )
                      : r.route === paths[group.protocol])
                )
              : null;
          const active = group.current?.active.filter(match) ?? [];
          const last = group.current?.last_answer;
          const line = group.current;
          const expectedView =
            line && memberViews(line).find((view) => view.isExpected);
          const fault =
            expectedView &&
            (expectedView.tone === "bad" || expectedView.tone === "warn")
              ? expectedView
              : null;
          return {
            group,
            client,
            active,
            // 未上报工具名的请求只走协议共用的出站段，每个协议画一次。
            anonymous:
              client && toolIndex === 0 && line
                ? {
                    active: line.active.filter((r) => r.client === "Generic"),
                    answer: last?.client === "Generic" ? last : null,
                  }
                : null,
            fault,
            answer: last && match(last) ? last : null,
            count: requests?.length,
            latency: requests && median(requests),
          };
        });
      }),
    [groups, clients, today]
  );
  const peak = Math.max(
    1,
    ...rows.map((row) => row.count ?? row.active.length)
  );
  const defaultModels = new Map(
    actions.providers.map((p) => [p.id, p.default_model])
  );
  const model = (m: LineMember) =>
    m.model_override || defaultModels.get(m.provider_id) || m.provider_name;
  const height = rows.length * 64;
  return (
    <div className="route-card" role="group" aria-label={t("lines.flow")}>
      <div className="route-header" aria-hidden>
        <span>{t("lines.col.client_short")}</span>
        <span />
        <span>{t("lines.col.provider")}</span>
        <span>{t("lines.backup")}</span>
        <span>{t("req.today")}</span>
        <span>{t("lines.median")}</span>
        <span />
      </div>
      <div className="relative">
        <div className="route-wires" aria-hidden>
          <svg
            width="100%"
            height="100%"
            viewBox={"0 0 240 " + height}
            preserveAspectRatio="none"
          >
            {rows.map((row, index) => {
              const { group, client, count, active, fault, answer } = row;
              const y = index * 64 + 32;
              const hub =
                height / 2 +
                (rows.length < 2 ? 0 : (12 * index) / (rows.length - 1) - 6);
              const outgoing = `C 175 ${hub} 176 ${y} 237 ${y}`;
              const d = `M 3 ${y} C 64 ${y} 65 ${hub} 120 ${hub} ${outgoing}`;
              const broken =
                isDown(group) ||
                !!fault ||
                (client && client.status.state !== "connected");
              const animate = running && !broken && !reducedMotion;
              const width =
                0.75 + 0.5 * Math.ceil((3 * (count ?? active.length)) / peak);
              return (
                <g
                  key={client?.entry.id ?? group.protocol}
                  opacity={highlight === null || highlight === index ? 1 : 0.25}
                >
                  <path
                    data-client={client?.entry.id ?? group.protocol}
                    d={d}
                    stroke={
                      broken
                        ? "var(--color-warning)"
                        : highlight === index && !animate
                          ? "var(--color-text-muted)"
                          : "var(--color-line)"
                    }
                    fill="none"
                    strokeDasharray={!running || broken ? "3 4" : undefined}
                    strokeWidth={width}
                    vectorEffect="non-scaling-stroke"
                  />
                  {animate && highlight === index && (
                    <path
                      className="route-trace"
                      d={d}
                      pathLength="100"
                      strokeWidth={Math.max(2, width)}
                      strokeDasharray="100"
                    />
                  )}
                  {[3, 237].map((x) => (
                    <circle
                      key={x}
                      cx={x}
                      cy={y}
                      r="2"
                      fill="var(--color-bg)"
                      stroke={
                        broken
                          ? "var(--color-warning)"
                          : "var(--color-text-muted)"
                      }
                    />
                  ))}
                  {animate && (
                    <g key={group.current?.profile.id}>
                      <RoutePulses path={d} active={active} answer={answer} />
                      {row.anonymous && (
                        <RoutePulses
                          path={`M 120 ${hub} ${outgoing}`}
                          {...row.anonymous}
                        />
                      )}
                    </g>
                  )}
                </g>
              );
            })}
          </svg>
          <div className={cn("hub", !running && "off")}>
            <BrandMark />
          </div>
        </div>
        {rows.map(
          ({ group, client, active, answer, count, latency, fault }, index) => {
            const line = group.current;
            const first = line && memberViews(line)[0];
            const expected = line?.expected;
            const preferred = line?.members.find(
              (m) => m.provider_id === line.preferred_provider_id
            );
            const others =
              line?.profile.mode === "failover"
                ? line.members.filter(
                    (m) =>
                      m.provider_id !==
                        (line.preferred_provider_id ?? expected?.provider_id) &&
                      !m.routing_conditions
                  )
                : [];
            const conditional = line?.members.some((m) => m.routing_conditions);
            const backup = others.map(model).join(" · ");
            const replies = [
              ...new Set(
                active.flatMap((r) =>
                  r.current ? [r.current.provider_name] : []
                )
              ),
            ];
            const actual = [
              ...new Set(
                active.flatMap((r) => (r.current ? [r.current.model] : []))
              ),
            ].join(" · ");
            const state = client?.status.state;
            const title = protocol(group.protocol);
            const open = () => onOpen(group.protocol);
            const currentName = expected?.model || expected?.provider_name;
            const changed =
              preferred &&
              expected &&
              preferred.provider_id !== expected.provider_id;
            const previous = answer
              ? [answer.model, answer.provider].filter(Boolean).join(" · ")
              : null;
            return (
              <section
                key={client?.entry.id ?? group.protocol}
                aria-label={lineName(group.protocol)}
                className="route-row"
                onMouseEnter={() => setHighlight(index)}
                onMouseLeave={() => setHighlight(null)}
                onFocus={() => setHighlight(index)}
                onBlur={() => setHighlight(null)}
              >
                <button
                  className="flex min-w-0 items-center gap-2.5 text-left"
                  onClick={() => (client ? onClient(client.entry.id) : open())}
                  title={paths[group.protocol] ?? title}
                >
                  <ToolLogo
                    name={client?.entry.display_name ?? title}
                    id={client?.entry.id}
                  />
                  <span className="min-w-0">
                    <span className="block truncate font-medium">
                      {client?.entry.display_name ?? title}
                    </span>
                    <span
                      className={cn(
                        "block truncate text-xs",
                        state && state !== "connected"
                          ? "text-warning"
                          : "text-text-muted"
                      )}
                    >
                      {state
                        ? state === "connected"
                          ? title
                          : t(`client.state.${state}`)
                        : t("lines.no_client")}
                    </span>
                  </span>
                </button>
                <span />
                <div className="min-w-0 pr-3">
                  {line && expected ? (
                    <Menu
                      width={272}
                      label={t("lines.set_preferred")}
                      trigger={(props) => (
                        <button
                          {...props}
                          type="button"
                          title={
                            t("lines.expected_model") +
                            " · " +
                            currentName +
                            " · " +
                            expected.provider_name
                          }
                          className="model-picker"
                        >
                          <span
                            className={cn(
                              "truncate",
                              changed && "text-warning"
                            )}
                          >
                            {currentName}
                          </span>
                          <ChevronDown className="size-3.5 flex-none text-text-muted" />
                        </button>
                      )}
                    >
                      {(close) => (
                        <>
                          {line.members.map((m) => (
                            <MenuItem
                              key={m.provider_id}
                              disabled={
                                actions.busy ||
                                m === preferred ||
                                line.profile.selection_strategy !== "priority"
                              }
                              onClick={() => {
                                close();
                                void actions.setPreferred(line, m);
                              }}
                            >
                              <span className="truncate">
                                {model(m)} · {m.provider_name}{" "}
                                {m === preferred && t("lines.member.preferred")}
                              </span>
                            </MenuItem>
                          ))}
                          <MenuItem
                            onClick={() => {
                              close();
                              open();
                            }}
                          >
                            {t("lines.open_line", { name: title })}
                          </MenuItem>
                        </>
                      )}
                    </Menu>
                  ) : (
                    <button
                      className="block w-full truncate text-left text-error"
                      onClick={open}
                    >
                      {line
                        ? t("lines.cant_take", { name: title })
                        : t("lines.no_plan")}
                    </button>
                  )}
                  <div
                    className={cn(
                      "mt-1 truncate text-xs",
                      fault ? "text-warning" : "text-text-secondary"
                    )}
                    title={actual || previous || undefined}
                  >
                    {replies.length ? (
                      <>
                        <span>
                          {t("lines.member.active")} · {replies.join("、")}
                        </span>{" "}
                        · {actual}
                      </>
                    ) : fault && line ? (
                      describe(fault, line, now)
                    ) : !expected && first ? (
                      describe(first, line, now)
                    ) : previous ? (
                      t("lines.answered") + " · " + previous
                    ) : (
                      expected &&
                      t("lines.expected_model") + " · " + expected.provider_name
                    )}
                  </div>
                </div>
                <button
                  onClick={open}
                  className="min-w-0 pr-2 text-left text-xs"
                  title={backup}
                >
                  <span
                    className={cn("block truncate", changed && "text-warning")}
                  >
                    {changed
                      ? t("lines.member.preferred") + " · " + model(preferred)
                      : backup || (conditional ? t("lines.conditional") : "—")}
                  </span>
                  {line && (
                    <span className="block truncate text-text-muted">
                      {t(`lines.mode.${line.profile.mode}`)} ·{" "}
                      {t(`lines.strategy.${line.profile.selection_strategy}`)}
                    </span>
                  )}
                </button>
                <span>{count ?? "—"}</span>
                <span className="font-mono text-xs text-text-secondary">
                  {latency ?? "—"}
                </span>
                <button
                  onClick={open}
                  aria-label={t("lines.open_line", { name: title })}
                  className="grid h-8 place-items-end items-center"
                >
                  <ChevronRight className="size-4 text-text-muted" />
                </button>
              </section>
            );
          }
        )}
      </div>
    </div>
  );
}

// 同一路线的并发光点错开，流量突增时限制同时绘制的数量。
const MAX_PULSES = 4;

function RoutePulses({
  path,
  active,
  answer,
}: {
  path: string;
  active: ActiveRequest[];
  answer: RequestSummary | null;
}) {
  const [pulses, setPulses] = useState<{ id: string; delay: number }[]>([]);
  const previousAnswer = useRef(answer?.request_id);
  const seen = useRef(new Map<string, number>());

  useEffect(() => {
    const incoming: string[] = [];
    for (const { request_id, current } of active) {
      if (!current || seen.current.get(request_id) === current.index) continue;
      seen.current.set(request_id, current.index);
      incoming.push(request_id + ":" + current.index);
    }

    // 网关可能在两次快照之间就完成了短请求。首次加载的历史应答不播放。
    if (
      answer &&
      answer.request_id !== previousAnswer.current &&
      !seen.current.has(answer.request_id) &&
      Date.now() - Date.parse(answer.timestamp) < 3000
    ) {
      incoming.push(answer.request_id);
    }
    previousAnswer.current = answer?.request_id;
    if (seen.current.size > 128) {
      const live = new Set(active.map((r) => r.request_id));
      for (const id of seen.current.keys()) {
        if (!live.has(id)) seen.current.delete(id);
      }
    }
    if (!incoming.length) return;
    setPulses((current) => [
      ...current,
      ...incoming
        .slice(0, MAX_PULSES - current.length)
        .map((id, i) => ({ id, delay: i * 190 })),
    ]);
  }, [active, answer]);

  return pulses.map(({ id, delay }) => (
    <g
      key={id}
      className="route-pulse"
      style={{ animationDelay: delay + "ms" }}
      onAnimationEnd={(event) => {
        if (event.target === event.currentTarget)
          setPulses((items) => items.filter((item) => item.id !== id));
      }}
    >
      <path
        d={path}
        pathLength="100"
        strokeWidth="2.5"
        strokeDasharray="0 103 7 0"
        opacity=".32"
      />
      <path
        d={path}
        pathLength="100"
        strokeWidth="10"
        strokeDasharray=".1 110"
        opacity=".12"
      />
      <path
        d={path}
        pathLength="100"
        strokeWidth="5"
        strokeDasharray=".1 110"
      />
    </g>
  ));
}
