import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import * as api from "@/lib/api";
import { CopyAction } from "@/components/common/CopyAction";
import {
  Cost,
  Dot,
  Inspector,
  InspectorSection,
  type Tone,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { agoMessage } from "@/lib/relativeTime";
import { formatTimestamp } from "@/lib/utils";
import type {
  LivePlanStep,
  SessionCapabilities,
  SessionListItem,
  SessionOperation,
  SessionUsageSummary,
} from "@/lib/bindings";
import { CODELEVELER } from "./model";
import type { LiveSession } from "./useLiveSession";
import type { SessionState } from "./sessionState";

interface ContextPanelProps {
  item: SessionListItem;
  session: LiveSession;
  state: SessionState;
  onConnectionSettings: () => void;
  onClose: () => void;
}

/// 右栏：现在什么状态、能做什么、做过什么。
export function ContextPanel({
  item,
  session,
  state,
  onConnectionSettings,
  onClose,
}: ContextPanelProps) {
  const { t } = useI18n();
  const { live } = session;
  const isControllable = item.agent === CODELEVELER;
  return (
    <Inspector narrow title={t("sess.details")} onClose={onClose}>
      <InspectorSection title={t("sess.panel.status")}>
        <p className="flex items-center gap-2">
          <Dot tone={state.tone} />
          {t(state.key)}
        </p>
      </InspectorSection>
      <Abilities capabilities={(live ?? item).capabilities} item={item} />
      {live?.goal && (
        <InspectorSection title={t("sess.panel.goal")}>
          <p className="whitespace-pre-wrap text-text-secondary [overflow-wrap:anywhere]">
            {live.goal}
          </p>
        </InspectorSection>
      )}
      {live && live.plan_steps.length > 0 && <Plan steps={live.plan_steps} />}
      {live && live.background.length > 0 && (
        <InspectorSection title={t("sess.panel.background")}>
          {live.background.map((task) => (
            <p key={task.task_id} className="flex gap-2">
              <code className="min-w-0 flex-1 truncate font-mono text-xs">
                {task.label || task.task_id}
              </code>
              <span className="flex-none text-xs text-text-secondary">
                {t(`sess.bg.${task.state}`, task.state)}
              </span>
            </p>
          ))}
        </InspectorSection>
      )}
      {isControllable && (
        <Operations
          operations={session.operations}
          error={session.operationsError}
        />
      )}
      <Usage sessionId={item.native_session_id} />
      <About item={item} pid={live?.runtime_online ? live.runtime_pid : null} />
      {isControllable && (
        <InspectorSection>
          <button
            type="button"
            className="link self-start text-text-secondary"
            onClick={onConnectionSettings}
          >
            {t("sess.panel.connection")}
          </button>
        </InspectorSection>
      )}
    </Inspector>
  );
}

const ABILITIES: [keyof SessionCapabilities, string][] = [
  ["read_history", "read"],
  ["muxlayer_submit", "submit"],
  ["muxlayer_steer", "steer"],
  ["muxlayer_interrupt", "interrupt"],
  ["muxlayer_approval", "approval"],
  ["muxlayer_clarification", "clarification"],
  ["muxlayer_resume", "resume"],
  ["muxlayer_reconnect", "reconnect"],
  ["muxlayer_open", "open"],
];

/// 只列后端说现在真能做的，不列做不了的。
function Abilities({
  capabilities,
  item,
}: {
  capabilities: SessionCapabilities;
  item: SessionListItem;
}) {
  const { t } = useI18n();
  const names = ABILITIES.filter(([field]) => capabilities[field]).map(
    ([, name]) => t(`sess.can.${name}`)
  );
  if (item.resume_command) names.push(t("sess.can.terminal"));
  if (names.length === 0) return null;
  return (
    <InspectorSection title={t("sess.panel.abilities")}>
      <ul className="flex flex-col gap-1 text-text-secondary">
        {names.map((name) => (
          <li key={name}>{name}</li>
        ))}
      </ul>
    </InspectorSection>
  );
}

const STEP_TONE: Record<string, Tone> = { in_progress: "live" };

function Plan({ steps }: { steps: LivePlanStep[] }) {
  const { t } = useI18n();
  return (
    <InspectorSection title={t("sess.panel.plan")}>
      <ol className="flex flex-col gap-2">
        {steps.map((step, index) => (
          <li key={index} className="flex items-baseline gap-2">
            <Dot tone={STEP_TONE[step.status]} />
            <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
              {step.description}
              {step.status && (
                <span className="block text-xs text-text-muted">
                  {t(`sess.plan.${step.status}`, step.status)}
                </span>
              )}
            </span>
          </li>
        ))}
      </ol>
    </InspectorSection>
  );
}

const OPERATION_TEXT_TONE: Record<string, string> = {
  failed: "text-error",
  unknown: "text-warning",
};

function Operations({
  operations,
  error,
}: {
  operations: SessionOperation[];
  error: string | null;
}) {
  const { t, locale } = useI18n();
  return (
    <InspectorSection title={t("sess.panel.operations")}>
      {error ? (
        <p role="alert" className="text-error">
          {t("sess.op_failed", { error })}
        </p>
      ) : (
        operations.length === 0 && (
          <p className="text-text-muted">{t("sess.op_none")}</p>
        )
      )}
      <ul className="flex flex-col gap-1.5">
        {operations.map((operation) => {
          const state = operation.acknowledged
            ? "acknowledged"
            : operation.state;
          return (
            <li key={operation.operation_id} className="flex flex-col">
              <span className="flex gap-2">
                <span className="flex-1">{t(`sess.op.${operation.kind}`)}</span>
                <span
                  className={
                    OPERATION_TEXT_TONE[state] ?? "text-text-secondary"
                  }
                >
                  {t(`sess.op_state.${state}`)}
                </span>
              </span>
              <span className="text-xs tabular-nums text-text-muted">
                {formatTimestamp(operation.submitted_at, locale)}
                {operation.error_code &&
                  `${t("ui.comma")}${t(
                    `sess.err.${operation.error_code}`,
                    operation.error_code
                  )}`}
              </span>
            </li>
          );
        })}
      </ul>
    </InspectorSection>
  );
}

type UsageState =
  | { status: "loading" }
  | { status: "failed" }
  | { status: "ready"; usage: SessionUsageSummary | null };

function Usage({ sessionId }: { sessionId: string }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [state, setState] = useState<UsageState>({ status: "loading" });
  useEffect(() => {
    if (!sessionId) return;
    let isCurrent = true;
    api
      .aggregateRequestLogsBySession({ session_id: sessionId }, 1)
      .then((rows) => {
        if (isCurrent) setState({ status: "ready", usage: rows[0] ?? null });
      })
      .catch(() => {
        if (isCurrent) setState({ status: "failed" });
      });
    return () => {
      isCurrent = false;
    };
  }, [sessionId]);

  if (!sessionId || state.status === "loading") return null;
  const usage = state.status === "ready" ? state.usage : null;
  return (
    <InspectorSection
      title={t("sess.panel.usage")}
      action={
        usage && (
          <button
            type="button"
            className="link text-xs text-text-secondary"
            onClick={() =>
              navigate(`/requests?session=${encodeURIComponent(sessionId)}`)
            }
          >
            {t("sess.usage_open")}
          </button>
        )
      }
    >
      <p
        className={
          state.status === "failed"
            ? "text-error"
            : "tabular-nums text-text-secondary"
        }
      >
        {state.status === "failed"
          ? t("sess.usage_failed")
          : usage
            ? t("sess.usage_line", {
                n: usage.request_count,
                tokens: (
                  usage.input_tokens + usage.output_tokens
                ).toLocaleString(),
              })
            : t("sess.usage_none")}
        {usage && (
          <>
            {t("ui.comma")}
            <Cost
              cost={usage.cost}
              calls={usage.request_count}
              unpriced={usage.unpriced_count}
            />
          </>
        )}
      </p>
    </InspectorSection>
  );
}

const updatedAgo = (iso: string) => agoMessage(iso, Date.now());

function About({ item, pid }: { item: SessionListItem; pid: number | null }) {
  const { t } = useI18n();
  const rows: [string, string, boolean][] = [
    ["id", item.native_session_id, true],
    ["project", item.project, true],
    ["file", item.source_path, true],
    [
      "recorded",
      t(
        `sess.recorded.${item.native_history_status}`,
        item.native_history_status
      ),
      false,
    ],
    [
      "updated",
      item.updated_at ? t(...updatedAgo(item.updated_at)) : "",
      false,
    ],
    ["messages", item.message_count ? String(item.message_count) : "", false],
    ["process", pid ? String(pid) : "", false],
  ];
  const visible = rows.filter(([, value]) => value !== "");
  return (
    <InspectorSection title={t("sess.panel.about")}>
      {item.conflict && (
        <p className="text-text-secondary">{t("sess.about.conflict")}</p>
      )}
      <dl className="flex flex-col gap-2">
        {visible.map(([name, value, canCopy]) => (
          <div key={name} className="flex items-center gap-1">
            <div className="min-w-0 flex-1">
              <dt className="text-xs text-text-muted">
                {t(`sess.about.${name}`)}
              </dt>
              <dd
                title={value}
                className={canCopy ? "truncate font-mono text-xs" : undefined}
              >
                {value}
              </dd>
            </div>
            {canCopy && (
              <CopyAction
                iconOnly
                text={value}
                label={t("gw.copy", { what: t(`sess.about.${name}`) })}
              />
            )}
          </div>
        ))}
      </dl>
    </InspectorSection>
  );
}
