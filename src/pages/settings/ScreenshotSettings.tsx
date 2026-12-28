import {
  ShortcutDialog,
  shortcutLabel,
} from "@/components/common/ShortcutDialog";
import { useCallback, useEffect, useRef, useState } from "react";
import { Camera, FolderOpen } from "lucide-react";
import {
  Button,
  LoadFailed,
  Loading,
  Segmented,
  SettingRow,
  Switch,
} from "@/components/ui";
import {
  commands,
  type ScreenshotSettings as Options,
  type ScreenshotStatus,
} from "@/lib/bindings";
import { useI18n } from "@/lib/i18n";
import { SettingGroup } from "./parts";

const message = (e: unknown) =>
  e && typeof e === "object" && "message" in e ? String(e.message) : String(e);

export function ScreenshotSettings() {
  const { t } = useI18n();
  const [status, setStatus] = useState<ScreenshotStatus>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [editing, setEditing] = useState(false);
  const version = useRef(0);
  const load = useCallback(
    async (
      next: Options | null = null,
      report: (reason: string) => void = setError
    ) => {
      const id = ++version.current;
      try {
        if (next) setBusy(true);
        const res = await commands.screenshotSettings(next);
        if (id !== version.current) return;
        if (res.status === "error") throw res.error;
        setStatus(res.data);
        setError(res.data.error ?? "");
        return true;
      } catch (e) {
        if (id === version.current) report(message(e));
      } finally {
        if (id === version.current) setBusy(false);
      }
    },
    []
  );
  useEffect(() => {
    void load();
  }, [load]);
  useEffect(() => {
    if (status?.platform !== "macos" || busy || editing) return;
    const focus = () => void load();
    window.addEventListener("focus", focus);
    return () => window.removeEventListener("focus", focus);
  }, [load, busy, editing, status?.platform]);
  if (!status)
    return error ? (
      <LoadFailed
        title={t("settings.load_failed")}
        message={error}
        busy={busy}
        onRetry={() => void load()}
      />
    ) : (
      <Loading />
    );
  const s = status.settings;
  const mac = status.platform === "macos";
  const portal = status.platform === "linux";
  const save = (change: Partial<Options>) => void load({ ...s, ...change });
  const act = async (action: "start" | "permission" | "folder") => {
    setBusy(true);
    try {
      const result = await commands.screenshotAction(action);
      if (result.status === "error") throw result.error;
      if (action === "folder" && result.data)
        await load({ ...s, directory: result.data });
      else if (action === "permission") await load();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  };
  const toggle = (
    key:
      | "enabled"
      | "magnifier"
      | "dimensions"
      | "smart_window"
      | "cursor"
      | "remember_style"
      | "copy_on_save",
    hint?: string
  ) => {
    const label = t(`shot.${key}`);
    return (
      <SettingRow title={label} hint={hint}>
        <Switch
          label={label}
          checked={s[key]}
          disabled={busy}
          onChange={(v) => save({ [key]: v })}
        />
      </SettingRow>
    );
  };
  const defaultKey = mac ? "Control+Command+A" : "Control+Alt+A";
  return (
    <>
      <SettingGroup title={t("set.screenshot")}>
        {toggle("enabled", t(portal ? "shot.portal" : "shot.hint"))}
        {error && (
          <p className="py-2 text-danger" role="alert">
            {error}
          </p>
        )}
        {status.shortcut_supported !== false && (
          <SettingRow
            title={t("shot.shortcut")}
            hint={
              <kbd className="font-mono">
                {shortcutLabel(s.shortcut, status.platform, t("shot.space"))}
              </kbd>
            }
          >
            <Button
              disabled={busy}
              onClick={(e) => {
                e.currentTarget.focus();
                setEditing(true);
              }}
            >
              {t("shot.change")}
            </Button>
            {editing && (
              <ShortcutDialog
                feature="screenshot"
                platform={status.platform}
                current={s.shortcut}
                enabled={s.enabled}
                busy={busy}
                onClose={() => setEditing(false)}
                onSave={async (shortcut, takeover, report) => {
                  if (await load({ ...s, shortcut, takeover }, report))
                    setEditing(false);
                }}
              />
            )}
            {s.shortcut !== defaultKey && (
              <Button
                disabled={busy}
                onClick={() => save({ shortcut: defaultKey, takeover: false })}
              >
                {t("shot.reset")}
              </Button>
            )}
          </SettingRow>
        )}
        {mac && (
          <SettingRow
            title={t("shot.access")}
            hint={t(status.authorized ? "shot.granted" : "shot.needed")}
          >
            {!status.authorized && (
              <Button disabled={busy} onClick={() => void act("permission")}>
                {t("shot.allow")}
              </Button>
            )}
          </SettingRow>
        )}
        <SettingRow
          title={t("shot.try")}
          hint={!portal ? t("shot.keys") : undefined}
        >
          <Button
            disabled={!s.enabled || busy}
            onClick={() => void act("start")}
          >
            <Camera className="size-4" />
            {t("shot.start")}
          </Button>
        </SettingRow>
      </SettingGroup>
      {!portal && (
        <>
          <SettingGroup title={t("shot.selection")}>
            {toggle("smart_window")}
            {toggle("magnifier")}
            {toggle("dimensions")}
            {toggle("cursor")}
            {toggle("remember_style")}
          </SettingGroup>
          <SettingGroup title={t("shot.save")}>
            <SettingRow
              title={t("shot.location")}
              hint={
                <span className="break-all">
                  {s.directory || t("shot.pictures")}
                </span>
              }
            >
              <Button disabled={busy} onClick={() => void act("folder")}>
                <FolderOpen className="size-4" />
                {t("shot.folder")}
              </Button>
              {s.directory && (
                <Button disabled={busy} onClick={() => save({ directory: "" })}>
                  {t("shot.reset")}
                </Button>
              )}
            </SettingRow>
            <SettingRow title={t("shot.format")}>
              <Segmented
                label={t("shot.format")}
                value={s.format}
                options={[
                  ["png", "PNG"],
                  ["jpg", "JPEG"],
                ]}
                onChange={(format) => {
                  if (!busy) save({ format });
                }}
              />
            </SettingRow>
            {toggle("copy_on_save")}
          </SettingGroup>
        </>
      )}
    </>
  );
}
