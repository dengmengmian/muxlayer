import { useState } from "react";
import { Button, IconButton, Notice } from "@/components/ui";
import { X } from "lucide-react";
import { useI18n } from "@/lib/i18n";
import { useSessionDrafts } from "@/store/sessionDrafts";
import type { LiveSessionView, SessionOperation } from "@/lib/bindings";
import { controlErrorText } from "./model";
import type { LiveSession } from "./useLiveSession";

const OFFLINE_REASONS = new Set([
  "reconnect_cancelled",
  "session_missing",
  "unsupported_protocol",
]);

/// 对话上方的提示：连接、结果未知的操作、刚才的失败。没有就不占地方。
export function SessionNotices({ session }: { session: LiveSession }) {
  const { t } = useI18n();
  const { live, error, unresolved } = session;
  return (
    <div className="flex max-h-[45%] flex-none flex-col gap-2 overflow-y-auto px-5 pb-2 empty:hidden">
      {live && <Connection live={live} session={session} />}
      {unresolved.map((operation) => (
        <UnknownOperation
          key={operation.operation_id}
          operation={operation}
          session={session}
        />
      ))}
      {error && (
        <Notice
          tone="bad"
          action={
            <IconButton
              label={t("ui.close")}
              icon={X}
              onClick={session.dismissError}
            />
          }
        >
          {controlErrorText(error, t)}
        </Notice>
      )}
    </div>
  );
}

function Connection({
  live,
  session,
}: {
  live: LiveSessionView;
  session: LiveSession;
}) {
  const { t } = useI18n();
  const isBusy = session.busy !== null;
  if (live.connection === "reconnecting") {
    return (
      <Notice
        tone="warn"
        action={
          <Button
            busy={session.busy === "cancel-reconnect"}
            disabled={isBusy}
            onClick={() => void session.cancelReconnect()}
          >
            {t("sess.cancel_reconnect")}
          </Button>
        }
      >
        {t("sess.reconnecting", {
          n: Math.max(live.reconnect_attempt, 1),
          max: live.reconnect_limit,
        })}
      </Notice>
    );
  }
  if (!live.runtime_online) {
    const reason = live.connection_error;
    return (
      <Notice tone="warn">
        <p>
          {t(
            OFFLINE_REASONS.has(reason)
              ? `sess.offline.${reason}`
              : "sess.offline"
          )}
        </p>
        <div className="flex flex-wrap items-center gap-2 pt-2">
          {live.capabilities.muxlayer_reconnect && (
            <Button
              kind="primary"
              busy={session.busy === "connect"}
              disabled={isBusy}
              title={t("sess.reconnect_hint")}
              onClick={() => void session.connect()}
            >
              {t("sess.reconnect")}
            </Button>
          )}
          {live.capabilities.muxlayer_open && (
            <Button
              busy={session.busy === "open"}
              disabled={isBusy}
              title={t("sess.open_hint")}
              onClick={() => void session.open()}
            >
              {t("sess.open")}
            </Button>
          )}
        </div>
        <p className="pt-1 text-xs">{t("sess.reconnect_hint")}</p>
      </Notice>
    );
  }
  if (live.restarted) return <Notice>{t("sess.restarted")}</Notice>;
  if (live.missed_deltas) return <Notice>{t("sess.missed")}</Notice>;
  return null;
}

/// 一条可能执行了、也可能没执行的操作。这里绝不自动重发，
/// 只给「核对」（不重发）、「放回输入框」和「知道了」，由用户看清楚再决定。
function UnknownOperation({
  operation,
  session,
}: {
  operation: SessionOperation;
  session: LiveSession;
}) {
  const { t } = useI18n();
  const id = operation.operation_id;
  const message = useSessionDrafts((s) => s.sent[id]);
  const [isStillUnknown, setStillUnknown] = useState(false);
  const isBusy = session.busy !== null;
  const textKey =
    operation.kind === "send" && !message
      ? "sess.unknown.send_lost"
      : `sess.unknown.${operation.kind}`;
  const check = async () => setStillUnknown(await session.check(id));
  return (
    <Notice tone="warn">
      <p>{t(isStillUnknown ? "sess.unknown.still" : textKey)}</p>
      {message && (
        <p className="mt-1 line-clamp-3 whitespace-pre-wrap text-text-primary">
          {message.content}
        </p>
      )}
      <div className="flex flex-wrap gap-2 pt-2">
        {message && (
          <>
            <Button
              busy={session.busy === "check"}
              disabled={isBusy}
              onClick={() => void check()}
            >
              {t("sess.unknown.check")}
            </Button>
            <Button disabled={isBusy} onClick={() => void session.takeBack(id)}>
              {t("sess.unknown.take_back")}
            </Button>
          </>
        )}
        <Button
          busy={session.busy === "acknowledge"}
          disabled={isBusy}
          onClick={() => void session.acknowledge(id)}
        >
          {t("sess.unknown.acknowledge")}
        </Button>
      </div>
    </Notice>
  );
}
