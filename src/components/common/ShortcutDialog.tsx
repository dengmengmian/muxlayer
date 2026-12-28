import { Channel } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";
import { Button, Dialog } from "@/components/ui";
import { commands, type ShortcutConflict } from "@/lib/bindings";
import { useI18n } from "@/lib/i18n";

const message = (e: unknown) =>
  e && typeof e === "object" && "message" in e ? String(e.message) : String(e);

const modifiers = ["Control", "Command", "Alt", "Shift"];
const arrows: Record<string, string> = {
  ArrowLeft: "←",
  ArrowRight: "→",
  ArrowUp: "↑",
  ArrowDown: "↓",
};

export function shortcutLabel(
  shortcut: string,
  platform: string,
  space: string
) {
  const mac = platform === "macos";
  const names: Record<string, string> = {
    ...arrows,
    Space: space,
    Control: mac ? "⌃" : "Ctrl",
    Command: mac ? "⌘" : platform === "windows" ? "Win" : "Super",
    Alt: mac ? "⌥" : "Alt",
    Shift: mac ? "⇧" : "Shift",
  };
  return shortcut
    .split("+")
    .map((key) => names[key] ?? key)
    .join(mac ? "" : "+");
}

function alternatives(draft: string, current: string, platform: string) {
  const parts = draft.split("+");
  const main = parts.pop()!;
  return modifiers
    .filter((m) => m !== "Command" || platform === "macos" || parts.includes(m))
    .sort((a, b) => Number(parts.includes(a)) - Number(parts.includes(b)))
    .map((toggle) =>
      modifiers.filter((m) => parts.includes(m) !== (m === toggle))
    )
    .filter((mods) => mods.length && mods[0] !== "Shift")
    .map((mods) => [...mods, main].join("+"))
    .filter((key) => key !== current);
}

export function ShortcutDialog({
  feature,
  platform,
  current,
  enabled,
  busy,
  onClose,
  onSave,
}: {
  feature: "screenshot" | "clipboard";
  platform: string;
  current: string;
  enabled: boolean;
  busy: boolean;
  onClose: () => void;
  onSave: (
    shortcut: string,
    takeover: boolean,
    report: (reason: string) => void
  ) => void;
}) {
  const { t } = useI18n();
  const field = useRef<HTMLInputElement>(null);
  const session = useRef(0);
  const active = useRef(false);
  const [mode, setMode] = useState<
    "preparing" | "pick" | "separate" | "paused"
  >("preparing");
  const [recordError, setRecordError] = useState("");
  const [pending, setPending] = useState<string[]>([]);
  const [draft, setDraft] = useState("");
  const [error, setError] = useState("");
  const [checking, setChecking] = useState(false);
  const [conflict, setConflict] = useState<ShortcutConflict | null>(null);
  const version = useRef(0);
  const label = (key: string) => shortcutLabel(key, platform, t("shot.space"));
  const check = useCallback(
    async (next: string, suggest = false) => {
      const id = ++version.current;
      setChecking(true);
      setError("");
      try {
        for (const key of suggest
          ? alternatives(next, current, platform)
          : [next]) {
          const result = await commands.shortcutCheck(key);
          if (id !== version.current) return;
          if (result.status === "error") throw result.error;
          if (suggest && result.data) continue;
          if (suggest) setDraft(key);
          setConflict(result.data);
          return;
        }
        setError(t("shot.no_alternative"));
      } catch (e) {
        if (id === version.current) setError(message(e));
      } finally {
        if (id === version.current) setChecking(false);
      }
    },
    [current, platform, t]
  );

  useEffect(() => {
    if (!draft || busy) return;
    const recheck = () => void check(draft);
    window.addEventListener("focus", recheck);
    return () => window.removeEventListener("focus", recheck);
  }, [busy, check, draft]);

  const edit = useCallback(
    (next: string, parts: string[] = []) => {
      ++version.current;
      setDraft(next);
      setPending(parts);
      setError("");
      setConflict(null);
      setChecking(false);
      if (next) void check(next);
    },
    [check]
  );

  const begin = useCallback(async () => {
    if (active.current || document.activeElement !== field.current) return;
    active.current = true;
    const id = ++session.current;
    setRecordError("");
    setMode("preparing");
    try {
      const channel = new Channel<string>((key) => {
        if (id === session.current) edit(key);
      });
      const result = await commands.shortcutRecord(channel);
      if (id !== session.current) return;
      if (result.status === "error") throw result.error;
      setMode(result.data ? "pick" : "separate");
    } catch (e) {
      if (id === session.current) {
        setRecordError(message(e));
        setMode("separate");
      }
    }
  }, [edit]);
  const end = useCallback(() => {
    if (!active.current) return;
    active.current = false;
    setMode((prev) => (prev === "separate" ? prev : "paused"));
    ++session.current;
    void commands
      .shortcutAction("end_recording")
      .then((result) => {
        if (result.status === "error") throw result.error;
      })
      .catch((e) => setRecordError(message(e)));
  }, []);
  useEffect(() => {
    const focus = () => void begin();
    window.addEventListener("focus", focus);
    window.addEventListener("blur", end);
    window.addEventListener("pagehide", end);
    focus();
    return () => {
      window.removeEventListener("focus", focus);
      window.removeEventListener("blur", end);
      window.removeEventListener("pagehide", end);
      end();
    };
  }, [begin, end]);

  const toggleModifier = (mod: string) => {
    edit(
      "",
      modifiers.filter((m) => pending.includes(m) !== (m === mod))
    );
    field.current?.focus();
  };

  const record = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (
      event.key === "Escape" ||
      (event.key === "Tab" && !event.ctrlKey && !event.metaKey && !event.altKey)
    )
      return;
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat || event.nativeEvent.isComposing || !active.current)
      return;
    const mod = event.key === "Meta" ? "Command" : event.key;
    const held = modifiers.filter(
      (_, i) => [event.ctrlKey, event.metaKey, event.altKey, event.shiftKey][i]
    );
    if (modifiers.includes(mod)) {
      edit(
        "",
        modifiers.filter(
          (m) => pending.includes(m) || held.includes(m) || m === mod
        )
      );
      return;
    }
    const parts = held.length ? held : pending;
    const key = event.code.replace(/^(Key|Digit)(?=[A-Z0-9]$)/, "");
    if (!key || !parts.some((m) => m !== "Shift")) {
      edit("");
      setError(t("shot.incomplete"));
      return;
    }
    edit([...parts, key].join("+"));
  };

  const requestAccess = async () => {
    field.current?.focus();
    try {
      const result = await commands.shortcutAction("recording_permission");
      if (result.status === "error") throw result.error;
    } catch (e) {
      setRecordError(message(e));
    }
  };
  const owner = conflict?.owner ?? "";
  const takeover =
    !!conflict &&
    (conflict.evidence === "unknown" || conflict.evidence === "configured") &&
    (platform === "macos" || platform === "windows");
  const issue = conflict
    ? t(`shot.conflict_${conflict.evidence}`, { owner })
    : "";
  const hint =
    (!draft && !pending.length) || (draft === current && !checking && !!draft)
      ? t("shot.current", { key: label(current) })
      : !draft
        ? t("shot.next")
        : checking
          ? t("shot.checking")
          : t("shot.clear");

  return (
    <Dialog
      open
      title={t(
        feature === "clipboard" ? "clipboard.shortcut" : "shot.shortcut"
      )}
      onClose={onClose}
      locked={busy}
      footer={
        <>
          <Button disabled={busy} onClick={onClose}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={busy}
            disabled={
              !draft ||
              (draft === current && !takeover) ||
              checking ||
              !!error ||
              (!!conflict && !takeover)
            }
            onClick={() => onSave(draft, takeover, setError)}
          >
            {t("settings.save")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">{t(`shot.${mode}`)}</p>
      {mode === "separate" && (
        <div className="flex flex-wrap gap-2">
          {modifiers.map((mod) => (
            <Button
              key={mod}
              aria-pressed={pending.includes(mod)}
              kind={pending.includes(mod) ? "primary" : "default"}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => toggleModifier(mod)}
            >
              {platform === "macos"
                ? mod === "Alt"
                  ? "Option"
                  : mod
                : label(mod)}
            </Button>
          ))}
        </div>
      )}
      <div className="flex items-center gap-2">
        <input
          ref={field}
          readOnly
          aria-label={t("shot.listen")}
          aria-invalid={!!error || (!!conflict && !takeover)}
          className="form-input min-w-0 flex-1 text-center font-medium"
          value={label(draft || pending.join("+"))}
          placeholder={t("shot.listen")}
          onFocus={() => void begin()}
          onBlur={end}
          onKeyDown={record}
          disabled={busy}
        />
        <Button
          disabled={busy}
          onClick={() => {
            edit("");
            field.current?.focus();
          }}
        >
          {t("shot.retry")}
        </Button>
      </div>
      {recordError && (
        <span className="text-error" role="alert">
          {recordError}
        </span>
      )}
      {platform === "macos" && mode === "separate" && (
        <div className="flex items-center gap-2 text-text-secondary">
          <span className="flex-1">{t("shot.access_hint")}</span>
          <Button onClick={() => void requestAccess()}>
            {t("shot.access_record")}
          </Button>
        </div>
      )}
      {error || issue ? (
        <span
          role="alert"
          className={error || !takeover ? "text-error" : "text-text-secondary"}
        >
          {error ||
            [
              issue,
              takeover &&
                t(enabled ? "shot.takeover" : "shot.takeover_later", {
                  feature: t(`set.${feature}`),
                }),
            ]
              .filter(Boolean)
              .join(" ")}
        </span>
      ) : (
        <span role="status" className="text-text-secondary">
          {hint}
        </span>
      )}
      {conflict && !checking && (
        <div className="flex flex-wrap gap-2">
          <Button onClick={() => void check(draft, true)}>
            {t("shot.suggest")}
          </Button>
        </div>
      )}
    </Dialog>
  );
}
