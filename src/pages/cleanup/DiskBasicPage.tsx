import { useNavigate } from "react-router-dom";
import { HardDrive, RefreshCw } from "lucide-react";
import { Button, Notice } from "@/components/ui";
import { formatBytes } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import { StatCard } from "@/components/cleanup/Bits";
import {
  SnapshotNotice,
  useSnapshotReadiness,
} from "@/components/cleanup/Snapshot";
import { candidateIdsForProject } from "@/types/cleanup";

export function DiskBasicPage() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const scan = useCleanup((s) => s.scan);
  const startScan = useCleanup((s) => s.startScan);
  const { scanning, refreshing } = useSnapshotReadiness();

  if (!scan) {
    return (
      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
        <div className="mx-auto w-full max-w-[1320px] px-5 pt-4">
          <h2 className="text-[17px] font-semibold">
            {t("cleanup.disk.title")}
          </h2>
          <p className="mt-0.5 text-xs text-text-secondary">
            {t("cleanup.disk.subtitle")}
          </p>
          <div className="mt-10 flex flex-col items-center gap-3 rounded-lg border border-border bg-card px-6 py-10 text-center">
            <HardDrive
              className="size-5 text-text-secondary"
              aria-hidden="true"
            />
            <h3 className="text-sm font-semibold">
              {t("cleanup.disk.no_scan")}
            </h3>
            <p className="text-xs text-text-secondary">
              {t("cleanup.disk.no_scan_desc")}
            </p>
            <div className="flex gap-2">
              <Button kind="primary" onClick={() => navigate("/cleanup/dev")}>
                {t("cleanup.disk.goto_dev")}
              </Button>
              <Button
                kind="default"
                busy={scanning}
                disabled={scanning || !!refreshing}
                onClick={() => void startScan()}
              >
                <RefreshCw className="size-3.5" />
                {t("cleanup.refresh")}
              </Button>
            </div>
          </div>
        </div>
      </div>
    );
  }

  const projects = [...scan.projects].sort(
    (a, b) => b.totalBytes - a.totalBytes || a.name.localeCompare(b.name)
  );
  const repoMap = new Map<
    string,
    {
      repoName: string;
      repoRoot: string;
      count: number;
      total: number;
      cleanable: number;
    }
  >();
  for (const w of scan.worktrees) {
    const entry = repoMap.get(w.repoRoot) ?? {
      repoName: w.repoName,
      repoRoot: w.repoRoot,
      count: 0,
      total: 0,
      cleanable: 0,
    };
    entry.count += 1;
    entry.total += w.outsideRoots || !w.accessible ? 0 : w.totalBytes;
    entry.cleanable += w.buildCleanableBytes;
    repoMap.set(w.repoRoot, entry);
  }
  const repos = Array.from(repoMap.values()).sort(
    (a, b) => b.total - a.total || a.repoName.localeCompare(b.repoName)
  );
  const worktreeTotal = scan.worktrees.reduce(
    (sum, w) => sum + (w.outsideRoots || !w.accessible ? 0 : w.totalBytes),
    0
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
      <div className="mx-auto w-full max-w-[1320px] px-5 pb-6 pt-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2 className="text-[17px] font-semibold">
              {t("cleanup.disk.title")}
            </h2>
            <p className="mt-0.5 text-xs text-text-secondary">
              {t("cleanup.disk.subtitle")}
            </p>
          </div>
          <Button
            kind="default"
            busy={scanning}
            disabled={scanning || !!refreshing}
            onClick={() => void startScan()}
          >
            <RefreshCw className="size-3.5" />
            {t("cleanup.refresh")}
          </Button>
        </div>

        <div className="mt-3">
          <SnapshotNotice />
        </div>

        <div className="mt-3 grid grid-cols-2 gap-2 lg:grid-cols-4">
          <StatCard
            label={t("cleanup.disk.total")}
            value={formatBytes(scan.totals.totalBytes)}
            hint={`${scan.totals.projects} · ${t("cleanup.tab.dev")}`}
          />
          <StatCard
            label={t("cleanup.disk.build")}
            value={formatBytes(scan.totals.buildBytes)}
          />
          <StatCard
            label={t("cleanup.disk.cleanable")}
            value={formatBytes(scan.totals.cleanableBytes)}
            hint={t("cleanup.dev.only_rust_note")}
          />
          <StatCard
            label={t("cleanup.disk.worktrees")}
            value={formatBytes(worktreeTotal)}
            hint={t("cleanup.disk.worktree_count", {
              n: scan.worktrees.length,
            })}
          />
        </div>

        {scan.incomplete && (
          <div className="mt-3">
            <Notice tone="warn">{t("cleanup.scan_incomplete")}</Notice>
          </div>
        )}

        <div className="mt-3 overflow-hidden rounded-lg border border-border bg-card">
          <div className="flex items-center gap-2 border-b border-border bg-card-secondary px-3.5 py-2 text-sm font-medium">
            {t("cleanup.disk.projects_panel")}
            <span className="text-xs font-normal text-text-muted">
              {projects.length}
            </span>
          </div>
          <div className="overflow-x-auto">
            <table className="w-full min-w-[760px] border-collapse text-sm">
              <thead>
                <tr className="border-b border-border text-xs text-text-secondary">
                  <th className="px-3 py-2 text-left font-medium">
                    {t("cleanup.disk.col.project")}
                  </th>
                  <th className="px-2 py-2 text-right font-medium">
                    {t("cleanup.disk.col.total")}
                  </th>
                  <th className="px-2 py-2 text-right font-medium">
                    {t("cleanup.disk.col.source")}
                  </th>
                  <th className="px-2 py-2 text-right font-medium">
                    {t("cleanup.disk.col.build")}
                  </th>
                  <th className="px-2 py-2 text-right font-medium">
                    {t("cleanup.disk.col.deps")}
                  </th>
                  <th className="px-2 py-2 text-right font-medium">
                    {t("cleanup.disk.col.other")}
                  </th>
                  <th className="px-2 py-2 text-right font-medium">
                    {t("cleanup.disk.col.cleanable")}
                  </th>
                  <th className="px-3 py-2 text-right font-medium" />
                </tr>
              </thead>
              <tbody>
                {projects.map((p) => (
                  <tr
                    key={p.id}
                    className="border-b border-border align-top last:border-b-0"
                  >
                    <td className="max-w-[320px] px-3 py-2">
                      <div className="font-medium">{p.name}</div>
                      <div className="break-all font-mono text-[11px] text-text-muted">
                        {p.path}
                      </div>
                    </td>
                    <td className="whitespace-nowrap px-2 py-2 text-right tabular-nums">
                      {formatBytes(p.totalBytes)}
                    </td>
                    <td className="whitespace-nowrap px-2 py-2 text-right tabular-nums text-text-secondary">
                      {formatBytes(p.sourceBytes)}
                    </td>
                    <td className="whitespace-nowrap px-2 py-2 text-right tabular-nums text-text-secondary">
                      {formatBytes(p.buildBytes)}
                    </td>
                    <td className="whitespace-nowrap px-2 py-2 text-right tabular-nums text-text-secondary">
                      {formatBytes(p.depsBytes)}
                    </td>
                    <td className="whitespace-nowrap px-2 py-2 text-right tabular-nums text-text-secondary">
                      {formatBytes(p.otherBytes)}
                    </td>
                    <td className="whitespace-nowrap px-2 py-2 text-right tabular-nums">
                      {candidateIdsForProject(p).length > 0
                        ? formatBytes(p.cleanableBytes)
                        : "—"}
                    </td>
                    <td className="whitespace-nowrap px-3 py-2 text-right">
                      {p.rust ? (
                        <Button
                          kind="ghost"
                          onClick={() =>
                            navigate(
                              `/cleanup/dev/rust?project=${encodeURIComponent(p.id)}`
                            )
                          }
                        >
                          {t("cleanup.disk.view_rust")}
                        </Button>
                      ) : null}
                    </td>
                  </tr>
                ))}
                {projects.length === 0 && (
                  <tr>
                    <td
                      colSpan={8}
                      className="px-3 py-8 text-center text-xs text-text-secondary"
                    >
                      {t("cleanup.dev.empty")}
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>
        </div>

        <div className="mt-3 overflow-hidden rounded-lg border border-border bg-card">
          <div className="border-b border-border bg-card-secondary px-3.5 py-2 text-sm font-medium">
            {t("cleanup.disk.repos_panel")}
          </div>
          {repos.length === 0 ? (
            <div className="px-3.5 py-6 text-center text-xs text-text-secondary">
              {t("cleanup.wt.empty")}
            </div>
          ) : (
            <ul>
              {repos.map((repo) => (
                <li
                  key={repo.repoRoot}
                  className="flex flex-wrap items-center gap-2 border-b border-border px-3.5 py-2.5 text-sm last:border-b-0"
                >
                  <span className="font-medium">{repo.repoName}</span>
                  <span className="text-xs text-text-muted">
                    {t("cleanup.disk.worktree_count", { n: repo.count })}
                  </span>
                  <span className="flex-1" />
                  <span className="text-xs text-text-secondary">
                    {t("cleanup.disk.wt_total", {
                      total: formatBytes(repo.total),
                    })}
                  </span>
                  <span className="text-xs text-text-secondary">
                    {t("cleanup.disk.wt_cleanable", {
                      bytes: formatBytes(repo.cleanable),
                    })}
                  </span>
                  <Button
                    kind="default"
                    onClick={() => navigate("/cleanup/dev/worktrees")}
                  >
                    {t("cleanup.disk.view_wt")}
                  </Button>
                </li>
              ))}
            </ul>
          )}
        </div>

        <p className="mt-3 text-xs text-text-muted">{t("cleanup.disk.note")}</p>
      </div>
    </div>
  );
}
