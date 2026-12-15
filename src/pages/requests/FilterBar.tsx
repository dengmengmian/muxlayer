import { useEffect, useRef, useState } from "react";
import { X } from "lucide-react";
import { Button } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useDebouncedValue } from "@/lib/useDebouncedValue";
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
  "provider",
  "model",
  "client",
  "line",
  "kind",
  "source",
];

interface FilterBarProps {
  filters: Filters;
  onChange: (patch: Partial<Filters>) => void;
  onClear: () => void;
  /// 只显示这些条件；不给就全部显示。
  only?: readonly FilterKey[];
}

export function FilterBar({
  filters,
  onChange,
  onClear,
  only,
}: FilterBarProps) {
  const { t } = useI18n();
  const isShown = (key: FilterKey) => !only || only.includes(key);
  const moreKeys = MORE_KEYS.filter(isShown);
  const activeMore = moreKeys.filter((key) => filters[key]).length;
  const [isOpen, setOpen] = useState(false);
  // 有条件在起作用就一定摊开，不让人对着变少的列表猜原因。
  const isExpanded = isOpen || activeMore > 0;
  const set = (key: FilterKey) => (value: string) => onChange({ [key]: value });

  return (
    <div className="flex flex-none flex-col gap-2 px-6 pb-3">
      <div className="flex flex-wrap items-center gap-2">
        <SearchBox value={filters.q} onCommit={set("q")} />
        {isShown("range") && (
          <Choice
            label={t("req.filter.range")}
            all={t("req.all.range")}
            value={filters.range}
            options={RANGES.map((range) => [range, t(`req.range.${range}`)])}
            onChange={set("range")}
          />
        )}
        {isShown("outcome") && (
          <Choice
            label={t("req.filter.outcome")}
            all={t("req.all.outcome")}
            value={filters.outcome}
            options={OUTCOMES.map((item) => [item, t(`req.outcome.${item}`)])}
            onChange={set("outcome")}
          />
        )}
        {activeMore === 0 && (
          <Button aria-expanded={isExpanded} onClick={() => setOpen(!isOpen)}>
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
      </div>
      {isExpanded && (
        <MoreFilters keys={moreKeys} filters={filters} set={set} />
      )}
    </div>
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
    provider: providers.map((item) => [item.name, item.name]),
    model: models.map((model) => [model, model]),
    client: (clients ?? []).map(({ entry }) => [entry.id, entry.display_name]),
    line: profiles.map((item) => [
      item.id,
      `${lineName(item.input_protocol)} · ${item.name}`,
    ]),
    kind: FAILURE_KINDS.map((kind) => [kind, t(`fail.${kind}`)]),
    source: SOURCES.map((source) => [source, t(`req.source.${source}`)]),
  };
  return (
    <div className="flex flex-wrap items-center gap-2">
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
      className="form-input !w-auto max-w-44"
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
      className="form-input !w-56"
    />
  );
}
