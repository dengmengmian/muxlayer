import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { Channel } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "./api";
import { useWindowSizeMemory } from "./useWindowSizeMemory";
import type { TerminalEvent, WindowContext } from "./types";

type Phase = "connecting" | "ready" | "reconnecting" | "stalled" | "closed" | "failed";

interface Tab {
  id: string;
  phase: Phase;
  detail: string;
  /** True only when the remote PTY is owned by a session that survives a
   *  transport loss (remote screen). */
  persistent: boolean;
  /** Manual reconnect re-runs the terminal effect with the same session id,
   *  which reattaches the persistent remote session instead of creating a
   *  new one. */
  attempt: number;
}

/** Heartbeats arrive every 5s from the session task. A 20s silence means the
 *  task itself (not just an idle remote shell) stopped making progress. */
const HEARTBEAT_TIMEOUT_MS = 20_000;
const ACK_BATCH_BYTES = 64 * 1024;
const ACK_BATCH_MS = 100;

type GridSize = { cols: number; rows: number };

/** Send the fitted grid only when it actually changed. Redundant window-change
 *  requests make the remote shell redraw its prompt (SIGWINCH) for no reason,
 *  which is visible as duplicated prompt lines in zsh. */
function reportResize(
  sessionId: string,
  term: Terminal,
  last: { current: GridSize | null },
  reason: string,
) {
  const cols = term.cols;
  const rows = term.rows;
  const previous = last.current;
  if (previous && previous.cols === cols && previous.rows === rows) return;
  last.current = { cols, rows };
  void api.terminalResize(sessionId, cols, rows).catch(() => undefined);
  void api
    .terminalDiagEvent(sessionId, "frontend_resize", cols * rows, `${cols}x${rows} ${reason}`)
    .catch(() => undefined);
}

function encodeBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let offset = 0; offset < bytes.length; offset += chunk) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + chunk));
  }
  return btoa(binary);
}

function decodeBase64(data: string): Uint8Array {
  const binary = atob(data);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    bytes[index] = binary.charCodeAt(index);
  }
  return bytes;
}

function newSessionId(): string {
  const raw = crypto.randomUUID().replace(/-/g, "");
  return `t${raw}`;
}

export function TerminalWindow() {
  useWindowSizeMemory("meshvia.window.terminal.size");
  const [context, setContext] = useState<WindowContext | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [active, setActive] = useState<string | null>(null);

  useEffect(() => {
    let disposed = false;
    api
      .windowContext()
      .then((next) => {
        if (disposed) return;
        setContext(next);
        const id = next.sessionId ?? newSessionId();
        setTabs([{ id, phase: "connecting", detail: "", persistent: false, attempt: 0 }]);
        setActive(id);
        document.title = `${next.deviceName} — 终端`;
      })
      .catch((failure) => {
        if (!disposed) setError(typeof failure === "string" ? failure : "无法读取窗口上下文");
      });
    return () => {
      disposed = true;
    };
  }, []);

  const updateTab = useCallback(
    (id: string, phase: Phase, detail: string, persistent?: boolean) => {
      setTabs((current) =>
        current.map((tab) =>
          tab.id === id
            ? {
                ...tab,
                phase,
                detail,
                persistent: persistent ?? tab.persistent,
              }
            : tab,
        ),
      );
    },
    [],
  );

  const addTab = useCallback(() => {
    if (!context) return;
    const id = newSessionId();
    setTabs((current) => [
      ...current,
      { id, phase: "connecting", detail: "", persistent: false, attempt: 0 },
    ]);
    setActive(id);
  }, [context]);

  const closeTab = useCallback(
    (id: string) => {
      void api.terminalClose(id).catch(() => undefined);
      setTabs((current) => {
        const next = current.filter((tab) => tab.id !== id);
        if (next.length === 0) {
          void getCurrentWindow().close();
          return next;
        }
        setActive((currentActive) =>
          currentActive === id ? next[next.length - 1].id : currentActive,
        );
        return next;
      });
    },
    [],
  );

  const reconnect = useCallback(
    (id: string) => {
      void api.terminalClose(id).catch(() => undefined);
      // Keep the session id: the backend derives the remote screen name from
      // it, so reconnecting reattaches the same remote PTY when it still
      // exists instead of silently opening a new shell.
      setTabs((current) =>
        current.map((tab) =>
          tab.id === id
            ? { ...tab, phase: "connecting", detail: "", attempt: tab.attempt + 1 }
            : tab,
        ),
      );
      setActive(id);
    },
    [],
  );

  const endRemote = useCallback(
    (id: string) => {
      if (
        !window.confirm(
          "结束远端会话？正在该会话中运行的程序会被终止。关闭窗口只会断开连接并保留会话。",
        )
      ) {
        return;
      }
      void api.terminalEndRemote(id).catch((failure) => {
        updateTab(id, "failed", sshFailureText(failure) || "结束远端会话失败");
      });
    },
    [updateTab],
  );

  const newWindow = useCallback(() => {
    if (!context) return;
    void api
      .openTerminalWindow(context.deviceId, context.deviceName, newSessionId())
      .catch(() => undefined);
  }, [context]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!event.metaKey || event.ctrlKey || event.altKey) return;
      const key = event.key.toLowerCase();
      if (key === "t") {
        event.preventDefault();
        addTab();
      } else if (key === "n") {
        event.preventDefault();
        newWindow();
      } else if (key === "w") {
        event.preventDefault();
        if (tabs.length > 1 && active) closeTab(active);
        else void getCurrentWindow().close();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [active, addTab, closeTab, newWindow, tabs.length]);

  if (error) {
    return (
      <div className="terminal-window">
        <div className="terminal-fatal">
          <strong>无法打开终端窗口</strong>
          <p>{error}</p>
          <button type="button" className="button" onClick={() => void getCurrentWindow().close()}>
            关闭
          </button>
        </div>
      </div>
    );
  }

  if (!context || !active) {
    return (
      <div className="terminal-window">
        <div className="terminal-fatal">正在准备终端…</div>
      </div>
    );
  }

  const activeTab = tabs.find((tab) => tab.id === active) ?? tabs[0];
  const canReconnect =
    activeTab.phase === "closed" || activeTab.phase === "failed" || activeTab.phase === "stalled";

  return (
    <div className="terminal-window">
      <div className="terminal-window-bar">
        <div className="terminal-window-tabs">
          {tabs.map((tab) => (
            <button
              type="button"
              key={tab.id}
              className={tab.id === active ? "terminal-window-tab active" : "terminal-window-tab"}
              // The terminal owns keyboard focus. Tab clicks must not move
              // DOM focus to the button, or the next keystroke is lost.
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => setActive(tab.id)}
              title={context.deviceName}
            >
              <span className={`status-dot ${tab.phase}`} aria-hidden="true" />
              {context.deviceName}
              <span
                role="button"
                tabIndex={0}
                className="terminal-window-tab-close"
                onMouseDown={(event) => event.preventDefault()}
                onClick={(event) => {
                  event.stopPropagation();
                  closeTab(tab.id);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter") closeTab(tab.id);
                }}
              >
                ×
              </span>
            </button>
          ))}
          <button
            type="button"
            className="terminal-window-icon"
            onMouseDown={(event) => event.preventDefault()}
            onClick={addTab}
            title="新建标签"
          >
            +
          </button>
        </div>
        <button
          type="button"
          className="terminal-window-icon"
          onMouseDown={(event) => event.preventDefault()}
          onClick={newWindow}
          title="新建终端窗口"
        >
          ⧉
        </button>
      </div>
      <div className="terminal-window-panes">
        {tabs.map((tab) => (
          <TerminalSessionPane
            key={tab.id}
            sessionId={tab.id}
            attempt={tab.attempt}
            deviceId={context.deviceId}
            active={tab.id === active}
            onPhase={(phase, detail, persistent) =>
              updateTab(tab.id, phase, detail, persistent)
            }
          />
        ))}
        {activeTab.phase === "reconnecting" && (
          <div className="terminal-reconnect-notice" role="status">
            <strong>连接已中断，正在恢复远端会话…</strong>
            <span>此期间的按键不会发送，也不会自动重放。</span>
          </div>
        )}
      </div>
      <div className={`terminal-status ${activeTab.phase}`}>
        <span className={`status-dot ${activeTab.phase}`} aria-hidden="true" />
        <span>{statusText(activeTab)}</span>
        {activeTab.persistent && activeTab.phase !== "failed" && (
          <span className="terminal-status-persistent">持久会话</span>
        )}
        <span className="terminal-status-spacer" />
        <span className="terminal-status-device">{context.deviceName}</span>
        {activeTab.persistent && activeTab.phase !== "failed" && (
          <button
            type="button"
            className="terminal-status-action"
            onClick={() => endRemote(activeTab.id)}
            title="终止远端 screen 会话及其中的程序"
          >
            结束远端会话
          </button>
        )}
        {canReconnect && (
          <button
            type="button"
            className="terminal-status-action"
            onClick={() => reconnect(activeTab.id)}
          >
            重新连接
          </button>
        )}
      </div>
    </div>
  );
}

function statusText(tab: Tab): string {
  switch (tab.phase) {
    case "connecting":
      return "正在连接 SSH…";
    case "ready":
      return tab.detail || "已连接";
    case "reconnecting":
      return tab.detail || "正在重新连接…";
    case "stalled":
      return tab.detail || "连接无响应";
    case "closed":
      return tab.detail || "连接已断开";
    case "failed":
      return tab.detail || "连接失败";
  }
}

function TerminalSessionPane(props: {
  sessionId: string;
  attempt: number;
  deviceId: string;
  active: boolean;
  onPhase: (phase: Phase, detail: string, persistent?: boolean) => void;
}) {
  const container = useRef<HTMLDivElement | null>(null);
  const terminal = useRef<Terminal | null>(null);
  const fit = useRef<FitAddon | null>(null);
  const opened = useRef(false);
  /** Grid size last handed to the backend, so resize signals are not repeated. */
  const lastSentSize = useRef<GridSize | null>(null);
  const activeRef = useRef(props.active);
  activeRef.current = props.active;
  const onPhaseRef = useRef(props.onPhase);
  onPhaseRef.current = props.onPhase;

  useEffect(() => {
    onPhaseRef.current("connecting", "");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.sessionId, props.attempt]);

  useEffect(() => {
    const element = container.current;
    if (!element) return;
    const term = new Terminal({
      fontFamily: 'SFMono-Regular, Menlo, Monaco, "Cascadia Mono", monospace',
      fontSize: 13,
      lineHeight: 1.25,
      cursorBlink: true,
      scrollback: 8000,
      allowProposedApi: true,
      macOptionIsMeta: true,
      theme: {
        background: "#101413",
        foreground: "#d9e6e1",
        cursor: "#7fd8c4",
        selectionBackground: "#25564d",
      },
    });
    const fitting = new FitAddon();
    term.loadAddon(fitting);
    term.open(element);
    fitting.fit();
    term.focus();
    terminal.current = term;
    fit.current = fitting;
    // open_terminal was given this grid; a later report only sends a change.
    lastSentSize.current = { cols: term.cols, rows: term.rows };

    let disposed = false;
    let phase: Phase = "connecting";
    const report = (next: Phase, detail: string, persistent?: boolean) => {
      if (phase === next && detail === "" && persistent === undefined) return;
      phase = next;
      onPhaseRef.current(next, detail, persistent);
    };
    // Content-free diagnostics: counts only, never keystrokes or terminal
    // text. A key that produces no terminal data within 150 ms is recorded so
    // focus loss, IME composition and swallowed input become visible.
    const diagEvent = (event: string, value: number, detail = "") => {
      void api.terminalDiagEvent(props.sessionId, event, value, detail).catch(() => undefined);
    };
    let composing = false;
    let pendingKey = 0;
    const clearPendingKey = () => {
      if (pendingKey !== 0) {
        window.clearTimeout(pendingKey);
        pendingKey = 0;
      }
    };
    const noteKeyGap = () => {
      pendingKey = 0;
      const focused = document.activeElement === term.textarea;
      diagEvent("frontend_key_gap", 1, focused ? "no_data_focused" : "no_data_unfocused");
    };
    const isCountedKey = (event: KeyboardEvent) => {
      if (event.isComposing || event.keyCode === 229) return false;
      if (event.metaKey || event.ctrlKey || event.altKey) return false;
      return !["Shift", "Control", "Alt", "Meta", "CapsLock", "Fn", "Dead"].includes(event.key);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (!activeRef.current || composing || !isCountedKey(event)) return;
      clearPendingKey();
      pendingKey = window.setTimeout(noteKeyGap, 150);
    };
    window.addEventListener("keydown", onKeyDown, true);

    // ---- Input: buffer until the PTY exists, then serialise the writes so
    // keystrokes can never be reordered or silently dropped by the runtime.
    const pendingInput: string[] = [];
    let flushTimer = 0;
    let readyForInput = false;
    let inputFailed = false;
    let writeChain: Promise<void> = Promise.resolve();
    // Before the first prompt we buffer keystrokes. During an outage we must
    // not buffer them for replay, so they are dropped and counted instead.
    let bufferBeforeReady = true;
    let locallyDropped = 0;
    // Incremented whenever the transport becomes unusable. Buffered input
    // from the old transport must never be written into a reattached shell.
    let inputGeneration = 0;

    const flushInput = () => {
      flushTimer = 0;
      if (disposed || !readyForInput || inputFailed || pendingInput.length === 0) return;
      const text = pendingInput.join("");
      pendingInput.length = 0;
      // Keep each IPC message bounded; byte chunking is safe because the
      // remote side receives a continuous byte stream.
      const bytes = new TextEncoder().encode(text);
      const generation = inputGeneration;
      for (let offset = 0; offset < bytes.length; offset += 64 * 1024) {
        const data = encodeBase64(bytes.subarray(offset, offset + 64 * 1024));
        writeChain = writeChain.then(async () => {
          if (disposed || inputFailed || generation !== inputGeneration) return;
          try {
            await api.terminalWrite(props.sessionId, data);
          } catch (failure) {
            inputFailed = true;
            report("failed", writeFailureText(failure));
          }
        });
      }
    };

    const scheduleFlush = () => {
      if (flushTimer !== 0) return;
      flushTimer = window.setTimeout(flushInput, 4);
    };

    const enqueueInput = (text: string) => {
      if (disposed || inputFailed || text.length === 0) return;
      if (!readyForInput && !bufferBeforeReady) {
        locallyDropped += new TextEncoder().encode(text).length;
        return;
      }
      pendingInput.push(text);
      scheduleFlush();
    };

    const markReady = (persistent: boolean, detail = "已连接") => {
      readyForInput = true;
      bufferBeforeReady = true;
      let effective = detail;
      if (locallyDropped > 0) {
        effective = `${detail}；中断期间 ${locallyDropped} 字节输入未发送`;
        locallyDropped = 0;
      }
      report("ready", effective, persistent);
      scheduleFlush();
      // The PTY may have been sized before layout settled; only send a change.
      reportResize(props.sessionId, term, lastSentSize, "ready");
      diagEvent("frontend_ready", term.cols * term.rows, `${term.cols}x${term.rows}`);
    };

    // ---- Output flow control: acknowledge parsed bytes in batches. The
    // backend pauses the SSH reader above 4 MiB unacknowledged bytes.
    let ackPending = 0;
    let ackTimer = 0;
    let receivedPending = 0;
    let receivedTimer = 0;
    const sendAck = () => {
      ackTimer = 0;
      if (disposed || ackPending === 0) return;
      const bytes = ackPending;
      ackPending = 0;
      void api.terminalAck(props.sessionId, bytes, "parsed").catch(() => undefined);
    };
    const sendReceived = () => {
      receivedTimer = 0;
      if (disposed || receivedPending === 0) return;
      const bytes = receivedPending;
      receivedPending = 0;
      void api.terminalAck(props.sessionId, bytes, "received").catch(() => undefined);
    };
    const noteReceived = (bytes: number) => {
      receivedPending += bytes;
      if (receivedPending >= ACK_BATCH_BYTES) {
        if (receivedTimer !== 0) {
          window.clearTimeout(receivedTimer);
          receivedTimer = 0;
        }
        sendReceived();
      } else if (receivedTimer === 0) {
        receivedTimer = window.setTimeout(sendReceived, ACK_BATCH_MS);
      }
    };
    const acknowledge = (bytes: number) => {
      ackPending += bytes;
      if (ackPending >= ACK_BATCH_BYTES) {
        if (ackTimer !== 0) {
          window.clearTimeout(ackTimer);
          ackTimer = 0;
        }
        sendAck();
      } else if (ackTimer === 0) {
        ackTimer = window.setTimeout(sendAck, ACK_BATCH_MS);
      }
    };

    // ---- Liveness: the backend emits a heartbeat every 5s. An idle remote
    // shell is healthy; a silent local reader is not. Only the latter trips
    // this watchdog.
    let lastHeartbeat = performance.now();
    const watchdog = window.setInterval(() => {
      if (disposed || inputFailed) return;
      // Browsers throttle timers and IPC in occluded windows. That is not a
      // dead SSH session, so do not judge liveness while hidden.
      if (document.visibilityState === "hidden") return;
      if (phase !== "ready" && phase !== "stalled") return;
      const silentFor = performance.now() - lastHeartbeat;
      if (silentFor > HEARTBEAT_TIMEOUT_MS) {
        report("stalled", "连接无响应；可重新连接");
      }
    }, 5000);

    const resize = () => {
      try {
        fitting.fit();
        reportResize(props.sessionId, term, lastSentSize, "observer");
      } catch {
        // A hidden tab has no layout; the next activation fits again.
      }
    };
    const observer = new ResizeObserver(resize);
    observer.observe(element);
    // WebKit can miss ResizeObserver notifications for an absolutely
    // positioned xterm host when the native window is resized. Mirror the
    // native resize event so the remote PTY always receives window-change.
    const onWindowResize = () => {
      window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(resize, 80);
    };
    let resizeTimer = 0;
    window.addEventListener("resize", onWindowResize);
    let unlistenWindowResize: (() => void) | null = null;
    void getCurrentWindow()
      .onResized(() => {
        window.clearTimeout(resizeTimer);
        resizeTimer = window.setTimeout(resize, 80);
      })
      .then((stop) => {
        if (disposed) stop();
        else unlistenWindowResize = stop;
      });

    const dataDisposable = term.onData((data) => {
      clearPendingKey();
      enqueueInput(data);
    });

    term.attachCustomKeyEventHandler((event) => {
      if (event.type !== "keydown" || !event.metaKey) return true;
      const key = event.key.toLowerCase();
      if (key === "c" && term.hasSelection()) {
        void navigator.clipboard.writeText(term.getSelection());
        return false;
      }
      if (key === "a") {
        term.selectAll();
        return false;
      }
      return true;
    });

    const handlePaste = (event: ClipboardEvent) => {
      const text = event.clipboardData?.getData("text/plain") ?? "";
      if (!text) return;
      event.preventDefault();
      event.stopPropagation();
      // Route through xterm so bracketed paste and newline normalisation
      // match the remote application's mode instead of writing raw bytes.
      term.paste(text);
    };
    element.addEventListener("paste", handlePaste, true);

    // xterm can stop mousedown propagation from its canvas. Capture the
    // gesture first so clicking anywhere in the pane always restores the
    // hidden textarea's focus; otherwise typing silently goes nowhere.
    const focusOnPointer = () => term.focus();
    element.addEventListener("mousedown", focusOnPointer, true);

    const textarea = term.textarea;
    const onFocus = () =>
      diagEvent(
        "frontend_focus",
        0,
        document.activeElement === textarea ? "textarea" : "other",
      );
    const onBlur = () => diagEvent("frontend_blur", 0, "");
    const onCompositionStart = () => {
      composing = true;
      diagEvent("frontend_composition_start", 0, "");
    };
    const onCompositionEnd = () => {
      composing = false;
      diagEvent("frontend_composition_end", 0, "");
    };
    textarea?.addEventListener("focus", onFocus);
    textarea?.addEventListener("blur", onBlur);
    textarea?.addEventListener("compositionstart", onCompositionStart);
    textarea?.addEventListener("compositionend", onCompositionEnd);

    const onEvent = new Channel<TerminalEvent>();
    onEvent.onmessage = (payload) => {
      if (disposed) return;
      try {
        handleEvent(payload);
      } catch (failure) {
        // A renderer error must not leave a green "connected" terminal that
        // silently swallows output. Surface it and offer a reconnect.
        inputFailed = true;
        report(
          "failed",
          `终端输出处理失败：${failure instanceof Error ? failure.message : String(failure)}`,
        );
      }
    };
    const handleEvent = (payload: TerminalEvent) => {
      switch (payload.type) {
        case "ready":
          lastHeartbeat = performance.now();
          markReady(
            payload.persistent,
            payload.persistent ? "已连接 · 持久会话" : "已连接",
          );
          break;
        case "reconnecting":
          lastHeartbeat = performance.now();
          // Nothing typed during the outage may be replayed into the shell
          // that comes back. The backend reports what it dropped.
          inputGeneration += 1;
          pendingInput.length = 0;
          readyForInput = false;
          bufferBeforeReady = false;
          report(
            "reconnecting",
            `正在重新连接（第 ${payload.attempt} 次）…`,
          );
          break;
        case "restored":
          lastHeartbeat = performance.now();
          markReady(
            payload.persistent,
            payload.persistent
              ? "远端会话已恢复"
              : "已重连（新 Shell，原会话未能恢复）",
          );
          break;
        case "input_dropped":
          report(phase, `连接中断：${payload.bytes} 字节输入未发送`);
          break;
        case "input_uncertain":
          report(
            phase,
            `输入结果未知（${payload.bytes} 字节），未自动重放；请确认远端状态`,
          );
          break;
        case "data": {
          if (!readyForInput) markReady(false);
          const bytes = decodeBase64(payload.data);
          noteReceived(bytes.length);
          term.write(bytes, () => acknowledge(bytes.length));
          break;
        }
        case "heartbeat":
          lastHeartbeat = performance.now();
          if (phase === "stalled") report("ready", "已连接");
          break;
        case "exit":
          inputFailed = true;
          // The remote shell (and therefore the screen session that owned
          // it) has ended. There is nothing left to keep or terminate.
          report("closed", `远端进程已退出（${payload.code}）`, false);
          break;
        case "closed":
          inputFailed = true;
          report("closed", payload.reason || "连接已断开");
          break;
        case "error":
          inputFailed = true;
          report("failed", payload.message);
          break;
      }
    };

    const open = async () => {
      try {
        await api.openTerminal(props.deviceId, term.cols, term.rows, props.sessionId, onEvent);
        if (disposed) {
          // The tab was closed while the handshake was in flight; the
          // backend session must not outlive its window.
          void api.terminalClose(props.sessionId).catch(() => undefined);
          return;
        }
        opened.current = true;
        // "Connected" is a backend event, not the return value of the open
        // call: the typed Ready event carries the persistence state and is
        // the only gate for input.
      } catch (failure) {
        if (disposed) return;
        report("failed", sshFailureText(failure));
      }
    };
    void open();

    const reportFrontendError = (message: string) => {
      if (disposed) return;
      inputFailed = true;
      report("failed", `终端渲染异常：${message}`);
      void api.terminalDiagNote(props.sessionId, message).catch(() => undefined);
    };
    const onError = (event: ErrorEvent) => {
      const error = event.error;
      const stack =
        error instanceof Error && typeof error.stack === "string"
          ? ` | ${error.stack}`
          : ` | at ${event.filename ?? "?"}:${event.lineno ?? 0}:${event.colno ?? 0}`;
      reportFrontendError(`${event.message || "unknown script error"}${stack}`);
    };
    const onUnhandled = (event: PromiseRejectionEvent) => {
      const reason = event.reason;
      reportFrontendError(
        reason instanceof Error ? reason.message : String(reason ?? "unhandled rejection"),
      );
    };
    window.addEventListener("error", onError);
    window.addEventListener("unhandledrejection", onUnhandled);

    const onWindowFocus = () => {
      if (activeRef.current) term.focus();
    };
    window.addEventListener("focus", onWindowFocus);

    return () => {
      disposed = true;
      observer.disconnect();
      window.clearTimeout(resizeTimer);
      window.clearTimeout(flushTimer);
      window.clearTimeout(ackTimer);
      window.clearTimeout(receivedTimer);
      window.clearInterval(watchdog);
      window.removeEventListener("resize", onWindowResize);
      unlistenWindowResize?.();
      element.removeEventListener("paste", handlePaste, true);
      element.removeEventListener("mousedown", focusOnPointer, true);
      window.removeEventListener("focus", onWindowFocus);
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("error", onError);
      window.removeEventListener("unhandledrejection", onUnhandled);
      clearPendingKey();
      textarea?.removeEventListener("focus", onFocus);
      textarea?.removeEventListener("blur", onBlur);
      textarea?.removeEventListener("compositionstart", onCompositionStart);
      textarea?.removeEventListener("compositionend", onCompositionEnd);
      dataDisposable.dispose();
      if (opened.current) void api.terminalClose(props.sessionId).catch(() => undefined);
      term.dispose();
      terminal.current = null;
      fit.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.sessionId, props.attempt]);

  useEffect(() => {
    if (!props.active) return;
    const term = terminal.current;
    if (!term) return;
    const timer = window.setTimeout(() => {
      try {
        fit.current?.fit();
        term.focus();
        reportResize(props.sessionId, term, lastSentSize, "active");
      } catch {
        // ignore hidden pane transitions
      }
    }, 30);
    return () => window.clearTimeout(timer);
  }, [props.active, props.sessionId]);

  // A status/phase update re-renders the window. If that render moves focus
  // to the document body, the next keystrokes are silently lost. Restore
  // focus only when nothing else owns it; never steal it from a tab, menu or
  // other real control.
  useEffect(() => {
    if (!props.active) return;
    const timer = window.setTimeout(() => {
      const term = terminal.current;
      if (!term) return;
      const active = document.activeElement as HTMLElement | null;
      const ownsFocus =
        active &&
        active !== document.body &&
        active !== document.documentElement;
      if (!ownsFocus) term.focus();
    }, 0);
    return () => window.clearTimeout(timer);
  });

  return (
    <div
      ref={container}
      className={props.active ? "terminal-window-pane active" : "terminal-window-pane"}
      onMouseDown={(event) => {
        if (event.button === 0) terminal.current?.focus();
      }}
    />
  );
}

function writeFailureText(failure: unknown): string {
  if (typeof failure === "object" && failure !== null) {
    const message = (failure as { message?: string }).message;
    if (message) return `输入未能发送：${message}`;
  }
  const text = typeof failure === "string" ? failure : "未知错误";
  return `输入未能发送：${text}`;
}

function sshFailureText(failure: unknown): string {
  if (typeof failure === "object" && failure !== null) {
    const kind = (failure as { kind?: string }).kind;
    const message = (failure as { message?: string }).message;
    if (kind === "setup_required") return "尚未完成一次性设置，请回到主窗口完成终端设置";
    if (kind === "unknown_host_key" || kind === "host_key_changed")
      return "SSH 主机密钥需要确认，请回到主窗口完成设置";
    if (kind === "remote_service_unavailable")
      return "无法连接远端 SSH：对端可能离线、网络仍在连接，或未开启远程登录。请重试";
    if (message) return message;
  }
  return typeof failure === "string" ? failure : "SSH 连接失败";
}
