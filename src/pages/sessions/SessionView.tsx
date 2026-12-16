import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { PanelRightClose, PanelRightOpen } from "lucide-react";
import {
  Blank,
  Button,
  IconButton,
  Loading,
  Notice,
  TONE_TEXT,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { SessionListItem } from "@/lib/bindings";
import { ApprovalCard } from "./ApprovalCard";
import { ClarificationCard } from "./ClarificationCard";
import { Composer } from "./Composer";
import { ContextPanel } from "./ContextPanel";
import { MessageRow, rowFromHistory, rowFromLive } from "./Messages";
import { isUnknownCreation, projectName } from "./model";
import { SessionNotices } from "./SessionNotices";
import { sessionState } from "./sessionState";
import { useHistory, type SessionHistory } from "./useHistory";
import { useLiveSession, type LiveSession } from "./useLiveSession";

interface SessionViewProps {
  item: SessionListItem;
  isPanelOpen: boolean;
  onPanelChange: (isOpen: boolean) => void;
  onConnectionSettings: () => void;
}

/// 中栏和右栏。父组件用会话身份做 key，换会话就整个重建，旧内容不会串过来。
export function SessionView({
  item,
  isPanelOpen,
  onPanelChange,
  onConnectionSettings,
}: SessionViewProps) {
  const { t } = useI18n();
  const history = useHistory(item);
  const session = useLiveSession(item);
  const { live } = session;
  const state = sessionState(item, live, session.isConnecting);
  const isNew = isUnknownCreation(item);
  const agentName = t(`sess.agent.${item.agent}`, item.agent);

  return (
    <>
      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex min-h-[56px] flex-none items-center gap-2 border-b border-border px-6 py-2">
          <div className="min-w-0 flex-1">
            <h2
              className="truncate text-base font-semibold tracking-[-0.01em]"
              title={item.title}
            >
              {isNew
                ? t("sess.unknown_creation")
                : item.title || t("sess.untitled")}
            </h2>
            <p
              className="truncate text-xs text-text-secondary"
              title={item.project}
            >
              {[agentName, item.project && projectName(item.project)]
                .filter(Boolean)
                .join(t("ui.comma"))}
            </p>
          </div>
          {!isNew && (
            <span className={cn("flex-none text-xs", TONE_TEXT[state.tone])}>
              {t(state.key)}
            </span>
          )}
          {live?.capabilities.muxlayer_interrupt && (
            <Button
              busy={session.busy === "interrupt"}
              disabled={session.busy !== null}
              onClick={() => void session.interrupt()}
            >
              {t("sess.stop")}
            </Button>
          )}
          <IconButton
            label={t(isPanelOpen ? "sess.panel_close" : "sess.panel_open")}
            icon={isPanelOpen ? PanelRightClose : PanelRightOpen}
            aria-expanded={isPanelOpen}
            onClick={() => onPanelChange(!isPanelOpen)}
          />
        </header>
        <SessionNotices session={session} />
        {isNew ? (
          <div className="flex-1" />
        ) : (
          <Transcript item={item} history={history} session={session} />
        )}
        {live?.capabilities.muxlayer_approval && live.approval && (
          <ApprovalCard
            key={live.approval.request_id}
            approval={live.approval}
            session={session}
          />
        )}
        {live?.capabilities.muxlayer_clarification && live.clarification && (
          <ClarificationCard
            key={live.clarification.request_id}
            clarification={live.clarification}
            session={session}
          />
        )}
        {!isNew && <Composer item={item} session={session} />}
      </div>
      {isPanelOpen && (
        <ContextPanel
          item={item}
          session={session}
          state={state}
          onConnectionSettings={onConnectionSettings}
          onClose={() => onPanelChange(false)}
        />
      )}
    </>
  );
}

const NEAR_BOTTOM = 48;

function Transcript({
  item,
  history,
  session,
}: {
  item: SessionListItem;
  history: SessionHistory;
  session: LiveSession;
}) {
  const { t } = useI18n();
  const { live, isConnecting } = session;
  const { page } = history;
  // 实时快照只带最近几轮。要看更早的，先把保存的历史整段接在上面，中间不留空缺。
  const [isHistoryShown, setHistoryShown] = useState(false);
  const isLive = live !== null;
  const showsHistory = !isLive || isHistoryShown;
  const scrollRef = useRef<HTMLDivElement>(null);
  const isAtBottom = useRef(true);
  const heightBefore = useRef(0);

  const savedRows = useMemo(
    () => (showsHistory ? history.messages.map(rowFromHistory) : []),
    [showsHistory, history.messages]
  );
  const liveRows = useMemo(
    () => (live?.messages ?? []).map(rowFromLive),
    [live]
  );

  // 停在底部时跟着新内容走；用户往上翻了就不打扰。
  // 往上面补内容时，让眼前那一句留在原位。
  useLayoutEffect(() => {
    const node = scrollRef.current;
    if (!node) return;
    if (isAtBottom.current) node.scrollTop = node.scrollHeight;
    else node.scrollTop += node.scrollHeight - heightBefore.current;
  }, [savedRows]);
  useLayoutEffect(() => {
    const node = scrollRef.current;
    if (!node) return;
    if (isAtBottom.current) node.scrollTop = node.scrollHeight;
    heightBefore.current = node.scrollHeight;
  });

  const isEmpty = savedRows.length === 0 && liveRows.length === 0;
  const isMissing = page?.read_status === "missing";
  const isLoading = history.isReading && !page && !isLive;
  const hasHiddenTurns =
    isLive &&
    !isHistoryShown &&
    live.omitted_turns > 0 &&
    history.messages.length > 0;

  return (
    <div
      ref={scrollRef}
      className="min-h-0 flex-1 overflow-y-auto px-5 pb-4 [overflow-anchor:none]"
      onScroll={({ currentTarget: node }) => {
        isAtBottom.current =
          node.scrollHeight - node.scrollTop - node.clientHeight < NEAR_BOTTOM;
      }}
    >
      <div className="mx-auto flex max-w-[720px] flex-col gap-4 pt-4">
        {history.error && (
          <Notice
            tone="bad"
            action={
              <Button onClick={() => void history.reread()}>
                {t("ui.retry")}
              </Button>
            }
          >
            {t("sess.history_failed", { error: history.error })}
          </Notice>
        )}
        {showsHistory && page?.read_status === "partial" && (
          <Notice>{t("sess.history_partial")}</Notice>
        )}
        {showsHistory &&
          page?.error &&
          !isMissing &&
          page.read_status !== "partial" && (
            <Notice tone="warn">
              {t("sess.history_failed", { error: page.error })}
            </Notice>
          )}
        {showsHistory && page?.older_cursor && (
          <Button
            kind="ghost"
            className="self-start"
            busy={history.isLoadingEarlier}
            onClick={() => {
              isAtBottom.current = false;
              void history.loadEarlier();
            }}
          >
            {t("sess.earlier")}
          </Button>
        )}
        {hasHiddenTurns && (
          <Button
            kind="ghost"
            className="self-start"
            onClick={() => {
              isAtBottom.current = false;
              setHistoryShown(true);
            }}
          >
            {t("sess.saved_history")}
          </Button>
        )}
        <ol className="flex flex-col gap-5">
          {savedRows.map((row) => (
            <MessageRow key={`saved:${row.key}`} row={row} />
          ))}
          {isLive && isHistoryShown && savedRows.length > 0 && (
            <li className="border-t border-border pt-2 text-xs text-text-muted">
              {t("sess.live_from_here")}
            </li>
          )}
          {liveRows.map((row) => (
            <MessageRow key={row.key} row={row} />
          ))}
        </ol>
        {isLoading && <Loading className="px-0" />}
        {isEmpty && isMissing && !isLive && (
          <Blank title={t("sess.history_gone_title")}>
            {t("sess.history_gone")}
          </Blank>
        )}
        {isEmpty &&
          !isMissing &&
          !isLoading &&
          !history.error &&
          !isConnecting && (
            <p className="py-6 text-text-muted">{t("sess.no_messages")}</p>
          )}
        {!isLive && history.hasNewer && item.updated_at && (
          <Notice
            action={
              <Button
                busy={history.isReading}
                onClick={() => {
                  isAtBottom.current = true;
                  void history.reread();
                }}
              >
                {t("sess.reload")}
              </Button>
            }
          >
            {t("sess.newer")}
          </Notice>
        )}
      </div>
    </div>
  );
}
