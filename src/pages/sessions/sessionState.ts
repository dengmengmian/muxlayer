import type { Tone } from "@/components/ui";
import type { LiveSessionView, SessionListItem } from "@/lib/bindings";
import { CODELEVELER } from "./model";

export interface SessionState {
  tone: Tone;
  /// 文案键。
  key: string;
}

/// 一句话状态，完全取自后端字段。
export function sessionState(
  item: SessionListItem,
  live: LiveSessionView | null,
  isConnecting: boolean
): SessionState {
  if (item.agent !== CODELEVELER) {
    return { tone: "neutral", key: "sess.state.read_only" };
  }
  if (!live) {
    return {
      tone: "neutral",
      key: isConnecting ? "sess.state.connecting" : "sess.state.not_running",
    };
  }
  if (live.connection === "reconnecting") {
    return { tone: "warn", key: "sess.state.reconnecting" };
  }
  if (!live.runtime_online) return { tone: "warn", key: "sess.state.offline" };
  if (live.approval || live.clarification) {
    const reason = live.approval ? "approval" : "clarification";
    return { tone: "wait", key: `sess.reason.${reason}` };
  }
  if (live.turn_running) return { tone: "live", key: "sess.state.running" };
  return live.accepting_work
    ? { tone: "neutral", key: "sess.state.idle" }
    : { tone: "warn", key: "sess.state.not_accepting" };
}
