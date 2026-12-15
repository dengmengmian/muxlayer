import { useState } from "react";
import * as api from "@/lib/api";
import { Button, Dialog, Notice, Segmented, Switch } from "@/components/ui";
import { FileButton } from "@/components/common/FileButton";
import { fileStamp, useFiles } from "@/lib/files";
import { useI18n } from "@/lib/i18n";
import type { McpMatrix } from "@/lib/bindings";
import { userPlaces } from "./model";
import { PlacePicker } from "./PlacePicker";
import type { McpChange } from "./McpChangeDialog";

/// 只认「导出」写出来的样子；工具自己的配置格式不同，交给后端只会得到一句英文报错。
function isMcpExport(text: string): boolean {
  try {
    const value: unknown = JSON.parse(text);
    return (
      typeof value === "object" &&
      value !== null &&
      "version" in value &&
      "servers" in value &&
      Array.isArray(value.servers)
    );
  } catch {
    return false;
  }
}

export function ImportDialog({
  matrix,
  onSubmit,
  onClose,
}: {
  matrix: McpMatrix;
  onSubmit: (change: McpChange) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [payload, setPayload] = useState("");
  const [where, setWhere] = useState<"file" | "chosen">("file");
  const [selected, setSelected] = useState<string[]>([]);
  const [isChecked, setChecked] = useState(false);
  const places = userPlaces(matrix);
  const isValid = isMcpExport(payload);
  const isMissingTarget = where === "chosen" && selected.length === 0;

  const submit = () => {
    setChecked(true);
    if (!isValid || isMissingTarget) return;
    const targets = places
      .filter((place) => selected.includes(place.key))
      .map((place) => place.location.client);
    onSubmit({
      title: t("mcp.import_title"),
      requests: [
        where === "chosen"
          ? { kind: "import", payload, targets }
          : { kind: "import", payload },
      ],
    });
  };

  return (
    <Dialog
      open
      wide
      title={t("mcp.import_title")}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t("ui.cancel")}</Button>
          <Button kind="primary" disabled={!payload.trim()} onClick={submit}>
            {t("mcp.form.next")}
          </Button>
        </>
      }
    >
      <div className="flex items-center gap-2">
        <span className="flex-1 text-text-secondary">
          {t("mcp.import_paste")}
        </span>
        <FileButton
          label={t("mcp.import_file")}
          accept="application/json,.json"
          onPick={async (file) => setPayload(await file.text())}
        />
      </div>
      <textarea
        aria-label={t("mcp.import_paste")}
        rows={7}
        value={payload}
        onChange={(event) => setPayload(event.target.value)}
        className="form-input flex-none resize-y font-mono"
        spellCheck={false}
      />
      {isChecked && !isValid && (
        <p role="alert" className="text-error">
          {t("mcp.import_bad")}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-3">
        <span className="font-semibold">{t("mcp.import_where")}</span>
        <Segmented
          label={t("mcp.import_where")}
          value={where}
          options={[
            ["file", t("mcp.import_as_file")],
            ["chosen", t("mcp.import_chosen")],
          ]}
          onChange={setWhere}
        />
      </div>
      {where === "chosen" && (
        <PlacePicker
          label={t("mcp.form.targets")}
          places={places}
          selected={selected}
          onChange={setSelected}
          error={isChecked && isMissingTarget ? t("mcp.error.targets") : null}
        />
      )}
      <p className="text-xs text-text-muted">{t("mcp.import_keep")}</p>
    </Dialog>
  );
}

export function ExportDialog({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const files = useFiles();
  const [hasSecrets, setHasSecrets] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const run = async () => {
    setBusy(true);
    setError(null);
    try {
      const content = await api.exportMcpServers(hasSecrets);
      const suffix = hasSecrets ? "-with-secrets" : "";
      await files.save(`muxlayer-mcp-${fileStamp()}${suffix}.json`, content);
      onClose();
    } catch (reason) {
      setError((reason as api.AppError).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open
      title={t("mcp.export_title")}
      onClose={onClose}
      locked={busy}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            {t("ui.cancel")}
          </Button>
          <Button kind="primary" busy={busy} onClick={() => void run()}>
            {t("mcp.export_run")}
          </Button>
        </>
      }
    >
      <div className="flex items-center gap-2">
        <Switch
          label={t("mcp.export_secrets")}
          checked={hasSecrets}
          onChange={setHasSecrets}
        />
        {t("mcp.export_secrets")}
      </div>
      <Notice tone={hasSecrets ? "warn" : "neutral"}>
        {t(hasSecrets ? "mcp.export_with" : "mcp.export_without")}
      </Notice>
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
    </Dialog>
  );
}
