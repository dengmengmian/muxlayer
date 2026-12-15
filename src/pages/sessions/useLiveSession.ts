import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import * as api from "@/lib/api";
import type {
  ApprovalDecision,
  LiveSessionView,
  SessionListItem,
  SessionOperation,
} from "@/lib/bindings";
import { useSessionAttention } from "@/store/sessionAttention";
import { useSessionDrafts } from "@/store/sessionDrafts";
import {
  CODELEVELER,
  isDefinitelyNotExecuted,
  isOutcomeUnknown,
  isUnknownCreation,
  sessionKey,
  sessionRef,
  unresolvedOf,
} from "./model";

/// 上一个操作还没回来就又点了一次：什么都没发，也不算成功。
const STILL_BUSY: api.AppError = { code: "STILL_BUSY", message: "" };
const VIEW_MS = 1000;
const OPERATION_LIMIT = 20;
/// 连不上是常态（CodeLeveler 没开着），不当成出错。
const NOT_RUNNING = new Set([
  "LEVELER_RUNTIME_OFFLINE",
  "LEVELER_SESSION_MISSING",
]);

export type LiveAction =
  | "connect"
  | "cancel-reconnect"
  | "open"
  | "resume"
  | "send"
  | "interrupt"
  | "approval"
  | "clarify"
  | "acknowledge"
  | "check";

/// 和 CodeLeveler 的实时连接。组件按会话重建，所以这里只管一个会话。
/// 状态全部以后端给的 view 为准；命令发出后用返回的新 view 替换。
export function useLiveSession(item: SessionListItem) {
  const key = sessionKey(item);
  const isControllable = item.agent === CODELEVELER;
  const canConnect = isControllable && !isUnknownCreation(item);
  const { agent, native_session_id, namespace, project } = item;
  const identity = useMemo(
    () => ({ agent, native_session_id, namespace, project }),
    [agent, native_session_id, namespace, project]
  );

  const [live, setLive] = useState<LiveSessionView | null>(null);
  const [isConnecting, setConnecting] = useState(canConnect);
  const [error, setError] = useState<api.AppError | null>(null);
  const [operations, setOperations] = useState<SessionOperation[]>([]);
  const [operationsError, setOperationsError] = useState<string | null>(null);
  const [busy, setBusy] = useState<LiveAction | null>(null);
  const isMounted = useRef(true);
  const inFlight = useRef<LiveAction | null>(null);
  // 命令返回后换代，命令发出前就在路上的轮询结果不能再盖回来。
  const epoch = useRef(0);

  const loadOperations = useCallback(async () => {
    if (!isControllable) return;
    try {
      const list = await api.sessionLevelerOperations(
        sessionRef(identity),
        OPERATION_LIMIT
      );
      if (!isMounted.current) return;
      setOperations(list);
      setOperationsError(null);
    } catch (reason) {
      if (isMounted.current) {
        setOperationsError((reason as api.AppError).message);
      }
    }
  }, [identity, isControllable]);

  useEffect(() => {
    isMounted.current = true;
    void loadOperations();
    return () => {
      isMounted.current = false;
    };
  }, [loadOperations]);

  // 选中时：本次运行接入过就沿用，断着也不擅自重连；没接入过才接入一次。
  useEffect(() => {
    if (!canConnect) return;
    let isCurrent = true;
    const connect = async () => {
      const ref = sessionRef(identity);
      try {
        const view =
          (await api.sessionLevelerView(ref)) ??
          (await api.sessionLevelerAttach(ref));
        if (isCurrent) setLive(view);
      } catch (reason) {
        const failure = reason as api.AppError;
        if (isCurrent && !NOT_RUNNING.has(failure.code)) setError(failure);
      } finally {
        if (isCurrent) setConnecting(false);
      }
    };
    void connect();
    return () => {
      isCurrent = false;
    };
  }, [canConnect, identity]);

  const isAttached = live !== null;
  useEffect(() => {
    if (!isAttached) return;
    let isCurrent = true;
    let isPolling = false;
    const poll = async () => {
      if (document.hidden || isPolling) return;
      isPolling = true;
      const started = epoch.current;
      try {
        const view = await api.sessionLevelerView(sessionRef(identity));
        if (isCurrent && view && started === epoch.current) setLive(view);
      } catch {
        // 单次没读到就保留上一份；连接断了后端会在 view 里说明。
      } finally {
        isPolling = false;
      }
    };
    const timer = window.setInterval(() => void poll(), VIEW_MS);
    return () => {
      isCurrent = false;
      window.clearInterval(timer);
    };
  }, [isAttached, identity]);

  // 待处理事项有变化时，侧栏角标和操作记录跟着更新。
  const pending = [
    live?.approval?.request_id,
    live?.clarification?.request_id,
    ...(live?.unresolved_operations ?? []).map((item) => item.operation_id),
  ].join("|");
  const lastPending = useRef(pending);
  useEffect(() => {
    if (lastPending.current === pending) return;
    lastPending.current = pending;
    void useSessionAttention.getState().refresh();
    void loadOperations();
  }, [pending, loadOperations]);

  const run = async (
    action: LiveAction,
    command: () => Promise<LiveSessionView | null>
  ): Promise<api.AppError | null> => {
    if (inFlight.current) return STILL_BUSY;
    inFlight.current = action;
    setBusy(action);
    setError(null);
    let failure: api.AppError | null = null;
    try {
      const view = await command();
      epoch.current += 1;
      if (isMounted.current && view) setLive(view);
    } catch (reason) {
      failure = reason as api.AppError;
      if (isMounted.current) setError(failure);
    }
    inFlight.current = null;
    if (isMounted.current) {
      setBusy(null);
      void loadOperations();
    }
    void useSessionAttention.getState().refresh();
    return failure;
  };

  const generation = live?.generation;
  const ref = () => sessionRef(identity, generation);
  const latestView = () => api.sessionLevelerView(sessionRef(identity));

  const send = async () => {
    const store = useSessionDrafts.getState();
    const content = (store.drafts[key] ?? "").trim();
    if (!content || inFlight.current) return;
    const previous = Object.entries(store.sent).find(
      ([, message]) => message.sessionKey === key && message.content === content
    );
    const messageId = previous?.[0] ?? crypto.randomUUID();
    store.remember(messageId, { sessionKey: key, content });
    const failure = await run(
      "send",
      async () => (await api.sessionLevelerSend(ref(), content, messageId)).view
    );
    const after = useSessionDrafts.getState();
    const isDraftUntouched = (after.drafts[key] ?? "").trim() === content;
    if (!failure) {
      after.forget(messageId);
      if (isDraftUntouched) after.setDraft(key, "");
      return;
    }
    // 结果未知时内容挪到提示里，输入框清空，避免顺手又发一遍。
    if (isOutcomeUnknown(failure)) {
      if (isDraftUntouched) after.setDraft(key, "");
      if (isMounted.current) setError(null);
      return;
    }
    if (!previous && isDefinitelyNotExecuted(failure)) after.forget(messageId);
  };

  /// 拿同一个编号再问一次。后端对结果未知的编号只查记录，不会重发。
  /// 返回真表示查过了，还是不知道。
  const check = async (operationId: string): Promise<boolean> => {
    const message = useSessionDrafts.getState().sent[operationId];
    if (!message) return false;
    const failure = await run(
      "check",
      async () =>
        (
          await api.sessionLevelerSend(
            sessionRef(identity),
            message.content,
            operationId
          )
        ).view
    );
    if (!failure) useSessionDrafts.getState().forget(operationId);
    const isStillUnknown = failure !== null && isOutcomeUnknown(failure);
    if (isStillUnknown && isMounted.current) setError(null);
    return isStillUnknown;
  };

  const acknowledge = async (operationId: string) => {
    const failure = await run("acknowledge", async () => {
      await api.sessionLevelerAcknowledgeOperation(
        sessionRef(identity),
        operationId
      );
      return canConnect ? latestView() : null;
    });
    if (!failure) useSessionDrafts.getState().forget(operationId);
    return failure;
  };

  /// 用户看过后判断没送到：把原文放回输入框，由他自己再发，届时用新编号。
  const takeBack = async (operationId: string) => {
    const message = useSessionDrafts.getState().sent[operationId];
    if (!message || (await acknowledge(operationId))) return;
    const store = useSessionDrafts.getState();
    const draft = store.drafts[key] ?? "";
    store.setDraft(
      key,
      draft.trim() ? `${message.content}\n${draft}` : message.content
    );
  };

  return {
    live,
    isConnecting,
    error,
    operations,
    operationsError,
    unresolved: live ? live.unresolved_operations : unresolvedOf(operations),
    busy,
    dismissError: () => setError(null),
    connect: () =>
      run("connect", () =>
        live
          ? api.sessionLevelerReconnect(sessionRef(identity))
          : api.sessionLevelerAttach(sessionRef(identity))
      ),
    cancelReconnect: () =>
      run("cancel-reconnect", () =>
        api.sessionLevelerCancelReconnect(sessionRef(identity))
      ),
    open: () => run("open", () => api.sessionLevelerOpen(sessionRef(identity))),
    // 不带编号：上一次「接着做」结果未知时，后端会拦下来，重启后也一样。
    resume: () =>
      run(
        "resume",
        async () => (await api.sessionLevelerResume(ref(), "", null)).view
      ),
    interrupt: () =>
      run(
        "interrupt",
        async () => (await api.sessionLevelerInterrupt(ref())).view
      ),
    approve: (
      requestId: string,
      decision: ApprovalDecision,
      isConfirmed: boolean
    ) =>
      run(
        "approval",
        async () =>
          (
            await api.sessionLevelerApproval(
              ref(),
              requestId,
              decision,
              isConfirmed
            )
          ).view
      ),
    clarify: (requestId: string, answers: string[]) =>
      run(
        "clarify",
        async () =>
          (await api.sessionLevelerClarification(ref(), requestId, answers))
            .view
      ),
    send,
    check,
    acknowledge,
    takeBack,
  };
}

export type LiveSession = ReturnType<typeof useLiveSession>;
