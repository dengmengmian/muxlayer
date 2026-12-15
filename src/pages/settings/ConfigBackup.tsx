import { useState } from "react";
import * as api from "@/lib/api";
import { FileButton } from "@/components/common/FileButton";
import { toast } from "@/components/common/Toast";
import {
  Button,
  Dialog,
  SettingRow,
  Switch,
  useConfirm,
} from "@/components/ui";
import { fileStamp, useFiles } from "@/lib/files";
import { useI18n } from "@/lib/i18n";
import {
  useGatewaySettings,
  useProviders,
  useRouteProfiles,
} from "@/store/global";
import { useLines } from "@/store/lines";
import { SettingGroup } from "./parts";
import {
  decodeShareCode,
  encodeShareCode,
  readBackup,
  type BackupContent,
} from "./backupFile";

export function ConfigBackup() {
  const { t } = useI18n();
  const files = useFiles();
  const [withKeys, setWithKeys] = useState(false);
  const [isExporting, setExporting] = useState(false);
  const [isPasting, setPasting] = useState(false);
  const [ask, dialog] = useConfirm();

  const exportFile = async () => {
    setExporting(true);
    try {
      const json = await api.exportConfigJson(withKeys);
      const suffix = withKeys ? "-with-keys" : "";
      await files.save(`muxlayer-config-${fileStamp()}${suffix}.json`, json);
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
    } finally {
      setExporting(false);
    }
  };
  const copyShareCode = async () => {
    try {
      // 分享码是发给别人的，任何时候都不带 API Key。
      await files.copy(encodeShareCode(await api.exportConfigJson(false)));
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
    }
  };
  const runImport = async (backup: BackupContent) => {
    const summary = await api.importConfigJson(backup.json);
    toast(
      summary.secrets_applied ? "success" : "warning",
      t(summary.secrets_applied ? "data.imported" : "data.imported_no_keys", {
        providers: summary.providers_imported,
        lines: summary.route_profiles_imported,
      })
    );
    await Promise.all([
      useProviders.getState().refetch(),
      useRouteProfiles.getState().refetch(),
      useGatewaySettings.getState().refetch(),
      useLines.getState().refresh(),
    ]);
  };
  const askImport = (backup: BackupContent) =>
    ask({
      title: t("data.import_title"),
      confirmLabel: t("data.import_run"),
      danger: true,
      body: (
        <div className="flex flex-col gap-2">
          <p>
            {t("data.import_body", {
              providers: backup.providers,
              lines: backup.lines,
            })}
          </p>
          {!backup.hasKeys && (
            <p className="text-warning">{t("data.import_no_keys")}</p>
          )}
          <p>{t("data.import_backup_first")}</p>
        </div>
      ),
      run: () => runImport(backup),
    });

  return (
    <SettingGroup title={t("data.backup")} hint={t("data.backup_hint")}>
      <SettingRow
        title={t("data.export")}
        hint={
          withKeys ? (
            <span className="text-warning">{t("data.with_keys_on")}</span>
          ) : (
            t("data.with_keys_off")
          )
        }
      >
        <span className="text-text-secondary">{t("data.with_keys")}</span>
        <Switch
          label={t("data.with_keys")}
          checked={withKeys}
          onChange={setWithKeys}
        />
        <Button busy={isExporting} onClick={() => void exportFile()}>
          {t("data.export_run")}
        </Button>
      </SettingRow>
      <SettingRow title={t("data.share")} hint={t("data.share_hint")}>
        <Button onClick={() => void copyShareCode()}>
          {t("data.share_run")}
        </Button>
      </SettingRow>
      <SettingRow title={t("data.import")} hint={t("data.import_hint")}>
        <FileButton
          label={t("data.import_file")}
          accept="application/json,.json"
          onPick={async (file) => {
            const backup = readBackup(await file.text());
            if (backup) askImport(backup);
            else toast("error", t("data.file_bad"));
          }}
        />
        <Button onClick={() => setPasting(true)}>
          {t("data.import_code")}
        </Button>
      </SettingRow>
      {isPasting && (
        <ShareCodeDialog
          onClose={() => setPasting(false)}
          onRead={(backup) => {
            setPasting(false);
            askImport(backup);
          }}
        />
      )}
      {dialog}
    </SettingGroup>
  );
}

function ShareCodeDialog({
  onRead,
  onClose,
}: {
  onRead: (backup: BackupContent) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [code, setCode] = useState("");
  const [isBad, setBad] = useState(false);
  const next = () => {
    const backup = decodeShareCode(code);
    if (backup) onRead(backup);
    else setBad(true);
  };
  return (
    <Dialog
      open
      title={t("data.import_code")}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t("ui.cancel")}</Button>
          <Button kind="primary" disabled={!code.trim()} onClick={next}>
            {t("data.code_next")}
          </Button>
        </>
      }
    >
      <textarea
        aria-label={t("data.code")}
        aria-invalid={isBad || undefined}
        value={code}
        onChange={(event) => {
          setCode(event.target.value);
          setBad(false);
        }}
        rows={5}
        spellCheck={false}
        data-autofocus
        className="form-input w-full resize-none font-mono text-xs"
      />
      {isBad && (
        <p role="alert" className="text-error">
          {t("data.code_bad")}
        </p>
      )}
    </Dialog>
  );
}
