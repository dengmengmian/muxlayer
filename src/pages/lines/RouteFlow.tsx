import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { Menu, MenuItem } from "@/components/ui";
import { BrandMark, ToolLogo } from "@/components/ui/ToolLogo";
import { useI18n } from "@/lib/i18n";
import type { LineMember, RequestPage } from "@/lib/bindings";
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
  const rows = useMemo(
    () =>
      groups.flatMap((group) => {
        const linked = clients.filter(
          (c) =>
            isConnected(c.status) && lineProtocolOf(c.entry) === group.protocol
        );
        const tools: (Client | null)[] = linked.length ? linked : [null];
        return tools.map((client) => {
          const match = (r: { client: string | null }) =>
            client
              ? r.client === client.entry.id ||
                r.client === client.entry.display_name
              : true;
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
            {rows.map(({ group, client, count, active, fault }, index) => {
              const y = index * 64 + 32;
              const hub =
                height / 2 +
                (rows.length < 2 ? 0 : (12 * index) / (rows.length - 1) - 6);
              const d = `M 3 ${y} C 64 ${y} 65 ${hub} 120 ${hub} S 176 ${y} 237 ${y}`;
              const broken =
                isDown(group) ||
                !!fault ||
                (client && client.status.state !== "connected");
              const event = active.find((r) => r.current);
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
                        : highlight === index
                          ? "var(--color-text-muted)"
                          : "var(--color-line)"
                    }
                    fill="none"
                    strokeDasharray={!running || broken ? "3 4" : undefined}
                    strokeWidth={
                      0.75 +
                      0.5 * Math.ceil((3 * (count ?? active.length)) / peak)
                    }
                    vectorEffect="non-scaling-stroke"
                  />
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
                  {running && !broken && event?.current && (
                    <circle
                      className="route-pulse"
                      key={event.request_id + ":" + event.current.index}
                      r="2.25"
                      opacity="0"
                      fill="currentColor"
                    >
                      <animateMotion
                        begin="indefinite"
                        ref={startPulse}
                        path={d}
                        dur="1.2s"
                        calcMode="spline"
                        keyTimes="0;1"
                        keySplines=".42 0 .58 1"
                      />
                      <animate
                        begin="indefinite"
                        ref={startPulse}
                        attributeName="opacity"
                        values="0;1;1;0"
                        dur="1.2s"
                      />
                    </circle>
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

// 动态插入时从请求事件开始计时，避免沿用 SVG 文档打开的时间。
function startPulse(element: SVGElement | null) {
  if (element && "beginElement" in element)
    (element as SVGAnimationElement).beginElement();
}
