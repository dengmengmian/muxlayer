import { useEffect, useRef, useState, type ReactNode } from "react";
import { Filter, Layers, ListFilter, SlidersHorizontal, X } from "lucide-react";
import { Button, Menu, MenuItem } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useDebouncedValue } from "@/lib/useDebouncedValue";
import { cn } from "@/lib/utils";
import { useClients } from "@/store/clients";
import { useProviders, useRouteProfiles } from "@/store/global";
import { useLineText } from "../lines/useLineText";
import { listedModels, readProvider } from "../providers/model";
import {
  FAILURE_KINDS,
  hasFilters,
  OUTCOMES,
  RANGES,
  shortId,
  SOURCES,
  type FilterKey,
  type Filters,
} from "./model";

const MORE_KEYS: FilterKey[] = [
  "range",
  "outcome",
  "kind",
  "provider",
  "model",
  "client",
  "line",
];

const TOOL_BUTTON =
  "inline-flex h-[33px] flex-none items-center gap-1.5 rounded-md border px-3 text-[13px] font-medium transition-colors";

interface FilterBarProps {
  filters: Filters;
  onChange: (patch: Partial<Filters>) => void;
  onClear: () => void;
  /// 只显示这些条件；不给就全部显示。
  only?: readonly FilterKey[];
  /// 是否处于按会话视图；给了切换函数就显示「按会话」。
  isSession?: boolean;
  onToggleSession?: () => void;
  /// 工具条右侧的自检、预算和「…」菜单。
  actions?: ReactNode;
}

export function FilterBar({
  filters,
  onChange,
  onClear,
  only,
  isSession = false,
  onToggleSession,
  actions,
}: FilterBarProps) {
  const { t } = useI18n();
  const isShown = (key: FilterKey) => !only || only.includes(key);
  const moreKeys = MORE_KEYS.filter(isShown);
  const isQuickFailed = filters.outcome === "failed";
  // 「只看失败」有自己的开关，不再额外摊开一整行筛选。
  const activeMore = moreKeys.filter(
    (key) => filters[key] && !(key === "outcome" && isQuickFailed)
  ).length;
  const [isOpen, setOpen] = useState(false);
  // 有条件在起作用就一定摊开，不让人对着变少的列表猜原因。
  const isExpanded = isOpen || activeMore > 0;
  const set = (key: FilterKey) => (value: string) => onChange({ [key]: value });
  const failed = isQuickFailed;

  return (
    <div className="flex flex-none flex-wrap items-center gap-2 border-b border-border px-6 py-2.5">
      <SearchBox value={filters.q} onCommit={set("q")} />
      {isShown("outcome") && (
        <button
          type="button"
          aria-pressed={failed}
          onClick={() => set("outcome")(failed ? "" : "failed")}
          className={cn(
            TOOL_BUTTON,
            failed
              ? "border-transparent bg-selected text-accent"
              : "border-border-strong bg-card text-text-primary hover:bg-hover"
          )}
        >
          <ListFilter className="h-4 w-4" aria-hidden="true" />
          {t("req.failed_only")}
        </button>
      )}
      {isShown("source") && (
        <SourceMenu value={filters.source} onChange={set("source")} />
      )}
      {onToggleSession && (
        <button
          type="button"
          aria-pressed={isSession}
          onClick={onToggleSession}
          className={cn(
            TOOL_BUTTON,
            isSession
              ? "border-transparent bg-selected text-accent"
              : "border-border-strong bg-card text-text-primary hover:bg-hover"
          )}
        >
          <Layers className="h-4 w-4" aria-hidden="true" />
          {t(isSession ? "req.by_request" : "req.by_session")}
        </button>
      )}
      {activeMore === 0 && moreKeys.length > 0 && (
        <Button aria-expanded={isExpanded} onClick={() => setOpen(!isOpen)}>
          <SlidersHorizontal className="h-4 w-4" aria-hidden="true" />
          {t(isExpanded ? "req.filter_less" : "req.filter_more")}
        </Button>
      )}
      {filters.session && (
        <Button
          onClick={() => onChange({ session: "" })}
          title={filters.session}
          aria-label={t("req.session_clear")}
        >
          {t("req.session_only", { id: shortId(filters.session) })}
          <X className="h-3.5 w-3.5" aria-hidden="true" />
        </Button>
      )}
      {hasFilters(filters) && (
        <Button kind="ghost" onClick={onClear}>
          {t("req.filter_clear")}
        </Button>
      )}
      {actions && (
        <div className="ml-auto flex flex-wrap items-center justify-end gap-x-3 gap-y-1">
          {actions}
        </div>
      )}
      {isExpanded && moreKeys.length > 0 && (
        <MoreFilters keys={moreKeys} filters={filters} set={set} />
      )}
    </div>
  );
}

function SourceMenu({
  value,
  onChange,
}: {
  value: string;
  onChange: (value: string) => void;
}) {
  const { t } = useI18n();
  const known = SOURCES.some((source) => source === value);
  const label = value
    ? known
      ? t(`req.source.${value}`)
      : value
    : t("req.all.source");
  return (
    <Menu
      label={t("req.filter.source")}
      trigger={(props) => (
        <button
          type="button"
          {...props}
          className={cn(
            TOOL_BUTTON,
            value
              ? "border-transparent bg-selected text-accent"
              : "border-border-strong bg-card text-text-primary hover:bg-hover"
          )}
        >
          <Filter className="h-4 w-4" aria-hidden="true" />
          <span className="max-w-[140px] truncate">{label}</span>
        </button>
      )}
    >
      {(close) => {
        const pick = (source: string) => {
          onChange(source);
          close();
        };
        return (
          <>
            <MenuItem
              className={cn(!value && "font-semibold text-accent")}
              onClick={() => pick("")}
            >
              {t("req.all.source")}
            </MenuItem>
            {SOURCES.map((source) => (
              <MenuItem
                key={source}
                className={cn(value === source && "font-semibold text-accent")}
                onClick={() => pick(source)}
              >
                {t(`req.source.${source}`)}
              </MenuItem>
            ))}
          </>
        );
      }}
    </Menu>
  );
}

type Options = readonly (readonly [value: string, label: string])[];

function MoreFilters({
  keys,
  filters,
  set,
}: {
  keys: FilterKey[];
  filters: Filters;
  set: (key: FilterKey) => (value: string) => void;
}) {
  const { t } = useI18n();
  const { lineName } = useLineText();
  const providers = useProviders((s) => s.items);
  const profiles = useRouteProfiles((s) => s.items);
  const clients = useClients((s) => s.value);
  const models = [
    ...new Set(
      providers.flatMap((item) => listedModels(readProvider(item).draft))
    ),
  ].sort();
  const options: Partial<Record<FilterKey, Options>> = {
    range: RANGES.map((range) => [range, t(`req.range.${range}`)]),
    outcome: OUTCOMES.map((outcome) => [outcome, t(`req.outcome.${outcome}`)]),
    provider: providers.map((item) => [item.name, item.name]),
    model: models.map((model) => [model, model]),
    client: (clients ?? []).map(({ entry }) => [entry.id, entry.display_name]),
    line: profiles.map((item) => [
      item.id,
      `${lineName(item.input_protocol)} · ${item.name}`,
    ]),
    kind: FAILURE_KINDS.map((kind) => [kind, t(`fail.${kind}`)]),
  };
  return (
    <div className="flex w-full flex-wrap items-center gap-2 pt-1">
      {keys.map((key) => (
        <Choice
          key={key}
          label={t(`req.filter.${key}`)}
          all={t(`req.all.${key}`)}
          value={filters[key]}
          options={options[key] ?? []}
          onChange={set(key)}
        />
      ))}
    </div>
  );
}

function Choice({
  label,
  all,
  value,
  options,
  onChange,
}: {
  label: string;
  all: string;
  value: string;
  options: Options;
  onChange: (value: string) => void;
}) {
  const isKnown = value === "" || options.some(([key]) => key === value);
  return (
    <select
      aria-label={label}
      value={value}
      onChange={(event) => onChange(event.target.value)}
      className="form-input !h-[33px] !min-h-[33px] !w-auto max-w-44 !py-0"
    >
      <option value="">{all}</option>
      {/* 已删除的供应商、线路仍能筛旧记录。 */}
      {!isKnown && <option value={value}>{value}</option>}
      {options.map(([key, text]) => (
        <option key={key} value={key}>
          {text}
        </option>
      ))}
    </select>
  );
}

function SearchBox({
  value,
  onCommit,
}: {
  value: string;
  onCommit: (value: string) => void;
}) {
  const { t } = useI18n();
  const [text, setText] = useState(value);
  const settled = useDebouncedValue(text.trim());
  const committed = useRef(value);
  const commit = useRef(onCommit);
  useEffect(() => {
    commit.current = onCommit;
  });
  useEffect(() => {
    // 网址被别处改了（清空筛选、后退）时，输入框跟着变。
    if (value === committed.current) return;
    committed.current = value;
    setText(value);
  }, [value]);
  useEffect(() => {
    if (settled === committed.current) return;
    committed.current = settled;
    commit.current(settled);
  }, [settled]);
  return (
    <input
      type="search"
      aria-label={t("req.search")}
      placeholder={t("req.search")}
      value={text}
      onChange={(event) => setText(event.target.value)}
      className="form-input !h-[33px] !min-h-[33px] min-w-[160px] max-w-[300px] flex-1 !py-0"
    />
  );
}
