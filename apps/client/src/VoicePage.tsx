import { useEffect, useRef, useState } from "react";
import { api } from "./api";
import { desktopCopy, formatCopy } from "./desktopCopy";
import { errorText } from "./format";
import { t, type Lang } from "./copy";
import type { NetworkView } from "./types";
import { VoiceMeeting, type VoiceView } from "./voice";

const words = {
  zh: {
    mute: "静音", unmute: "取消静音", leave: "离开会议", copy: "复制会议码", copied: "已复制",
    playback: "启用声音", self: "你", connected: "语音已连接", connecting: "正在连接",
    disconnected: "正在恢复", failed: "语音连接失败",
    lease: "会议授权失效，请重新加入。", device: "麦克风已断开。",
    microphone: "无法使用麦克风，请检查系统权限和输入设备。",
    waiting: "等待成员加入", active: "会议进行中",
  },
  en: {
    mute: "Mute", unmute: "Unmute", leave: "Leave meeting", copy: "Copy code", copied: "Copied",
    playback: "Enable audio", self: "You", connected: "Audio connected", connecting: "Connecting",
    disconnected: "Reconnecting", failed: "Audio connection failed",
    lease: "Meeting authorization expired. Join again.", device: "Microphone disconnected.",
    microphone: "Check microphone permissions and input devices.",
    waiting: "Waiting for participants", active: "Meeting active",
  },
} as const;

export function VoicePage({
  networks,
  lang,
  personalNetworkId,
  onActive,
}: {
  networks: NetworkView[];
  lang: Lang;
  personalNetworkId?: string | null;
  onActive: (active: boolean) => void;
}) {
  const labels = words[lang];
  const ui = desktopCopy(lang);
  const network =
    networks.find(({ network_id }) => network_id === personalNetworkId) ?? networks[0];
  const [code, setCode] = useState("");
  const [view, setView] = useState<VoiceView | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [copied, setCopied] = useState(false);
  const meeting = useRef<VoiceMeeting | null>(null);
  const pending = useRef<AbortController | null>(null);

  useEffect(
    () => () => {
      pending.current?.abort();
      void meeting.current?.leave();
      onActive(false);
    },
    [onActive],
  );

  async function start(kind: "create" | "join") {
    if (!network || pending.current || meeting.current) return;
    const abort = new AbortController();
    pending.current = abort;
    setBusy(true);
    setError("");
    setCopied(false);
    try {
      meeting.current = await VoiceMeeting.start(
        kind === "create" ? { kind } : { kind, room_id: code.trim().toLowerCase() },
        (operation) => api.voiceRoom(network.network_id, operation),
        setView,
        (reason) => {
          meeting.current = null;
          setView(null);
          onActive(false);
          setError(labels[reason]);
        },
        abort.signal,
      );
      onActive(true);
    } catch (failure) {
      if (abort.signal.aborted) return;
      if (
        failure instanceof DOMException &&
        ["NotAllowedError", "NotFoundError", "NotReadableError", "SecurityError"].includes(
          failure.name,
        )
      ) {
        setError(`${ui.voice.microphone} ${ui.voice.microphoneHint}`);
      } else {
        setError(errorText(failure, t(lang)));
      }
    } finally {
      pending.current = null;
      if (!abort.signal.aborted) setBusy(false);
    }
  }

  function leave() {
    void meeting.current?.leave();
    meeting.current = null;
    setView(null);
    onActive(false);
  }

  return (
    <section className="voice-page">
      <div className="voice-head">
        <h1>{ui.voice.title}</h1>
        <p>{ui.voice.subtitle}</p>
        {network && (
          <span className="voice-group">
            {formatCopy(ui.voice.usingGroup, { name: network.name })}
          </span>
        )}
      </div>
      {error && <div className="error-box" role="alert">{error}</div>}
      {view ? (
        <div className="voice-active">
          <div className="voice-code-row">
            <label className="field">
              <span>{ui.voice.code}</span>
              <input
                readOnly
                className="mono"
                value={view.roomId}
                onFocus={(event) => event.currentTarget.select()}
              />
            </label>
            <button
              type="button"
              className="button secondary"
              onClick={() => {
                void navigator.clipboard
                  ?.writeText(view.roomId)
                  .then(() => setCopied(true))
                  .catch(() => setCopied(false));
              }}
            >
              {copied ? labels.copied : labels.copy}
            </button>
          </div>
          {view.participants.length === 1 && <p role="status">{ui.voice.waiting}</p>}
          <ul className="voice-participants">
            {view.participants.map((person) => (
              <li key={person.id}>
                <span className="voice-avatar">{person.name.slice(0, 1).toUpperCase()}</span>
                <strong>{person.name}</strong>
                <span className="muted">
                  {person.local
                    ? labels.self
                    : person.state === "connected"
                      ? labels.connected
                      : person.state === "disconnected"
                        ? labels.disconnected
                        : person.state === "failed" || person.state === "closed"
                          ? labels.failed
                          : labels.connecting}
                </span>
              </li>
            ))}
          </ul>
          <div className="voice-actions">
            <button
              type="button"
              className="button secondary"
              aria-pressed={view.muted}
              onClick={() => meeting.current?.toggleMute()}
            >
              {view.muted ? labels.unmute : labels.mute}
            </button>
            {view.playbackBlocked && (
              <button
                type="button"
                className="button secondary"
                onClick={() => void meeting.current?.enablePlayback()}
              >
                {labels.playback}
              </button>
            )}
            <button type="button" className="button danger" onClick={leave}>
              {labels.leave}
            </button>
          </div>
        </div>
      ) : network ? (
        <div className="voice-start">
          <button
            type="button"
            className="voice-start-card primary"
            disabled={busy}
            onClick={() => void start("create")}
          >
            <span className="voice-start-icon">＋</span>
            <strong>{ui.voice.start}</strong>
            <small>{ui.voice.active}</small>
          </button>
          <form
            className="voice-start-card"
            onSubmit={(event) => {
              event.preventDefault();
              void start("join");
            }}
          >
            <span className="voice-start-icon">#</span>
            <strong>{ui.voice.join}</strong>
            <label className="field">
              <span>{ui.voice.code}</span>
              <input
                value={code}
                onChange={(event) => setCode(event.target.value)}
                disabled={busy}
                placeholder="64 hex"
                autoCapitalize="off"
                spellCheck={false}
              />
            </label>
            <button
              type="submit"
              className="button secondary"
              disabled={busy || !/^[0-9a-f]{64}$/i.test(code.trim())}
            >
              {busy ? ui.voice.starting : ui.voice.joinButton}
            </button>
          </form>
        </div>
      ) : (
        <div className="notice">{ui.voice.noGroup}</div>
      )}
    </section>
  );
}
