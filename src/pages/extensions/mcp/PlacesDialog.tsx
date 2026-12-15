import { useState } from "react";
import { Button, Dialog, Field } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type {
  McpChangeRequest,
  McpLocation,
  McpMatrix,
  McpRow,
} from "@/lib/bindings";
import {
  locationKey,
  nameError,
  placeOf,
  takenPlaces,
  userPlaces,
  variantCount,
  variantLetter,
  type Place,
} from "./model";
import { PlacePicker } from "./PlacePicker";
import { usePlaceText } from "./usePlaceText";
import type { McpChange } from "./McpChangeDialog";

export type PlacesMode = "sync" | "rename" | "delete";

/// 同步、重命名、删除都要先说清楚动哪几处。
export function PlacesDialog({
  mode,
  matrix,
  row,
  onSubmit,
  onClose,
}: {
  mode: PlacesMode;
  matrix: McpMatrix;
  row: McpRow;
  onSubmit: (change: McpChange) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const placeText = usePlaceText();
  const own = row.cells.map((cell) => placeOf(matrix, cell));
  const [sourceKey, setSourceKey] = useState(own[0].key);
  const [selected, setSelected] = useState<string[]>(
    mode !== "sync" && own.length === 1 ? [own[0].key] : []
  );
  const [newName, setNewName] = useState(row.name);
  const [isChecked, setChecked] = useState(false);

  const variantOf = (key: string) =>
    row.cells.find((cell) => locationKey(cell) === key)?.variant;
  const hasVariants = variantCount(row) > 1;
  const noteOf = (place: Place) => {
    const variant = variantOf(place.key);
    if (variant === undefined) return t("mcp.cell.none");
    return hasVariants
      ? t("mcp.cell.variant", { v: variantLetter(variant) })
      : null;
  };

  const known = new Set(own.map((place) => place.key));
  const candidates =
    mode === "sync"
      ? [
          ...own,
          ...userPlaces(matrix).filter((place) => !known.has(place.key)),
        ].filter((place) => place.key !== sourceKey)
      : own;
  const targets = candidates.filter((place) => selected.includes(place.key));
  const clients = targets.map((place) => place.location.client);

  const nameProblem = (): string | null => {
    if (mode !== "rename") return null;
    const wrong = nameError(newName.trim(), clients);
    if (wrong) return t(wrong);
    const taken = takenPlaces(matrix, newName, targets);
    if (taken.length === 0) return null;
    return t("mcp.error.name_taken", {
      where: taken.map(placeText).join("、"),
    });
  };
  const problem = nameProblem();

  const requestsOf = (): McpChangeRequest[] => {
    if (mode === "sync") {
      const source = own.find((place) => place.key === sourceKey) ?? own[0];
      return [
        {
          kind: "sync",
          source: source.location,
          name: row.name,
          targets: targets.map((place) => place.location),
        },
      ];
    }
    const toRequest = (location: McpLocation): McpChangeRequest =>
      mode === "delete"
        ? { kind: "delete", location, name: row.name }
        : {
            kind: "rename",
            location,
            name: row.name,
            new_name: newName.trim(),
          };
    return targets.map((place) => toRequest(place.location));
  };

  const title = t(`mcp.pick.${mode}_title`, { name: row.name });
  const submit = (event: React.FormEvent) => {
    event.preventDefault();
    setChecked(true);
    if (problem || targets.length === 0) return;
    onSubmit({ title, requests: requestsOf() });
  };

  return (
    <Dialog
      open
      title={title}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t("ui.cancel")}</Button>
          <Button kind="primary" type="submit" form="mcp-places">
            {t("mcp.form.next")}
          </Button>
        </>
      }
    >
      <form id="mcp-places" onSubmit={submit} className="flex flex-col gap-4">
        {mode === "sync" && (
          <>
            {own.length > 1 && (
              <Field label={t("mcp.pick.sync_source")}>
                {({ id }) => (
                  <select
                    id={id}
                    value={sourceKey}
                    onChange={(event) => {
                      setSourceKey(event.target.value);
                      setSelected([]);
                    }}
                    className="form-input"
                  >
                    {own.map((place) => (
                      <option key={place.key} value={place.key}>
                        {[placeText(place), noteOf(place)]
                          .filter(Boolean)
                          .join(" · ")}
                      </option>
                    ))}
                  </select>
                )}
              </Field>
            )}
            <p className="text-text-secondary">{t("mcp.pick.sync_body")}</p>
          </>
        )}
        {mode === "rename" && (
          <Field
            label={t("mcp.pick.rename_new")}
            error={isChecked ? problem : null}
          >
            {({ id, describedBy }) => (
              <input
                id={id}
                aria-describedby={describedBy}
                value={newName}
                onChange={(event) => setNewName(event.target.value)}
                className="form-input"
                spellCheck={false}
              />
            )}
          </Field>
        )}
        <PlacePicker
          label={t(`mcp.pick.${mode}_where`)}
          places={candidates}
          selected={selected}
          onChange={setSelected}
          noteOf={noteOf}
          error={
            isChecked && targets.length === 0 ? t("mcp.error.targets") : null
          }
        />
      </form>
    </Dialog>
  );
}
