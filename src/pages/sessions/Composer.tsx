import type { KeyboardEvent } from "react";
import { Button } from "@/components/ui";
import { CopyAction } from "@/components/common/CopyAction";
import { useI18n } from "@/lib/i18n";
import { useSessionDrafts } from "@/store/sessionDrafts";
import type { SessionListItem } from "@/lib/bindings";
import { CODELEVELER, sessionKey } from "./model";
import type { LiveSession } from "./useLiveSession";

const IME_KEY_CODE = 229;

/// 中文输入法里回车是选词，不是发送。WebKit 会先结束输入再给按键，要靠键码认。
function isComposing(event: KeyboardEvent): boolean {
  return event.nativeEvent.isComposing || event.keyCode === IME_KEY_CODE;
}

/// 底部。能发消息就给输入框，不能就说清楚为什么、下一步是什么。
export function Composer({
  item,
  session,
}: {
  item: SessionListItem;
  session: LiveSession;
}) {
  const { live, isConnecting } = session;
  if (item.agent !== CODELEVELER) return <TerminalResume item={item} />;
  if (!live) {
    return isConnecting ? null : <NotRunning item={item} session={session} />;
  }
  // 断着的时候，怎么恢复写在上方的连接提示里；草稿仍留在输入框里。
  return <MessageBox item={item} session={session} />;
}

function Bar({ children }: { children: React.ReactNode }) {
  return (
    <div className="mx-auto flex w-full max-w-[760px] flex-none flex-col gap-2 px-5 pb-5 pt-2">
      {children}
    </div>
  );
}

function TerminalResume({ item }: { item: SessionListItem }) {
  const { t } = useI18n();
  const command = item.resume_command;
  if (!command) {
    return (
      <Bar>
        <p className="text-text-secondary">{t("sess.no_resume")}</p>
      </Bar>
    );
  }
  return (
    <Bar>
      <p className="text-text-secondary">{t("sess.terminal_resume")}</p>
      <div className="flex min-w-0 items-center gap-2">
        <code
          title={command}
          className="min-w-0 flex-1 truncate rounded-md bg-hover px-2.5 py-1 font-mono text-xs"
        >
          {command}
        </code>
        <CopyAction text={command} label={t("sess.copy_command")} />
      </div>
    </Bar>
  );
}

function NotRunning({
  item,
  session,
}: {
  item: SessionListItem;
  session: LiveSession;
}) {
  const { t } = useI18n();
  const isBusy = session.busy !== null;
  return (
    <Bar>
      <p>{t("sess.not_running")}</p>
      <div className="flex flex-wrap items-center gap-2">
        {item.capabilities.muxlayer_open && (
          <Button
            kind="primary"
            busy={session.busy === "open"}
            disabled={isBusy}
            onClick={() => void session.open()}
          >
            {t("sess.open")}
          </Button>
        )}
        <Button
          busy={session.busy === "connect"}
          disabled={isBusy}
          onClick={() => void session.connect()}
        >
          {t("sess.try_connect")}
        </Button>
      </div>
      {item.capabilities.muxlayer_open && (
        <p className="text-xs text-text-muted">{t("sess.open_hint")}</p>
      )}
    </Bar>
  );
}

function MessageBox({
  item,
  session,
}: {
  item: SessionListItem;
  session: LiveSession;
}) {
  const { t } = useI18n();
  const key = sessionKey(item);
  const draft = useSessionDrafts((s) => s.drafts[key] ?? "");
  const setDraft = useSessionDrafts((s) => s.setDraft);
  const { live, busy } = session;
  if (!live) return null;
  const { capabilities } = live;
  const isSteering = capabilities.muxlayer_steer;
  const canSend = capabilities.muxlayer_submit || isSteering;
  // 上一次「接着做」还没有定论时不给第二次机会，先让用户看清楚。
  const hasUnknownResume = session.unresolved.some(
    (operation) => operation.kind === "resume_task"
  );
  const canResume =
    live.resumable_task && capabilities.muxlayer_resume && !hasUnknownResume;

  const blocked = live.approval
    ? t("sess.blocked.approval")
    : live.clarification
      ? t("sess.blocked.clarification")
      : null;
  const submit = () => {
    if (canSend && busy === null) void session.send();
  };

  return (
    <Bar>
      {canResume && (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <Button
            busy={busy === "resume"}
            disabled={busy !== null}
            onClick={() => void session.resume()}
          >
            {t("sess.resume")}
          </Button>
          <span className="min-w-0 flex-1 text-xs text-text-muted">
            {t("sess.resume_hint")}
          </span>
        </div>
      )}
      <form
        className="flex flex-col gap-2 rounded-xl bg-card p-3 shadow-control focus-within:ring-1 focus-within:ring-accent"
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
      >
        <textarea
          rows={2}
          className="min-w-0 resize-none bg-transparent p-1"
          aria-label={t("sess.message")}
          placeholder={t(
            isSteering ? "sess.placeholder.running" : "sess.placeholder.idle"
          )}
          value={draft}
          onChange={(event) => setDraft(key, event.target.value)}
          onKeyDown={(event) => {
            if (event.key !== "Enter" || event.shiftKey) return;
            if (isComposing(event)) return;
            event.preventDefault();
            submit();
          }}
        />
        <div className="flex items-center gap-2">
          <span className="min-w-0 flex-1 text-xs text-text-muted">
            {blocked ?? t("sess.enter_hint")}
          </span>
          <Button
            type="submit"
            kind="primary"
            busy={busy === "send"}
            disabled={!canSend || busy !== null || !draft.trim()}
          >
            {t(isSteering ? "sess.steer" : "sess.send")}
          </Button>
        </div>
      </form>
    </Bar>
  );
}
