import { Plus, X } from "lucide-react";
import { Button, IconButton } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { PairRow } from "./model";

/// 环境变量、请求头这类「名字 = 值」的列表。
export function PairEditor({
  label,
  rows,
  onChange,
}: {
  label: string;
  rows: PairRow[];
  onChange: (rows: PairRow[]) => void;
}) {
  const { t } = useI18n();
  const update = (id: number, patch: Partial<PairRow>) =>
    onChange(rows.map((row) => (row.id === id ? { ...row, ...patch } : row)));
  const add = () => {
    const id = Math.max(-1, ...rows.map((row) => row.id)) + 1;
    onChange([...rows, { id, key: "", value: "" }]);
  };
  return (
    <fieldset>
      <legend className="mb-1.5 text-text-secondary">{label}</legend>
      <div className="flex flex-col items-start gap-1.5">
        {rows.map((row) => (
          <div key={row.id} className="flex w-full items-center gap-1.5">
            <input
              aria-label={t("mcp.pair_key", { what: label })}
              value={row.key}
              onChange={(event) => update(row.id, { key: event.target.value })}
              className="form-input basis-2/5 font-mono"
              spellCheck={false}
            />
            <input
              aria-label={t("mcp.pair_value", { what: label })}
              value={row.value}
              onChange={(event) =>
                update(row.id, { value: event.target.value })
              }
              className="form-input basis-3/5 font-mono"
              autoComplete="off"
              spellCheck={false}
            />
            <IconButton
              label={t("mcp.pair_remove", { key: row.key || label })}
              icon={X}
              onClick={() => onChange(rows.filter((r) => r.id !== row.id))}
            />
          </div>
        ))}
        <Button kind="ghost" onClick={add}>
          <Plus className="h-3.5 w-3.5" />
          {t("mcp.pair_add")}
        </Button>
      </div>
    </fieldset>
  );
}
