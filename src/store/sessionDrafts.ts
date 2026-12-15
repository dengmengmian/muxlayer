// 没发出去的文字。放在页面外面，切换会话或离开页面再回来都还在。
import { create } from "zustand";

export interface SentMessage {
  sessionKey: string;
  content: string;
}

interface SessionDraftStore {
  /// 会话 → 输入框里的文字。
  drafts: Record<string, string>;
  /// 澄清请求 → 每一题的回答。
  answers: Record<string, string[]>;
  /// 消息编号 → 已经交出去、但还没有定论的消息。
  /// 同样的内容再发时沿用原编号，后端只核对，不会发第二遍。
  sent: Record<string, SentMessage>;
  setDraft: (sessionKey: string, text: string) => void;
  setAnswers: (requestId: string, answers: string[]) => void;
  clearAnswers: (requestId: string) => void;
  remember: (messageId: string, message: SentMessage) => void;
  forget: (messageId: string) => void;
}

function without<T>(record: Record<string, T>, key: string): Record<string, T> {
  const { [key]: _removed, ...rest } = record;
  return rest;
}

export const useSessionDrafts = create<SessionDraftStore>()((set) => ({
  drafts: {},
  answers: {},
  sent: {},
  setDraft: (sessionKey, text) =>
    set((state) => ({ drafts: { ...state.drafts, [sessionKey]: text } })),
  setAnswers: (requestId, answers) =>
    set((state) => ({ answers: { ...state.answers, [requestId]: answers } })),
  clearAnswers: (requestId) =>
    set((state) => ({ answers: without(state.answers, requestId) })),
  remember: (messageId, message) =>
    set((state) => ({ sent: { ...state.sent, [messageId]: message } })),
  forget: (messageId) =>
    set((state) => ({ sent: without(state.sent, messageId) })),
}));
