import { Fragment, useEffect, useState } from "react";
import {
  Activity,
  ArrowRight,
  Copy,
  Ellipsis,
  Info,
  RefreshCw,
  Route as RouteIcon,
  X,
} from "lucide-react";
import { getVersion } from "@tauri-apps/api/app";
import { useNavigate } from "react-router-dom";
import * as api from "@/lib/api";
import {
  Button,
  Dialog,
  Dot,
  IconButton,
  LoadFailed,
  Loading,
  Menu,
  MenuItem,
  Notice,
  Tag,
  TONE_TEXT,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { buildReproPackage } from "@/lib/requestLogDebug";
import { cn, formatTimestamp } from "@/lib/utils";
import { useGatewayStatus } from "@/store/global";
import type { RequestLogDetail, RequestTrace } from "@/lib/bindings";
import { AttemptList, InternalCalls } from "./AttemptList";
import { ContentDialog } from "./ContentDialog";
import { ConversationDialog } from "./ConversationDialog";
import { CostSection } from "./CostSection";
import { RoutingSection } from "./RoutingSection";
import {
  buildCurl,
  OUTCOME_TONE,
  prettyJson,
  shortId,
  totalTokens,
} from "./model";
import { useCopy } from "./useCopy";

type Tab = "trace" | "diff" | "response";

const TABS: readonly [Tab, string][] = [
  ["trace", "req.tab.trace"],
  ["diff", "req.tab.diff"],
  ["response", "req.tab.response"],
];

const PROTOCOL_OF_ROUTE: Record<string, string> = {
  "/v1/responses": "openai_responses",
  "/v1/messages": "anthropic_messages",
  "/v1/chat/completions": "openai_chat_completions",
};

interface RequestDetailProps {
  requestId: string;
  /// 列表里这一行的最新日志编号；变了说明又有一次尝试，跟着重读。
  revision: string | null;
  onClose: () => void;
  onFilterSession: (sessionId: string) => void;
}

/// 选中请求后在列表下方展开的详情。表格继续占着上半截，自己不遮住列表。
export function RequestDetail({
  requestId,
  revision,
  onClose,
  onFilterSession,
}: RequestDetailProps) {
  const { t, locale } = useI18n();
  const copy = useCopy();
  const [trace, setTrace] = useState<RequestTrace | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  const [tab, setTab] = useState<Tab>("trace");
  const [detail, setDetail] = useState<RequestLogDetail | null>(null);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [detailVersion, setDetailVersion] = useState(0);
  const [contentId, setContentId] = useState<string | null>(null);
  const [isChatOpen, setChatOpen] = useState(false);
  const [isVerifyOpen, setVerifyOpen] = useState(false);

  useEffect(() => {
    let isCurrent = true;
    setError(null);
    api
      .getRequestTrace(requestId)
      .then((value) => isCurrent && setTrace(value))
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [requestId, revision, version]);

  const summary = trace?.summary ?? null;
  const logId = summary?.log_id ?? null;
  const hasContent = summary !== null && summary.outcome !== "imported";

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      // 上面还有弹窗或菜单时，ESC 先归它们。
      if (document.querySelector('[role="dialog"], [role="menu"]')) return;
      onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  useEffect(() => {
    if (!logId || !hasContent) {
      setDetail(null);
      setDetailError(null);
      return;
    }
    let isCurrent = true;
    setDetail(null);
    setDetailError(null);
    api
      .getRequestLogDetail(logId)
      .then((value) => isCurrent && setDetail(value))
      .catch((reason: api.AppError) => {
        if (isCurrent) setDetailError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [logId, hasContent, detailVersion]);

  const retryDetail = () => setDetailVersion((value) => value + 1);
  const isImported = summary?.outcome === "imported";

  return (
    <section
      role="region"
      aria-label={t("req.detail")}
      className="absolute inset-y-0 right-0 z-30 flex w-[640px] max-w-full flex-col border-l border-border-strong bg-sheet shadow-pop animate-slide-in-right"
    >
      <div className="flex flex-none items-center gap-2.5 px-[26px] pb-[9px] pt-3.5">
        <span
          className="min-w-0 truncate font-mono text-xs text-text-secondary"
          title={
            summary
              ? `${requestId} · ${formatTimestamp(summary.timestamp, locale)}`
              : requestId
          }
        >
          {requestId}
        </span>
        {summary?.session_id && (
          <span
            className="flex-none font-mono text-xs text-text-secondary"
            title={summary.session_id}
          >
            {shortId(summary.session_id)}
          </span>
        )}
        {summary && <Tag>{summary.source}</Tag>}
        <div className="ml-auto flex flex-none items-center gap-1">
          <Button kind="ghost" onClick={() => void copy(requestId)}>
            <Copy className="h-4 w-4" aria-hidden="true" />
            {t("req.copy")}
          </Button>
          {trace && (
            <RequestMenu
              trace={trace}
              detail={detail}
              detailError={detailError}
            />
          )}
          <IconButton label={t("ui.close")} icon={X} onClick={onClose} />
        </div>
      </div>

      {trace ? (
        isImported ? (
          <div className="min-h-0 overflow-y-auto px-[26px] pb-3 pt-1">
            <div className="flex items-start gap-2.5 rounded-md bg-info-soft px-[15px] py-3 text-[13px] leading-[1.7] text-info">
              <Info className="mt-0.5 h-4 w-4 flex-none" aria-hidden="true" />
              <p>{t("req.imported_note")}</p>
            </div>
            <CostSection trace={trace} />
            {summary?.session_id && (
              <SessionSection
                sessionId={summary.session_id}
                onOpenChat={() => setChatOpen(true)}
                onFilterSession={onFilterSession}
              />
            )}
          </div>
        ) : (
          <>
            <div
              role="tablist"
              aria-label={t("req.tabs")}
              className="flex flex-none items-center px-[26px] py-2"
            >
              <div className="inline-flex gap-px rounded-md bg-hover p-0.5">
                {TABS.map(([key, label]) => (
                  <button
                    key={key}
                    type="button"
                    role="tab"
                    aria-selected={tab === key}
                    onClick={() => setTab(key)}
                    className={cn(
                      "h-7 rounded-[5px] px-2.5 text-xs",
                      tab === key
                        ? "bg-card font-semibold text-text-primary shadow-sm"
                        : "text-text-secondary hover:text-text-primary"
                    )}
                  >
                    {t(label)}
                  </button>
                ))}
              </div>
            </div>
            <div
              role="tabpanel"
              aria-label={t(`req.tab.${tab}`)}
              className="min-h-0 overflow-y-auto px-[26px]"
            >
              {error && (
                <div className="pt-3">
                  <Notice tone="warn">{t("req.stale", { error })}</Notice>
                </div>
              )}
              {tab === "trace" && (
                <TraceTab
                  trace={trace}
                  detail={detail}
                  detailError={detailError}
                  onRetryDetail={retryDetail}
                  onOpenContent={setContentId}
                  onFilterSession={onFilterSession}
                  onOpenChat={() => setChatOpen(true)}
                />
              )}
              {tab === "diff" && (
                <CompareTab
                  detail={detail}
                  error={detailError}
                  onRetry={retryDetail}
                />
              )}
              {tab === "response" && (
                <ResponseTab
                  detail={detail}
                  error={detailError}
                  onRetry={retryDetail}
                />
              )}
            </div>
            {tab === "trace" && (
              <TraceActions
                trace={trace}
                onVerify={() => setVerifyOpen(true)}
              />
            )}
          </>
        )
      ) : error ? (
        <div className="min-h-0 overflow-y-auto">
          <LoadFailed message={error} onRetry={() => setVersion(version + 1)} />
        </div>
      ) : (
        <div className="min-h-0 overflow-y-auto">
          <Loading className="px-[26px]" />
        </div>
      )}

      {contentId && (
        <ContentDialog logId={contentId} onClose={() => setContentId(null)} />
      )}
      {isChatOpen && summary?.session_id && (
        <ConversationDialog
          sessionId={summary.session_id}
          source={summary.source}
          onClose={() => setChatOpen(false)}
        />
      )}
      {isVerifyOpen && (
        <VerifyDialog
          trace={trace}
          locale={locale}
          onClose={() => setVerifyOpen(false)}
        />
      )}
    </section>
  );
}

function TraceTab({
  trace,
  detail,
  detailError,
  onRetryDetail,
  onOpenContent,
  onFilterSession,
  onOpenChat,
}: {
  trace: RequestTrace;
  detail: RequestLogDetail | null;
  detailError: string | null;
  onRetryDetail: () => void;
  onOpenContent: (logId: string) => void;
  onFilterSession: (sessionId: string) => void;
  onOpenChat: () => void;
}) {
  const { summary, attempts, internal_calls: internalCalls } = trace;
  return (
    <div className="flex flex-col gap-1 py-3">
      <Timeline trace={trace} />
      <OutcomeLine trace={trace} />
      <RoutingSection
        detail={detail}
        error={detailError}
        isFailed={summary.failure_kind !== null}
        onRetry={onRetryDetail}
      />
      <Verdict trace={trace} />
      {attempts.length > 0 && (
        <AttemptList attempts={attempts} onOpen={onOpenContent} />
      )}
      {internalCalls.length > 0 && (
        <InternalCalls calls={internalCalls} onOpen={onOpenContent} />
      )}
      <CostSection trace={trace} />
      {summary.session_id && (
        <SessionSection
          sessionId={summary.session_id}
          onOpenChat={onOpenChat}
          onFilterSession={onFilterSession}
        />
      )}
    </div>
  );
}

/// 原型里成功请求只说一句：耗时、tokens、结果。
function OutcomeLine({ trace }: { trace: RequestTrace }) {
  const { t } = useI18n();
  const { summary } = trace;
  const isDone = summary.outcome === "succeeded";
  const isSwitched = summary.outcome === "succeeded_after_switch";
  if (!isDone && !isSwitched) return null;
  const total = totalTokens(summary);
  const latency =
    summary.latency_ms === null || summary.latency_ms <= 0
      ? "—"
      : `${Math.round(summary.latency_ms).toLocaleString("en-US")} ms`;
  return (
    <p className="mt-1 flex flex-wrap gap-x-2 text-[13px] text-text-secondary">
      <span>
        {t("req.total_time")} {latency}
      </span>
      <span>·</span>
      <span>
        {t("req.tokens_n", {
          n: total === null ? "—" : total.toLocaleString("en-US"),
        })}
      </span>
      <span>·</span>
      <span>{t(isSwitched ? "req.switched_done" : "req.finished")}</span>
    </p>
  );
}

function Timeline({ trace }: { trace: RequestTrace }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { summary } = trace;
  const protocol = PROTOCOL_OF_ROUTE[summary.route ?? ""];
  const finalProvider =
    summary.provider ??
    (summary.outcome === "blocked" ? t("req.not_sent") : "—");
  const steps = [
    summary.client ?? "—",
    protocol ? t(`lines.proto.${protocol}`) : (summary.route ?? "—"),
    ...summary.abandoned_providers.map((name) => {
      const attempt = trace.attempts.find(
        (item) => item.provider === name && item.failure_kind
      );
      return attempt?.failure_kind
        ? `${name} · ${t(`fail.${attempt.failure_kind}`)}`
        : name;
    }),
  ];
  const status =
    summary.status_code !== null
      ? String(summary.status_code)
      : t(`req.outcome.${summary.outcome}`);
  const tone = OUTCOME_TONE[summary.outcome];
  return (
    <div className="my-[19px] flex flex-wrap items-center gap-4 text-[13px]">
      {steps.map((step, index) => (
        <Fragment key={`${index}-${step}`}>
          {index > 0 && (
            <ArrowRight
              className="h-[15px] w-[15px] flex-none text-text-muted"
              aria-hidden="true"
            />
          )}
          <span className="font-medium [overflow-wrap:anywhere]">{step}</span>
        </Fragment>
      ))}
      <ArrowRight
        className="h-[15px] w-[15px] flex-none text-text-muted"
        aria-hidden="true"
      />
      {summary.provider_id ? (
        <button
          type="button"
          className="font-medium hover:underline"
          onClick={() =>
            navigate(
              `/providers?id=${encodeURIComponent(summary.provider_id ?? "")}`
            )
          }
        >
          {finalProvider}
        </button>
      ) : (
        <span className="font-medium [overflow-wrap:anywhere]">
          {finalProvider}
        </span>
      )}
      <ArrowRight
        className="h-[15px] w-[15px] flex-none text-text-muted"
        aria-hidden="true"
      />
      <span className={cn("font-semibold", TONE_TEXT[tone])}>{status}</span>
    </div>
  );
}

/// 自己取消的不用处理，原因不明的不乱猜。
const NO_ADVICE: ReadonlySet<string> = new Set(["cancelled", "other"]);

/// 一句话说清结果；失败时带上供应商的原话。
function Verdict({ trace }: { trace: RequestTrace }) {
  const { t } = useI18n();
  const { summary } = trace;
  const hasProblem = summary.failure_kind !== null || summary.error_message;
  const hasSwitched = summary.outcome === "succeeded_after_switch";
  if (!hasProblem && !hasSwitched) return null;
  const tone = OUTCOME_TONE[summary.outcome];
  const headline = hasSwitched
    ? t("req.switched_note", {
        from: summary.abandoned_providers.join(t("prov.list_join")),
        to: summary.provider ?? "—",
      })
    : summary.failure_kind
      ? t(`fail.${summary.failure_kind}`)
      : t("req.outcome.unknown");
  return (
    <div className="flex flex-col gap-1 border-l-2 border-border-strong py-1 pl-3">
      <p
        className={cn(
          "flex items-center gap-2 text-[13px] font-medium",
          TONE_TEXT[tone]
        )}
      >
        <Dot tone={tone} />
        {headline}
      </p>
      {summary.error_message && (
        <p className="text-xs text-text-secondary [overflow-wrap:anywhere]">
          {summary.error_message}
        </p>
      )}
      {summary.failure_kind &&
        !hasSwitched &&
        !NO_ADVICE.has(summary.failure_kind) && (
          <p className="text-xs text-text-secondary">
            {t(`advice.${summary.failure_kind}`)}
          </p>
        )}
    </div>
  );
}

function SessionSection({
  sessionId,
  onOpenChat,
  onFilterSession,
}: {
  sessionId: string;
  onOpenChat: () => void;
  onFilterSession: (sessionId: string) => void;
}) {
  const { t } = useI18n();
  const copy = useCopy();
  return (
    <section className="flex flex-col gap-2 border-t border-border py-3">
      <h3 className="text-[15px] font-semibold">{t("req.session")}</h3>
      <button
        type="button"
        title={sessionId}
        aria-label={t("req.session_copy")}
        className="self-start font-mono text-xs text-text-secondary"
        onClick={() => void copy(sessionId)}
      >
        {shortId(sessionId)}
      </button>
      <div className="flex flex-wrap gap-2">
        <Button onClick={onOpenChat}>{t("req.session_read")}</Button>
        <Button onClick={() => onFilterSession(sessionId)}>
          {t("req.session_requests")}
        </Button>
      </div>
    </section>
  );
}

function TraceActions({
  trace,
  onVerify,
}: {
  trace: RequestTrace;
  onVerify: () => void;
}) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const protocol = PROTOCOL_OF_ROUTE[trace.summary.route ?? ""];
  return (
    <div className="flex flex-none flex-wrap items-center justify-end gap-2 border-t border-border px-[26px] py-2">
      <Button onClick={() => navigate(protocol ? `/?line=${protocol}` : "/")}>
        <RouteIcon className="h-4 w-4" aria-hidden="true" />
        {t("req.action.check_path")}
      </Button>
      {trace.summary.outcome === "failed" && (
        <Button onClick={onVerify}>
          <RefreshCw className="h-4 w-4" aria-hidden="true" />
          {t("req.action.verify")}
        </Button>
      )}
      <Button onClick={() => navigate("/diagnostics")}>
        <Activity className="h-4 w-4" aria-hidden="true" />
        {t("req.self_check")}
      </Button>
    </div>
  );
}

function CompareTab({
  detail,
  error,
  onRetry,
}: {
  detail: RequestLogDetail | null;
  error: string | null;
  onRetry: () => void;
}) {
  const { t } = useI18n();
  if (error) {
    return (
      <LoadFailed
        message={t("req.detail_failed", { error })}
        onRetry={onRetry}
      />
    );
  }
  if (!detail) return <Loading className="px-0 py-3" />;
  return (
    <div className="grid gap-4 py-3 md:grid-cols-2">
      <TextBlock title={t("req.diff.client")} text={detail.raw_request} />
      <TextBlock
        title={t("req.diff.upstream")}
        text={detail.converted_request}
      />
    </div>
  );
}

function ResponseTab({
  detail,
  error,
  onRetry,
}: {
  detail: RequestLogDetail | null;
  error: string | null;
  onRetry: () => void;
}) {
  const { t, locale } = useI18n();
  if (error) {
    return (
      <LoadFailed
        message={t("req.detail_failed", { error })}
        onRetry={onRetry}
      />
    );
  }
  if (!detail) return <Loading className="px-0 py-3" />;
  const raw = detail.raw_response;
  const converted = detail.converted_response;
  const isBad = (detail.status_code ?? 0) >= 400;
  const total = totalTokens(detail);
  const summary = isBad
    ? (detail.error_message ?? t("req.outcome.failed"))
    : `usage.total_tokens = ${
        total === null
          ? "—"
          : new Intl.NumberFormat(locale === "zh" ? "zh-CN" : "en-US").format(
              total
            )
      }`;
  return (
    <div className="flex flex-col gap-3 py-3">
      <pre className="max-h-[24vh] overflow-auto whitespace-pre-wrap rounded-md bg-bg px-4 py-3.5 font-mono text-xs text-text-primary [overflow-wrap:anywhere]">
        {`HTTP ${detail.status_code ?? "—"}\n${summary}`}
      </pre>
      {(raw || converted) && (
        <div className="grid gap-4 md:grid-cols-2">
          <TextBlock title={t("req.side.response.raw")} text={raw} />
          <TextBlock
            title={t("req.side.response.converted")}
            text={converted}
          />
        </div>
      )}
    </div>
  );
}

function TextBlock({ title, text }: { title: string; text: string | null }) {
  const { t } = useI18n();
  return (
    <section className="flex min-w-0 flex-col gap-2" aria-label={title}>
      <h3 className="text-xs text-text-primary">{title}</h3>
      {text ? (
        <pre className="max-h-[32vh] overflow-auto whitespace-pre-wrap rounded-md bg-bg px-4 py-3.5 font-mono text-xs [overflow-wrap:anywhere]">
          {prettyJson(text)}
        </pre>
      ) : (
        <p className="text-xs text-text-muted">{t("req.content_none")}</p>
      )}
    </section>
  );
}

function RequestMenu({
  trace,
  detail,
  detailError,
}: {
  trace: RequestTrace;
  detail: RequestLogDetail | null;
  detailError: string | null;
}) {
  const { t } = useI18n();
  const copy = useCopy();
  const gateway = useGatewayStatus((s) => s.value);
  const curl =
    detail && gateway
      ? buildCurl(detail.route, detail.raw_request, gateway)
      : null;

  const copyPackage = async (withBodies: boolean) => {
    if (!detail) return;
    const appVersion = await getVersion().catch(() => "unknown");
    const text = buildReproPackage({
      ...detail,
      attempts: trace.attempts,
      app_version: appVersion,
      include_bodies: withBodies,
    });
    if (!(await copy(text))) download(text, trace.summary.request_id);
  };

  return (
    <Menu
      label={t("ui.more")}
      width={264}
      trigger={(props) => (
        <IconButton label={t("ui.more")} icon={Ellipsis} {...props} />
      )}
    >
      {(close) => {
        const run = (action: () => void) => () => {
          close();
          action();
        };
        return (
          <>
            <MenuItem onClick={run(() => void copy(trace.summary.request_id))}>
              {t("req.copy_id")}
            </MenuItem>
            <MenuItem
              disabled={!curl}
              onClick={run(() => curl && void copy(curl))}
            >
              <span>
                {t("req.copy_curl")}
                <span className="block text-xs text-text-muted">
                  {t(
                    detail && !curl ? "req.curl_missing" : "req.copy_curl_note"
                  )}
                </span>
              </span>
            </MenuItem>
            <MenuItem
              disabled={!detail}
              onClick={run(() => void copyPackage(true))}
            >
              <span>
                {t("req.copy_package")}
                <span className="block text-xs text-text-muted">
                  {t("req.copy_package_note")}
                </span>
              </span>
            </MenuItem>
            <MenuItem
              disabled={!detail}
              onClick={run(() => void copyPackage(false))}
            >
              {t("req.copy_package_bare")}
            </MenuItem>
            {detailError && (
              <p role="alert" className="px-2.5 py-1.5 text-xs text-error">
                {t("req.detail_failed", { error: detailError })}
              </p>
            )}
          </>
        );
      }}
    </Menu>
  );
}

function VerifyDialog({
  trace,
  locale,
  onClose,
}: {
  trace: RequestTrace | null;
  locale: string;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const copy = useCopy();
  const summary = trace?.summary;
  const repro = JSON.stringify(
    {
      request_id: summary?.request_id ?? "—",
      time: summary ? formatTimestamp(summary.timestamp, locale) : "—",
      client: summary?.client ?? null,
      model: summary?.model ?? null,
      status: summary?.status_code ?? null,
      outcome: summary?.outcome ?? null,
    },
    null,
    2
  );
  return (
    <Dialog
      open
      title={t("req.verify.title")}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t("ui.close")}</Button>
          <Button kind="primary" onClick={() => void copy(repro)}>
            {t("req.copy")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">{t("req.verify.note")}</p>
      <pre className="whitespace-pre-wrap rounded-md bg-hover p-3 font-mono text-xs">
        {repro}
      </pre>
    </Dialog>
  );
}

function download(text: string, requestId: string) {
  const url = URL.createObjectURL(
    new Blob([text], { type: "application/json" })
  );
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = `muxlayer-${requestId}.json`;
  anchor.click();
  URL.revokeObjectURL(url);
}
