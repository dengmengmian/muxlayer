import { useEffect, useRef, type ReactNode } from "react";
import { Activity } from "lucide-react";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import { Blank, Button, LoadFailed, Loading, Notice } from "@/components/ui";
import { firstRequestCommandsFor } from "@/lib/firstRequestCommands";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { isConnected, useClients } from "@/store/clients";
import { useProviders, useRouteProfiles } from "@/store/global";
import { useLines } from "@/store/lines";
import { BudgetLine } from "./requests/BudgetLine";
import { FilterBar } from "./requests/FilterBar";
import { RequestDetail } from "./requests/RequestDetail";
import { RequestTable } from "./requests/RequestTable";
import { UsagePanel } from "./requests/UsagePanel";
import { useCopy } from "./requests/useCopy";
import { useRecordActions } from "./requests/useRecordActions";
import { useRequestList } from "./requests/useRequestList";
import {
  clientIdOf,
  FILTER_KEYS,
  hasFilters,
  PAGE_SIZE,
  readFilters,
  readPage,
  toQuery,
  type FilterKey,
  type Filters,
} from "./requests/model";

const SESSION_FILTERS: FilterKey[] = ["q", "provider", "client", "source"];

type Patch = Record<string, string | undefined>;

/// 每一次请求的去向，和同一批记录汇总出来的用量。筛选和选中项都在网址里。
export function Requests() {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const signal = useLines((s) => s.value);
  const refreshClients = useClients((s) => s.refresh);
  const clients = useClients((s) => s.value);
  const clientsError = useClients((s) => s.error);
  const refetchProviders = useProviders((s) => s.refetch);
  const refetchProfiles = useRouteProfiles((s) => s.refetch);
  const scrollRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void refreshClients();
    void refetchProviders();
    void refetchProfiles();
  }, [refreshClients, refetchProviders, refetchProfiles]);

  const isUsage = params.get("view") === "usage";
  const isBySession = isUsage && params.get("by") === "session";
  const filters = readFilters(params);
  const page = readPage(params);
  const openId = params.get("request");
  // 工具编号要换成记录里的名字才能查，名单没读到之前先等。
  const isWaitingForClients =
    filters.client !== "" && clients === null && clientsError === null;

  const list = useRequestList(
    JSON.stringify([filters, page]),
    isUsage || isWaitingForClients
      ? null
      : () => toQuery(filters, page, clients, new Date()),
    signal,
    () => page > 1 || openId !== null || (scrollRef.current?.scrollTop ?? 0) > 0
  );
  const records = useRecordActions(() => void list.reload());

  const patchParams = (patch: Patch, replace = false) =>
    setParams(
      (old) => {
        const next = new URLSearchParams(old);
        for (const [key, value] of Object.entries(patch)) {
          if (value) next.set(key, value);
          else next.delete(key);
        }
        return next;
      },
      { replace }
    );
  // 换了条件就从第一页看起；已打开的详情不一定还在新条件里，一并收起。
  const filterBy = (patch: Partial<Filters>) =>
    patchParams({ ...patch, page: undefined, request: undefined }, true);
  const clearFilters = () =>
    filterBy(Object.fromEntries(FILTER_KEYS.map((key) => [key, ""])));
  const goToPage = (next: number) => {
    patchParams({ page: next > 1 ? String(next) : undefined });
    scrollRef.current?.scrollTo?.({ top: 0 });
  };
  const showLatest = () => {
    scrollRef.current?.scrollTo?.({ top: 0 });
    if (page > 1) patchParams({ page: undefined });
    else void list.reload();
  };
  const showRequests = ({ client, ...rest }: Partial<Filters>) => {
    const target: Patch = { ...rest };
    if (client) target.client = clientIdOf(client, clients);
    setParams(target as Record<string, string>);
  };
  const toggleBySession = () => {
    if (isBySession) {
      patchParams({ view: undefined, by: undefined, page: undefined }, true);
    } else {
      patchParams(
        {
          view: "usage",
          by: "session",
          request: undefined,
          page: undefined,
        },
        true
      );
    }
  };

  const selected = list.page?.items.find((item) => item.request_id === openId);
  const actions = (
    <>
      {!isUsage &&
        page === 1 &&
        !list.error &&
        !list.isLoading &&
        !list.waiting && (
          <span className="text-xs text-text-muted">{t("req.live")}</span>
        )}
      <span className="text-xs text-text-secondary">
        <BudgetLine />
      </span>
      <Link
        to="/diagnostics"
        className="link flex items-center gap-1.5 text-[13px]"
      >
        <Activity className="h-4 w-4" aria-hidden="true" />
        {t("req.self_check")}
      </Link>
      {records.menu}
    </>
  );

  const detail = openId && (
    <RequestDetail
      key={openId}
      requestId={openId}
      revision={selected?.log_id ?? null}
      onClose={() => patchParams({ request: undefined })}
      onFilterSession={(session) => showRequests({ session })}
    />
  );
  return (
    <div className="@container/list mx-auto flex h-full min-h-0 w-full min-w-0 max-w-[880px] flex-col pt-6">
      {!isUsage || isBySession ? (
        <FilterBar
          filters={filters}
          onChange={filterBy}
          onClear={clearFilters}
          only={isBySession ? SESSION_FILTERS : undefined}
          isSession={isBySession}
          onToggleSession={toggleBySession}
          actions={actions}
        />
      ) : (
        <div className="flex flex-none flex-wrap items-center justify-end gap-x-3 gap-y-1 px-6 py-2.5">
          {actions}
        </div>
      )}
      {records.notice && <div className="px-6 pt-2">{records.notice}</div>}
      {!isUsage && list.waiting > 0 && (
        <div className="absolute bottom-4 left-1/2 z-10 -translate-x-1/2 shadow-pop rounded-md">
          <Button onClick={showLatest}>
            {t("req.waiting", { n: list.waiting })}
          </Button>
        </div>
      )}
      {isUsage ? (
        <div className="min-h-0 flex-1 overflow-y-auto">
          <UsagePanel
            params={params}
            filters={filters}
            onParam={(patch) => patchParams(patch)}
            onShowRequests={showRequests}
          />
        </div>
      ) : (
        <div className="relative flex min-h-0 flex-1 flex-col">
          <div
            ref={scrollRef}
            data-testid="request-scroll"
            aria-busy={list.isLoading || undefined}
            className="min-h-0 flex-1 overflow-y-auto px-8 py-2"
          >
            {!selected && (list.page || list.error) && detail}
            <ListBody
              list={list}
              page={page}
              openId={openId}
              isFiltered={hasFilters(filters)}
              detail={selected && detail}
              onOpen={(id) =>
                patchParams(
                  { request: id === openId ? undefined : id },
                  openId !== null
                )
              }
              onClear={clearFilters}
              onPage={goToPage}
            />
          </div>
        </div>
      )}
      {records.dialog}
    </div>
  );
}

function ListBody({
  list,
  page,
  openId,
  detail,
  isFiltered,
  onOpen,
  onClear,
  onPage,
}: {
  list: ReturnType<typeof useRequestList>;
  page: number;
  openId: string | null;
  detail: ReactNode;
  isFiltered: boolean;
  onOpen: (id: string) => void;
  onClear: () => void;
  onPage: (page: number) => void;
}) {
  const { t } = useI18n();
  if (!list.page) {
    return list.error ? (
      <LoadFailed
        message={list.error}
        busy={list.isLoading}
        onRetry={() => void list.reload()}
      />
    ) : (
      <Loading />
    );
  }
  const { items, total } = list.page;
  const pageCount = Math.max(1, Math.ceil(total / PAGE_SIZE));
  return (
    <>
      {list.error && (
        <div className="px-6 pb-3">
          <Notice
            tone="warn"
            action={
              <Button busy={list.isLoading} onClick={() => void list.reload()}>
                {t("ui.retry")}
              </Button>
            }
          >
            {t("req.stale", { error: list.error })}
          </Notice>
        </div>
      )}
      {total === 0 && (isFiltered ? <NoMatch onClear={onClear} /> : <NoData />)}
      {total > 0 && (
        <div className={cn(list.isLoading && "opacity-50")}>
          <RequestTable
            items={items}
            selectedId={openId}
            detail={detail}
            onSelect={onOpen}
          />
          {pageCount > 1 && (
            <nav
              aria-label={t("req.pages")}
              className="flex items-center gap-3 border-t border-border px-[26px] py-3 tabular-nums text-text-secondary"
            >
              <span className="flex-1">
                {t("req.total", { n: total, page, pages: pageCount })}
              </span>
              <Button
                disabled={page <= 1 || list.isLoading}
                onClick={() => onPage(page - 1)}
              >
                {t("req.page_prev")}
              </Button>
              <Button
                disabled={page >= pageCount || list.isLoading}
                onClick={() => onPage(page + 1)}
              >
                {t("req.page_next")}
              </Button>
            </nav>
          )}
        </div>
      )}
    </>
  );
}

function NoMatch({ onClear }: { onClear: () => void }) {
  const { t } = useI18n();
  return (
    <Blank
      title={t("req.no_match")}
      actions={<Button onClick={onClear}>{t("req.filter_clear")}</Button>}
    />
  );
}

/// 一条记录都没有：已接入工具的，给出可以直接试的命令；没接入的，带去接入。
function NoData() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const copy = useCopy();
  const clients = useClients((s) => s.value);
  const connected = (clients ?? []).filter((item) => isConnected(item.status));
  const commands = firstRequestCommandsFor(
    connected.map((item) => item.entry.id)
  );
  if (commands.length === 0) {
    return (
      <Blank
        title={t("req.empty")}
        actions={
          <Button kind="primary" onClick={() => navigate("/clients")}>
            {t("req.empty_connect")}
          </Button>
        }
      >
        {t("req.empty_note")}
      </Blank>
    );
  }
  return (
    <Blank title={t("req.empty")}>
      <p>{t("req.empty_ready")}</p>
      <ul>
        {commands.map((item) => (
          <li key={item.command} className="flex items-center gap-3 pt-2">
            <span className="w-32 flex-none">{item.name}</span>
            <code className="font-mono text-xs text-text-primary">
              {item.command}
            </code>
            <Button
              aria-label={t("req.copy_command", { command: item.command })}
              onClick={() => void copy(item.command)}
            >
              {t("req.copy")}
            </Button>
          </li>
        ))}
      </ul>
    </Blank>
  );
}
