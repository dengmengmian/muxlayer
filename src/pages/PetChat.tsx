import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { ArrowLeft } from "lucide-react";
import * as api from "@/lib/api";
import {
  Blank,
  Button,
  IconButton,
  LoadFailed,
  Loading,
  Notice,
  useConfirm,
} from "@/components/ui";
import { events } from "@/lib/bindings";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { parseHistory, sendPetMessage, type ChatMessage } from "@/pet/chatCore";
import { PET_COMPONENTS } from "@/pet/petComponents";
import { visibleEntries } from "@/pet/petMemory";
import type { PetType } from "@/types/pet";
import { parseMemory, PetMemory, type Memory } from "./settings/PetMemory";

/// 和双击桌宠聊天是同一份记录、同一份记忆：任一边发消息，另一边实时跟上。
export function PetChat() {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const [petType, setPetType] = useState<PetType>("robot");
  const [messages, setMessages] = useState<ChatMessage[] | null>(null);
  const [memory, setMemory] = useState<Memory | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [input, setInput] = useState("");
  const [isSending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [isEditingMemory, setEditingMemory] = useState(false);
  const [ask, dialog] = useConfirm();
  const scrollRef = useRef<HTMLDivElement>(null);
  const name = t(`pet.kind.${petType}`);
  const Avatar = PET_COMPONENTS[petType];

  const load = useCallback(async () => {
    try {
      const [settings, history, rawMemory] = await Promise.all([
        api.getPetSettings(),
        api.getPetChatHistory(),
        api.getPetMemory(),
      ]);
      setPetType(settings.pet_type);
      setMessages(parseHistory(history));
      setMemory(parseMemory(rawMemory));
      setLoadError(null);
    } catch (reason) {
      setLoadError((reason as api.AppError).message);
    }
  }, []);
  useEffect(() => {
    void load();
    const listeners = [
      events.petSettingsChanged.listen(({ payload }) =>
        setPetType(payload.pet_type as PetType)
      ),
      events.petChatUpdated.listen(({ payload }) =>
        setMessages(parseHistory(payload))
      ),
      events.petMemoryChanged.listen(({ payload }) =>
        setMemory(parseMemory(payload))
      ),
    ];
    return () =>
      listeners.forEach((listener) => void listener.then((stop) => stop()));
  }, [load]);
  useEffect(() => {
    scrollRef.current?.scrollTo?.({ top: scrollRef.current.scrollHeight });
  }, [messages, isSending]);

  const send = async () => {
    const text = input.trim();
    if (!text || isSending || !messages || !memory) return;
    setInput("");
    setSendError(null);
    setSending(true);
    // 先显示出来；存好后的广播会用真正的记录替换。
    setMessages([...messages, { role: "user", content: text, ts: Date.now() }]);
    const result = await sendPetMessage({
      userMsg: text,
      petType,
      locale,
      history: messages,
      // 聊天核心会原地更新传进去的对象，给它一份副本。
      memory: { ...memory },
    });
    setSending(false);
    // 失败原因不放进聊天记录，否则下一句会当成上文发给模型。
    if (!result.ok) setSendError(result.errorText);
  };
  const askClear = () =>
    ask({
      title: t("chat.clear_title"),
      body: t("chat.clear_body"),
      confirmLabel: t("chat.clear_run"),
      danger: true,
      run: async () => {
        await api.savePetChatHistory("[]");
        setMessages([]);
        setSendError(null);
      },
    });

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex flex-none items-center gap-2 pb-3">
        <IconButton
          label={t("chat.back")}
          icon={ArrowLeft}
          onClick={() => navigate("/settings/pet")}
        />
        <h2 className="min-w-0 flex-1 truncate text-sm font-semibold">
          {t("chat.title", { name })}
        </h2>
        {memory && (
          <Button onClick={() => setEditingMemory(true)}>
            {t("memory.count", { n: visibleEntries(memory).length })}
          </Button>
        )}
        {messages && messages.length > 0 && (
          <Button kind="danger" onClick={askClear}>
            {t("chat.clear")}
          </Button>
        )}
      </header>
      {loadError && (
        <LoadFailed
          title={t("chat.failed")}
          message={loadError}
          onRetry={() => void load()}
        />
      )}
      {!messages && !loadError && <Loading className="px-0" />}
      {messages && (
        <>
          <div
            ref={scrollRef}
            role="log"
            aria-label={t("chat.messages")}
            tabIndex={0}
            className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto border-t border-border py-4"
          >
            {messages.length === 0 && (
              <Blank title={t("chat.empty")}>{t("chat.empty_body")}</Blank>
            )}
            {messages.map((message, index) => (
              <Bubble
                key={`${message.ts}-${index}`}
                message={message}
                speaker={message.role === "user" ? t("chat.you") : name}
                avatar={
                  message.role === "user" ? null : <Avatar state="idle" />
                }
              />
            ))}
            {isSending && (
              <p role="status" className="text-text-secondary">
                {t("chat.thinking", { name })}
              </p>
            )}
            {sendError && <Notice tone="bad">{sendError}</Notice>}
          </div>
          <form
            className="flex flex-none gap-2 border-t border-border pt-3"
            onSubmit={(event) => {
              event.preventDefault();
              void send();
            }}
          >
            <input
              aria-label={t("chat.input")}
              placeholder={t("chat.input")}
              className="form-input min-w-0 flex-1"
              value={input}
              onChange={(event) => setInput(event.target.value)}
            />
            <Button
              type="submit"
              kind="primary"
              busy={isSending}
              disabled={!input.trim()}
            >
              {t("chat.send")}
            </Button>
          </form>
        </>
      )}
      {isEditingMemory && memory && (
        <PetMemory
          memory={memory}
          onClose={() => setEditingMemory(false)}
          onSaved={(next) => {
            setMemory(next);
            setEditingMemory(false);
          }}
        />
      )}
      {dialog}
    </div>
  );
}

function Bubble({
  message,
  speaker,
  avatar,
}: {
  message: ChatMessage;
  speaker: string;
  avatar: React.ReactNode;
}) {
  const isMine = message.role === "user";
  return (
    <div className={cn("flex gap-2", isMine && "justify-end")}>
      {avatar && (
        <span
          aria-hidden="true"
          className="flex h-8 w-8 flex-none items-end justify-center overflow-hidden [&>svg]:h-full [&>svg]:w-auto"
        >
          {avatar}
        </span>
      )}
      <div
        className={cn(
          "max-w-[75%] whitespace-pre-wrap rounded-lg px-3 py-2 [overflow-wrap:anywhere]",
          isMine ? "bg-selected" : "border border-border"
        )}
      >
        <span className="sr-only">{speaker}：</span>
        {message.content}
      </div>
    </div>
  );
}
