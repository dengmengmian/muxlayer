import { useI18n } from "@/lib/i18n";
import { agoMessage, untilMessage } from "@/lib/relativeTime";
import { conditionMessages, memberMessage, type MemberView } from "./model";
import type { LineStatus } from "@/lib/bindings";

const KNOWN_PROTOCOLS = [
  "openai_responses",
  "anthropic_messages",
  "openai_chat_completions",
];

/// 线路页共用的几句话：协议名、相对时间、分流条件、供应商状态。
export function useLineText() {
  const { t } = useI18n();
  const protocol = (value: string) =>
    KNOWN_PROTOCOLS.includes(value) ? t(`lines.proto.${value}`) : value;
  const ago = (iso: string, now: number) => t(...agoMessage(iso, now));
  const until = (iso: string, now: number) => {
    const message = untilMessage(iso, now);
    return message && t(...message);
  };
  const conditions = (raw: string | null) =>
    conditionMessages(raw)
      .map(([key, vars]) => t(key, vars))
      .join(t("cond.join"));
  const member = (view: MemberView, line: LineStatus, now: number) =>
    t(
      ...memberMessage(view, line, {
        failure: (kind) => t(`fail.${kind}`),
        until: (iso) => until(iso, now),
        conditions,
      })
    );
  return {
    protocol,
    lineName: (value: string) =>
      t("lines.line_name", { name: protocol(value) }),
    ago,
    conditions,
    member,
  };
}
