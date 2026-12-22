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
  const [recording, setRecording] = useState(false);
  const version = useRef(0);
  const load = useCallback(async (next: Options | null = null) => {
    const id = ++version.current;
    try {
      if (next) setBusy(true);
      const res = await commands.screenshotSettings(next);
      if (id !== version.current) return;
      if (res.status === "error") throw res.error;
      setStatus(res.data);
      setError(res.data.error ?? "");
    } catch (e) {
      if (id === version.current) setError(message(e));
    } finally {
      if (id === version.current) setBusy(false);
    }
  }, []);
  useEffect(() => {
    void load();
  }, [load]);
  useEffect(() => {
    if (status?.platform !== "macos" || busy) return;
    const focus = () => void load();
    window.addEventListener("focus", focus);
    return () => window.removeEventListener("focus", focus);
  }, [load, busy, status?.platform]);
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
              <>
                <kbd className="font-mono">
                  {mac
                    ? s.shortcut
                        .replace("Control", "⌃")
                        .replace("Command", "⌘")
                        .replace("Alt", "⌥")
                        .replace("Shift", "⇧")
                        .replace(/\+/g, "")
                    : s.shortcut.replace("Control", "Ctrl")}
                </kbd>
                {(mac || recording) && (
                  <span role="status" className="mt-1 block">
                    {t(recording ? "shot.intercepted" : "shot.shared")}
                  </span>
                )}
              </>
            }
          >
            <Button
              disabled={busy}
              onClick={(e) => {
                e.currentTarget.focus();
                setRecording(true);
              }}
              onBlur={() => setRecording(false)}
              onKeyDown={(e) => {
                if (!recording) return;
                e.preventDefault();
                e.stopPropagation();
                if (e.key === "Escape") {
                  setRecording(false);
                  return;
                }
                if (
                  e.repeat ||
                  e.nativeEvent.isComposing ||
                  !(e.ctrlKey || e.altKey || e.metaKey) ||
                  !/^((Key[A-Z])|(Digit\d)|(F[1-9]|F1[0-9]|F2[0-4]))$/.test(
                    e.code
                  )
                )
                  return;
                const shortcut = [
                  e.ctrlKey && "Control",
                  e.metaKey && "Command",
                  e.altKey && "Alt",
                  e.shiftKey && "Shift",
                  e.code.replace(/Key|Digit/, ""),
                ]
                  .filter(Boolean)
                  .join("+");
                setRecording(false);
                if (shortcut !== s.shortcut) save({ shortcut });
              }}
            >
              {t(recording ? "shot.listen" : "shot.change")}
            </Button>
            {s.shortcut !== defaultKey && (
              <Button
                disabled={busy}
                onClick={() => save({ shortcut: defaultKey })}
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
