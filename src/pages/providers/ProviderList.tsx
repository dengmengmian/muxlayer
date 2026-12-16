import { useState } from "react";
import { CircleDot, Gauge, Plus, Search } from "lucide-react";
import { IconButton, Tag } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { tileInitial } from "@/lib/tiles";
import type { ProviderView } from "@/lib/bindings";
import { AVAILABILITY_TONE, matchesSearch, providerTone } from "./model";

export function ProviderList({
  items,
  coolingIds,
  selectedId,
  onSelect,
  onAdd,
  onLocalDiscover,
  onSpeedtest,
}: {
  items: ProviderView[];
  coolingIds: ReadonlySet<string>;
  selectedId: string | null;
  onSelect: (id: string) => void;
  onAdd: () => void;
  onLocalDiscover: () => void;
  onSpeedtest: () => void;
}) {
  const { t } = useI18n();
  const [search, setSearch] = useState("");
  const shown = items.filter((item) => matchesSearch(item, search));
  return (
    <nav
      aria-label={t("prov.list")}
      className="flex w-[258px] flex-none flex-col border-r border-border bg-[color-mix(in_srgb,var(--color-sidebar)_45%,var(--color-bg))] max-[1130px]:w-[212px] @max-[820px]/main:w-48"
    >
      <div className="flex items-center gap-1 px-3 pb-2 pt-4 max-[1130px]:px-2">
        <h1 className="min-w-0 flex-1 truncate px-1 text-[14px] font-semibold leading-snug">
          {t("shell.providers")}
        </h1>
        <IconButton icon={Plus} label={t("prov.add")} onClick={onAdd} />
      </div>
      <div className="px-3 pb-2 max-[1130px]:px-2">
        <input
          type="search"
          className="form-input"
          aria-label={t("prov.search")}
          placeholder={t("prov.search")}
          value={search}
          onChange={(event) => setSearch(event.target.value)}
        />
      </div>
      <ul className="min-h-0 flex-1 overflow-y-auto px-2 pb-4">
        {shown.map((item) => (
          <li key={item.id}>
            <button
              type="button"
              aria-current={item.id === selectedId}
              onClick={() => onSelect(item.id)}
              className={cn(
                "flex w-full items-center gap-2.5 rounded-md px-2.5 py-2 text-left hover:bg-hover",
                item.id === selectedId && "bg-selected"
              )}
            >
              <span
                aria-hidden="true"
                className={cn("tile", `tone-${providerTone(item)}`)}
              >
                {tileInitial(item.name)}
              </span>
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="flex w-full items-center gap-2">
                  <span
                    className={cn(
                      "min-w-0 flex-1 truncate text-sm font-medium",
                      !item.enabled && "text-text-muted",
                      item.id === selectedId && "font-semibold text-accent"
                    )}
                  >
                    {item.name}
                  </span>
                  {item.enabled && coolingIds.has(item.id) && (
                    <Tag tone="warn">{t("prov.cooling")}</Tag>
                  )}
                  {!item.enabled ? (
                    <Tag tone="neutral">{t("prov.avail.disabled")}</Tag>
                  ) : (
                    item.availability !== "verified" && (
                      <Tag tone={AVAILABILITY_TONE[item.availability]}>
                        {t(`prov.avail.${item.availability}`)}
                      </Tag>
                    )
                  )}
                </span>
                <span
                  className={cn(
                    "w-full truncate text-xs",
                    item.id === selectedId
                      ? "text-accent/80"
                      : "text-text-secondary"
                  )}
                >
                  {item.default_model}
                </span>
              </span>
              {item.is_active && (
                <>
                  <CircleDot
                    aria-hidden="true"
                    className="h-3.5 w-3.5 flex-none text-accent"
                  />
                  <span className="sr-only">{t("prov.global_default")}</span>
                </>
              )}
            </button>
          </li>
        ))}
        {shown.length === 0 && (
          <li className="px-2 py-1.5 text-text-muted">{t("prov.no_match")}</li>
        )}
      </ul>
      <div className="flex flex-none flex-wrap items-center gap-x-4 gap-y-1 px-4 pb-3 pt-2">
        <button
          type="button"
          className="link inline-flex items-center gap-1.5 text-xs"
          onClick={onLocalDiscover}
        >
          <Search aria-hidden="true" className="h-3.5 w-3.5" />
          {t("prov.local_discover")}
        </button>
        <button
          type="button"
          className="link inline-flex items-center gap-1.5 text-xs"
          onClick={onSpeedtest}
        >
          <Gauge aria-hidden="true" className="h-3.5 w-3.5" />
          {t("prov.speedtest_short")}
        </button>
      </div>
    </nav>
  );
}
