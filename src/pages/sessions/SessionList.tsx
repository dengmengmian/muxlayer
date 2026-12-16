import { useState, type ReactNode } from "react";
import { Plus, RefreshCcw } from "lucide-react";
import {
  Button,
  Dot,
  IconButton,
  LoadFailed,
  Loading,
  Notice,
  type Tone,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { agoMessage } from "@/lib/relativeTime";
import { cn } from "@/lib/utils";
import type { SessionListItem } from "@/lib/bindings";
import { AGENT_IDS, isUnknownCreation, projectName, sessionKey } from "./model";
import type { SessionFilters, SessionListData } from "./useSessionList";

interface SessionListProps {
  data: SessionListData;
  filters: SessionFilters;
  onFilter: (next: Partial<SessionFilters>) => void;
  selectedKey: string | null;
  onSelect: (item: SessionListItem) => void;
  onCreate: () => void;
}

/// 左栏：等用户处理的在最前，然后是进行中，最后是历史。
export function SessionList({
  data,
  filters,
  onFilter,
  selectedKey,
  onSelect,
  onCreate,
}: SessionListProps) {
  const { t } = useI18n();
  const { list, groups, error, projects, isScanning } = data;
  const isFiltered = Boolean(
    filters.agent || filters.project || filters.search
  );
  const rows = { selectedKey, onSelect };

  return (
    <div className="session-list flex w-[256px] @max-[820px]/main:w-[216px] flex-none flex-col border-r border-border bg-bg">
      <div className="flex min-h-[54px] flex-none items-center gap-1 pl-4 pr-2">
        <h2 className="flex-1 text-sm font-semibold">
          {t("sess.local_title")}
        </h2>
        <IconButton
          label={t("sess.rescan")}
          icon={RefreshCcw}
          busy={isScanning}
          onClick={() => void data.rescan()}
        />
        <IconButton label={t("sess.new")} icon={Plus} onClick={onCreate} />
      </div>
      <Filters filters={filters} projects={projects} onFilter={onFilter} />
      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-4">
        {list && groups ? (
          <>
            <SourceNotes data={data} />
            {error && <Notice tone="warn">{t("sess.stale", { error })}</Notice>}
            <Group
              title={t("sess.group.waiting")}
              items={groups.waiting}
              {...rows}
            />
            <Group
              title={t("sess.group.working")}
              items={groups.working}
              {...rows}
            />
            <Group
              title={t("sess.group.history")}
              note={t(`sess.sort.${list.sort}`)}
              items={groups.history}
              {...rows}
            />
            {isFiltered && list.items.length === 0 && (
              <div className="flex flex-col items-start gap-2 px-2 py-4 text-text-secondary">
                {t("sess.no_match")}
                <Button
                  onClick={() =>
                    onFilter({ agent: "", project: "", search: "" })
                  }
                >
                  {t("sess.clear_filters")}
                </Button>
              </div>
            )}
            {list.nextCursor && (
              <Button
                kind="ghost"
                className="mt-1 w-full"
                busy={data.isLoadingMore}
                onClick={() => void data.loadMore()}
              >
                {t("sess.load_more")}
              </Button>
            )}
          </>
        ) : error ? (
          <LoadFailed message={error} onRetry={() => data.reload()} />
        ) : (
          <Loading className="px-2" />
        )}
      </div>
    </div>
  );
}

function Filters({
  filters,
  projects,
  onFilter,
}: Pick<SessionListProps, "filters" | "onFilter"> & { projects: string[] }) {
  const { t } = useI18n();
  return (
    <div className="flex flex-none flex-col gap-2 px-3 pb-3">
      <input
        type="search"
        className="form-input"
        aria-label={t("sess.search")}
        placeholder={t("sess.search")}
        value={filters.search}
        onChange={(event) => onFilter({ search: event.target.value })}
      />
      <div className="grid grid-cols-2 gap-2">
        <select
          className="form-input"
          aria-label={t("sess.filter_agent")}
          value={filters.agent}
          onChange={(event) => onFilter({ agent: event.target.value })}
        >
          <option value="">{t("sess.all_agents")}</option>
          {AGENT_IDS.map((id) => (
            <option key={id} value={id}>
              {t(`sess.agent.${id}`)}
            </option>
          ))}
        </select>
        <select
          className="form-input"
          aria-label={t("sess.filter_project")}
          value={filters.project}
          onChange={(event) => onFilter({ project: event.target.value })}
        >
          <option value="">{t("sess.all_projects")}</option>
          {projects.map((path) => (
            <option key={path} value={path} title={path}>
              {projectName(path)}
            </option>
          ))}
        </select>
      </div>
    </div>
  );
}

/// 有的来源没装、有的读不了，都不影响其余会话，但要说清楚，不能当成「没有」。
function SourceNotes({ data }: { data: SessionListData }) {
  const { t } = useI18n();
  const list = data.list;
  // 一条都读不出来时，原因就是用户最需要看的，直接展开。
  const [choice, setOpen] = useState<boolean | null>(null);
  if (!list) return null;
  const isOpen = choice ?? list.items.length === 0;
  const agentName = (id: string) => t(`sess.agent.${id}`, id);
  const failed = list.sourceErrors.filter(
    (source) => source.availability !== "absent"
  );
  const absent = list.scan.agents.filter(
    (note) => note.availability === "absent"
  );
  return (
    <div className="flex flex-col gap-1.5 pb-1 empty:hidden">
      {failed.length > 0 && (
        <Notice tone="warn">
          <p>
            {list.items.length === 0
              ? t("sess.source_failed_only")
              : t("sess.source_failed", { n: failed.length })}
          </p>
          <button
            type="button"
            className="link"
            aria-expanded={isOpen}
            onClick={() => setOpen(!isOpen)}
          >
            {t("sess.source_details")}
          </button>
          {isOpen && (
            <ul className="mt-1 flex flex-col gap-1 text-xs">
              {failed.map((source) => (
                <li key={`${source.agent}:${source.path}`}>
                  {agentName(source.agent)}
                  {t("ui.comma")}
                  {t(
                    `sess.availability.${source.availability}`,
                    source.availability
                  )}
                  <span className="block font-mono">{source.path}</span>
                  {source.message}
                </li>
              ))}
            </ul>
          )}
        </Notice>
      )}
      {absent.map((note) => (
        <p key={note.agent} className="px-2 text-xs text-text-muted">
          {t("sess.source_absent", { agent: agentName(note.agent) })}
        </p>
      ))}
    </div>
  );
}

function Group({
  title,
  note,
  items,
  selectedKey,
  onSelect,
}: {
  title: string;
  note?: string;
  items: SessionListItem[];
  selectedKey: string | null;
  onSelect: (item: SessionListItem) => void;
}) {
  if (items.length === 0) return null;
  return (
    <section aria-label={title} className="pt-2">
      <h2 className="flex gap-2 px-2 pb-1 text-xs text-text-muted">
        <span className="flex-1">
          {title} · {items.length}
        </span>
        {note && <span>{note}</span>}
      </h2>
      <ul className="flex flex-col gap-1">
        {items.map((item) => (
          <li key={sessionKey(item)}>
            <Row
              item={item}
              isSelected={sessionKey(item) === selectedKey}
              onSelect={() => onSelect(item)}
            />
          </li>
        ))}
      </ul>
    </section>
  );
}

function Row({
  item,
  isSelected,
  onSelect,
}: {
  item: SessionListItem;
  isSelected: boolean;
  onSelect: () => void;
}) {
  const { t } = useI18n();
  const [tone, status] = rowStatus(item, t);
  const agentName = t(`sess.agent.${item.agent}`, item.agent);
  const title = isUnknownCreation(item)
    ? t("sess.unknown_creation")
    : item.title || t("sess.untitled");
  return (
    <button
      type="button"
      aria-current={isSelected || undefined}
      onClick={onSelect}
      title={item.last_message_summary ?? undefined}
      className={cn(
        "flex w-full flex-col gap-0.5 rounded-md px-2 py-1.5 text-left",
        isSelected ? "bg-hover shadow-hairline" : "hover:bg-hover"
      )}
    >
      <span className="flex w-full items-center gap-2">
        <Dot tone={tone} />
        <span className="truncate font-medium">{title}</span>
      </span>
      <span className="flex w-full gap-2 pl-4 text-xs text-text-secondary">
        <span className="min-w-0 flex-1 truncate">
          {item.project
            ? `${agentName}${t("ui.comma")}${projectName(item.project)}`
            : agentName}
        </span>
        <span className="flex-none">{status}</span>
      </span>
    </button>
  );
}

function rowStatus(
  item: SessionListItem,
  t: ReturnType<typeof useI18n>["t"]
): [Tone, ReactNode] {
  const reason = item.attention[0];
  if (reason) {
    const tone = reason === "outcome_unknown" ? "warn" : "wait";
    const text = t(`sess.reason.${reason}`);
    return [
      tone,
      <span className={tone === "warn" ? "text-warning" : "text-info"}>
        {text}
      </span>,
    ];
  }
  if (item.runtime_verified && item.runtime_status === "running") {
    return [
      "live",
      <span data-testid="live-running" className="text-success">
        {t("sess.row.running")}
      </span>,
    ];
  }
  if (item.runtime_verified && item.runtime_status === "reconnecting") {
    return [
      "warn",
      <span className="text-warning">{t("sess.row.reconnecting")}</span>,
    ];
  }
  if (item.read_status === "missing") {
    return ["neutral", t("sess.row.missing")];
  }
  if (item.read_status === "unreadable") {
    return ["neutral", t("sess.row.unreadable")];
  }
  if (item.conflict) return ["neutral", t("sess.row.conflict")];
  return [
    "neutral",
    item.updated_at ? t(...agoMessage(item.updated_at, Date.now())) : "",
  ];
}
