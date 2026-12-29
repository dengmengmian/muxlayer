import { useMemo, useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import { ChevronLeft, ChevronRight, RefreshCw } from "lucide-react";
import { Button, Notice, Tag } from "@/components/ui";
import {
  formatBytes,
  formatDateTime,
  localizeBackendText,
  relativeTime,
  rowStatusLabelKey,
} from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import { Checkbox } from "@/components/cleanup/Bits";
import {
  SnapshotNotice,
  useSnapshotReadiness,
} from "@/components/cleanup/Snapshot";
import { cn } from "@/lib/utils";
import { findProjectById, type RustRow, type RowStatus } from "@/types/cleanup";

function rowTone(status: RowStatus) {
  switch (status) {
    case "cleanable":
      return "live";
    case "stat":
      return "neutral";
    case "protected":
      return "wait";
    case "blocked":
    case "unknown":
      return "warn";
    default:
      return "neutral";
  }
}

function buildStateTone(state: string) {
  if (state === "idle") return "live";
  if (state === "building" || state === "unknown") return "warn";
  return "neutral";
}

export function RustArtifactsPage() {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const [search] = useSearchParams();
  const projectId = search.get("project");
  const scan = useCleanup((s) => s.scan);
  const selected = useCleanup((s) => s.selected);
  const toggleCandidate = useCleanup((s) => s.toggleCandidate);
  const setSelection = useCleanup((s) => s.setSelection);
  const clearSelection = useCleanup((s) => s.clearSelection);
  const createPlan = useCleanup((s) => s.createPlan);
  const planBusy = useCleanup((s) => s.planBusy);
  const planError = useCleanup((s) => s.planError);
  const planDialogOpen = useCleanup((s) => s.planDialogOpen);
  const startScan = useCleanup((s) => s.startScan);
  const { snapshotUsable, scanning, refreshing } = useSnapshotReadiness();
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [mode, setMode] = useState<"light" | "standard" | "full" | "custom">(
    "light"
  );

  const project = findProjectById(scan, projectId);

  const candidateMap = useMemo(() => {
    const map = new Map<string, { bytes: number; projectId: string }>();
    for (const p of scan?.projects ?? []) {
      for (const row of p.rust?.profiles.flatMap((pr) => pr.rows) ?? []) {
        if (row.candidateId && row.status === "cleanable") {
          map.set(row.candidateId, {
            bytes: row.reclaimableBytes,
            projectId: p.id,
          });
        }
      }
      for (const asset of p.assets ?? []) {
        if (asset.cleanable) {
          map.set(asset.id, {
            bytes: asset.reclaimableBytes,
            projectId: p.id,
          });
        }
      }
    }
    return map;
  }, [scan]);

  const projectCandidateIds = project?.rust
    ? project.rust.profiles
        .flatMap((profile) => profile.rows)
        .filter((row) => row.status === "cleanable" && row.candidateId !== null)
        .map((row) => row.candidateId as string)
    : [];
  const effectiveSelectedIds = projectCandidateIds.filter((id) =>
    selected.has(id)
  );
  let selectedBytes = 0;
  for (const id of effectiveSelectedIds) {
    selectedBytes += candidateMap.get(id)?.bytes ?? 0;
  }
  let otherProjectSelected = 0;
  if (projectId) {
    for (const id of selected) {
      if (candidateMap.has(id) && candidateMap.get(id)?.projectId !== projectId)
        otherProjectSelected += 1;
    }
  }

  if (!scan) {
    return (
      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
        <div className="mx-auto w-full max-w-[1320px] px-5 pt-4">
          <button
            type="button"
            className="link flex items-center gap-1 text-xs"
            onClick={() => navigate("/cleanup/dev")}
          >
            <ChevronLeft className="size-3.5" />
            {t("cleanup.rust.back_projects")}
          </button>
          <div className="mt-6 flex flex-col items-center gap-3 rounded-lg border border-border bg-card px-6 py-10 text-center">
            <h2 className="text-sm font-semibold">
              {t("cleanup.rust.project_not_found")}
            </h2>
            <Button
              kind="primary"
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
    );
  }

  if (!project) {
    return (
      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
        <div className="mx-auto w-full max-w-[1320px] px-5 pt-4">
          <button
            type="button"
            className="link flex items-center gap-1 text-xs"
            onClick={() => navigate("/cleanup/dev")}
          >
            <ChevronLeft className="size-3.5" />
            {t("cleanup.rust.back_projects")}
          </button>
          <div className="mt-3">
            <SnapshotNotice />
          </div>
          <div className="mt-6">
            <Notice tone="warn">{t("cleanup.rust.project_not_found")}</Notice>
          </div>
        </div>
      </div>
    );
  }

  const rust = project.rust;
  const rows: RustRow[] = rust ? rust.profiles.flatMap((p) => p.rows) : [];
  const cleanable = rows.filter(
    (r) => r.status === "cleanable" && r.candidateId
  );
  const incrementalRows = cleanable.filter(
    (r) => r.kind === "incremental_unit"
  );
  const profileRows = cleanable.filter(
    (r) => r.kind === "profile_artifacts" || r.kind === "unit_artifacts"
  );
  const standardRows = cleanable.filter((r) => r.defaultSelected);
  const stat = rows.filter((r) => r.status === "stat");
  const protectedRows = rows.filter((r) => r.status === "protected");
  const unknown = rows.filter(
    (r) => r.status === "blocked" || r.status === "unknown"
  );
  const allHereSelected =
    projectCandidateIds.length > 0 &&
    effectiveSelectedIds.length === projectCandidateIds.length;

  const switchMode = (next: "light" | "standard" | "full" | "custom") => {
    if (!snapshotUsable) return;
    setMode(next);
    clearSelection();
    if (next !== "custom") {
      const ids = (
        next === "light"
          ? incrementalRows
          : next === "standard"
            ? standardRows
            : cleanable
      )
        .map((r) => r.candidateId)
        .filter((id): id is string => Boolean(id));
      if (ids.length > 0) setSelection(ids, true);
    }
  };

  const renderRow = (row: RustRow) => {
    const isCleanable = row.status === "cleanable" && row.candidateId !== null;
    const checked =
      isCleanable && row.candidateId !== null && selected.has(row.candidateId);
    const open = Boolean(expanded[row.id]);
    return (
      <div key={row.id} className="border-b border-border last:border-b-0">
        <div className="flex items-start gap-2.5 px-3.5 py-2.5">
          <div className="mt-0.5">
            <Checkbox
              checked={checked}
              disabled={!isCleanable || !snapshotUsable}
              label={`${row.name} (${row.profile}${row.triple ? ` / ${row.triple}` : ""})`}
              title={
                !snapshotUsable
                  ? t("cleanup.snapshot.readonly_tip")
                  : isCleanable
                    ? row.name
                    : localizeBackendText(
                        row.reasons[0] ?? t("cleanup.rust.mode_suffix"),
                        locale
                      )
              }
              onChange={() => {
                if (row.candidateId && snapshotUsable) {
                  if (mode !== "custom") setMode("custom");
                  toggleCandidate(row.candidateId);
                }
              }}
            />
          </div>
          <div className="min-w-0 flex-1">
            <div className="break-all font-mono text-[13px] font-medium">
              {row.kind === "unit_artifacts"
                ? t("cleanup.rust.unit_row_name", {
                    n: String(row.unitCount ?? 0),
                  })
                : row.name}
            </div>
            <div className="mt-0.5 break-all font-mono text-[11px] text-text-muted">
              {row.path}
            </div>
            <div className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-[11px] text-text-secondary">
              {row.status === "cleanable" &&
                row.reclaimableBytes !== row.allocatedBytes && (
                  <span>
                    {t("cleanup.rust.row.reclaimable", {
                      bytes: formatBytes(row.reclaimableBytes),
                    })}
                  </span>
                )}
              {row.sharedHardlinkBytes > 0 && (
                <span className="text-warning">
                  {t("cleanup.rust.row.shared_hardlink", {
                    bytes: formatBytes(row.sharedHardlinkBytes),
                  })}
                </span>
              )}
              {row.newestMtimeMs && row.kind === "incremental_unit" && (
                <span>
                  {relativeTime(row.newestMtimeMs, locale) ??
                    t("cleanup.unknown")}
                </span>
              )}
              {row.kind === "profile_artifacts" && (
                <>
                  <Tag>{t("cleanup.rust.kind.profile_artifacts")}</Tag>
                  {row.requiresRebuild && (
                    <Tag tone="wait">{t("cleanup.asset.rebuild")}</Tag>
                  )}
                  {row.defaultSelected && (
                    <Tag tone="live">{t("cleanup.rust.stale_bundle")}</Tag>
                  )}
                </>
              )}
              {row.kind === "unit_artifacts" && (
                <>
                  <Tag tone="live">{t("cleanup.rust.kind.unit_artifacts")}</Tag>
                  {row.requiresRebuild && (
                    <Tag tone="wait">{t("cleanup.asset.rebuild")}</Tag>
                  )}
                  {row.defaultSelected && (
                    <Tag tone="live">{t("cleanup.rust.stale_bundle")}</Tag>
                  )}
                </>
              )}
              {row.reasons.map((reason, i) => (
                <span key={i} className="text-text-secondary">
                  {localizeBackendText(reason, locale)}
                </span>
              ))}
            </div>
            <button
              type="button"
              className="mt-1 flex items-center gap-1 text-[11px] text-text-muted hover:text-text-primary"
              onClick={() =>
                setExpanded((prev) => ({ ...prev, [row.id]: !prev[row.id] }))
              }
            >
              {open ? (
                <ChevronRight className="size-3 rotate-90" aria-hidden="true" />
              ) : (
                <ChevronRight className="size-3" aria-hidden="true" />
              )}
              {t("cleanup.rust.expand_details")}
            </button>
            {open && (
              <dl className="mt-2 grid grid-cols-[110px_minmax(0,1fr)] gap-x-3 gap-y-1 rounded-md bg-card-secondary px-3 py-2 text-[11px]">
                <dt className="text-text-secondary">
                  {t("cleanup.rust.detail_path")}
                </dt>
                <dd className="break-all font-mono">{row.path}</dd>
                <dt className="text-text-secondary">
                  {t("cleanup.rust.col.profile")}
                </dt>
                <dd className="font-mono">{row.profile}</dd>
                <dt className="text-text-secondary">
                  {t("cleanup.rust.detail_files")}
                </dt>
                <dd className="tabular-nums">{row.files}</dd>
                <dt className="text-text-secondary">
                  {t("cleanup.rust.detail_mtime")}
                </dt>
                <dd>{formatDateTime(row.newestMtimeMs, locale)}</dd>
                <dt className="text-text-secondary">
                  {t("cleanup.rust.col.size")}
                </dt>
                <dd className="tabular-nums">
                  {formatBytes(row.allocatedBytes)} ·{" "}
                  {t("cleanup.rust.detail_logical", {
                    n: row.logicalBytes.toLocaleString(),
                  })}
                </dd>
                {isCleanable && (
                  <>
                    <dt className="text-text-secondary">
                      {t("cleanup.plan.size")}
                    </dt>
                    <dd className="tabular-nums">
                      {formatBytes(row.reclaimableBytes)}
                    </dd>
                    <dt className="text-text-secondary">
                      {t("cleanup.rust.detail_lock")}
                    </dt>
                    <dd>{t("cleanup.rust.detail_lock_present")}</dd>
                  </>
                )}
              </dl>
            )}
          </div>
          <div className="flex flex-none flex-col items-end gap-1">
            <span className="whitespace-nowrap text-sm font-medium tabular-nums">
              {formatBytes(row.allocatedBytes)}
            </span>
            <Tag tone={rowTone(row.status)}>
              {t(rowStatusLabelKey(row.status))}
            </Tag>
            <span className="text-[11px] text-text-muted">{row.profile}</span>
          </div>
        </div>
      </div>
    );
  };

  const section = (title: string, list: RustRow[]) =>
    list.length > 0 ? (
      <div className="mt-3 overflow-hidden rounded-lg border border-border bg-card">
        <div className="flex items-center gap-2 border-b border-border bg-card-secondary px-3.5 py-2 text-xs font-medium">
          <span>{title}</span>
          <span className="text-text-muted">
            {formatBytes(list.reduce((s, r) => s + r.allocatedBytes, 0))}
          </span>
        </div>
        {list.map(renderRow)}
      </div>
    ) : null;

  return (
    <div className="flex min-h-0 flex-1">
      <div className="flex min-w-0 flex-1 flex-col">
        <div className="min-h-0 flex-1 overflow-y-auto px-5">
          <div className="mx-auto max-w-[1320px] pb-6 pt-4">
            <div className="flex flex-wrap items-center gap-1.5 text-xs text-text-secondary">
              <Link to="/cleanup/dev" className="hover:text-text-primary">
                {t("cleanup.tab.dev")}
              </Link>
              <ChevronRight className="size-3" aria-hidden="true" />
              <button
                type="button"
                className="hover:text-text-primary"
                onClick={() => navigate("/cleanup/dev")}
              >
                {project.name}
              </button>
              <ChevronRight className="size-3" aria-hidden="true" />
              <span className="text-text-primary">
                {t("cleanup.rust.title")}
              </span>
            </div>
            <div className="mt-3">
              <SnapshotNotice />
            </div>
            <div className="mt-1 flex flex-wrap items-start justify-between gap-2">
              <div className="min-w-0">
                <h2 className="text-[17px] font-semibold">
                  {t("cleanup.rust.title")}
                </h2>
                <p className="mt-0.5 text-xs text-text-secondary">
                  {t("cleanup.rust.subtitle")}
                </p>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                {rust && (
                  <Tag tone={buildStateTone(rust.buildState)}>
                    {t(`cleanup.rust.build_state.${rust.buildState}`)}
                  </Tag>
                )}
                {rust?.customDir && (
                  <Tag>{t("cleanup.rust.custom_dir_note")}</Tag>
                )}
              </div>
            </div>

            {!rust ? (
              <div className="mt-6 flex flex-col items-center gap-2 rounded-lg border border-border bg-card px-6 py-10 text-center">
                <h3 className="text-sm font-semibold">
                  {t("cleanup.rust.empty_title")}
                </h3>
                <p className="text-xs text-text-secondary">
                  {t("cleanup.rust.empty_desc")}
                </p>
              </div>
            ) : (
              <>
                <div className="mt-3 flex flex-col gap-2 rounded-lg border border-border bg-card px-3.5 py-2.5 text-xs">
                  <div className="flex flex-wrap items-center gap-x-6 gap-y-1">
                    <span>
                      <span className="text-text-secondary">
                        {t("cleanup.rust.target_dir")}:{" "}
                      </span>
                      <span className="break-all font-mono">
                        {rust.targetDir ?? "—"}
                      </span>
                    </span>
                    {!rust.sameDir && (
                      <span>
                        <span className="text-text-secondary">
                          {t("cleanup.rust.build_dir")}:{" "}
                        </span>
                        <span className="break-all font-mono">
                          {rust.buildDir ?? "—"}
                        </span>
                      </span>
                    )}
                    {rust.sameDir && (
                      <span className="text-text-muted">
                        {t("cleanup.rust.same_dir")}
                      </span>
                    )}
                    <span>
                      <span className="text-text-secondary">
                        {t("cleanup.rust.workspace")}:{" "}
                      </span>
                      <span className="break-all font-mono">
                        {rust.workspaceRoot}
                      </span>
                    </span>
                    <span>
                      <span className="text-text-secondary">
                        {t("cleanup.rust.cargo_version")}:{" "}
                      </span>
                      <span className="font-mono">
                        {rust.cargoVersion || "—"}
                      </span>{" "}
                      <Tag tone={rust.cargoVersionVerified ? "live" : "warn"}>
                        {rust.cargoVersionVerified
                          ? t("cleanup.rust.verified")
                          : t("cleanup.rust.unverified")}
                      </Tag>
                    </span>
                    <Tag tone={buildStateTone(rust.buildState)}>
                      {t(`cleanup.rust.build_state.${rust.buildState}`)}
                    </Tag>
                  </div>
                  {rust.shared && (
                    <Notice tone="warn">
                      {t("cleanup.rust.shared_notice")}
                    </Notice>
                  )}
                  {rust.outsideAuthorized && (
                    <Notice tone="warn">
                      {t("cleanup.rust.outside_notice")}
                    </Notice>
                  )}
                  {rust.error && (
                    <Notice tone="bad">
                      {localizeBackendText(rust.error, locale)}
                    </Notice>
                  )}
                  {rust.buildStateReasons
                    .filter(() => !rust.shared && !rust.outsideAuthorized)
                    .map((reason, i) => (
                      <div key={i} className="text-warning">
                        {localizeBackendText(reason, locale)}
                      </div>
                    ))}
                </div>

                <div className="mt-2 rounded-lg border border-border bg-card px-3.5 py-3">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-xs font-medium">
                      {t("cleanup.rust.mode_label")}
                    </span>
                    {(
                      [
                        ["light", "cleanup.rust.mode.light"],
                        ["standard", "cleanup.rust.mode.standard"],
                        ["full", "cleanup.rust.mode.full"],
                        ["custom", "cleanup.rust.mode.custom"],
                      ] as const
                    ).map(([value, key]) => (
                      <button
                        key={value}
                        type="button"
                        disabled={!snapshotUsable}
                        title={
                          snapshotUsable
                            ? undefined
                            : t("cleanup.snapshot.readonly_tip")
                        }
                        onClick={() => switchMode(value)}
                        aria-pressed={mode === value}
                        className={cn(
                          "rounded-md border px-2.5 py-1 text-xs disabled:cursor-not-allowed disabled:opacity-50",
                          mode === value
                            ? "border-accent bg-selected font-medium text-text-primary"
                            : "border-border bg-card text-text-secondary hover:bg-hover"
                        )}
                      >
                        {t(key)}
                      </button>
                    ))}
                  </div>
                  <ul className="mt-2 list-disc space-y-0.5 pl-4 text-[11px] text-text-secondary">
                    <li>{t(`cleanup.rust.mode_desc.${mode}`)}</li>
                    <li>
                      {t("cleanup.rust.mode_counts", {
                        incremental: incrementalRows.length,
                        profile: profileRows.length,
                        standard: standardRows.length,
                      })}
                    </li>
                  </ul>
                </div>

                {rust.profiles.length === 0 && !rust.error && (
                  <Notice tone="neutral">
                    {t("cleanup.rust.no_profiles")}
                  </Notice>
                )}

                {section(
                  t("cleanup.rust.section_cleanable_r2", {
                    n: cleanable.length,
                  }),
                  cleanable
                )}
                {section(
                  t("cleanup.rust.section_stat", { n: stat.length }),
                  stat
                )}
                {section(
                  t("cleanup.rust.section_protected", {
                    n: protectedRows.length,
                  }),
                  protectedRows
                )}
                {section(
                  t("cleanup.rust.section_unknown", { n: unknown.length }),
                  unknown
                )}

                {rows.length > 0 && cleanable.length === 0 && (
                  <div className="mt-3">
                    <Notice tone="neutral">
                      {t("cleanup.rust.selection_cleared")}
                    </Notice>
                  </div>
                )}
              </>
            )}
          </div>
        </div>

        {rust && (
          <div className="flex-none border-t border-border bg-bg px-5 py-2.5">
            <div className="mx-auto flex max-w-[1320px] flex-wrap items-center gap-x-3 gap-y-2">
              <div className="min-w-0 flex-1">
                {effectiveSelectedIds.length > 0 ? (
                  <div className="text-sm text-text-secondary">
                    {t("cleanup.rust.selected_summary", {
                      n: effectiveSelectedIds.length,
                      bytes: formatBytes(selectedBytes),
                    })}
                    {otherProjectSelected > 0 && (
                      <span className="ml-2 text-warning">
                        {t("cleanup.rust.other_projects", {
                          n: otherProjectSelected,
                        })}
                      </span>
                    )}
                  </div>
                ) : (
                  <div className="text-xs text-text-muted">
                    {cleanable.length > 0
                      ? t("cleanup.dev.no_selection")
                      : t("cleanup.rust.selection_cleared")}
                  </div>
                )}
                {planError && !planDialogOpen && (
                  <div className="mt-0.5 text-xs text-error" role="alert">
                    {t(`cleanup.error.${planError.code}`, planError.message)}
                  </div>
                )}
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  kind="default"
                  disabled={
                    cleanable.length === 0 || allHereSelected || !snapshotUsable
                  }
                  onClick={() => {
                    const ids = cleanable
                      .map((r) => r.candidateId)
                      .filter((id): id is string => Boolean(id));
                    setSelection(ids, true);
                  }}
                >
                  {t("cleanup.rust.select_all")}
                </Button>
                <Button
                  kind="default"
                  disabled={effectiveSelectedIds.length === 0}
                  onClick={() => setSelection(effectiveSelectedIds, false)}
                >
                  {t("cleanup.rust.clear_selection")}
                </Button>
                <Button kind="default" onClick={() => navigate("/cleanup/dev")}>
                  {t("cleanup.rust.back_projects")}
                </Button>
                <Button
                  kind="primary"
                  busy={planBusy}
                  disabled={
                    effectiveSelectedIds.length === 0 || !snapshotUsable
                  }
                  onClick={() => void createPlan(effectiveSelectedIds)}
                >
                  {t("cleanup.rust.generate_plan")}
                </Button>
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
