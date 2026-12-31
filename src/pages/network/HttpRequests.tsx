import { NetworkPager, pageItems } from "./NetworkPager";
import { Link } from "react-router-dom";
import { useMemo, useState } from "react";
import {
  Button,
  Inspector,
  InspectorSection,
  LoadFailed,
  Loading,
  Notice,
  Tag,
} from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import {
  Empty,
  formatDuration,
  formatTime,
  KeyValue,
  Panel,
  useResource,
  useSubmit,
  ClearCaptureButton,
} from "./shared";

const loadRequests = () => networkApi.httpsDebugRequests();

function HeaderList({
  headers,
}: {
  headers: { name: string; value: string }[];
}) {
  if (headers.length === 0) return <Empty>—</Empty>;
  return (
    <div className="flex flex-col gap-0.5 font-mono text-[11px] [overflow-wrap:anywhere]">
      {headers.map((header, index) => (
        <div key={`${header.name}-${index}`}>
          <span className="text-text-secondary">{header.name}:</span>{" "}
          <span>{header.value}</span>
        </div>
      ))}
    </div>
  );
}

export function HttpRequests() {
  const { t } = useI18n();
  const debug = useResource(networkApi.httpsDebugView, 5000);
  const submit = useSubmit();
  const res = useResource(loadRequests, 2500);
  const [page, setPage] = useState(1);
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<number | null>(null);

  const rows = useMemo(() => {
    if (!res.data) return [];
    const q = query.trim().toLowerCase();
    return res.data
      .filter((item) => {
        if (!q) return true;
        return [
          item.method,
          item.url,
          item.host,
          item.rule_label,
          item.outbound_label,
        ]
          .filter(Boolean)
          .some((part) => String(part).toLowerCase().includes(q));
      })
      .sort((a, b) => b.started_at_ms - a.started_at_ms);
  }, [res.data, query]);

  if (res.loading && !res.data) return <Loading />;
  if (!res.data)
    return (
      <LoadFailed
        title={t("net.load_failed")}
        message={res.error ?? ""}
        busy={res.busy}
        onRetry={() => void res.refresh()}
      />
    );
  const selected = rows.find((item) => item.id === selectedId) ?? null;

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <input
          aria-label={t("net.search")}
          placeholder={t("net.search")}
          className="form-input h-8 max-w-[280px] py-1"
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setPage(1);
            setSelectedId(null);
          }}
        />
        <span className="flex-1" />
        {debug.error ? (
          <Notice tone="warn">{debug.error}</Notice>
        ) : debug.data?.settings.enabled ? (
          <Button
            busy={submit.busy}
            onClick={() =>
              void submit.run(async () => {
                const profile = await networkApi.getActiveProfile();
                await networkApi.saveProfile({
                  ...profile,
                  capture: { ...profile.capture, mitm_enabled: false },
                });
                await debug.refreshSilent();
              })
            }
          >
            {t("net.http.stop")}
          </Button>
        ) : (
          debug.data && (
            <Link
              className="btn"
              data-kind="primary"
              title={t("net.http.scope")}
              to="/network/mitm"
            >
              {t("net.http.start")}
            </Link>
          )
        )}
        <ClearCaptureButton
          disabled={res.data.length === 0}
          onCleared={async () => {
            setSelectedId(null);
            await res.refreshSilent();
          }}
        />
      </div>
      {res.error && <Notice tone="warn">{res.error}</Notice>}
      <div className="flex min-h-0 flex-1 gap-0">
        <div className="flex min-w-0 flex-1 flex-col gap-3 overflow-y-auto pr-1">
          {rows.length === 0 ? (
            <Panel title={t("net.http.title")}>
              <Empty>
                {t(res.data.length ? "net.http.no_match" : "net.http.empty")}
              </Empty>
            </Panel>
          ) : (
            <div
              key={page}
              className="surface-panel surface-scroll min-h-0 overflow-auto"
            >
              <table className="w-full min-w-[620px] border-collapse text-left text-[13px]">
                <thead className="sticky top-0 z-[1] bg-card shadow-hairline">
                  <tr className="border-b border-border text-xs text-text-secondary">
                    <th className="px-3 py-2 font-medium">
                      {t("net.http.method")}
                    </th>
                    <th className="px-3 py-2 font-medium">
                      {t("net.http.url")}
                    </th>
                    <th className="px-3 py-2 font-medium">
                      {t("net.http.status")}
                    </th>
                    <th className="px-3 py-2 font-medium">
                      {t("net.connections.rule")}
                    </th>
                    <th className="px-3 py-2 font-medium">
                      {t("net.connections.outbound")}
                    </th>
                    <th className="px-3 py-2 font-medium">
                      {t("net.connections.duration")}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {pageItems(rows, page).map((request) => (
                    <tr
                      key={request.id}
                      className="cursor-pointer border-t border-border hover:bg-hover"
                      onClick={() => setSelectedId(request.id)}
                    >
                      <td className="px-3 py-1.5 font-mono text-xs">
                        {request.method}
                        <span className="block text-xs text-text-muted">
                          {formatTime(request.started_at_ms)}
                        </span>
                      </td>
                      <td className="max-w-[280px] truncate px-3 py-1.5 font-mono text-xs">
                        {request.url}
                      </td>
                      <td className="px-3 py-1.5">
                        {request.status != null ? (
                          <Tag tone={request.status >= 400 ? "bad" : "live"}>
                            {request.status}
                          </Tag>
                        ) : request.failure ? (
                          <Tag tone="bad">
                            {request.failure_kind ?? "error"}
                          </Tag>
                        ) : (
                          "—"
                        )}
                      </td>
                      <td className="max-w-[140px] truncate px-3 py-1.5 text-text-secondary">
                        {request.rule_label}
                      </td>
                      <td className="max-w-[140px] truncate px-3 py-1.5 text-text-secondary">
                        {request.outbound_label}
                      </td>
                      <td className="px-3 py-1.5 text-xs text-text-secondary">
                        {formatDuration(request.duration_ms)}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
          <NetworkPager
            page={page}
            total={rows.length}
            onChange={(next) => {
              setPage(next);
              setSelectedId(null);
            }}
          />
        </div>
        {selected && (
          <Inspector
            title={t("net.http.detail")}
            subtitle={`${selected.method} ${selected.host} · ${formatTime(selected.started_at_ms)}`}
            onClose={() => setSelectedId(null)}
          >
            <InspectorSection title={t("net.http.request")}>
              <KeyValue label={t("net.http.url")} mono>
                {selected.url}
              </KeyValue>
              <KeyValue label={t("net.connections.outbound")}>
                {selected.rule_label} → {selected.outbound_label}
              </KeyValue>
              {selected.body_redacted && (
                <Tag tone="warn">{t("net.http.redacted")}</Tag>
              )}
              {selected.request_body_truncated && (
                <Tag tone="warn">body truncated</Tag>
              )}
              {selected.failure && (
                <Notice tone="bad">{selected.failure}</Notice>
              )}
              <HeaderList headers={selected.request_headers} />
              {selected.request_body && (
                <pre className="max-h-[200px] overflow-auto rounded-md bg-card-secondary p-2 font-mono text-[11px] whitespace-pre-wrap [overflow-wrap:anywhere]">
                  {selected.request_body}
                </pre>
              )}
            </InspectorSection>
            <InspectorSection title={t("net.http.response")}>
              <HeaderList headers={selected.response_headers} />
              {selected.response_body && (
                <pre className="max-h-[240px] overflow-auto rounded-md bg-card-secondary p-2 font-mono text-[11px] whitespace-pre-wrap [overflow-wrap:anywhere]">
                  {selected.response_body}
                </pre>
              )}
            </InspectorSection>
            {(selected.modules.length > 0 || selected.scripts.length > 0) && (
              <InspectorSection title={t("net.http.scripts")}>
                {selected.scripts.map((script, index) => (
                  <div
                    key={index}
                    className="flex flex-col gap-1 rounded-md bg-card-secondary p-2 text-xs"
                  >
                    <div className="flex items-center gap-2">
                      <span className="font-medium">{script.module}</span>
                      <Tag
                        tone={
                          script.outcome === "applied"
                            ? "live"
                            : script.error
                              ? "bad"
                              : "neutral"
                        }
                      >
                        {script.stage} · {script.outcome}
                      </Tag>
                      <span className="text-text-muted">
                        {formatDuration(script.duration_ms)}
                      </span>
                    </div>
                    {script.changed.length > 0 && (
                      <span>changed: {script.changed.join(", ")}</span>
                    )}
                    {script.unsupported.length > 0 && (
                      <span className="text-warning">
                        unsupported: {script.unsupported.join(", ")}
                      </span>
                    )}
                    {script.error && (
                      <span className="text-error">{script.error}</span>
                    )}
                    {script.notes.map((note, i) => (
                      <span key={i} className="text-text-secondary">
                        {note}
                      </span>
                    ))}
                  </div>
                ))}
              </InspectorSection>
            )}
            {selected.notes.length > 0 && (
              <InspectorSection title={t("net.http.notes")}>
                <ul className="flex list-none flex-col gap-1 text-xs text-text-secondary">
                  {selected.notes.map((note, index) => (
                    <li key={index}>· {note}</li>
                  ))}
                </ul>
              </InspectorSection>
            )}
          </Inspector>
        )}
      </div>
    </div>
  );
}
