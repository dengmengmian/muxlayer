import { useEffect, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { Copy, ChevronDown } from "lucide-react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import {
  Button,
  Menu,
  MenuDivider,
  MenuItem,
  type Tone,
} from "@/components/ui";
import { toast } from "@/components/common/Toast";
import { durationMessage } from "@/lib/duration";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useGatewaySettings, useGatewayStatus } from "@/store/global";
import { useGatewayControl } from "@/store/gatewayControl";
import { activeRequestCount, useLines } from "@/store/lines";
import type { AppError } from "@/lib/api";
import { GatewayConfirm } from "./GatewayConfirm";

const PORT_IN_USE = "GATEWAY_PORT_IN_USE";

interface Summary {
  tone: Tone;
  title: string;
  detail: string;
}

export function GatewayMenu({ compact }: { compact: boolean }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const status = useGatewayStatus((s) => s.value);
  const statusError = useGatewayStatus((s) => s.error);
  const { pending, startError, start, askStop, askRestart, loadStartError } =
    useGatewayControl();
  const settings = useGatewaySettings((s) => s.value);
  const active = activeRequestCount(useLines((s) => s.value));
  // 运行时长按打开菜单那一刻算，菜单开着时不跳动。
  const [openedAt, setOpenedAt] = useState<number | null>(null);

  const running = status?.running ?? false;
  const known = status !== null;
  useEffect(() => {
    if (known && !running) void loadStartError().catch(() => {});
  }, [known, running, loadStartError]);

  const port = settings?.port ?? status?.port ?? "";
  const summary = ((): Summary => {
    if (pending === "stopping") {
      return { tone: "wait", title: t("gw.stopping"), detail: "" };
    }
    if (pending) return { tone: "wait", title: t("gw.starting"), detail: "" };
    if (!status) {
      return statusError
        ? { tone: "bad", title: t("gw.unreadable"), detail: statusError }
        : { tone: "neutral", title: t("gw.unknown"), detail: "" };
    }
    if (running) {
      return {
        tone: "live",
        title: t("gw.running"),
        detail: t("gw.port", { port: status.port }),
      };
    }
    if (startError) {
      return {
        tone: "bad",
        title: t("gw.failed"),
        detail:
          startError.code === PORT_IN_USE
            ? t("gw.port_used", { port })
            : startError.message,
      };
    }
    return {
      tone: "neutral",
      title: t("gw.stopped"),
      detail: t("gw.click_start"),
    };
  })();

  const act = (action: () => Promise<void>) =>
    action().catch((error: AppError) => toast("error", error.message));

  const copy = async (text: string) => {
    try {
      await writeText(text);
      toast("success", t("gw.copied"));
    } catch {
      toast("error", t("gw.copy_failed"));
    }
  };

  const base = status ? `http://${status.host}:${status.port}` : "";
  const addresses: [string, string][] = [
    [t("gw.base_url"), `${base}/v1`],
    ["Responses", `${base}/v1/responses`],
    ["Messages", `${base}/v1/messages`],
    ["Chat", `${base}/v1/chat/completions`],
  ];
  return (
    <>
      <Menu
        label={t("gw.menu")}
        width={340}
        trigger={(props) => (
          <button
            type="button"
            {...props}
            onClick={() => {
              setOpenedAt(Date.now());
              props.onClick();
            }}
            title={`${summary.title} ${summary.detail}`.trim()}
            aria-label={`${summary.title} ${summary.detail}`.trim()}
            className={cn(
              "flex w-full items-center gap-2 rounded-[10px] bg-bg text-left shadow-hairline hover:bg-hover",
              compact ? "h-9 justify-center" : "p-3",
              pathname === "/gateway" && "ring ring-border-strong"
            )}
          >
            <span
              aria-hidden
              className={cn(
                "size-1.5 shrink-0 rounded-full",
                summary.tone === "live"
                  ? "bg-gateway ring-2 ring-gateway/20"
                  : summary.tone === "bad"
                    ? "bg-error"
                    : "bg-text-muted"
              )}
            />
            {!compact && (
              <>
                <span className="flex min-w-0 flex-1 flex-col gap-1">
                  <span className="truncate font-medium">{summary.title}</span>
                  <span className="truncate font-mono text-xs text-text-muted">
                    {running && status
                      ? status.host + ":" + status.port
                      : summary.detail}
                  </span>
                </span>
                <ChevronDown className="size-3.5" />
              </>
            )}
          </button>
        )}
      >
        {(close) => (
          <>
            <div className="flex flex-col gap-1 px-2.5 py-2">
              <div className="flex items-center gap-2">
                <span className="min-w-0 flex-1 truncate font-semibold">
                  {summary.title}
                </span>
                {running ? (
                  <>
                    <Button
                      disabled={pending !== null}
                      onClick={() => {
                        close();
                        void act(askRestart);
                      }}
                    >
                      {t("gw.restart")}
                    </Button>
                    <Button
                      kind="danger"
                      disabled={pending !== null}
                      onClick={() => {
                        close();
                        askStop();
                      }}
                    >
                      {t("gw.stop")}
                    </Button>
                  </>
                ) : (
                  <Button
                    kind="primary"
                    busy={pending !== null}
                    disabled={!status}
                    onClick={() => {
                      close();
                      void act(start);
                    }}
                  >
                    {startError ? t("gw.retry") : t("gw.start")}
                  </Button>
                )}
              </div>
              {running ? (
                <span className="text-xs tabular-nums text-text-secondary">
                  {[
                    openedAt !== null &&
                      status?.started_at &&
                      t("gw.uptime", {
                        time: t(
                          ...durationMessage(
                            openedAt - Date.parse(status.started_at)
                          )
                        ),
                      }),
                    active === null
                      ? null
                      : active > 0
                        ? t("gw.active", { n: active })
                        : t("gw.idle"),
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
              ) : (
                summary.tone === "bad" && (
                  <span className="text-xs text-error [overflow-wrap:anywhere]">
                    {summary.detail}
                  </span>
                )
              )}
            </div>
            {running && (
              <>
                <MenuDivider />
                {addresses.map(([name, url]) => (
                  <MenuItem
                    key={name}
                    aria-label={t("gw.copy", { what: name })}
                    onClick={() => {
                      close();
                      void copy(url);
                    }}
                  >
                    <span className="w-[68px] flex-none text-text-secondary">
                      {name}
                    </span>
                    <code className="min-w-0 flex-1 truncate font-mono text-xs">
                      {url}
                    </code>
                    <Copy className="h-3.5 w-3.5 flex-none text-text-muted" />
                  </MenuItem>
                ))}
              </>
            )}
            <MenuDivider />
            <MenuItem
              onClick={() => {
                close();
                navigate("/gateway");
              }}
            >
              {startError?.code === PORT_IN_USE
                ? t("gw.change_port")
                : t("gw.settings")}
            </MenuItem>
            <MenuItem
              onClick={() => {
                close();
                navigate("/settings/diagnostics");
              }}
            >
              {t("gw.diagnose")}
            </MenuItem>
          </>
        )}
      </Menu>
      <GatewayConfirm />
    </>
  );
}
