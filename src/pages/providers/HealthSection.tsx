import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import * as api from "@/lib/api";
import { Cost, Button, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useClock } from "@/lib/useClock";
import { agoMessage, untilMessage } from "@/lib/relativeTime";
import {
  cn,
  formatLatency,
  formatOptionalLatency,
  formatTimestamp,
} from "@/lib/utils";
import { useLines } from "@/store/lines";
import type {
  ProviderDetailStats,
  ProviderHealth,
  ProviderLatencyPoint,
  ProviderRuntimeStatus,
  ProviderView,
} from "@/lib/bindings";
import { ProviderSection } from "./DetailSection";

const STATS_DAYS = 7;
const RECENT_POINTS = 40;
const BAR_PX = 40;

interface Health {
  health: ProviderHealth;
  stats: ProviderDetailStats;
  runtime: ProviderRuntimeStatus | null;
}

const isFailed = (status: number | null) =>
  status !== null && (status < 200 || status >= 400);

/// 供应商的健康、运行状态和最近用量。连接页摘要和请求记录共用同一份读法。
export function useProviderHealth(provider: ProviderView) {
  const overview = useLines((s) => s.value);
  const [data, setData] = useState<Health | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);

  // 有请求结束时线路概况会更新，跟着重读一次。
  useEffect(() => {
    let isCurrent = true;
    Promise.all([
      api.getProviderHealth(provider.name),
      api.aggregateProviderDetailStats(
        provider.name,
        STATS_DAYS,
        RECENT_POINTS
      ),
      api.listProviderRuntimeStatus(),
    ])
      .then(([health, stats, runtimes]) => {
        if (!isCurrent) return;
        const runtime =
          (runtimes ?? []).find((item) => item.provider_id === provider.id) ??
          null;
        setData({ health, stats, runtime });
        setError(null);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [provider.id, provider.name, overview, version]);

  return { data, error, reload: () => setVersion((value) => value + 1) };
}

/// 真实请求里的表现：现在有没有在冷却、最近多快、哪个模型在用。
export function HealthSection({ provider }: { provider: ProviderView }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { data, error, reload } = useProviderHealth(provider);

  return (
    <ProviderSection
      title={t("prov.usage")}
      action={
        <button
          type="button"
          className="link text-xs"
          onClick={() =>
            navigate(`/requests?provider=${encodeURIComponent(provider.name)}`)
          }
        >
          {t("prov.view_requests")}
        </button>
      }
    >
      {error && (
        <Notice
          tone="bad"
          action={<Button onClick={reload}>{t("ui.retry")}</Button>}
        >
          {error}
        </Notice>
      )}
      {!data && !error && <p className="text-text-muted">{t("ui.loading")}</p>}
      {data?.runtime && (
        <RuntimeNotice runtime={data.runtime} onReset={reload} />
      )}
      {data?.runtime && <ProbeResult runtime={data.runtime} />}
      {data && data.stats.latency_points.length === 0 && (
        <p className="text-text-secondary">{t("prov.usage_none")}</p>
      )}
      {data && data.stats.latency_points.length > 0 && (
        <>
          <Figures health={data.health} />
          <LatencyStrip points={data.stats.latency_points} />
          <ModelUsage stats={data.stats} />
          <RecentErrors health={data.health} />
        </>
      )}
    </ProviderSection>
  );
}

/// 设置里打开「定时检查供应商」后，最近一次的结果。没检查过就不显示。
function ProbeResult({ runtime }: { runtime: ProviderRuntimeStatus }) {
  const now = useClock();
  const { t } = useI18n();
  if (runtime.last_probe_at === null || runtime.last_probe_ok === null) {
    return null;
  }
  const time = t(...agoMessage(runtime.last_probe_at, now));
  return (
    <p className="text-text-secondary [overflow-wrap:anywhere]">
      {runtime.last_probe_ok
        ? t("prov.probe_ok", {
            time,
            ms: formatOptionalLatency(runtime.last_probe_latency_ms),
          })
        : t("prov.probe_bad", { time, why: runtime.last_probe_error ?? "" })}
    </p>
  );
}

export function RuntimeNotice({
  runtime,
  onReset,
}: {
  runtime: ProviderRuntimeStatus;
  onReset: () => void;
}) {
  const now = useClock();
  const { t } = useI18n();
  const refreshLines = useLines((s) => s.refresh);
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const left = runtime.cooldown_until
    ? untilMessage(runtime.cooldown_until, now)
    : null;
  if (runtime.available && !runtime.quota_exhausted && !left) return null;
  const reset = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.resetProviderRuntimeStatus(runtime.provider_id);
      onReset();
      void refreshLines();
    } catch (reason) {
      setError((reason as api.AppError).message);
    } finally {
      setBusy(false);
    }
  };
  const reason = runtime.last_error ?? runtime.last_error_code;
  return (
    <Notice
      tone="warn"
      action={
        <Button busy={isBusy} onClick={() => void reset()}>
          {t("prov.restore_now")}
        </Button>
      }
    >
      <p>
        {runtime.quota_exhausted
          ? t("prov.runtime_quota")
          : left
            ? t("prov.runtime_cooling", { time: t(...left) })
            : t("prov.runtime_paused")}
      </p>
      {reason && (
        <p className="text-xs">
          {t("prov.runtime_reason", {
            why: reason,
            n: runtime.consecutive_failures,
          })}
        </p>
      )}
      {error && <p role="alert">{error}</p>}
    </Notice>
  );
}

function Figures({ health }: { health: ProviderHealth }) {
  const { t } = useI18n();
  const hasHour = health.h1_total > 0;
  const hasDay = health.h24_total > 0;
  const cells: [string, string][] = [
    ["prov.usage_day", String(health.h24_total)],
    ["prov.usage_day_ok", hasDay ? `${health.h24_success_rate}%` : "—"],
    [
      "prov.usage_day_avg",
      hasDay ? formatLatency(health.h24_avg_latency_ms) : "—",
    ],
    ["prov.usage_hour_ok", hasHour ? `${health.h1_success_rate}%` : "—"],
    [
      "prov.usage_hour_p95",
      hasHour ? formatLatency(health.h1_p95_latency_ms) : "—",
    ],
  ];
  return (
    <dl className="flex flex-wrap gap-x-7 gap-y-2 tabular-nums">
      {cells.map(([key, value]) => (
        <div key={key} className="flex flex-col-reverse">
          <dt className="text-xs text-text-muted">{t(key)}</dt>
          <dd className="font-semibold">{value}</dd>
        </div>
      ))}
    </dl>
  );
}

function LatencyStrip({ points }: { points: ProviderLatencyPoint[] }) {
  const { t, locale } = useI18n();
  const slowest = Math.max(...points.map((point) => point.latency_ms), 1);
  const failures = points.filter((point) => isFailed(point.status_code));
  return (
    <figure className="flex flex-col gap-1">
      <div
        role="img"
        aria-label={t("prov.latency_label", {
          n: points.length,
          max: formatLatency(slowest),
          failed: failures.length,
        })}
        className="flex items-end gap-px"
        style={{ height: BAR_PX }}
      >
        {points.map((point, index) => (
          <span
            key={`${point.timestamp}-${index}`}
            title={`${formatTimestamp(point.timestamp, locale)} · ${point.model ?? "—"} · ${formatLatency(point.latency_ms)}`}
            className={cn(
              "max-w-3 flex-1",
              isFailed(point.status_code) ? "bg-error" : "bg-border-strong"
            )}
            style={{
              height: Math.max(2, (point.latency_ms / slowest) * BAR_PX),
            }}
          />
        ))}
      </div>
      <figcaption className="text-xs text-text-muted">
        {t("prov.latency_caption", {
          n: points.length,
          max: formatLatency(slowest),
        })}
      </figcaption>
    </figure>
  );
}

function ModelUsage({ stats }: { stats: ProviderDetailStats }) {
  const { t } = useI18n();
  if (stats.model_stats.length === 0) return null;
  return (
    <table className="w-full table-fixed text-left tabular-nums">
      <thead className="text-xs text-text-muted">
        <tr>
          <th className="py-1 font-normal">{t("prov.usage_week_model")}</th>
          <th className="w-16 py-1 text-right font-normal">
            {t("prov.usage_calls")}
          </th>
          <th className="w-16 py-1 text-right font-normal">
            {t("lines.week.success")}
          </th>
          <th className="w-20 py-1 text-right font-normal">
            {t("lines.week.latency")}
          </th>
          <th className="w-20 py-1 text-right font-normal">
            {t("lines.week.cost")}
          </th>
        </tr>
      </thead>
      <tbody>
        {stats.model_stats.map((row) => (
          <tr key={row.model} className="border-t border-border align-top">
            <td className="py-1 font-mono text-xs [overflow-wrap:anywhere]">
              {row.model}
            </td>
            <td className="py-1 text-right">{row.request_count}</td>
            <td className="py-1 text-right">
              {Math.round(row.success_rate * 100)}%
            </td>
            <td className="py-1 text-right">
              {formatLatency(row.avg_latency_ms)}
            </td>
            <td className="py-1 text-right">
              <Cost
                cost={row.cost}
                calls={row.request_count}
                unpriced={row.unpriced_count ?? 0}
              />
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function RecentErrors({ health }: { health: ProviderHealth }) {
  const { t, locale } = useI18n();
  if (health.recent_errors.length === 0) return null;
  return (
    <details>
      <summary className="text-text-secondary">
        {t("prov.recent_errors", { n: health.recent_errors.length })}
      </summary>
      <ul className="pt-1 text-xs">
        {health.recent_errors.map((item, index) => (
          <li
            key={`${item.timestamp}-${index}`}
            className="border-t border-border py-1 [overflow-wrap:anywhere]"
          >
            <span className="tabular-nums text-text-muted">
              {formatTimestamp(item.timestamp, locale)} · {item.status_code}
            </span>{" "}
            {item.message}
          </li>
        ))}
      </ul>
    </details>
  );
}
