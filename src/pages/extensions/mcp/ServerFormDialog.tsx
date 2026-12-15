import { useMemo, useState } from "react";
import { Button, Dialog, Field, Segmented, Switch } from "@/components/ui";
import { useCloseGuard } from "@/components/common/useCloseGuard";
import { useI18n } from "@/lib/i18n";
import type {
  McpCell,
  McpChangeRequest,
  McpMatrix,
  McpTransport,
} from "@/lib/bindings";
import {
  draftOf,
  emptyForm,
  formErrors,
  formOf,
  isRemote,
  placeOf,
  takenPlaces,
  userPlaces,
  type FormErrors,
  type ServerForm,
} from "./model";
import { PairEditor } from "./PairEditor";
import { PlacePicker } from "./PlacePicker";
import { usePlaceText } from "./usePlaceText";
import type { McpChange } from "./McpChangeDialog";

const TRANSPORTS: McpTransport[] = ["stdio", "http", "sse"];

/// 新增（写进勾选的几个工具）或编辑（只改一份）。提交后先进预览，不直接写。
export function ServerFormDialog({
  matrix,
  editing,
  onSubmit,
  onClose,
}: {
  matrix: McpMatrix;
  editing: { name: string; cell: McpCell } | null;
  onSubmit: (change: McpChange) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const placeText = usePlaceText();
  const original = useMemo(
    () => (editing ? formOf(editing.name, editing.cell) : emptyForm()),
    [editing]
  );
  const [form, setForm] = useState<ServerForm>(original);
  const [selected, setSelected] = useState<string[]>([]);
  const [isChecked, setChecked] = useState(false);

  const places = userPlaces(matrix);
  const own = editing ? placeOf(matrix, editing.cell) : null;
  const targets = own
    ? [own]
    : places.filter((place) => selected.includes(place.key));
  const clients = targets.map((place) => place.location.client);
  const name = form.name.trim();
  const isRenamed = editing !== null && name !== editing.name;
  const taken = editing && !isRenamed ? [] : takenPlaces(matrix, name, targets);
  const errors = formErrors(form, clients);
  const nameProblem = taken.length
    ? t("mcp.error.name_taken", { where: taken.map(placeText).join("、") })
    : errors.name && t(errors.name);
  const isDirty =
    selected.length > 0 || JSON.stringify(form) !== JSON.stringify(original);
  const canSwitchOff = matrix.clients.some(
    (column) => column.supports_enabled && clients.includes(column.client)
  );
  const isRemoteServer = isRemote(form.transport);
  const set = (patch: Partial<ServerForm>) => setForm({ ...form, ...patch });
  const shown = (key: keyof FormErrors) => {
    const message = errors[key];
    return isChecked && message ? t(message) : null;
  };

  const [close, guard] = useCloseGuard(isDirty, onClose);

  const submit = (event: React.FormEvent) => {
    event.preventDefault();
    setChecked(true);
    if (taken.length > 0 || Object.keys(errors).length > 0) return;
    const draft = draftOf(form);
    const requests = targets.map(
      ({ location }): McpChangeRequest =>
        isRenamed
          ? {
              kind: "rename",
              location,
              name: editing.name,
              new_name: name,
              draft,
            }
          : { kind: "upsert", location, name, draft }
    );
    onSubmit({
      title: editing
        ? t("mcp.form.edit_title", { name: editing.name })
        : t("mcp.form.add_title"),
      requests,
    });
  };

  return (
    <Dialog
      open
      wide
      title={
        editing
          ? t("mcp.form.edit_title", { name: editing.name })
          : t("mcp.form.add_title")
      }
      onClose={close}
      footer={
        <>
          <Button onClick={close}>{t("ui.cancel")}</Button>
          <Button kind="primary" type="submit" form="mcp-form">
            {t("mcp.form.next")}
          </Button>
        </>
      }
    >
      <form id="mcp-form" onSubmit={submit} className="flex flex-col gap-3.5">
        {own && (
          <p className="text-text-secondary">
            {t("mcp.form.edit_scope", { where: placeText(own) })}
          </p>
        )}
        <Field
          label={t("mcp.field.name")}
          error={isChecked || taken.length > 0 ? nameProblem : null}
        >
          {({ id, describedBy }) => (
            <input
              id={id}
              aria-describedby={describedBy}
              aria-invalid={isChecked && Boolean(nameProblem)}
              value={form.name}
              onChange={(event) => set({ name: event.target.value })}
              className="form-input"
              spellCheck={false}
            />
          )}
        </Field>
        <Field label={t("mcp.transport")} error={shown("transport")}>
          {() => (
            <Segmented
              label={t("mcp.transport")}
              value={form.transport}
              options={TRANSPORTS.map(
                (key) => [key, t(`mcp.transport.${key}`)] as const
              )}
              onChange={(transport) => set({ transport })}
            />
          )}
        </Field>
        {isRemoteServer ? (
          <Field label={t("mcp.field.url")} error={shown("url")}>
            {({ id, describedBy }) => (
              <input
                id={id}
                aria-describedby={describedBy}
                value={form.url}
                onChange={(event) => set({ url: event.target.value })}
                placeholder="https://"
                className="form-input font-mono"
                spellCheck={false}
              />
            )}
          </Field>
        ) : (
          <LocalFields form={form} set={set} commandError={shown("command")} />
        )}
        {isRemoteServer && (
          <PairEditor
            label={t("mcp.field.headers")}
            rows={form.headers}
            onChange={(headers) => set({ headers })}
          />
        )}
        <PairEditor
          label={t("mcp.field.env")}
          rows={form.env}
          onChange={(env) => set({ env })}
        />
        {shown("pairs") && (
          <p role="alert" className="text-xs text-error">
            {shown("pairs")}
          </p>
        )}
        {editing && (
          <p className="text-xs text-text-muted">
            {t("mcp.field.secret_hint")}
          </p>
        )}
        {canSwitchOff && (
          <div className="flex items-center gap-2">
            <Switch
              label={t("mcp.field.enabled")}
              checked={form.isEnabled}
              onChange={(isEnabled) => set({ isEnabled })}
            />
            {t("mcp.field.enabled")}
          </div>
        )}
        {!editing && (
          <PlacePicker
            label={t("mcp.form.targets")}
            places={places}
            selected={selected}
            onChange={setSelected}
            error={shown("targets")}
          />
        )}
      </form>
      {guard}
    </Dialog>
  );
}

function LocalFields({
  form,
  set,
  commandError,
}: {
  form: ServerForm;
  set: (patch: Partial<ServerForm>) => void;
  commandError: string | null;
}) {
  const { t } = useI18n();
  return (
    <>
      <Field label={t("mcp.field.command")} error={commandError}>
        {({ id, describedBy }) => (
          <input
            id={id}
            aria-describedby={describedBy}
            value={form.command}
            onChange={(event) => set({ command: event.target.value })}
            placeholder="npx"
            className="form-input font-mono"
            spellCheck={false}
          />
        )}
      </Field>
      <Field label={t("mcp.field.args")} hint={t("mcp.field.args_hint")}>
        {({ id, describedBy }) => (
          <textarea
            id={id}
            aria-describedby={describedBy}
            rows={3}
            value={form.args}
            onChange={(event) => set({ args: event.target.value })}
            className="form-input resize-y font-mono"
            spellCheck={false}
          />
        )}
      </Field>
      <Field label={t("mcp.field.cwd")}>
        {({ id }) => (
          <input
            id={id}
            value={form.cwd}
            onChange={(event) => set({ cwd: event.target.value })}
            className="form-input font-mono"
            spellCheck={false}
          />
        )}
      </Field>
    </>
  );
}
