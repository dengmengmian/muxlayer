import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import { InspectorSection } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { extractLastSseEvent } from "@/lib/lastSseEvent";
import type { RequestLogDetail } from "@/lib/bindings";
import { useLineText } from "../lines/useLineText";
import { readRouteTrace, type RouteTrace } from "./model";

const SKIP_REASONS = [
  "disabled",
  "runtime_unavailable",
  "cooldown",
  "unsupported_vision",
];
const MODES = ["manual", "failover"];

/// 网关当时为什么选这家：方案、条件、每个候选被跳过的原因。
export function RoutingSection({
  logId,
  isFailed,
}: {
  logId: string;
  isFailed: boolean;
}) {
  const { t } = useI18n();
  const [detail, setDetail] = useState<RequestLogDetail | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let isCurrent = true;
    setDetail(null);
    setError(null);
    api
      .getRequestLogDetail(logId)
      .then((value) => isCurrent && setDetail(value))
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [logId]);

  if (error) {
    return (
      <InspectorSection title={t("req.routing")}>
        <p role="alert" className="text-error [overflow-wrap:anywhere]">
          {error}
        </p>
      </InspectorSection>
    );
  }
  const trace = readRouteTrace(detail?.trace_json ?? null);
  const lastEvent =
    detail && isFailed
      ? extractLastSseEvent(detail.sse_events).eventType
      : null;
  if (!trace?.route_decision && !lastEvent && !hasAdjustments(trace)) {
    return null;
  }
  return (
    <InspectorSection title={t("req.routing")}>
      {trace?.route_decision && <Decision decision={trace.route_decision} />}
      {trace && <Adjustments trace={trace} />}
      {lastEvent && (
        <p className="text-xs text-text-secondary">
          {t("req.last_event", { event: lastEvent })}
        </p>
      )}
    </InspectorSection>
  );
}

const hasAdjustments = (trace: RouteTrace | null) =>
  Boolean(trace?.degradation || trace?.error_mapper || trace?.circuit_breaker);

function Decision({
  decision,
}: {
  decision: NonNullable<RouteTrace["route_decision"]>;
}) {
  const { t } = useI18n();
  const { conditions } = useLineText();
  const matched = decision.matched_conditions;
  const matchedText =
    matched && Object.keys(matched).length > 0
      ? conditions(JSON.stringify(matched))
      : "";
  const mode = decision.mode ?? "";
  return (
    <>
      <p>
        {t("req.routing_plan", {
          plan: decision.profile_name ?? "—",
          mode: MODES.includes(mode) ? t(`req.mode.${mode}`) : mode || "—",
        })}
      </p>
      {matchedText && (
        <p className="text-xs text-text-secondary">
          {t("req.routing_matched", { what: matchedText })}
        </p>
      )}
      {decision.candidates && decision.candidates.length > 0 && (
        <ul className="text-xs">
          {decision.candidates.map((candidate, index) => {
            const isPicked =
              candidate.provider_name === decision.selected_provider_name;
            const skipped = candidate.skip_reasons ?? [];
            return (
              <li
                key={`${candidate.provider_name}-${index}`}
                className="flex gap-2 border-t border-border py-1"
              >
                <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                  {candidate.provider_name ?? "—"}
                </span>
                <span className="text-text-muted">
                  {skipped.length > 0
                    ? skipped
                        .map((reason) =>
                          SKIP_REASONS.includes(reason)
                            ? t(`req.skip.${reason}`)
                            : reason
                        )
                        .join(t("prov.list_join"))
                    : t(isPicked ? "req.picked" : "req.not_needed")}
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </>
  );
}

function Adjustments({ trace }: { trace: RouteTrace }) {
  const { t } = useI18n();
  const { degradation, error_mapper: mapper, circuit_breaker: breaker } = trace;
  return (
    <div className="text-xs text-text-secondary [overflow-wrap:anywhere]">
      {degradation && (
        <p>
          {t("req.degraded", {
            from: degradation.requested_model ?? "—",
            to: degradation.picked ?? "—",
          })}
        </p>
      )}
      {mapper && (
        <p>
          {t("req.error_mapped", {
            from: mapper.upstream_code ?? "—",
            to: mapper.mapped_code ?? "—",
          })}
        </p>
      )}
      {breaker && (
        <p>
          {t("req.breaker", {
            state: [breaker.observed_state, breaker.transition]
              .filter(Boolean)
              .join(" → "),
          })}
        </p>
      )}
    </div>
  );
}
