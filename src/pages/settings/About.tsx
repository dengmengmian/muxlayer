import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { openUrl } from "@tauri-apps/plugin-opener";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { toast } from "@/components/common/Toast";
import { Button, SettingRow, useConfirm } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { SettingGroup } from "./parts";

const REPOSITORY = "https://github.com/dengmengmian/muxlayer";

const messageOf = (reason: unknown) =>
  reason instanceof Error ? reason.message : String(reason);

export function About() {
  const { t } = useI18n();
  const [version, setVersion] = useState<string | null>(null);
  const [hasVersionError, setVersionError] = useState(false);
  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => setVersionError(true));
  }, []);
  return (
    <SettingGroup title="MuxLayer">
      <SettingRow title={t("about.version")}>
        <span className="tabular-nums">
          {hasVersionError ? t("about.version_failed") : version}
        </span>
      </SettingRow>
      <Updates />
      <SettingRow title={t("about.license")}>MIT</SettingRow>
      <SettingRow title={t("about.source")}>
        <Button
          onClick={() =>
            openUrl(REPOSITORY).catch(() =>
              toast("error", t("about.open_failed"))
            )
          }
        >
          {t("about.open_github")}
        </Button>
      </SettingRow>
    </SettingGroup>
  );
}

function Updates() {
  const { t } = useI18n();
  const [update, setUpdate] = useState<Update | null>(null);
  const [result, setResult] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isChecking, setChecking] = useState(false);
  const [ask, dialog] = useConfirm();

  const run = async () => {
    setChecking(true);
    setError(null);
    setResult(null);
    try {
      const found = await check();
      setUpdate(found);
      setResult(
        found
          ? t("about.available", { version: found.version })
          : t("about.latest")
      );
    } catch (reason) {
      setError(t("about.check_failed", { error: messageOf(reason) }));
    } finally {
      setChecking(false);
    }
  };
  const askInstall = (found: Update) =>
    ask({
      title: t("about.install_title", { version: found.version }),
      body: t("about.install_body"),
      confirmLabel: t("about.install"),
      run: async () => {
        await found.downloadAndInstall();
        await relaunch();
      },
    });
  return (
    <SettingRow
      title={t("about.update")}
      hint={
        error ? (
          <span role="alert" className="text-error">
            {error}
          </span>
        ) : (
          result && <span role="status">{result}</span>
        )
      }
    >
      {update ? (
        <Button kind="primary" onClick={() => askInstall(update)}>
          {t("about.install")}
        </Button>
      ) : (
        <Button busy={isChecking} onClick={() => void run()}>
          {t("about.check")}
        </Button>
      )}
      {dialog}
    </SettingRow>
  );
}
