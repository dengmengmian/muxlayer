import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import { Button, Cost, Dialog, LoadFailed, Loading } from "@/components/ui";
import { MarkdownContent } from "@/components/common/MarkdownContent";
import { useI18n } from "@/lib/i18n";
import { formatTimestamp } from "@/lib/utils";
import type { ConversationMessage, SessionUsageSummary } from "@/lib/bindings";
import { messageKind, shortId, tokenText } from "./model";
import { useCopy } from "./useCopy";

interface ConversationDialogProps {
  sessionId: string;
  source: string;
  onClose: () => void;
}

/// 从本机的 Claude Code / Codex 记录里读出整段对话。
export function ConversationDialog({
  sessionId,
  source,
  onClose,
}: ConversationDialogProps) {
  const { t } = useI18n();
  const copy = useCopy();
  const [messages, setMessages] = useState<ConversationMessage[] | null>(null);
  const [usage, setUsage] = useState<SessionUsageSummary | null>(null);
  const [command, setCommand] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);

  useEffect(() => {
    let isCurrent = true;
    setError(null);
    Promise.all([
      api.getSessionConversation(sessionId),
      api.aggregateRequestLogsBySession({ session_id: sessionId }, 1),
      api.sessionResumeCommand(sessionId, source),
    ])
      .then(([loaded, sessions, resume]) => {
        if (!isCurrent) return;
        setMessages(loaded);
        setUsage(sessions[0] ?? null);
        setCommand(resume);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [sessionId, source, version]);

  return (
    <Dialog
      open
      wide
      title={t("req.chat", { id: shortId(sessionId) })}
      onClose={onClose}
      footer={
        <>
          {command && (
            <Button onClick={() => void copy(command)} title={command}>
              {t("req.chat_resume")}
            </Button>
          )}
          <Button onClick={onClose}>{t("ui.close")}</Button>
        </>
      }
    >
      {usage && (
        <p className="tabular-nums text-text-secondary">
          {t("req.chat_usage", {
            n: usage.request_count,
            tokens: tokenText(usage.input_tokens + usage.output_tokens),
          })}
          {t("ui.comma")}
          <Cost
            cost={usage.cost}
            calls={usage.request_count}
            unpriced={usage.unpriced_count}
          />
        </p>
      )}
      {error ? (
        <LoadFailed message={error} onRetry={() => setVersion(version + 1)} />
      ) : !messages ? (
        <Loading />
      ) : messages.length === 0 ? (
        <p className="text-text-secondary">{t("req.chat_none")}</p>
      ) : (
        <ol className="flex flex-col">
          {messages.map((message, index) => (
            <Message key={index} message={message} />
          ))}
        </ol>
      )}
    </Dialog>
  );
}

function Message({ message }: { message: ConversationMessage }) {
  const { t, locale } = useI18n();
  const kind = messageKind(message.text);
  const text = message.text.trim();
  const time = message.timestamp
    ? formatTimestamp(message.timestamp, locale)
    : "";
  const speaker = t(message.role === "user" ? "req.chat_user" : "req.chat_ai");
  return (
    <li className="border-t border-border py-2.5 first:border-t-0">
      {kind === "chat" && (
        <>
          <div className="pb-1 text-xs tabular-nums text-text-muted">
            <span className="font-semibold text-text-secondary">{speaker}</span>{" "}
            {time}
          </div>
          <MarkdownContent content={message.text} />
        </>
      )}
      {kind === "tool_call" && (
        <p className="text-xs text-text-muted">
          {t("req.chat_tool", {
            name: text.replace(/^\[Tool:\s*/, "").replace(/\]$/, ""),
          })}{" "}
          {time}
        </p>
      )}
      {kind === "tool_result" && (
        <details>
          <summary className="text-xs text-text-muted">
            {t("req.chat_result")} {time}
          </summary>
          <pre className="mt-1.5 max-h-64 overflow-auto whitespace-pre-wrap rounded-md bg-hover p-3 font-mono text-xs [overflow-wrap:anywhere]">
            {text.replace(/^\[Tool result\]\s*/, "")}
          </pre>
        </details>
      )}
    </li>
  );
}
