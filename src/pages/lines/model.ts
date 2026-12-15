import type {
  ActiveRequest,
  FailureKind,
  LineMember,
  LineOverview,
  LineStatus,
} from "@/lib/bindings";
import type { Tone } from "@/components/ui";
import type { RoutingConditions } from "@/types/route-profile";

/// 一个入口协议下的全部方案。同一时间只有一个生效。
export interface LineGroup {
  protocol: string;
  current: LineStatus | null;
  plans: LineStatus[];
}

const PROTOCOL_ORDER = [
  "openai_responses",
  "anthropic_messages",
  "openai_chat_completions",
];

export function groupLines(overview: LineOverview): LineGroup[] {
  const groups = new Map<string, LineStatus[]>();
  for (const line of overview.lines) {
    const protocol = line.profile.input_protocol;
    groups.set(protocol, [...(groups.get(protocol) ?? []), line]);
  }
  const rank = (protocol: string) => {
    const index = PROTOCOL_ORDER.indexOf(protocol);
    return index < 0 ? PROTOCOL_ORDER.length : index;
  };
  return [...groups]
    .map(([protocol, plans]) => ({
      protocol,
      plans,
      current: plans.find((plan) => plan.is_effective) ?? null,
    }))
    .sort((a, b) => rank(a.protocol) - rank(b.protocol));
}

/// 请求现在会不会直接失败。只认后端给出的结论，不在前端推测。
export function isDown(group: LineGroup): boolean {
  return !group.current?.expected;
}

/// 各供应商手上正在应答的请求数。
export function answeringCounts(active: ActiveRequest[]): Map<string, number> {
  const counts = new Map<string, number>();
  for (const request of active) {
    const id = request.current?.provider_id;
    if (id) counts.set(id, (counts.get(id) ?? 0) + 1);
  }
  return counts;
}

export type Message = [key: string, vars?: Record<string, string | number>];

export function parseConditions(raw: string | null): RoutingConditions | null {
  if (!raw) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    return parsed && typeof parsed === "object" ? parsed : null;
  } catch {
    return null;
  }
}

export function conditionMessages(raw: string | null): Message[] {
  const c = parseConditions(raw);
  if (!c) return [];
  const parts: Message[] = [];
  if (c.model_name_match?.length) {
    parts.push(["cond.model", { v: c.model_name_match.join(" / ") }]);
  }
  if (c.has_images != null) {
    parts.push([c.has_images ? "cond.images" : "cond.no_images"]);
  }
  if (c.has_tools != null) {
    parts.push([c.has_tools ? "cond.tools" : "cond.no_tools"]);
  }
  if (c.min_input_chars != null) {
    parts.push(["cond.min", { n: c.min_input_chars }]);
  }
  if (c.max_input_chars != null) {
    parts.push(["cond.max", { n: c.max_input_chars }]);
  }
  if (c.system_keywords?.length) {
    parts.push(["cond.system", { v: c.system_keywords.join(" / ") }]);
  }
  return parts;
}

export interface MemberView {
  member: LineMember;
  /// 现在手上有几个请求。
  answering: number;
  isPreferred: boolean;
  isExpected: boolean;
  /// 固定模式下首选以外、又没有分流条件的供应商不会被用到。
  isIdleByMode: boolean;
  backupRank: number;
  tone: Tone;
}

const MEMBER_TONE: Record<LineMember["state"], Tone> = {
  healthy: "neutral",
  unknown: "neutral",
  cooling_down: "warn",
  failing: "bad",
  missing_credential: "warn",
  disabled_in_line: "neutral",
  provider_disabled: "neutral",
  invalid_conditions: "bad",
};

export function memberViews(line: LineStatus): MemberView[] {
  const counts = answeringCounts(line.active);
  const isFixed = line.profile.mode === "manual";
  let backups = 0;
  return line.members.map((member) => {
    const answering = counts.get(member.provider_id) ?? 0;
    const isPreferred = member.provider_id === line.preferred_provider_id;
    const isConditional = member.routing_conditions !== null;
    const isExpected = member.provider_id === line.expected?.provider_id;
    if (!isPreferred && !isConditional) backups += 1;
    return {
      member,
      answering,
      isPreferred,
      isExpected,
      isIdleByMode:
        isFixed &&
        !isPreferred &&
        !isConditional &&
        !isExpected &&
        answering === 0,
      backupRank: backups,
      tone: answering > 0 ? "live" : MEMBER_TONE[member.state],
    };
  });
}

/// 供应商下面那行小字。优先说异常，其次说角色。
export function memberMessage(
  view: MemberView,
  line: LineStatus,
  describe: {
    failure: (kind: FailureKind) => string;
    until: (iso: string) => string | null;
    conditions: (raw: string) => string;
  }
): Message {
  const { member } = view;
  if (view.answering > 0) return ["lines.member.active"];
  const until = member.cooldown_until
    ? describe.until(member.cooldown_until)
    : null;
  if (member.state === "cooling_down" && until) {
    return ["lines.member.cooling", { time: until }];
  }
  if (member.state === "failing" && member.last_failure) {
    return [
      "lines.member.failing",
      { why: describe.failure(member.last_failure.kind) },
    ];
  }
  if (
    member.state === "missing_credential" ||
    member.state === "disabled_in_line" ||
    member.state === "provider_disabled" ||
    member.state === "invalid_conditions"
  ) {
    return [`lines.member.${member.state}`];
  }
  if (member.routing_conditions) {
    return [
      "lines.member.only",
      { what: describe.conditions(member.routing_conditions) },
    ];
  }
  if (view.isPreferred) return ["lines.member.preferred"];
  if (view.isExpected) return ["lines.member.expected"];
  if (view.isIdleByMode) return ["lines.member.off_fixed"];
  if (line.preferred_provider_id === null) return ["lines.member.candidate"];
  return ["lines.member.backup", { n: view.backupRank }];
}

/// 线路此刻在做什么。没有进行中的请求就是空闲，绝不把「预计」说成「正在」。
export function nowMessage(line: LineStatus): { tone: Tone; message: Message } {
  const switching = line.active.find((r) => r.phase === "switching");
  if (switching) {
    const from =
      switching.abandoned[switching.abandoned.length - 1]?.attempt
        .provider_name;
    const to = switching.current?.provider_name;
    if (from && to) {
      return {
        tone: "warn",
        message: ["lines.now.switching", { from, to }],
      };
    }
  }
  const answering = line.active.filter((r) => r.current);
  if (answering.length > 0) {
    const names = new Set(answering.map((r) => r.current?.provider_name ?? ""));
    const provider = [...names].join("、");
    return {
      tone: "live",
      message:
        answering.length === 1
          ? ["lines.now.active", { provider }]
          : ["lines.now.active_many", { provider, n: answering.length }],
    };
  }
  if (line.active.length > 0) {
    return { tone: "live", message: ["lines.now.selecting"] };
  }
  return { tone: "neutral", message: ["lines.now.idle"] };
}
