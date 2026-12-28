import { Link } from "react-router-dom";
import { useI18n } from "@/lib/i18n";
import type { NetworkOverview } from "@/types/network";
import { formatBytes, formatRate } from "./shared";

export function ProxyTraffic({
  overview,
  at,
}: {
  overview: NetworkOverview;
  at: number;
}) {
  const { t } = useI18n();
  const stats = overview.connections;
  const samples = (overview.proxy_traffic ?? []).filter(
    (s) => s.at_ms > at - 60000 && s.at_ms <= at
  );
  const latest = samples[samples.length - 1];
  const down = latest?.down ?? stats.download_bytes_per_sec;
  const up = latest?.up ?? stats.upload_bytes_per_sec;
  const peak = Math.max(0, ...samples.flatMap((s) => [s.down, s.up]));
  const points = (key: "down" | "up") =>
    samples.map((s) => [
      360 - (at - s.at_ms) * 0.006,
      45 - (41 * s[key]) / Math.max(1, peak),
    ]);
  const line = (key: "down" | "up") =>
    "M" +
    points(key)
      .map(([x, y]) => x + "," + y)
      .join(" L");
  return (
    <Link
      to="/network/connections"
      className="flex min-w-0 flex-col justify-center gap-2 text-xs tabular-nums text-text-secondary"
    >
      <div className="flex justify-between">
        <strong className="text-[13px] text-text-primary">
          {t("net.home.traffic")}
        </strong>
        {t("net.home.minute")}
      </div>
      <div className="relative h-14">
        <svg
          viewBox="0 0 360 48"
          preserveAspectRatio="none"
          className="h-full w-full"
          aria-hidden
        >
          {[4, 24, 45].map((y) => (
            <line
              key={y}
              x1={0}
              x2={360}
              y1={y}
              y2={y}
              stroke="currentColor"
              className="text-border-strong"
              strokeDasharray={y === 45 ? undefined : "3 4"}
              strokeWidth={0.6}
            />
          ))}
          {peak > 0 && latest && (
            <>
              <path
                d={line("down") + " V45 H" + points("down")[0][0] + " Z"}
                className="fill-gateway/10"
              />
              {(["down", "up"] as const).map((key) => (
                <g
                  key={key}
                  className={
                    key === "down" ? "text-gateway" : "text-text-muted"
                  }
                >
                  <path
                    d={line(key)}
                    stroke="currentColor"
                    fill="none"
                    strokeWidth="1.6"
                    vectorEffect="non-scaling-stroke"
                  />
                  {samples.length === 1 && (
                    <circle
                      cx={points(key)[0][0]}
                      cy={points(key)[0][1]}
                      r="2"
                      fill="currentColor"
                    />
                  )}
                </g>
              ))}
            </>
          )}
        </svg>
        {!peak && (
          <span className="absolute inset-0 flex items-center justify-center">
            <span className="bg-card px-2">
              {t(down || up ? "net.home.sampling" : "net.home.noTraffic")}
            </span>
          </span>
        )}
      </div>
      <div className="flex flex-wrap gap-x-5 gap-y-1 font-medium">
        <span className="text-gateway">
          ↓ {t("net.home.down")} {formatRate(down)}
        </span>
        <span>
          ↑ {t("net.home.up")} {formatRate(up)}
        </span>
      </div>
      <span className="text-text-muted">
        {t("net.home.total")} ↓ {formatBytes(stats.download_bytes)} · ↑{" "}
        {formatBytes(stats.upload_bytes)}
      </span>
    </Link>
  );
}
