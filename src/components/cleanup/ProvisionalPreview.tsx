import { useI18n } from "@/lib/i18n";
import { formatBytes } from "@/lib/cleanupFormat";
import type { ProvisionalPreview } from "@/lib/cleanupUnifiedApi";

function Highlight({ path }: { path: string }) {
  const cut = path.length > 72 ? `…${path.slice(-71)}` : path;
  return (
    <span className="truncate text-xs" title={path}>
      {cut}
    </span>
  );
}

/**
 * Read-only preview of entries observed during the current real scan.
 * The backend marks this data `provisional`; it is never selectable and is
 * never passed to plan/quarantine commands.
 */
export function ProvisionalPreviewPanel({
  preview,
}: {
  preview: ProvisionalPreview | null;
}) {
  const { t } = useI18n();
  const hasData = !!preview && preview.entries > 0;
  return (
    <div
      className="cleanup-panel mx-auto mt-5 w-full max-w-[960px] px-5 py-4 text-left"
      data-testid="provisional-preview"
      data-result-state="provisional"
    >
      <div className="flex flex-wrap items-center gap-2">
        <span className="rounded bg-hover px-2 py-0.5 text-[11px] font-medium">
          {t("cleanup.provisional.badge")}
        </span>
        <span className="text-[11px] text-text-muted">
          {t("cleanup.provisional.note")}
        </span>
      </div>
      {!hasData || !preview ? (
        <p className="mt-3 text-xs text-text-secondary">
          {t("cleanup.provisional.waiting")}
        </p>
      ) : (
        <>
          <div className="mt-3 grid grid-cols-2 gap-3 sm:grid-cols-5">
            <div>
              <div className="text-[17px] font-semibold tabular-nums">
                {preview.files.toLocaleString()}
              </div>
              <div className="text-[11px] text-text-secondary">
                {t("cleanup.provisional.files")}
              </div>
            </div>
            <div>
              <div className="text-[17px] font-semibold tabular-nums">
                {preview.dirs.toLocaleString()}
              </div>
              <div className="text-[11px] text-text-secondary">
                {t("cleanup.provisional.dirs")}
              </div>
            </div>
            <div>
              <div className="text-[17px] font-semibold tabular-nums">
                {formatBytes(preview.allocatedBytes)}
              </div>
              <div className="text-[11px] text-text-secondary">
                {t("cleanup.provisional.discovered")}
              </div>
            </div>
            <div>
              <div className="text-[17px] font-semibold tabular-nums">
                {preview.projectCount.toLocaleString()}
                {preview.projectCountCapped ? "+" : ""}
              </div>
              <div className="text-[11px] text-text-secondary">
                {t("cleanup.provisional.projects")}
              </div>
            </div>
            <div>
              <div className="text-[17px] font-semibold tabular-nums">
                {preview.permissionDenied.toLocaleString()}
              </div>
              <div className="text-[11px] text-text-secondary">
                {t("cleanup.provisional.inaccessible")}
              </div>
            </div>
          </div>

          <div className="mt-4 grid gap-4 md:grid-cols-2">
            {preview.topDirectories.length > 0 ? (
              <div>
                <div className="mb-1.5 text-xs font-medium text-text-secondary">
                  {t("cleanup.provisional.topDirs")}
                </div>
                <ul className="space-y-1">
                  {preview.topDirectories.slice(0, 8).map((d) => (
                    <li
                      key={d.path}
                      className="flex items-center justify-between gap-3"
                    >
                      <Highlight path={d.path} />
                      <span className="shrink-0 text-xs tabular-nums text-text-secondary">
                        {formatBytes(d.allocatedBytes)}
                      </span>
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
            {preview.topFiles.length > 0 ? (
              <div>
                <div className="mb-1.5 text-xs font-medium text-text-secondary">
                  {t("cleanup.provisional.topFiles")}
                </div>
                <ul className="space-y-1">
                  {preview.topFiles.slice(0, 8).map((f) => (
                    <li
                      key={f.path}
                      className="flex items-center justify-between gap-3"
                    >
                      <Highlight path={f.path} />
                      <span className="shrink-0 text-xs tabular-nums text-text-secondary">
                        {formatBytes(f.allocatedBytes)}
                      </span>
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
          </div>

          {preview.projects.length > 0 ? (
            <div className="mt-4">
              <div className="mb-1.5 text-xs font-medium text-text-secondary">
                {t("cleanup.provisional.projectList")}
              </div>
              <ul className="space-y-1">
                {preview.projects.slice(0, 6).map((p) => (
                  <li
                    key={p.path}
                    className="flex items-center justify-between gap-3"
                  >
                    <Highlight path={p.path} />
                    <span className="shrink-0 text-[10px] text-text-muted">
                      {p.markers.join(" · ")}
                    </span>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}

          {preview.cacheCategories.length > 0 ? (
            <div className="mt-4">
              <div className="mb-1.5 text-xs font-medium text-text-secondary">
                {t("cleanup.provisional.categories")}
              </div>
              <div className="flex flex-wrap gap-1.5">
                {preview.cacheCategories.map((c) => (
                  <span
                    key={c.key}
                    className="rounded bg-hover px-2 py-0.5 text-[11px] tabular-nums"
                  >
                    {c.key} · {formatBytes(c.allocatedBytes)} · {c.files}
                  </span>
                ))}
              </div>
            </div>
          ) : null}

          <p className="mt-3 text-[11px] text-text-muted">
            {t("cleanup.provisional.pending")}
          </p>
        </>
      )}
    </div>
  );
}
