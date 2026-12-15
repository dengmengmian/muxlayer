import type {
  CostBasis,
  FailureKind,
  RequestOutcome,
  RequestPage,
  RequestQuery,
  RequestSummary,
} from "@/lib/bindings";
import type { Tone } from "@/components/ui";
import type { Client } from "@/store/clients";
import { redactSecrets } from "@/lib/requestLogDebug";

export const PAGE_SIZE = 100;
const DAY_MS = 24 * 60 * 60 * 1000;

export const RANGES = ["today", "24h", "7d", "30d"] as const;
export type Range = (typeof RANGES)[number];
const RANGE_DAYS: Record<Exclude<Range, "today">, number> = {
  "24h": 1,
  "7d": 7,
  "30d": 30,
};

export const OUTCOMES = [
  "succeeded",
  "succeeded_after_switch",
  "failed",
  "cancelled",
  "blocked",
] as const satisfies readonly RequestOutcome[];

export const FAILURE_KINDS = [
  "auth",
  "quota",
  "rate_limited",
  "timeout",
  "network",
  "server",
  "invalid_request",
  "missing_credential",
  "no_route",
  "budget",
  "cancelled",
  "other",
] as const satisfies readonly FailureKind[];

export const SOURCES = [
  "gateway",
  "imported",
  "claude_session",
  "codex_session",
  "gemini_session",
] as const;

export const OUTCOME_TONE: Record<RequestOutcome, Tone> = {
  succeeded: "live",
  succeeded_after_switch: "warn",
  failed: "bad",
  blocked: "bad",
  cancelled: "neutral",
  imported: "neutral",
  unknown: "neutral",
};

/// 网址参数名就是筛选项的名字，所以链接可以直接分享、刷新后也还在。
export const FILTER_KEYS = [
  "q",
  "range",
  "outcome",
  "kind",
  "provider",
  "model",
  "client",
  "line",
  "source",
  "session",
] as const;
export type FilterKey = (typeof FILTER_KEYS)[number];
export type Filters = Record<FilterKey, string>;

const ALLOWED: Partial<Record<FilterKey, readonly string[]>> = {
  range: RANGES,
  outcome: OUTCOMES,
  kind: FAILURE_KINDS,
};

/// 认不出的取值当作没筛选，免得一个写错的链接让列表莫名其妙变空。
export function readFilters(params: URLSearchParams): Filters {
  const entries = FILTER_KEYS.map((key) => {
    const value = params.get(key)?.trim() ?? "";
    const allowed = ALLOWED[key];
    return [key, allowed && !allowed.includes(value) ? "" : value];
  });
  return Object.fromEntries(entries) as Filters;
}

export function readPage(params: URLSearchParams): number {
  const page = Number(params.get("page"));
  return Number.isInteger(page) && page > 1 ? page : 1;
}

export const hasFilters = (filters: Filters) =>
  FILTER_KEYS.some((key) => filters[key] !== "");

/// 记录里存的是工具的显示名，网址里用的是固定编号。认不出的编号按原文查。
export function clientNameOf(value: string, clients: Client[] | null): string {
  return (
    clients?.find((client) => client.entry.id === value)?.entry.display_name ??
    value
  );
}

/// 反过来：统计表里只有显示名，链接里要用编号。
export function clientIdOf(name: string, clients: Client[] | null): string {
  return (
    clients?.find((client) => client.entry.display_name === name)?.entry.id ??
    name
  );
}

/// 「今天」从本机零点算起，其余是往前推的整段时间。
export function rangeStart(range: string, now: Date): string | null {
  if (range === "today") {
    return new Date(
      now.getFullYear(),
      now.getMonth(),
      now.getDate()
    ).toISOString();
  }
  const days = RANGE_DAYS[range as keyof typeof RANGE_DAYS];
  return days ? new Date(now.getTime() - days * DAY_MS).toISOString() : null;
}

export function toQuery(
  filters: Filters,
  page: number,
  clients: Client[] | null,
  now: Date
): RequestQuery {
  const orNull = (value: string) => value || null;
  return {
    from: rangeStart(filters.range, now),
    to: null,
    client: orNull(clientNameOf(filters.client, clients)),
    provider: orNull(filters.provider),
    model: orNull(filters.model),
    route: null,
    route_profile_id: orNull(filters.line),
    outcome: orNull(filters.outcome) as RequestOutcome | null,
    failure_kind: orNull(filters.kind) as FailureKind | null,
    keyword: orNull(filters.q),
    source: orNull(filters.source),
    session_id: orNull(filters.session),
    limit: PAGE_SIZE,
    offset: (page - 1) * PAGE_SIZE,
  };
}

export interface HeldPage {
  shown: RequestPage;
  /// 已经到了、但为了不打断正在看的人而没插进列表的条数。
  waiting: number;
}

/// 正在看列表时来了新数据：原有的行就地更新，新行只计数，不挪动位置。
export function mergeWhileReading(
  shown: RequestPage,
  next: RequestPage
): HeldPage {
  const latest = new Map(next.items.map((item) => [item.request_id, item]));
  return {
    shown: {
      items: shown.items.map((item) => latest.get(item.request_id) ?? item),
      total: shown.total,
    },
    waiting: Math.max(0, next.total - shown.total),
  };
}

export const totalTokens = (
  row: Pick<RequestSummary, "input_tokens" | "output_tokens">
): number | null =>
  row.input_tokens === null && row.output_tokens === null
    ? null
    : (row.input_tokens ?? 0) + (row.output_tokens ?? 0);

const THOUSAND = 1_000;
const MILLION = 1_000_000;

/// null 是供应商没报告，和 0 不是一回事。
export function tokenText(value: number | null): string {
  if (value === null) return "—";
  if (value < THOUSAND) return String(value);
  if (value < MILLION) return `${(value / THOUSAND).toFixed(1)}K`;
  return `${(value / MILLION).toFixed(1)}M`;
}

function parseObject(raw: string | null): Record<string, unknown> | null {
  if (!raw) return null;
  try {
    const value: unknown = JSON.parse(raw);
    return value && typeof value === "object" && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

export const readCostBasis = (raw: string | null): CostBasis | null =>
  parseObject(raw) as CostBasis | null;

export interface RouteTrace {
  route_decision?: {
    profile_name?: string;
    mode?: string;
    selected_provider_name?: string;
    selected_model?: string;
    matched_conditions?: Record<string, unknown> | null;
    candidates?: {
      provider_name?: string;
      model?: string | null;
      skip_reasons?: string[];
    }[];
  };
  error_mapper?: { upstream_code?: string | null; mapped_code?: string };
  circuit_breaker?: { observed_state?: string; transition?: string | null };
  degradation?: { requested_model?: string; picked?: string | null };
}

export const readRouteTrace = (raw: string | null): RouteTrace | null =>
  parseObject(raw) as RouteTrace | null;

export function prettyJson(raw: string): string {
  try {
    return JSON.stringify(JSON.parse(raw), null, 2);
  } catch {
    return raw;
  }
}

const LOCAL_TOKEN_PLACEHOLDER = "YOUR_LOCAL_TOKEN";
const quoteForShell = (text: string) => `'${text.replace(/'/g, "'\\''")}'`;

/// 生成一条发给本机网关的命令。令牌用占位符，内容里的密钥也会遮住。
/// 内容不完整（例如被截断）时返回 null，免得复制出一条跑不通的命令。
export function buildCurl(
  route: string | null,
  rawRequest: string | null,
  gateway: { host: string; port: number }
): string | null {
  if (!route?.startsWith("/") || !parseObject(rawRequest)) return null;
  const host = gateway.host === "0.0.0.0" ? "127.0.0.1" : gateway.host;
  return [
    `curl ${quoteForShell(`http://${host}:${gateway.port}${route}`)}`,
    `-H 'Content-Type: application/json'`,
    `-H 'Authorization: Bearer ${LOCAL_TOKEN_PLACEHOLDER}'`,
    `--data-raw ${quoteForShell(redactSecrets(rawRequest ?? ""))}`,
  ].join(" \\\n  ");
}

/// 在终端继续这段对话的命令。经网关的请求没有本地会话文件，返回 null。
export function resumeCommand(
  sessionId: string,
  source: string
): string | null {
  if (source === "codex_session") return `codex resume ${sessionId}`;
  if (source === "gateway") return null;
  return `claude --resume ${sessionId}`;
}

export type MessageKind = "chat" | "tool_call" | "tool_result";

export function messageKind(text: string): MessageKind {
  const trimmed = text.trim();
  if (/^\[Tool:\s*.+\]$/.test(trimmed)) return "tool_call";
  if (/^\[Tool result\]/.test(trimmed)) return "tool_result";
  return "chat";
}

export const shortId = (id: string) =>
  id.length <= 18 ? id : `${id.slice(0, 8)}…${id.slice(-6)}`;
