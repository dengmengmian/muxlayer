import { Pencil } from "lucide-react";
import {
  Button,
  IconButton,
  Inspector,
  InspectorSection,
  Tag,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { McpCell, McpMatrix, McpRow } from "@/lib/bindings";
import {
  fieldValue,
  locationKey,
  placeOf,
  variantCount,
  variantLetter,
} from "./model";
import type { PlacesMode } from "./PlacesDialog";
import { usePlaceText } from "./usePlaceText";

export function ServerInspector({
  matrix,
  row,
  onEdit,
  onPick,
  onClose,
}: {
  matrix: McpMatrix;
  row: McpRow;
  onEdit: (cell: McpCell) => void;
  onPick: (mode: PlacesMode) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const missing = matrix.clients.filter((column) =>
    row.missing_clients.includes(column.client)
  );
  return (
    <Inspector title={row.name} onClose={onClose}>
      <div className="flex flex-wrap gap-2 px-5 pb-3.5">
        <Button onClick={() => onPick("sync")}>{t("mcp.sync")}</Button>
        <Button onClick={() => onPick("rename")}>{t("mcp.rename")}</Button>
        <Button kind="danger" onClick={() => onPick("delete")}>
          {t("mcp.delete")}
        </Button>
      </div>
      {!row.is_consistent && <Differences row={row} matrix={matrix} />}
      {row.cells.map((cell) => (
        <CellSection
          key={locationKey(cell)}
          cell={cell}
          matrix={matrix}
          hasVariants={!row.is_consistent}
          onEdit={() => onEdit(cell)}
        />
      ))}
      {missing.length > 0 && (
        <InspectorSection title={t("mcp.missing")}>
          <p className="text-text-secondary">
            {missing.map((column) => column.display_name).join("、")}
          </p>
        </InspectorSection>
      )}
    </Inspector>
  );
}

/// 只列取值不同的项，相同的不重复。
function Differences({ row, matrix }: { row: McpRow; matrix: McpMatrix }) {
  const { t } = useI18n();
  const placeText = usePlaceText();
  const fieldLabel = (field: string) => {
    const dot = field.indexOf(".");
    if (dot < 0) return t(`mcp.field.${field}`);
    return `${t(`mcp.field.${field.slice(0, dot)}`)} ${field.slice(dot + 1)}`;
  };
  const valueText = (cell: McpCell, field: string) => {
    const value = fieldValue(cell, field);
    if (value === null) return t("mcp.value_none");
    return field === "transport" ? t(`mcp.transport.${value}`) : value;
  };
  return (
    <InspectorSection title={t("mcp.detail_diff")}>
      <p className="text-text-secondary">
        {t("mcp.detail_diff_body", { n: variantCount(row) })}
      </p>
      {row.differing_fields.map((field) => {
        const values = row.cells.map((cell) => valueText(cell, field));
        const looksSame = new Set(values).size === 1;
        return (
          <dl
            key={field}
            className="rounded-md border border-border bg-card-secondary p-2.5 text-xs"
          >
            <dt className="mb-1 font-semibold">{fieldLabel(field)}</dt>
            {row.cells.map((cell) => (
              <dd key={locationKey(cell)} className="flex gap-2 py-0.5">
                <span className="w-24 flex-none text-text-secondary [overflow-wrap:anywhere]">
                  {placeText(placeOf(matrix, cell))}
                </span>
                <code className="min-w-0 flex-1 break-all font-mono">
                  {valueText(cell, field)}
                </code>
              </dd>
            ))}
            {looksSame && (
              <dd className="text-text-secondary">{t("mcp.value_hidden")}</dd>
            )}
          </dl>
        );
      })}
    </InspectorSection>
  );
}

function CellSection({
  cell,
  matrix,
  hasVariants,
  onEdit,
}: {
  cell: McpCell;
  matrix: McpMatrix;
  hasVariants: boolean;
  onEdit: () => void;
}) {
  const { t } = useI18n();
  const place = placeOf(matrix, cell);
  const where = usePlaceText()(place);
  const details: [string, string][] = [
    ["transport", t(`mcp.transport.${cell.transport}`)],
    ["url", cell.url ?? ""],
    ["command", cell.command],
    ["args", cell.args.join("\n")],
    ["cwd", cell.cwd ?? ""],
    ["headers", cell.headers.map((h) => `${h.key}: ${h.value}`).join("\n")],
    ["env", cell.env.map((e) => `${e.key}=${e.value}`).join("\n")],
    ["extra", cell.extra_fields.join("\n")],
  ];
  return (
    <InspectorSection
      title={place.clientName}
      action={
        <>
          {!cell.is_enabled && <Tag>{t("mcp.cell.off")}</Tag>}
          {hasVariants && (
            <Tag tone="warn">
              {t("mcp.cell.variant", { v: variantLetter(cell.variant) })}
            </Tag>
          )}
          <IconButton
            label={t("mcp.edit_label", { where })}
            icon={Pencil}
            onClick={onEdit}
          />
        </>
      }
    >
      <p className="text-xs text-text-secondary [overflow-wrap:anywhere]">
        {place.projectPath
          ? t("mcp.project_scope", { path: place.projectPath })
          : t("mcp.user_scope")}
      </p>
      {cell.issues.map((code) => (
        <p key={code} className="text-error">
          {t(`mcp.issue.${code}`)}
        </p>
      ))}
      <dl className="grid grid-cols-[72px_minmax(0,1fr)] gap-x-3 gap-y-1 text-xs">
        {details
          .filter(([, value]) => value)
          .map(([field, value]) => (
            <div key={field} className="contents">
              <dt className="text-text-secondary">{t(`mcp.field.${field}`)}</dt>
              <dd className="whitespace-pre-wrap break-all font-mono">
                {value}
              </dd>
            </div>
          ))}
      </dl>
    </InspectorSection>
  );
}
