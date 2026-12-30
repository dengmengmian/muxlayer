import { useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Button, Dialog, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { ManifestImportResult, ManifestValidation } from "@/lib/bindings";
import { useAgentGateway } from "@/store/agentGateway";
import { Technical } from "./Info";
import { agentErrorText } from "./model";

const EXAMPLE = `schema = 1
id = "my-agent"
name = "My Agent"
description = "ACP-compatible coding agent"
protocol = "acp"
command = "my-agent"
args = ["--acp"]

[discovery]
bin_names = ["my-agent"]
version_args = ["--version"]
`;

export function ManifestDialog({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const detect = useAgentGateway((s) => s.detect);
  const [raw, setRaw] = useState(EXAMPLE);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<api.AppError | null>(null);
  const [imported, setImported] = useState<ManifestImportResult | null>(
    null
  );
  const [validation, setValidation] = useState<ManifestValidation | null>(
    null
  );

  const validate = async () => {
    setBusy(true);
    setError(null);
    setValidation(null);
    try {
      const result = await api.validateAgentGatewayManifest(raw);
      setValidation(result);
      toast(
        "success",
        t("agents.manifest.valid", {
          id: result.id,
          protocol: result.protocol,
          adapter: result.adapter,
        })
      );
    } catch (reason) {
      setError(reason as api.AppError);
    } finally {
      setBusy(false);
    }
  };

  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      const result = await api.importAgentGatewayManifest(raw);
      setImported(result);
      toast("success", t("agents.manifest.imported", { id: result.id }));
      await detect();
    } catch (reason) {
      setError(reason as api.AppError);
    } finally {
      setBusy(false);
    }
  };

  const enable = async () => {
    if (!imported) return;
    setBusy(true);
    setError(null);
    try {
      await api.setAgentGatewayAgentEnabled(imported.id, true);
      toast("success", t("agents.manifest.enabled", { id: imported.id }));
      await detect();
      onClose();
    } catch (reason) {
      setError(reason as api.AppError);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open
      wide
      locked={busy}
      title={t("agents.manifest.title")}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={busy} data-autofocus>
            {t("ui.cancel")}
          </Button>
          {imported ? (
            <Button kind="primary" busy={busy} onClick={() => void enable()}>
              {t("agents.manifest.enable_now")}
            </Button>
          ) : (
            <>
              <Button busy={busy} onClick={() => void validate()}>
                {t("agents.manifest.validate")}
              </Button>
              <Button kind="primary" busy={busy} onClick={() => void submit()}>
                {t("agents.manifest.import")}
              </Button>
            </>
          )}
        </>
      }
    >
      <p className="text-text-secondary">{t("agents.manifest.help")}</p>
      <textarea
        aria-label={t("agents.manifest.editor")}
        className="min-h-64 w-full rounded-md border border-border bg-input px-3 py-2 font-mono text-xs"
        spellCheck={false}
        value={raw}
        onChange={(event) => {
          setRaw(event.target.value);
          setImported(null);
          setValidation(null);
        }}
      />
      {validation && (
        <Notice tone="warn">
          <p className="mb-1">{t("agents.manifest.exec_preview")}</p>
          <Technical
            lines={[
              `${t("agents.manifest.command")}: ${validation.command}`,
              `${t("agents.manifest.args")}: ${JSON.stringify(validation.args)}`,
              ...(validation.run_args.length > 0
                ? [
                    `${t("agents.manifest.run_args")}: ${JSON.stringify(validation.run_args)}`,
                  ]
                : []),
              ...(validation.resume_args.length > 0
                ? [
                    `${t("agents.manifest.resume_args")}: ${JSON.stringify(validation.resume_args)}`,
                  ]
                : []),
            ]}
          />
        </Notice>
      )}
      {imported && (
        <Notice tone="warn">
          {t("agents.manifest.imported_trust", { id: imported.id })}
        </Notice>
      )}
      {error && (
        <div className="flex flex-col gap-1">
          <p role="alert" className="text-error">
            {agentErrorText(error, t)}
          </p>
          <Technical lines={[error.message]} />
        </div>
      )}
    </Dialog>
  );
}
