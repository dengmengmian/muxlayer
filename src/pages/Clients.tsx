import { useEffect, useMemo } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { History } from "lucide-react";
import {
  Blank,
  Button,
  Dot,
  LoadFailed,
  Loading,
  type Tone,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { tileInitial, tileTone } from "@/lib/tiles";
import { useClock } from "@/lib/useClock";
import {
  isConnected,
  lineProtocolOf,
  useClients,
  type Client,
} from "@/store/clients";
import { useLines } from "@/store/lines";
import { groupLines } from "./lines/model";
import { ClientDetail } from "./lines/ClientInspector";

const STATE_TONE: Record<string, Tone> = {
  connected: "live",
  stale_address: "warn",
  stale_token: "warn",
  unreadable: "bad",
  not_connected: "neutral",
  not_installed: "neutral",
};

function orderedClients(clients: Client[]): Client[] {
  const missing = (c: Client) => c.status.install.state === "not_installed";
  return [...clients.filter((c) => !missing(c)), ...clients.filter(missing)];
}

/// 客户端：这台电脑上有哪些编程工具、接入到哪一步、配置写去了哪里。
export function ClientsPage() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const clients = useClients((s) => s.value);
  const error = useClients((s) => s.error);
  const refresh = useClients((s) => s.refresh);
  const overview = useLines((s) => s.value);
  const refreshLines = useLines((s) => s.refresh);
  const now = useClock();

  useEffect(() => {
    void refresh();
    void refreshLines();
    const onFocus = () => {
      void refresh();
      void refreshLines();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refresh, refreshLines]);

  const ordered = useMemo(
    () => (clients ? orderedClients(clients) : []),
    [clients]
  );
  const groups = useMemo(
    () => (overview ? groupLines(overview) : []),
    [overview]
  );
  const selected =
    ordered.find((c) => c.entry.id === params.get("client")) ??
    ordered.find((c) => isConnected(c.status)) ??
    ordered[0];

  return (
    <div className="flex h-full min-w-0">
      <nav
        aria-label={t("clients.local")}
        className="flex w-[258px] flex-none flex-col border-r border-border bg-[color-mix(in_srgb,var(--color-sidebar)_45%,var(--color-bg))]"
      >
        <h2 className="px-4 pb-2 pt-4 text-[14px] font-semibold">
          {t("clients.local")}
        </h2>
        <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-4">
          {!clients && !error && <Loading className="px-2" />}
          {!clients && error && (
            <LoadFailed message={error} onRetry={() => void refresh()} />
          )}
          {clients && ordered.length === 0 && (
            <p className="px-2 py-2 text-text-secondary">
              {t("client.all_connected")}
            </p>
          )}
          <ul>
            {ordered.map((client) => {
              const { entry, status } = client;
              const active = client === selected;
              return (
                <li key={entry.id}>
                  <button
                    type="button"
                    aria-current={active}
                    onClick={() => setParams({ client: entry.id })}
                    className={cn(
                      "flex w-full items-center gap-2.5 rounded-md px-2.5 py-2 text-left hover:bg-hover",
                      active && "bg-selected"
                    )}
                  >
                    <span
                      aria-hidden="true"
                      className={cn(
                        "tile",
                        `tone-${tileTone(entry.display_name)}`
                      )}
                    >
                      {tileInitial(entry.display_name)}
                    </span>
                    <span className="min-w-0 flex-1">
                      <span
                        className={cn(
                          "block truncate text-sm font-medium",
                          active && "font-semibold text-accent"
                        )}
                      >
                        {entry.display_name}
                      </span>
                      <span className="block truncate text-xs text-text-secondary">
                        {t(`client.state.${status.state}`)}
                      </span>
                    </span>
                    <Dot tone={STATE_TONE[status.state] ?? "neutral"} />
                  </button>
                </li>
              );
            })}
          </ul>
        </div>
      </nav>
      <div className="min-w-0 flex-1 overflow-y-auto">
        {error && clients && <p className="px-7 pt-3 text-warning">{error}</p>}
        {!clients ? (
          error ? null : (
            <Loading />
          )
        ) : selected ? (
          <div className="mx-auto w-full max-w-[880px] pb-10">
            <header className="flex flex-wrap items-center gap-3.5 px-[34px] pb-4 pt-6">
              <span
                aria-hidden="true"
                className={cn(
                  "tile tile-lg",
                  `tone-${tileTone(selected.entry.display_name)}`
                )}
              >
                {tileInitial(selected.entry.display_name)}
              </span>
              <div className="min-w-0 flex-1">
                <h2 className="text-[21px] font-semibold leading-tight tracking-[-0.02em]">
                  {selected.entry.display_name}
                </h2>
                <p className="mt-1 flex items-center gap-2 text-xs text-text-secondary">
                  <Dot tone={STATE_TONE[selected.status.state] ?? "neutral"} />
                  {t(`client.state.${selected.status.state}`)}
                </p>
              </div>
              <Button
                onClick={() =>
                  document
                    .getElementById("client-history")
                    ?.scrollIntoView({ block: "nearest" })
                }
              >
                <History className="h-4 w-4" aria-hidden="true" />
                {t("client.history")}
              </Button>
            </header>
            <div className="px-[14px]">
              <ClientDetail
                key={selected.entry.id}
                client={selected}
                group={groups.find(
                  (g) => g.protocol === lineProtocolOf(selected.entry)
                )}
                now={now}
                onOpenLine={(protocol) => navigate(`/?line=${protocol}`)}
              />
            </div>
          </div>
        ) : (
          <Blank title={t("clients.local")}>{t("client.all_connected")}</Blank>
        )}
      </div>
    </div>
  );
}
