import { useState } from "react";
import { MoreHorizontal, Plus } from "lucide-react";
import { IconButton, Menu, MenuItem, Tag } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { ProviderView } from "@/lib/bindings";
import { AVAILABILITY_TONE, matchesSearch } from "./model";

export function ProviderList({
  items,
  coolingIds,
  selectedId,
  onSelect,
  onAdd,
  onSpeedtest,
}: {
  items: ProviderView[];
  coolingIds: ReadonlySet<string>;
  selectedId: string | null;
  onSelect: (id: string) => void;
  onAdd: () => void;
  onSpeedtest: () => void;
}) {
  const { t } = useI18n();
  const [search, setSearch] = useState("");
  const shown = items.filter((item) => matchesSearch(item, search));
  return (
    <nav
      aria-label={t("prov.list")}
      className="flex w-60 flex-none flex-col border-r border-border @max-[820px]/main:w-48"
    >
      <div className="flex items-center gap-1 px-4 pb-2 pt-4">
        <h1 className="min-w-0 flex-1 truncate text-[18px] font-semibold leading-snug">
          {t("shell.providers")}
        </h1>
        <Menu
          label={t("ui.more")}
          trigger={(props) => (
            <IconButton {...props} icon={MoreHorizontal} label={t("ui.more")} />
          )}
        >
          {(close) => (
            <MenuItem
              onClick={() => {
                close();
                onSpeedtest();
              }}
            >
              {t("prov.speedtest")}
            </MenuItem>
          )}
        </Menu>
        <IconButton icon={Plus} label={t("prov.add")} onClick={onAdd} />
      </div>
      <div className="px-4 pb-2">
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
                "flex w-full flex-col rounded-md px-2 py-1.5 text-left hover:bg-hover",
                item.id === selectedId && "bg-selected"
              )}
            >
              <span className="flex w-full items-center gap-2">
                <span
                  className={cn(
                    "min-w-0 flex-1 truncate font-semibold",
                    !item.enabled && "text-text-muted"
                  )}
                >
                  {item.name}
                </span>
                {item.enabled && coolingIds.has(item.id) && (
                  <Tag tone="warn">{t("prov.cooling")}</Tag>
                )}
                {item.availability !== "verified" && (
                  <Tag tone={AVAILABILITY_TONE[item.availability]}>
                    {t(`prov.avail.${item.availability}`)}
                  </Tag>
                )}
              </span>
              <span className="w-full truncate text-xs text-text-secondary">
                {item.default_model}
              </span>
            </button>
          </li>
        ))}
        {shown.length === 0 && (
          <li className="px-2 py-1.5 text-text-muted">{t("prov.no_match")}</li>
        )}
      </ul>
    </nav>
  );
}
