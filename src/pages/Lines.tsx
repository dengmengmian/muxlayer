import { useEffect, useMemo, useState } from "react";
import { Plus } from "lucide-react";
import { useNavigate, useSearchParams } from "react-router-dom";
import * as api from "@/lib/api";
import {
  Button,
  LoadFailed,
  Loading,
  Notice,
  PageHead,
  Tag,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { formatCost } from "@/lib/utils";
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
  LineStatus,
  ProviderView,
  RequestStats,
} from "@/lib/bindings";
import { groupLines, isDown, type LineGroup } from "./lines/model";
import { CheckDialog } from "./lines/CheckDialog";
import { ClientInspector } from "./lines/ClientInspector";
import { LineInspector } from "./lines/LineInspector";
import { LineRail } from "./lines/LineRail";
import { useLineActions, type LineActions } from "./lines/useLineActions";
import { useLineText } from "./lines/useLineText";

const CLOCK_MS = 1000;
const NO_LINES: LineGroup[] = [];
const NO_PROVIDERS: ProviderView[] = [];

/// 首页。回答三个问题：谁接进来了、请求现在由谁应答、哪里断了。
/// 详情开在右侧，用网址参数记住（?line= / ?client= / ?clients=1）。
export function LinesPage() {
  const { t } = useI18n();
  const { protocol: protocolName } = useLineText();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const { value: overview, error, refresh } = useLines();
  const clients = useClients((s) => s.value);
  const refreshClients = useClients((s) => s.refresh);
  const { value: status } = useGatewayStatus();
  /// null = 还没读到，不能当成没有供应商。
  const [providers, setProviders] = useState<ProviderView[] | null>(null);
  const [stats, setStats] = useState<RequestStats | null>(null);
  const [budget, setBudget] = useState<BudgetStatus | null>(null);
  const [isChecking, setChecking] = useState(false);
  const now = useClock();

  const groups = useMemo(
    () => (overview ? groupLines(overview) : NO_LINES),
    [overview]
  );
  const clientsOn = (line: LineStatus) =>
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
    };
    read();
    window.addEventListener("focus", read);
    return () => window.removeEventListener("focus", read);
  }, [refresh, refreshClients]);
  // 有新的应答、失败或线路改动时，今天的数字和供应商列表跟着更新。
  useEffect(() => {
    let isCurrent = true;
    void Promise.allSettled([
      api.listProviders(),
      api.getRequestStats(),
      api.getBudgetStatus(),
    ]).then(([list, today, spend]) => {
      if (!isCurrent) return;
      if (list.status === "fulfilled") setProviders(list.value);
      setStats(today.status === "fulfilled" ? today.value : null);
      setBudget(spend.status === "fulfilled" ? spend.value : null);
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

  // 没有工具在用的线路断了不影响谁，只在它那一行标出来，不占标题。
  const used = groups.filter(
    (g) => !clients || (g.current && clientsOn(g.current).length > 0)
  );
  const down = used.filter(isDown);
  // 线路通着但工具拿的是旧地址或旧令牌，对用户来说一样是用不了。
  const stale = (clients ?? [])
    .filter((c) => isConnected(c.status) && c.status.state !== "connected")
    .map((c) => c.entry.display_name);
  const isOff = status !== null && !status.running;
  // 全新安装会自带一个没填密钥的供应商，所以看有没有能用的，不看数量。
  const needsSetup =
    providers !== null &&
    providers.every((p) => p.availability === "missing_credentials") &&
    clients !== null &&
    !clients.some((c) => isConnected(c.status));
  const title = needsSetup
    ? t("lines.setup_title")
    : isOff
      ? t("lines.gateway_off")
      : groups.length === 0
        ? t("lines.none")
        : overview.budget === "blocking"
          ? t("lines.budget_stopped")
          : down.length > 0
            ? t("lines.some_down", {
                names: down.map((g) => protocolName(g.protocol)).join("、"),
              })
            : stale.length > 0
              ? t("lines.some_stale", { names: stale.join("、") })
              : used.length === 0
                ? t("lines.unused")
                : t("lines.all_ok", { n: used.length });

  return (
    <div className="flex h-full min-w-0">
      <div className="min-w-0 flex-1 overflow-y-auto">
        <PageHead
          title={title}
          subtitle={stats && <Today stats={stats} budget={budget} />}
          actions={
            <>
              <Button disabled={isOff} onClick={() => setChecking(true)}>
                {t("check.open")}
              </Button>
              <Button onClick={() => navigate("/providers?new=1")}>
                <Plus aria-hidden="true" className="h-4 w-4" />
                {t("lines.add_provider")}
              </Button>
            </>
          }
        />
        {needsSetup && (
          <div className="px-6 pb-3">
            <Notice
              action={
                <Button kind="primary" onClick={() => navigate("/setup")}>
                  {t("lines.setup_start")}
                </Button>
              }
            >
              {t("lines.setup_note")}
            </Notice>
          </div>
        )}
        <Alerts
          overview={overview}
          error={error}
          isOff={isOff && !needsSetup}
        />
        {groups.map((group) => (
          <Lane
            key={group.protocol}
            group={group}
            clients={(clients ?? []).filter(
              (c) =>
                isConnected(c.status) &&
                lineProtocolOf(c.entry) === group.protocol
            )}
            now={now}
            actions={actions}
            isOpen={group === openedGroup}
            onOpen={() => open({ line: group.protocol })}
            onOpenClient={(id) => open({ client: id })}
          />
        ))}
        <Unconnected
          clients={clients}
          isFocused={params.has("clients")}
          onOpen={(id) => open({ client: id })}
        />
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

/// 花费和请求页、预算用同一个数：只算经网关花掉的钱。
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
    <span className="flex flex-wrap gap-x-3">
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
          onClick={() => navigate("/requests?view=usage")}
        >
          {t("req.unpriced_today", { n: budget.unpriced_today })}
        </button>
      )}
    </span>
  );
}

function Alerts({
  overview,
  error,
  isOff,
}: {
  overview: NonNullable<ReturnType<typeof useLines.getState>["value"]>;
  error: string | null;
  isOff: boolean;
}) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { pending, startError, start } = useGatewayControl();
  const waiting = overview.unassigned_active.length;
  return (
    <div className="flex flex-col gap-2 px-6 pb-3 empty:hidden">
      {isOff && (
        <Notice
          tone={startError ? "bad" : "warn"}
          action={
            <Button
              kind="primary"
              busy={pending === "starting"}
              onClick={() => void start()}
            >
              {t("gw.start")}
            </Button>
          }
        >
          {startError?.message ?? t("lines.gateway_off_note")}
        </Notice>
      )}
      {overview.budget !== "normal" && (
        <Notice
          tone={overview.budget === "blocking" ? "bad" : "warn"}
          action={
            <Button onClick={() => navigate("/settings/gateway")}>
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
    </div>
  );
}

function Lane({
  group,
  clients,
  now,
  actions,
  isOpen,
  onOpen,
  onOpenClient,
}: {
  group: LineGroup;
  clients: Client[];
  now: number;
  actions: LineActions;
  isOpen: boolean;
  onOpen: () => void;
  onOpenClient: (id: string) => void;
}) {
  const { t } = useI18n();
  const { protocol: protocolName, lineName } = useLineText();
  return (
    <section
      aria-label={lineName(group.protocol)}
      className={`lane border-t border-border px-6 py-5 ${isOpen ? "bg-hover" : ""}`}
    >
      <div className="lane-from flex min-w-0 flex-col items-start gap-1">
        {clients.length === 0 && (
          <span className="text-text-muted">{t("lines.no_client")}</span>
        )}
        {clients.map(({ entry, status }) => (
          <button
            key={entry.id}
            type="button"
            onClick={() => onOpenClient(entry.id)}
            className="-ml-1.5 flex max-w-full items-center gap-2 rounded-md px-1.5 py-0.5 hover:bg-hover"
          >
            <span className="truncate font-semibold">{entry.display_name}</span>
            {status.state !== "connected" && (
              <Tag tone="warn">{t(`client.state.${status.state}`)}</Tag>
            )}
          </button>
        ))}
      </div>
      <button
        type="button"
        onClick={onOpen}
        aria-expanded={isOpen}
        aria-label={t("lines.open_line", {
          name: protocolName(group.protocol),
        })}
        className="link flex-none self-start text-left text-text-secondary"
      >
        {protocolName(group.protocol)}
      </button>
      <div className="min-w-0">
        {group.current ? (
          <LineRail line={group.current} now={now} actions={actions} />
        ) : (
          <p className="text-error">{t("lines.no_plan")}</p>
        )}
      </div>
    </section>
  );
}

function Unconnected({
  clients,
  isFocused,
  onOpen,
}: {
  clients: Client[] | null;
  isFocused: boolean;
  onOpen: (id: string) => void;
}) {
  const { t } = useI18n();
  const error = useClients((s) => s.error);
  const refresh = useClients((s) => s.refresh);
  const rest = (clients ?? []).filter((c) => !isConnected(c.status));
  const isMissing = (c: Client) => c.status.install.state === "not_installed";
  const ordered = [
    ...rest.filter((c) => !isMissing(c)),
    ...rest.filter(isMissing),
  ];
  return (
    <section
      className="flex flex-col gap-2 border-t border-border px-6 pb-8 pt-5"
      ref={(node) => {
        if (node && isFocused) node.scrollIntoView({ block: "nearest" });
      }}
    >
      <h2 className="text-text-secondary">{t("client.unconnected")}</h2>
      {error && (
        <Notice
          tone="bad"
          action={
            <Button onClick={() => void refresh()}>{t("ui.retry")}</Button>
          }
        >
          {error}
        </Notice>
      )}
      {clients && rest.length === 0 && (
        <p className="text-text-muted">{t("client.all_connected")}</p>
      )}
      <div className="flex flex-wrap gap-2">
        {ordered.map((client) => (
          <Button
            key={client.entry.id}
            title={isMissing(client) ? t("client.not_installed") : undefined}
            className={isMissing(client) ? "opacity-60" : undefined}
            onClick={() => onOpen(client.entry.id)}
          >
            {client.entry.display_name}
          </Button>
        ))}
      </div>
    </section>
  );
}
