import { useEffect, useRef, useState } from "react";
import { Ellipsis } from "lucide-react";
import { getVersion } from "@tauri-apps/api/app";
import { useNavigate } from "react-router-dom";
import * as api from "@/lib/api";
import {
  Button,
  IconButton,
  Inspector,
  InspectorSection,
  LoadFailed,
  Loading,
  Menu,
  MenuItem,
  Notice,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { buildReproPackage } from "@/lib/requestLogDebug";
import { formatOptionalLatency, formatTimestamp } from "@/lib/utils";
import { useGatewayStatus, useRouteProfiles } from "@/store/global";
import { useLineText } from "../lines/useLineText";
import type {
  FailureKind,
  RequestLogDetail,
  RequestTrace,
} from "@/lib/bindings";
import { AttemptList, InternalCalls } from "./AttemptList";
import { ContentDialog } from "./ContentDialog";
import { ConversationDialog } from "./ConversationDialog";
import { CostSection } from "./CostSection";
import { RoutingSection } from "./RoutingSection";
import { buildCurl, OUTCOME_TONE, shortId } from "./model";
import { useCopy } from "./useCopy";

interface RequestInspectorProps {
  requestId: string;
  /// 列表里这一行的最新日志编号；变了说明又有一次尝试，跟着重读。
  revision: string | null;
  onClose: () => void;
  onFilterSession: (sessionId: string) => void;
}

export function RequestInspector({
  requestId,
  revision,
  onClose,
  onFilterSession,
}: RequestInspectorProps) {
  const { t, locale } = useI18n();
  const [trace, setTrace] = useState<RequestTrace | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);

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

  if (!trace) {
    return (
      <Inspector title={t("req.detail")} onClose={onClose}>
        {error ? (
          <LoadFailed message={error} onRetry={() => setVersion(version + 1)} />
        ) : (
          <Loading />
        )}
      </Inspector>
    );
  }
  const { summary } = trace;
  return (
    <Inspector
      title={t(`req.outcome.${summary.outcome}`)}
      subtitle={formatTimestamp(summary.timestamp, locale)}
      onClose={onClose}
      actions={<RequestMenu trace={trace} />}
    >
      {error && (
        <div className="px-5 pb-3">
          <Notice tone="warn">{t("req.stale", { error })}</Notice>
        </div>
      )}
      <Verdict trace={trace} />
      <Overview trace={trace} />
      <TraceBody trace={trace} onFilterSession={onFilterSession} />
    </Inspector>
  );
}

/// 自己取消的不用处理，原因不明的不乱猜。
const NO_ADVICE: ReadonlySet<FailureKind> = new Set(["cancelled", "other"]);

/// 一句话说清结果；失败时带上供应商的原话。
function Verdict({ trace }: { trace: RequestTrace }) {
  const { t } = useI18n();
  const { summary } = trace;
  const isImported = summary.outcome === "imported";
  const hasProblem = summary.failure_kind !== null || summary.error_message;
  const hasSwitched = summary.outcome === "succeeded_after_switch";
  if (!isImported && !hasProblem && !hasSwitched) return null;
  const tone = OUTCOME_TONE[summary.outcome];
  return (
    <div className="px-5 pb-3.5">
      <Notice tone={tone === "live" ? "neutral" : tone}>
        {isImported && <p>{t("req.imported_note")}</p>}
        {hasSwitched && (
          <p>
            {t("req.switched_note", {
              from: summary.abandoned_providers.join(t("prov.list_join")),
              to: summary.provider ?? "—",
            })}
          </p>
        )}
        {summary.failure_kind && !hasSwitched && (
          <p>{t(`fail.${summary.failure_kind}`)}</p>
        )}
        {summary.error_message && (
          <p className="text-xs">{summary.error_message}</p>
        )}
        {summary.failure_kind &&
          !hasSwitched &&
          !NO_ADVICE.has(summary.failure_kind) && (
            <p>{t(`advice.${summary.failure_kind}`)}</p>
          )}
      </Notice>
    </div>
  );
}

function Overview({ trace }: { trace: RequestTrace }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { lineName } = useLineText();
  const profiles = useRouteProfiles((s) => s.items);
  const { summary } = trace;
  const profile = profiles.find((item) => item.id === summary.route_profile_id);
  const line = profile
    ? `${lineName(profile.input_protocol)} · ${profile.name}`
    : summary.route;
  return (
    <InspectorSection>
      <dl className="grid grid-cols-[84px_minmax(0,1fr)] gap-x-3 gap-y-1.5 [overflow-wrap:anywhere]">
        <Fact name={t("req.col.provider")}>
          {summary.provider_id ? (
            <button
              type="button"
              className="link text-left"
              onClick={() => navigate(`/providers?id=${summary.provider_id}`)}
            >
              {summary.provider}
            </button>
          ) : (
            (summary.provider ?? "—")
          )}
        </Fact>
        <Fact name={t("req.col.model")}>{summary.model ?? "—"}</Fact>
        <Fact name={t("req.col.client")}>{summary.client ?? "—"}</Fact>
        <Fact name={t("req.line")}>{line ?? "—"}</Fact>
        <Fact name={t("req.total_time")}>
          {formatOptionalLatency(summary.latency_ms)}
        </Fact>
        <Fact name={t("req.id")}>
          <span className="font-mono text-xs">{summary.request_id}</span>
        </Fact>
      </dl>
    </InspectorSection>
  );
}

function Fact({ name, children }: { name: string; children: React.ReactNode }) {
  return (
    <>
      <dt className="text-text-muted">{name}</dt>
      <dd>{children}</dd>
    </>
  );
}

function TraceBody({
  trace,
  onFilterSession,
}: {
  trace: RequestTrace;
  onFilterSession: (sessionId: string) => void;
}) {
  const { t } = useI18n();
  const copy = useCopy();
  const [contentId, setContentId] = useState<string | null>(null);
  const [isChatOpen, setChatOpen] = useState(false);
  const { summary, attempts, internal_calls: internalCalls } = trace;
  const sessionId = summary.session_id;
  const hasContent = summary.outcome !== "imported";
  return (
    <>
      {attempts.length > 0 && hasContent && (
        <AttemptList attempts={attempts} onOpen={setContentId} />
      )}
      {internalCalls.length > 0 && (
        <InternalCalls calls={internalCalls} onOpen={setContentId} />
      )}
      <CostSection trace={trace} />
      {hasContent && (
        <RoutingSection
          logId={summary.log_id}
          isFailed={summary.failure_kind !== null}
        />
      )}
      {sessionId && (
        <InspectorSection title={t("req.session")}>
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
            <Button onClick={() => setChatOpen(true)}>
              {t("req.session_read")}
            </Button>
            <Button onClick={() => onFilterSession(sessionId)}>
              {t("req.session_requests")}
            </Button>
          </div>
        </InspectorSection>
      )}
      {contentId && (
        <ContentDialog logId={contentId} onClose={() => setContentId(null)} />
      )}
      {isChatOpen && sessionId && (
        <ConversationDialog
          sessionId={sessionId}
          source={summary.source}
          onClose={() => setChatOpen(false)}
        />
      )}
    </>
  );
}

function RequestMenu({ trace }: { trace: RequestTrace }) {
  const { t } = useI18n();
  const copy = useCopy();
  const gateway = useGatewayStatus((s) => s.value);
  const [detail, setDetail] = useState<RequestLogDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const loadedId = useRef<string | null>(null);
  const logId = trace.summary.log_id;

  // 菜单打开时就把内容读好：剪贴板只认紧跟点击的写入，点完再读会被拒绝。
  const prepare = async () => {
    if (loadedId.current === logId) return;
    loadedId.current = logId;
    setDetail(null);
    setError(null);
    try {
      const value = await api.getRequestLogDetail(logId);
      if (loadedId.current === logId) setDetail(value);
    } catch (reason) {
      if (loadedId.current !== logId) return;
      loadedId.current = null;
      setError((reason as api.AppError).message);
    }
  };

  const copyPackage = async (hasBodies: boolean) => {
    if (!detail) return;
    const appVersion = await getVersion().catch(() => "unknown");
    const text = buildReproPackage({
      ...detail,
      attempts: trace.attempts,
      app_version: appVersion,
      include_bodies: hasBodies,
    });
    if (!(await copy(text))) download(text, trace.summary.request_id);
  };
  const curl =
    detail && gateway
      ? buildCurl(detail.route, detail.raw_request, gateway)
      : null;

  return (
    <Menu
      label={t("ui.more")}
      width={264}
      trigger={(props) => (
        <IconButton
          label={t("ui.more")}
          icon={Ellipsis}
          {...props}
          onClick={() => {
            void prepare();
            props.onClick();
          }}
        />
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
            {error && (
              <p role="alert" className="px-2.5 py-1.5 text-xs text-error">
                {error}
              </p>
            )}
          </>
        );
      }}
    </Menu>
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
