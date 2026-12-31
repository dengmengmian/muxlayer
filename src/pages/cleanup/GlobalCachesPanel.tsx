import { useMemo } from "react";
import { RefreshCw, Shield } from "lucide-react";
import { Button, Notice, Tag } from "@/components/ui";
import { formatBytes, localizeBackendText } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import { cn } from "@/lib/utils";
import { Checkbox } from "@/components/cleanup/Bits";
import {
  SnapshotNotice,
  useSnapshotReadiness,
} from "@/components/cleanup/Snapshot";

const ECOSYSTEM_ORDER = [
  "rust",
  "npm",
  "pnpm",
  "yarn",
  "go",
  "python",
  "pip",
  "uv",
  "electron",
  "swift",
  "xcode",
];

function cacheStateTone(state: string): "live" | "warn" | "wait" | "neutral" {
  switch (state) {
    case "available":
      return "live";
    case "tool_missing":
      return "neutral";
    case "unsupported":
      return "wait";
    default:
      return "warn";
  }
}

export function GlobalCachesPanel({
  showSnapshotNotice = true,
}: {
  showSnapshotNotice?: boolean;
}) {
  const { t, locale } = useI18n();
  const { scan, snapshotUsable, refreshing } = useSnapshotReadiness();
  const selected = useCleanup((s) => s.selected);
  const setSelection = useCleanup((s) => s.setSelection);
  const createPlan = useCleanup((s) => s.createPlan);
  const planBusy = useCleanup((s) => s.planBusy);
  const planError = useCleanup((s) => s.planError);
  const planDialogOpen = useCleanup((s) => s.planDialogOpen);
  const startScan = useCleanup((s) => s.startScan);
  const refreshGlobal = useCleanup((s) => s.refreshGlobal);

  const caches = useMemo(() => scan?.globalCaches ?? [], [scan]);
  const candidateBytes = useMemo(() => {
    const map = new Map<string, number>();
    for (const cache of caches) {
      if (cache.candidateId) map.set(cache.candidateId, cache.reclaimableBytes);
    }
    return map;
  }, [caches]);

  const selectedCacheIds = useMemo(
    () =>
      caches
        .filter(
          (cache) =>
            cache.cleanable &&
            cache.candidateId !== null &&
            selected.has(cache.candidateId)
        )
        .map((cache) => cache.candidateId as string),
    [caches, selected]
  );
  const selectedCaches = selectedCacheIds.length;

  const selectedBytes = useMemo(() => {
    let sum = 0;
    for (const id of selectedCacheIds) sum += candidateBytes.get(id) ?? 0;
    return sum;
  }, [selectedCacheIds, candidateBytes]);

  const grouped = useMemo(() => {
    const map = new Map<string, typeof caches>();
    for (const cache of caches) {
      const list = map.get(cache.ecosystem) ?? [];
      list.push(cache);
      map.set(cache.ecosystem, list);
    }
    return Array.from(map.entries()).sort(
      (a, b) =>
        ECOSYSTEM_ORDER.indexOf(a[0]) - ECOSYSTEM_ORDER.indexOf(b[0]) ||
        a[0].localeCompare(b[0])
    );
  }, [caches]);

  const totalSize = caches.reduce((s, c) => s + c.allocatedBytes, 0);
  const cleanableSize = caches.reduce(
    (s, c) => s + (c.cleanable ? c.reclaimableBytes : 0),
    0
  );
  const availableCount = caches.filter((c) => c.cleanable).length;

  if (!scan) {
    return (
      <div className="flex flex-col items-center gap-3 rounded-lg border border-border bg-card px-6 py-10 text-center">
        <h3 className="text-sm font-semibold">
          {t("cleanup.cache.empty_title")}
        </h3>
        <p className="text-xs text-text-secondary">
          {t("cleanup.cache.empty_desc")}
        </p>
        <Button kind="primary" onClick={() => void startScan()}>
          <RefreshCw className="size-3.5" />
          {t("cleanup.refresh")}
        </Button>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-[1320px] pb-6">
          {showSnapshotNotice && (
            <div className="pt-3">
              <SnapshotNotice />
            </div>
          )}
          <div
            className={cn(
              "rounded-lg border border-border bg-card px-3.5 py-2.5 text-xs",
              showSnapshotNotice ? "mt-3" : "mt-0"
            )}
          >
            <div className="flex flex-wrap items-center gap-x-5 gap-y-1">
              <span className="font-medium">
                {t("cleanup.cache.summary", {
                  total: formatBytes(totalSize),
                  cleanable: formatBytes(cleanableSize),
                  n: availableCount,
                })}
              </span>
              <span className="text-text-muted">
                {t("cleanup.cache.summary_scope", { n: caches.length })}
              </span>
              {caches.some(
                (c) => c.allocatedBytes === 0 && c.state === "tool_missing"
              ) && (
                <Tag tone="neutral">{t("cleanup.cache.tool_missing_tag")}</Tag>
              )}
            </div>
            <div className="mt-1 text-text-secondary">
              {t("cleanup.cache.not_auto_note")}
            </div>
            <div className="mt-2 flex flex-wrap items-center gap-2">
              <Button
                kind="ghost"
                busy={refreshing === "global"}
                disabled={!snapshotUsable}
                onClick={() => void refreshGlobal()}
              >
                <RefreshCw className="size-3.5" />
                {t("cleanup.cache.refresh")}
              </Button>
              {!snapshotUsable && (
                <span className="text-text-muted">
                  {t("cleanup.snapshot.readonly_tip")}
                </span>
              )}
            </div>
          </div>

          {grouped.length === 0 && (
            <Notice tone="neutral">{t("cleanup.cache.none_detected")}</Notice>
          )}

          {grouped.map(([ecosystem, items]) => (
            <div key={ecosystem} className="mt-3">
              <div className="mb-1.5 flex items-center gap-2 px-1">
                <h3 className="text-sm font-semibold">
                  {t(`cleanup.cache.eco.${ecosystem}`, ecosystem)}
                </h3>
                <span className="text-xs text-text-muted">
                  {items.length} ·{" "}
                  {formatBytes(items.reduce((s, c) => s + c.allocatedBytes, 0))}
                </span>
              </div>
              <div className="overflow-hidden rounded-lg border border-border bg-card">
                {items.map((cache) => {
                  const selectedHere =
                    cache.candidateId !== null &&
                    selected.has(cache.candidateId);
                  return (
                    <div
                      key={cache.id}
                      className="flex items-start gap-3 border-b border-border px-3.5 py-2.5 last:border-b-0"
                    >
                      <div className="mt-0.5">
                        <Checkbox
                          checked={selectedHere}
                          disabled={
                            !cache.cleanable ||
                            !cache.candidateId ||
                            !snapshotUsable
                          }
                          label={cache.name}
                          title={
                            cache.cleanable
                              ? t("cleanup.cache.select_hint")
                              : localizeBackendText(
                                  cache.notes[0] ?? t("cleanup.cache.readonly"),
                                  locale
                                )
                          }
                          onChange={(next) => {
                            if (cache.candidateId) {
                              setSelection([cache.candidateId], next);
                            }
                          }}
                        />
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-sm font-medium">
                            {cache.name}
                          </span>
                          <Tag tone={cacheStateTone(cache.state)}>
                            {t(`cleanup.cache.state.${cache.state}`)}
                          </Tag>
                          {cache.cleanable ? (
                            <Tag tone="live">
                              {cache.action === "official_command"
                                ? t("cleanup.cache.action.official")
                                : t("cleanup.cache.action.tree")}
                            </Tag>
                          ) : (
                            <Tag tone="wait">
                              {t("cleanup.cache.action.readonly")}
                            </Tag>
                          )}
                          {cache.requiresNetwork && (
                            <Tag tone="warn">{t("cleanup.asset.network")}</Tag>
                          )}
                        </div>
                        <details className="mt-1 text-[11px] text-text-muted">
                          <summary className="cursor-pointer select-none">
                            {t("cleanup.r8.details")}
                          </summary>
                          <div className="mt-1 break-all font-mono">
                            {cache.path || t("cleanup.cache.path_unknown")}
                          </div>
                          {cache.toolVersion && (
                            <div className="mt-0.5">
                              {t("cleanup.cache.tool_version")}:{" "}
                              <span className="font-mono">
                                {cache.toolVersion}
                              </span>
                            </div>
                          )}
                          {cache.notes.length > 0 && (
                            <ul className="mt-1 list-disc space-y-0.5 pl-4 text-text-secondary">
                              {cache.notes.map((note, i) => (
                                <li key={i}>
                                  {localizeBackendText(note, locale)}
                                </li>
                              ))}
                            </ul>
                          )}
                          {cache.recovery && (
                            <div className="mt-1">
                              {localizeBackendText(cache.recovery, locale)}
                            </div>
                          )}
                        </details>
                      </div>
                      <div className="flex flex-none flex-col items-end gap-0.5 text-right">
                        <span className="text-sm font-medium tabular-nums">
                          {formatBytes(cache.allocatedBytes)}
                        </span>
                        {cache.cleanable && (
                          <span className="text-[11px] text-text-secondary tabular-nums">
                            {t("cleanup.cache.est", {
                              bytes: formatBytes(cache.reclaimableBytes),
                            })}
                          </span>
                        )}
                        {cache.state === "tool_missing" && (
                          <span className="text-[11px] text-text-muted">
                            {t("cleanup.cache.not_installed")}
                          </span>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          ))}

          <div className="mt-3 flex items-start gap-2 text-xs text-text-muted">
            <Shield className="mt-0.5 size-3.5 flex-none" aria-hidden="true" />
            <span>{t("cleanup.cache.safety_note")}</span>
          </div>
        </div>
      </div>

      <div className="flex-none border-t border-border bg-bg px-5 py-2.5">
        <div className="mx-auto flex max-w-[1320px] flex-wrap items-center gap-2">
          <div className="min-w-0 flex-1 text-sm text-text-secondary">
            {selectedCaches > 0 ? (
              t("cleanup.cache.selected", {
                n: selectedCaches,
                bytes: formatBytes(selectedBytes),
              })
            ) : (
              <span className="text-xs text-text-muted">
                {t("cleanup.cache.no_selection")}
              </span>
            )}
            {planError && !planDialogOpen && (
              <div className="mt-0.5 text-xs text-error" role="alert">
                {t(`cleanup.error.${planError.code}`, planError.message)}
              </div>
            )}
          </div>
          <Button
            kind="default"
            disabled={selectedCaches === 0}
            onClick={() => setSelection(selectedCacheIds, false)}
          >
            {t("cleanup.dev.clear_selection")}
          </Button>
          <Button
            kind="primary"
            busy={planBusy}
            disabled={selectedCaches === 0 || !snapshotUsable}
            onClick={() => void createPlan(selectedCacheIds)}
          >
            {t("cleanup.cache.generate_plan")}
          </Button>
        </div>
      </div>
    </div>
  );
}
