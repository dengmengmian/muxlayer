import { useEffect, useMemo, useState, type ComponentType } from "react";
import { Braces, ChevronRight, Code, Globe, LayoutGrid } from "lucide-react";
import { useNavigate, useSearchParams } from "react-router-dom";
import * as api from "@/lib/api";
import {
  Button,
  Dot,
  LoadFailed,
  Loading,
  Notice,
  Tag,
  TONE_TEXT,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { tileInitial, tileTone } from "@/lib/tiles";
import {
  cn,
  formatCost,
  formatOptionalLatency,
  formatTimestamp,
} from "@/lib/utils";
import { useGatewayStatus } from "@/store/global";
import { useGatewayControl } from "@/store/gatewayControl";
import { useLines } from "@/store/lines";
import {
  isConnected,
  lineProtocolOf,
  useClients,
  type Client,
} from "@/store/clients";
import type {
  BudgetStatus,
  ProviderView,
  RequestStats,
  RequestSummary,
} from "@/lib/bindings";
import { groupLines, memberViews, type LineGroup } from "./lines/model";
import { OUTCOME_TONE, tokenText, totalTokens } from "./requests/model";
import { CheckDialog } from "./lines/CheckDialog";
import { ClientInspector } from "./lines/ClientInspector";
import { GlobalSwitchDialog } from "./lines/GlobalSwitchDialog";
import { LineInspector } from "./lines/LineInspector";
import { PlanLibraryDialog } from "./lines/PlanLibraryDialog";
import { useLineActions } from "./lines/useLineActions";
import { useLineText } from "./lines/useLineText";

const CLOCK_MS = 1000;
const NO_LINES: LineGroup[] = [];
const NO_PROVIDERS: ProviderView[] = [];
const RECENT_LIMIT = 6;

const PROTOCOL_PATH: Record<string, string> = {
  openai_responses: "/v1/responses",
  anthropic_messages: "/v1/messages",
  openai_chat_completions: "/v1/chat/completions",
};
const PROTOCOL_ICON: Record<string, ComponentType<{ className?: string }>> = {
  openai_responses: Code,
  anthropic_messages: Braces,
  openai_chat_completions: LayoutGrid,
};
const PROTOCOL_TONE: Record<string, string> = {
  openai_responses: "blue",
  anthropic_messages: "orange",
  openai_chat_completions: "teal",
};

/// 模型路径。回答：每个协议现在由谁应答、怎么切换、最近实际走了哪条路。
/// 详情和编辑器都是弹窗；打开的是哪条线路记在网址参数里（?line= / ?client=）。
export function LinesPage() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const { value: overview, error, refresh } = useLines();
  const clients = useClients((s) => s.value);
  const refreshClients = useClients((s) => s.refresh);
  const { value: status } = useGatewayStatus();
  const { pending, startError, start } = useGatewayControl();
  /// null = 还没读到，不能当成没有供应商。
  const [providers, setProviders] = useState<ProviderView[] | null>(null);
  const [stats, setStats] = useState<RequestStats | null>(null);
  const [budget, setBudget] = useState<BudgetStatus | null>(null);
  const [recent, setRecent] = useState<RequestSummary[] | null>(null);
  const [isChecking, setChecking] = useState(false);
  const [isLibraryOpen, setLibraryOpen] = useState(false);
  const [isGlobalOpen, setGlobalOpen] = useState(false);
  const now = useClock();

  const groups = useMemo(
    () => (overview ? groupLines(overview) : NO_LINES),
    [overview]
  );
  const clientsOn = (line: { profile: { input_protocol: string } }) =>
    (clients ?? [])
      .filter(
        (c) =>
          isConnected(c.status) &&
          lineProtocolOf(c.entry) === line.profile.input_protocol
      )
      .map((c) => c.entry.display_name);
  const [actions, dialogs] = useLineActions(
    providers ?? NO_PROVIDERS,
    clientsOn
  );

  // 配置文件可能在窗口外被改（手工编辑、客户端自己写），切回来时重读。
  useEffect(() => {
    const read = () => {
      void refresh();
      void refreshClients();
      Promise.resolve(api.listProviders())
        .then((list) => setProviders(list ?? []))
        .catch(() => {});
    };
    read();
    window.addEventListener("focus", read);
    return () => window.removeEventListener("focus", read);
  }, [refresh, refreshClients]);
  // 有新的应答、失败或线路改动时，今天的数字、供应商和最近请求跟着更新。
  useEffect(() => {
    let isCurrent = true;
    void Promise.allSettled([
      Promise.resolve(api.listProviders()),
      Promise.resolve(api.getRequestStats()),
      Promise.resolve(api.getBudgetStatus()),
      Promise.resolve(
        api.listRequests({
          from: null,
          to: null,
          client: null,
          provider: null,
          model: null,
          route: null,
          route_profile_id: null,
          outcome: null,
          failure_kind: null,
          keyword: null,
          source: null,
          session_id: null,
          limit: RECENT_LIMIT,
          offset: null,
        })
      ),
    ]).then(([list, today, spend, page]) => {
      if (!isCurrent) return;
      if (list.status === "fulfilled") setProviders(list.value ?? []);
      setStats(today.status === "fulfilled" ? today.value : null);
      setBudget(spend.status === "fulfilled" ? spend.value : null);
      if (page.status === "fulfilled" && page.value) {
        setRecent(page.value.items ?? []);
      } else {
        setRecent([]);
      }
    });
    return () => {
      isCurrent = false;
    };
  }, [overview]);

  const openedProtocol = params.get("line");
  const openedClient = clients?.find(
    (c) => c.entry.id === params.get("client")
  );
  const openedGroup = groups.find((g) => g.protocol === openedProtocol);
  const open = (next: Record<string, string>) => setParams(next);
  const close = () => setParams({});

  if (!overview) {
    return error ? (
      <LoadFailed
        title={t("ui.load_failed")}
        message={error}
        onRetry={() => void refresh()}
      />
    ) : (
      <Loading />
    );
  }

  const stale = (clients ?? []).filter(
    (c) => isConnected(c.status) && c.status.state !== "connected"
  );
  // 全新安装会自带一个没填密钥的供应商，所以看有没有能用的，不看数量。
  const needsSetup =
    providers !== null &&
    providers.every((p) => p.availability === "missing_credentials") &&
    clients !== null &&
    !clients.some((c) => isConnected(c.status));
  const globalProvider = providers?.find((p) => p.is_active) ?? null;

  return (
    <div className="flex h-full min-w-0">
      <div className="min-w-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex w-full max-w-[1080px] flex-col px-[34px] pb-10 pt-6">
          <div className="flex flex-wrap items-center gap-2.5 pb-3">
            <h2 className="min-w-0 flex-1 text-[18px] font-semibold tracking-[-0.02em]">
              {t("lines.default_paths")}
            </h2>
            <Button
              disabled={status !== null && !status.running}
              onClick={() => setChecking(true)}
            >
              {t("check.open")}
            </Button>
            <Button
              disabled={!providers || providers.length === 0}
              onClick={() => setGlobalOpen(true)}
            >
              <Globe aria-hidden="true" className="h-4 w-4" />
              {t("lines.global_btn", {
                name: globalProvider?.name ?? t("lines.nobody"),
              })}
            </Button>
            <Button onClick={() => setLibraryOpen(true)}>
              <LayoutGrid aria-hidden="true" className="h-4 w-4" />
              {t("lines.library")}
            </Button>
          </div>

          {status !== null && (
            <div className="mb-3">
              {status.running ? (
                <div className="runtime">
                  <Dot tone="live" />
                  <span className="font-medium text-text-primary">
                    {t("gw.running")}
                  </span>
                  <code className="font-mono text-xs">
                    {status.host}:{status.port}
                  </code>
                  <button
                    type="button"
                    className="link ml-auto text-[13px]"
                    onClick={() => navigate("/gateway")}
                  >
                    {t("lines.manage_gateway")}
                  </button>
                </div>
              ) : (
                <div className="runtime">
                  <Dot tone={startError ? "bad" : "neutral"} />
                  <span className="min-w-0 flex-1 text-text-primary">
                    {startError
                      ? (startError.message ?? t("gw.failed"))
                      : t("lines.gateway_off_note")}
                  </span>
                  <Button
                    kind="primary"
                    busy={pending === "starting"}
                    onClick={() => void start()}
                  >
                    {t(startError ? "gw.retry" : "gw.start")}
                  </Button>
                </div>
              )}
            </div>
          )}

          {needsSetup && (
            <div className="mb-3 rounded-md border border-border bg-card p-4">
              <h3 className="text-[16px] font-semibold">
                {t("lines.setup_title")}
              </h3>
              <p className="mt-1 text-text-secondary">
                {t("lines.setup_note")}
              </p>
              <div className="mt-3">
                <Button kind="primary" onClick={() => navigate("/setup")}>
                  {t("lines.setup_start")}
                </Button>
              </div>
            </div>
          )}

          <Alerts
            overview={overview}
            error={error}
            staleNames={stale.map((c) => c.entry.display_name)}
          />

          {stats && <Today stats={stats} budget={budget} />}

          {groups.length === 0 ? (
            <p className="border-t border-border py-8 text-center text-text-secondary">
              {t("lines.none")}
            </p>
          ) : (
            <>
              <div className="flow-head" aria-hidden="true">
                <span>{t("lines.col.client")}</span>
                <span />
                <span>{t("lines.col.provider")}</span>
                <span>{t("lines.col.routing")}</span>
                <span />
              </div>
              {groups.map((group) => (
                <FlowRow
                  key={group.protocol}
                  group={group}
                  clients={clients ?? []}
                  now={now}
                  onOpen={() => open({ line: group.protocol })}
                />
              ))}
            </>
          )}

          <RecentRequests items={recent} />
        </div>
      </div>

      {openedGroup && (
        <LineInspector
          key={openedGroup.protocol}
          group={openedGroup}
          planId={params.get("plan")}
          now={now}
          actions={actions}
          onSelectPlan={(id) => open({ line: openedGroup.protocol, plan: id })}
          onClose={close}
        />
      )}
      {openedClient && (
        <ClientInspector
          key={openedClient.entry.id}
          client={openedClient}
          group={groups.find(
            (g) => g.protocol === lineProtocolOf(openedClient.entry)
          )}
          now={now}
          onOpenLine={(protocol) => open({ line: protocol })}
          onClose={close}
        />
      )}
      {isLibraryOpen && (
        <PlanLibraryDialog
          groups={groups}
          onPick={(protocol, planId) => {
            setLibraryOpen(false);
            open({ line: protocol, plan: planId });
          }}
          onClose={() => setLibraryOpen(false)}
        />
      )}
      {isGlobalOpen && providers && (
        <GlobalSwitchDialog
          providers={providers}
          onClose={() => setGlobalOpen(false)}
          onChanged={async () => {
            const list = await api.listProviders();
            setProviders(list);
          }}
        />
      )}
      {dialogs}
      {isChecking && <CheckDialog onClose={() => setChecking(false)} />}
    </div>
  );
}

/// 冷却倒计时和「几分钟前」要走字。
function useClock(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), CLOCK_MS);
    return () => clearInterval(timer);
  }, []);
  return now;
}

function Today({
  stats,
  budget,
}: {
  stats: RequestStats;
  budget: BudgetStatus | null;
}) {
  const { t } = useI18n();
  const navigate = useNavigate();
  return (
    <div className="flex flex-wrap gap-x-3 pb-2 text-xs text-text-secondary">
      <button
        type="button"
        className="link"
        onClick={() => navigate("/requests?range=today")}
      >
        {t("lines.today", { n: stats.today_total })}
      </button>
      {stats.today_errors > 0 && (
        <button
          type="button"
          className="link text-error"
          onClick={() => navigate("/requests?range=today&outcome=failed")}
        >
          {t("lines.today_failed", { n: stats.today_errors })}
        </button>
      )}
      {budget && (
        <span>
          {t("lines.today_cost", { cost: formatCost(budget.spent_today) })}
        </span>
      )}
      {budget !== null && budget.unpriced_today > 0 && (
        <button
          type="button"
          className="link text-warning"
          onClick={() => navigate("/usage")}
        >
          {t("req.unpriced_today", { n: budget.unpriced_today })}
        </button>
      )}
    </div>
  );
}

function Alerts({
  overview,
  error,
  staleNames,
}: {
  overview: NonNullable<ReturnType<typeof useLines.getState>["value"]>;
  error: string | null;
  staleNames: string[];
}) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { pending, startError, start } = useGatewayControl();
  const waiting = overview.unassigned_active.length;
  return (
    <div className="flex flex-col gap-2 pb-3 empty:hidden">
      {overview.budget !== "normal" && (
        <Notice
          tone={overview.budget === "blocking" ? "bad" : "warn"}
          action={
            <Button onClick={() => navigate("/gateway")}>
              {t("lines.budget_open")}
            </Button>
          }
        >
          {t(
            overview.budget === "blocking"
              ? "lines.budget_block"
              : "lines.budget_cheapest"
          )}
        </Notice>
      )}
      {error && <Notice tone="warn">{t("lines.stale", { error })}</Notice>}
      {waiting > 0 && <Notice>{t("lines.unassigned", { n: waiting })}</Notice>}
      {staleNames.length > 0 && (
        <Notice tone="warn">
          {t("lines.some_stale", { names: staleNames.join("、") })}
        </Notice>
      )}
      {startError && pending === null && (
        <Notice tone="bad">
          {startError.message}
          <Button className="ml-2" onClick={() => void start().catch(() => {})}>
            {t("gw.retry")}
          </Button>
        </Notice>
      )}
    </div>
  );
}

function FlowRow({
  group,
  clients,
  now,
  onOpen,
}: {
  group: LineGroup;
  clients: Client[];
  now: number;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const { protocol: protocolName, lineName, member: describe } = useLineText();
  const line = group.current;
  const Icon = PROTOCOL_ICON[group.protocol] ?? Code;
  const tone = PROTOCOL_TONE[group.protocol] ?? "blue";
  const path = PROTOCOL_PATH[group.protocol] ?? group.protocol;
  const connected = clients.filter(
    (c) => isConnected(c.status) && lineProtocolOf(c.entry) === group.protocol
  );
  const expected = line?.expected ?? null;
  const expectedName =
    expected?.provider_name ?? line?.members[0]?.provider_name ?? null;
  const others = line
    ? line.members
        .filter((m) => m.provider_name !== expectedName)
        .map((m) => m.provider_name)
    : [];
  const views = line ? memberViews(line) : [];
  const first = views[0] ?? null;
  const activeNames = views
    .filter((view) => view.answering > 0)
    .map((view) => view.member.provider_name);
  const down = line !== null && !line.expected;
  const clientTitle =
    connected.length > 0
      ? `${connected.map((c) => c.entry.display_name).join("、")} · ${protocolName(group.protocol)}`
      : protocolName(group.protocol);
  const clientSub =
    connected.length > 0 ? path : `${path} · ${t("lines.no_client")}`;
  return (
    <section aria-label={lineName(group.protocol)}>
      <button
        type="button"
        onClick={onOpen}
        aria-label={t("lines.open_line", {
          name: protocolName(group.protocol),
        })}
        className="flow"
      >
        <div className="flex min-w-0 items-center gap-3">
          <span aria-hidden="true" className={cn("tile", `tone-${tone}`)}>
            <Icon className="h-5 w-5" />
          </span>
          <div className="min-w-0">
            <div className="truncate text-[15px] font-medium tracking-[-0.01em]">
              {clientTitle}
            </div>
            <div className="truncate text-xs text-text-secondary">
              <span className="font-mono">{clientSub}</span>
            </div>
            {connected.some((c) => c.status.state !== "connected") && (
              <Tag tone="warn">
                {t(
                  `client.state.${
                    connected.find((c) => c.status.state !== "connected")!
                      .status.state
                  }`
                )}
              </Tag>
            )}
          </div>
        </div>
        <div
          aria-hidden="true"
          className={cn("wire", line && line.members.length > 1 && "branch")}
        >
          <svg viewBox="0 0 100 64" preserveAspectRatio="none">
            <path d="M0 32 C38 32 42 16 100 16" />
            {line && line.members.length > 1 && (
              <path d="M0 32 C38 32 42 48 100 48" strokeDasharray="4 4" />
            )}
          </svg>
          <i />
          {line && <b />}
          {line && line.members.length > 1 && <b className="branch-dot" />}
        </div>
        <div className="min-w-0">
          {line && !down && expectedName ? (
            <>
              <div className="flex min-w-0 items-center gap-3">
                <span
                  aria-hidden="true"
                  className={cn("tile", `tone-${tileTone(expectedName)}`)}
                >
                  {tileInitial(expectedName)}
                </span>
                <div className="min-w-0">
                  <div className="truncate text-[15px] font-medium tracking-[-0.01em]">
                    {expectedName}
                  </div>
                  <div className="truncate font-mono text-xs text-text-secondary">
                    {expected?.model ?? "—"}
                  </div>
                </div>
              </div>
              {others.length > 0 && (
                <div className="mt-1 truncate pl-[48px] text-xs text-text-secondary">
                  {t("lines.others")} {others.join("、")}
                </div>
              )}
              {activeNames.length > 0 && (
                <div className="mt-1 pl-[48px] text-xs text-success">
                  {t("lines.member.active")} · {activeNames.join("、")}
                </div>
              )}
            </>
          ) : (
            <div className="flex min-w-0 items-center gap-3">
              {expectedName && (
                <span
                  aria-hidden="true"
                  className={cn("tile", `tone-${tileTone(expectedName)}`)}
                >
                  {tileInitial(expectedName)}
                </span>
              )}
              <div className="min-w-0">
                <div className="text-[15px] font-medium text-error">
                  {down
                    ? t("lines.cant_take", {
                        name: protocolName(group.protocol),
                      })
                    : t("lines.no_plan")}
                </div>
                {line && first && (
                  <div
                    className={cn("truncate text-xs", TONE_TEXT[first.tone])}
                  >
                    {describe(first, line, now)}
                  </div>
                )}
              </div>
            </div>
          )}
        </div>
        {line && (
          <div className="flex min-w-0 flex-col gap-0.5 text-xs">
            <span className="flex items-center gap-1.5 text-[13px] font-medium text-text-primary">
              <Dot
                tone={line.profile.mode === "failover" ? "wait" : "neutral"}
              />
              {t(`lines.mode.${line.profile.mode}`)}
            </span>
            <span className="text-text-secondary">
              {t(`lines.strategy.${line.profile.selection_strategy}`)}
            </span>
          </div>
        )}
        <ChevronRight
          className="h-4 w-4 flex-none text-text-muted"
          aria-hidden="true"
        />
      </button>
    </section>
  );
}

function RecentRequests({ items }: { items: RequestSummary[] | null }) {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  if (items === null) return null;
  return (
    <section className="mt-8">
      <div className="mb-2 flex items-center gap-2">
        <h2 className="min-w-0 flex-1 text-[18px] font-semibold tracking-[-0.02em]">
          {t("lines.recent")}
        </h2>
        <button
          type="button"
          className="link text-[13px]"
          onClick={() => navigate("/requests")}
        >
          {t("lines.all_logs")} →
        </button>
      </div>
      {items.length === 0 ? (
        <p className="border-t border-border py-5 text-text-secondary">
          {t("lines.recent_empty")}
        </p>
      ) : (
        <table className="w-full text-left tabular-nums">
          <thead className="text-xs text-text-secondary">
            <tr>
              <th className="py-1.5 pr-3 font-normal">{t("req.col.time")}</th>
              <th className="py-1.5 pr-3 font-normal">
                {t("lines.col.client_short")}
              </th>
              <th className="py-1.5 pr-3 font-normal">
                {t("req.col.provider")}
              </th>
              <th className="py-1.5 pr-3 font-normal">{t("req.col.model")}</th>
              <th className="py-1.5 pr-3 font-normal">
                {t("lines.col.status")}
              </th>
              <th className="py-1.5 pr-3 text-right font-normal">
                {t("req.col.latency")}
              </th>
              <th className="py-1.5 text-right font-normal">
                {t("req.col.tokens")}
              </th>
            </tr>
          </thead>
          <tbody>
            {items.map((item) => (
              <RecentRow
                key={item.request_id}
                item={item}
                locale={locale}
                onOpen={() =>
                  navigate(
                    `/requests?request=${encodeURIComponent(item.request_id)}`
                  )
                }
              />
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}

function RecentRow({
  item,
  locale,
  onOpen,
}: {
  item: RequestSummary;
  locale: string;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const tone = OUTCOME_TONE[item.outcome];
  const switched = item.outcome === "succeeded_after_switch";
  const statusText =
    item.status_code !== null
      ? String(item.status_code)
      : t(`req.outcome.${item.outcome}`);
  const time = formatTimestamp(item.timestamp, locale).split(" ").slice(-1)[0];
  return (
    <tr
      onClick={onOpen}
      className="cursor-pointer border-t border-border align-middle hover:bg-hover"
    >
      <td className="py-2.5 pr-3">{time}</td>
      <td className="truncate py-2.5 pr-3">{item.client ?? "—"}</td>
      <td className="truncate py-2.5 pr-3">{item.provider ?? "—"}</td>
      <td className="truncate py-2.5 pr-3 font-mono text-xs">
        {item.model ?? "—"}
      </td>
      <td className="whitespace-nowrap py-2.5 pr-3">
        <span className="flex items-center gap-2">
          <Dot tone={tone} />
          <span className={cn(TONE_TEXT[tone])}>
            {statusText}
            {switched && ` · ${t("lines.switched_tag")}`}
          </span>
        </span>
      </td>
      <td className="whitespace-nowrap py-2.5 pr-3 text-right">
        {formatOptionalLatency(item.latency_ms)}
      </td>
      <td className="whitespace-nowrap py-2.5 text-right">
        {tokenText(totalTokens(item))}
      </td>
    </tr>
  );
}
