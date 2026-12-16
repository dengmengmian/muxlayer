import { useEffect, useMemo, useState } from "react";
import { Globe, LayoutGrid } from "lucide-react";
import { useNavigate, useSearchParams } from "react-router-dom";
import * as api from "@/lib/api";
import { Button, Dot, LoadFailed, Loading, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";

import { useClock } from "@/lib/useClock";
import { RequestTable } from "./requests/RequestTable";
import { RouteFlow } from "./lines/RouteFlow";
import { Today } from "./lines/Today";
import { readFilters, toQuery } from "./requests/model";
import { useGatewayStatus } from "@/store/global";
import { useGatewayControl } from "@/store/gatewayControl";
import { useLines } from "@/store/lines";
import { isConnected, lineProtocolOf, useClients } from "@/store/clients";
import type {
  BudgetStatus,
  ProviderView,
  RequestPage,
  RequestSummary,
} from "@/lib/bindings";
import { groupLines, type LineGroup } from "./lines/model";

import { CheckDialog } from "./lines/CheckDialog";
import { ClientInspector } from "./lines/ClientInspector";
import { GlobalSwitchDialog } from "./lines/GlobalSwitchDialog";
import { LineInspector } from "./lines/LineInspector";
import { PlanLibraryDialog } from "./lines/PlanLibraryDialog";
import { useLineActions } from "./lines/useLineActions";

const NO_LINES: LineGroup[] = [];
const NO_PROVIDERS: ProviderView[] = [];
const RECENT_LIMIT = 6;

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
  const [today, setToday] = useState<RequestPage | null>(null);
  const [failures, setFailures] = useState<number | null>(null);
  const [switches, setSwitches] = useState<number | null>(null);
  const [logError, setLogError] = useState<string | null>(null);
  const [budget, setBudget] = useState<BudgetStatus | null>(null);
  const [recent, setRecent] = useState<RequestSummary[] | null>(null);
  const [isChecking, setChecking] = useState(false);
  const [isLibraryOpen, setLibraryOpen] = useState(false);
  const [isGlobalOpen, setGlobalOpen] = useState(false);
  const now = useClock(1000);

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
    };
    read();
    window.addEventListener("focus", read);
    return () => window.removeEventListener("focus", read);
  }, [refresh, refreshClients]);
  // 统计与最近列表使用不同口径，避免将补录数据算进网关流量。
  useEffect(() => {
    if (!overview) return;
    let current = true;
    const query = toQuery(
      readFilters(new URLSearchParams("range=today&source=gateway")),
      1,
      null,
      new Date()
    );
    const refreshLogs = async () => {
      const [list, day, spend, page] = await Promise.allSettled([
        api.listProviders(),
        api.listRequests({ ...query, limit: 500 }),
        api.getBudgetStatus(),
        api.listRequests({
          ...query,
          from: null,
          source: null,
          limit: RECENT_LIMIT,
        }),
      ]);
      if (!current) return;
      if (list.status === "fulfilled") setProviders(list.value ?? []);
      setBudget(spend.status === "fulfilled" ? spend.value : null);
      const result = day.status === "fulfilled" ? day.value : null;
      setToday(result ?? null);
      setSwitches(null);
      setFailures(null);
      setRecent(
        page.status === "fulfilled" ? (page.value?.items ?? null) : null
      );
      const failure = [list, day, spend, page].find(
        (res) => res.status === "rejected"
      );
      setLogError(
        failure?.status === "rejected"
          ? (failure.reason?.message ?? String(failure.reason))
          : null
      );
      if (result && result.total > result.items.length) {
        try {
          const [switched, failed] = await Promise.all([
            api.listRequests({
              ...query,
              outcome: "succeeded_after_switch",
              limit: 1,
            }),
            api.listRequests({ ...query, outcome: "failed", limit: 1 }),
          ]);
          if (current) {
            setSwitches(switched.total);
            setFailures(failed.total);
          }
        } catch (reason) {
          if (current) setLogError((reason as Error).message);
        }
      }
    };
    void refreshLogs();
    return () => {
      current = false;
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
        <div className="mx-auto flex w-full max-w-[1056px] flex-col px-8 pb-10 pt-8">
          <Today
            failures={failures}
            today={today}
            switches={switches}
            budget={budget}
            now={now}
          />
          {logError && <Notice tone="warn">{logError}</Notice>}
          {status && !status.running && (
            <div className="runtime mb-3">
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
          {needsSetup && (
            <div className="mb-5 flex items-center gap-4 rounded-lg bg-hover px-4 py-3">
              <div className="flex-1">
                <h3 className="text-base font-semibold">
                  {t("lines.setup_title")}
                </h3>
                <p className="mt-1 text-text-secondary">
                  {t("lines.setup_note")}
                </p>
              </div>
              <div>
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

          <div className="flex flex-wrap items-center gap-2 pb-4">
            <h2 className="min-w-0 flex-1 text-sm font-semibold tracking-[-0.02em]">
              {t("lines.route")}
            </h2>
            {status?.running && (
              <Button kind="ghost" onClick={() => navigate("/gateway")}>
                {t("lines.manage_gateway")}
              </Button>
            )}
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

          {groups.length === 0 ? (
            <p className="py-8 text-center text-text-secondary">
              {t("lines.none")}
            </p>
          ) : (
            <RouteFlow
              groups={groups}
              clients={clients ?? []}
              today={today}
              running={!!status?.running}
              actions={actions}
              now={now}
              onOpen={(line) => open({ line })}
              onClient={(client) => open({ client })}
            />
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

function RecentRequests({ items }: { items: RequestSummary[] | null }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  if (items === null) return null;
  return (
    <section className="mt-12">
      <div className="mb-4 flex items-center gap-2">
        <h2 className="min-w-0 flex-1 text-sm font-semibold tracking-[-0.02em]">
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
        <RequestTable
          items={items}
          onSelect={(id) =>
            navigate("/requests?request=" + encodeURIComponent(id))
          }
        />
      )}
    </section>
  );
}
