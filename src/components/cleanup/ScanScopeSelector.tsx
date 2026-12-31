import { useEffect, useMemo, useState } from "react";
import {
  HardDrive,
  FolderPlus,
  Plus,
  ShieldOff,
  Trash2,
  X,
} from "lucide-react";
import { Button, Notice, Tag } from "@/components/ui";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import { formatBytes, localizeBackendText } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanupDisk } from "@/store/cleanupDisk";
import type { ProtectionRule } from "@/types/cleanup";
import type { ScanScope, ScanScopeKind } from "@/types/cleanupR3";
import { cn } from "@/lib/utils";

/**
 * R7 unified ScanScope selector shared by Disk analysis, Large files and
 * Duplicates. Default is Entire Mac; custom paths/volume lists only appear
 * after the user explicitly picks those options.
 */
export function ScanScopeSelector({
  disabled = false,
}: {
  disabled?: boolean;
}) {
  const { t, locale } = useI18n();
  const scope = useCleanupDisk((s) => s.scanScope);
  const info = useCleanupDisk((s) => s.scopeInfo);
  const volumes = useCleanupDisk((s) => s.scopeVolumes);
  const loaded = useCleanupDisk((s) => s.scopeLoaded);
  const loading = useCleanupDisk((s) => s.scopeLoading);
  const error = useCleanupDisk((s) => s.scopeError);
  const loadScope = useCleanupDisk((s) => s.loadScope);
  const saveScope = useCleanupDisk((s) => s.saveScope);
  const setScopeDraft = useCleanupDisk((s) => s.setScopeDraft);
  const loadVolumes = useCleanupDisk((s) => s.loadScopeVolumes);
  const [showExclusions, setShowExclusions] = useState(false);
  const [showAdvancedPath, setShowAdvancedPath] = useState(false);
  const [pathInput, setPathInput] = useState("");
  const [rules, setRules] = useState<ProtectionRule[]>([]);
  const [exclusionInput, setExclusionInput] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!loaded) void loadScope();
  }, [loaded, loadScope]);

  useEffect(() => {
    if (scope.kind === "volumes" && volumes.length === 0) void loadVolumes();
  }, [scope.kind, volumes.length, loadVolumes]);

  const loadRules = async () => {
    try {
      const res = await cleanupApi.protectionsList();
      setRules(res.user.filter((r) => r.kind === "exclude"));
    } catch {
      // exclusions list is auxiliary; errors surface on add/save
    }
  };

  const toggleExclusions = () => {
    const next = !showExclusions;
    setShowExclusions(next);
    if (next) void loadRules();
  };

  useEffect(() => {
    if (!showExclusions) return;
    void loadRules();
  }, [showExclusions, info?.resolved.exclusions.length]);

  const applyScope = async (next: ScanScope) => {
    setBusy(true);
    const ok = await saveScope(next);
    setBusy(false);
    return ok;
  };

  const changeKind = (kind: ScanScopeKind) => {
    const next: ScanScope = {
      kind,
      volumes: kind === "volumes" ? scope.volumes : [],
      directories: kind === "directories" ? scope.directories : [],
      exclusions: scope.exclusions,
    };
    // Switching to Volumes/Custom folders before picking anything is a local
    // draft only; the backend validates and persists once a selection exists.
    setScopeDraft(next);
    const hasSelection =
      kind === "entireMac" ||
      kind === "home" ||
      (kind === "volumes" && next.volumes.length > 0) ||
      (kind === "directories" && next.directories.length > 0);
    if (hasSelection) void applyScope(next);
  };

  const addDir = async (path: string) => {
    const p = path.trim();
    if (!p) return;
    if (!p.startsWith("/")) {
      toast("error", t("cleanup.scope.advancedPathInvalid"));
      return;
    }
    const dirs = scope.directories.includes(p)
      ? scope.directories
      : [...scope.directories, p];
    const ok = await applyScope({
      ...scope,
      kind: "directories",
      directories: dirs,
    });
    if (ok) {
      setPathInput("");
      setShowAdvancedPath(false);
    }
  };

  const pickAndAdd = async () => {
    try {
      const picked = await cleanupApi.pickFolder();
      if (picked) await addDir(picked);
    } catch {
      toast("error", t("cleanup.disk.pickFailed"));
    }
  };

  const removeDir = (path: string) => {
    void applyScope({
      ...scope,
      directories: scope.directories.filter((d) => d !== path),
    });
  };

  const toggleVolume = (id: string) => {
    const set = new Set(scope.volumes);
    if (set.has(id)) set.delete(id);
    else set.add(id);
    const next: ScanScope = { ...scope, kind: "volumes", volumes: [...set] };
    setScopeDraft(next);
    if (next.volumes.length > 0) void applyScope(next);
  };

  const addExclusion = async (path: string) => {
    const p = path.trim();
    if (!p) return;
    if (!p.startsWith("/")) {
      toast("error", t("cleanup.scope.advancedPathInvalid"));
      return;
    }
    try {
      await cleanupApi.protectionsAdd("exclude", p, "scan exclusion");
      setExclusionInput("");
      await loadRules();
      await loadScope();
      const ok = await cleanupApi.protectionsList();
      setRules(ok.user.filter((r) => r.kind === "exclude"));
      toast("success", t("cleanup.scope.exclusionAdded"));
    } catch (e) {
      const msg = e as { message?: string };
      toast(
        "error",
        localizeBackendText(msg?.message ?? "", locale) ||
          t("cleanup.scope.exclusionFailed")
      );
    }
  };

  const pickExclusion = async () => {
    try {
      const picked = await cleanupApi.pickFolder();
      if (picked) await addExclusion(picked);
    } catch {
      toast("error", t("cleanup.scope.exclusionFailed"));
    }
  };

  const removeExclusion = async (id: string) => {
    try {
      await cleanupApi.protectionsRemove(id);
      await loadRules();
      await loadScope();
    } catch (e) {
      const msg = e as { message?: string };
      toast(
        "error",
        localizeBackendText(msg?.message ?? "", locale) ||
          t("cleanup.scope.exclusionFailed")
      );
    }
  };

  const listable = useMemo(
    () => volumes.filter((v) => v.selectable || v.role === "network"),
    [volumes]
  );
  const resolved =
    info && info.scope.kind === scope.kind ? info.resolved : null;
  const exclusionCount = resolved?.exclusions.length ?? 0;
  const rootCount = resolved?.roots.length ?? 0;

  return (
    <div className="mt-3 rounded-lg border border-border bg-card px-3 py-2.5">
      <div className="flex flex-wrap items-center gap-2">
        <label
          htmlFor="cleanup-scan-scope"
          className="text-xs font-semibold text-text-secondary"
        >
          {t("cleanup.scope.label")}
        </label>
        <select
          id="cleanup-scan-scope"
          aria-label={t("cleanup.scope.label")}
          value={scope.kind}
          disabled={disabled || loading || busy}
          onChange={(e) => changeKind(e.target.value as ScanScopeKind)}
          className="h-8 rounded-md border border-border bg-bg px-2 text-xs font-medium"
        >
          <option value="entireMac">{t("cleanup.scope.entireMac")}</option>
          <option value="home">{t("cleanup.scope.home")}</option>
          <option value="volumes">{t("cleanup.scope.volumes")}</option>
          <option value="directories">{t("cleanup.scope.directories")}</option>
        </select>
        <Button
          kind="ghost"
          className="h-8 px-2 text-xs"
          onClick={toggleExclusions}
        >
          <ShieldOff className="size-3.5" />
          {t("cleanup.scope.manageExclusions")}
          {exclusionCount > 0 && (
            <span className="ml-1 rounded bg-selected px-1.5 text-[11px] tabular-nums">
              {exclusionCount}
            </span>
          )}
        </Button>
        {resolved && (
          <span className="ml-auto text-[11px] text-text-muted">
            {t("cleanup.scope.summary", {
              roots: rootCount,
              excluded: exclusionCount,
            })}
          </span>
        )}
      </div>

      {!loaded || loading ? (
        <div className="mt-2 flex items-center gap-2 text-[11px] text-text-muted">
          <span className="spinner" aria-hidden="true" />
          {t("cleanup.scope.loading")}
        </div>
      ) : null}

      {info?.fallbackUsed && (
        <div className="mt-2">
          <Notice tone="warn">{t("cleanup.scope.fallbackNotice")}</Notice>
        </div>
      )}
      {error && (
        <div className="mt-2">
          <Notice tone="bad">{localizeBackendText(error, locale)}</Notice>
        </div>
      )}

      <p
        className="mt-2 text-[11px] text-text-muted"
        title={resolved?.rootsDisplay.join("  ·  ")}
      >
        {scope.kind === "entireMac" && t("cleanup.scope.entireMacDesc")}
        {scope.kind === "home" && t("cleanup.scope.homeDesc")}
        {resolved && resolved.rootsDisplay.length > 0 && (
          <span
            className="ml-1 inline-block max-w-full truncate align-bottom font-mono text-[11px] text-text-muted"
            title={resolved.rootsDisplay.join("  ·  ")}
          >
            {t("cleanup.scope.selectedRoots", {
              paths: resolved.rootsDisplay.join("  ·  "),
            })}
          </span>
        )}
      </p>
      {resolved && resolved.warnings.length > 0 && (
        <p className="mt-1 text-[11px] text-warning">
          {resolved.warnings
            .map((w) => {
              const idx = w.lastIndexOf(":");
              const code = idx >= 0 ? w.slice(idx + 1) : w;
              const path = idx >= 0 ? w.slice(0, idx) : "";
              const key = `cleanup.scope.warn.${code}`;
              if (!t(key, "")) return localizeBackendText(w, locale);
              return t(key, { path });
            })
            .join(" · ")}
        </p>
      )}

      {scope.kind === "volumes" && (
        <div className="mt-2.5">
          <div className="text-xs font-semibold">
            {t("cleanup.scope.volumesTitle")}
          </div>
          {scope.volumes.length === 0 && (
            <div className="mt-1 text-[11px] text-text-muted">
              {t("cleanup.scope.noVolumes")}
            </div>
          )}
          <ul className="mt-1.5 grid grid-cols-1 gap-1.5 md:grid-cols-2">
            {listable.map((v) => {
              const checked = scope.volumes.includes(v.id);
              return (
                <li key={v.id}>
                  <label
                    className={cn(
                      "flex cursor-pointer items-start gap-2 rounded-md border border-border px-2 py-1.5 text-xs",
                      !v.selectable && "cursor-not-allowed opacity-60",
                      checked && "border-accent bg-selected"
                    )}
                  >
                    <input
                      type="checkbox"
                      className="mt-0.5"
                      checked={checked}
                      disabled={!v.selectable || disabled || busy}
                      onChange={() => toggleVolume(v.id)}
                      aria-label={v.name}
                    />
                    <span className="min-w-0 flex-1">
                      <span className="flex flex-wrap items-center gap-1.5">
                        <HardDrive className="size-3.5 text-text-secondary" />
                        <span
                          className="truncate font-medium"
                          title={v.mountPoint}
                        >
                          {v.name}
                        </span>
                        <Tag tone="neutral">
                          {v.external
                            ? t("cleanup.scope.vol.external")
                            : v.network
                              ? t("cleanup.scope.vol.network")
                              : t("cleanup.scope.vol.internal")}
                        </Tag>
                        <Tag tone="neutral">{v.fsType}</Tag>
                        {v.readOnly && (
                          <Tag tone="wait">
                            {t("cleanup.scope.vol.readOnly")}
                          </Tag>
                        )}
                        {!v.accessible && v.role !== "network" && (
                          <Tag tone="bad">
                            {t("cleanup.scope.vol.unavailable")}
                          </Tag>
                        )}
                      </span>
                      <span className="mt-0.5 block text-[11px] tabular-nums text-text-secondary">
                        {t("cleanup.scope.vol.free", {
                          size: formatBytes(v.availableBytes),
                        })}{" "}
                        ·{" "}
                        {t("cleanup.scope.vol.total", {
                          size: formatBytes(v.totalBytes),
                        })}
                        {v.skipReason &&
                          ` · ${t(`cleanup.scope.skip.${v.skipReason}`, v.skipReason)}`}
                      </span>
                    </span>
                  </label>
                </li>
              );
            })}
          </ul>
        </div>
      )}

      {scope.kind === "directories" && (
        <div className="mt-2.5">
          <div className="flex flex-wrap items-center gap-1.5">
            {scope.directories.length === 0 && (
              <span className="text-[11px] text-text-muted">
                {t("cleanup.scope.noDirs")}
              </span>
            )}
            {scope.directories.map((d) => (
              <span
                key={d}
                className="flex max-w-full items-center gap-1 rounded-md bg-selected px-2 py-0.5 font-mono text-[11px]"
              >
                <span className="truncate" title={d}>
                  {d}
                </span>
                <button
                  type="button"
                  aria-label={t("cleanup.scope.removeDir", { path: d })}
                  onClick={() => removeDir(d)}
                  className="rounded p-0.5 hover:bg-hover"
                >
                  <X className="size-3" />
                </button>
              </span>
            ))}
          </div>
          <div className="mt-2 flex flex-wrap items-center gap-2">
            <Button
              kind="default"
              disabled={disabled || busy}
              onClick={() => void pickAndAdd()}
            >
              <FolderPlus className="size-3.5" />
              {t("cleanup.scope.addFolder")}
            </Button>
            <Button
              kind="ghost"
              className="h-8 px-2 text-xs"
              onClick={() => setShowAdvancedPath((v) => !v)}
            >
              {t("cleanup.scope.advancedPath")}
            </Button>
          </div>
          {showAdvancedPath && (
            <div className="mt-1.5 flex items-center gap-1.5">
              <input
                type="text"
                value={pathInput}
                onChange={(e) => setPathInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void addDir(pathInput);
                }}
                placeholder={t("cleanup.scope.advancedPathPlaceholder")}
                aria-label={t("cleanup.scope.advancedPathPlaceholder")}
                className="h-8 min-w-0 flex-1 rounded-md border border-border bg-bg px-2 font-mono text-xs"
              />
              <Button
                kind="default"
                disabled={!pathInput.trim() || busy}
                onClick={() => void addDir(pathInput)}
              >
                {t("cleanup.dev.path_confirm")}
              </Button>
            </div>
          )}
        </div>
      )}

      {showExclusions && (
        <div className="mt-2.5 rounded-md border border-border bg-card-secondary px-3 py-2">
          <div className="text-xs font-semibold">
            {t("cleanup.scope.exclusionsTitle")}
          </div>
          <p className="mt-0.5 text-[11px] text-text-secondary">
            {t("cleanup.scope.exclusionsDesc")}
          </p>
          <div className="mt-1.5 flex flex-wrap gap-1.5">
            {rules.length === 0 ? (
              <span className="text-[11px] text-text-muted">
                {t("cleanup.scope.noExclusions")}
              </span>
            ) : (
              rules.map((r) => (
                <span
                  key={r.id}
                  className="flex max-w-full items-center gap-1 rounded-md bg-selected px-2 py-0.5 font-mono text-[11px]"
                >
                  <span className="truncate" title={r.value}>
                    {r.value}
                  </span>
                  <button
                    type="button"
                    aria-label={t("cleanup.scope.removeExclusion", {
                      path: r.value,
                    })}
                    onClick={() => void removeExclusion(r.id)}
                    className="rounded p-0.5 hover:bg-hover"
                  >
                    <Trash2 className="size-3" />
                  </button>
                </span>
              ))
            )}
          </div>
          <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
            <Button kind="default" onClick={() => void pickExclusion()}>
              <FolderPlus className="size-3.5" />
              {t("cleanup.scope.addExclusion")}
            </Button>
            <input
              type="text"
              value={exclusionInput}
              onChange={(e) => setExclusionInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void addExclusion(exclusionInput);
              }}
              placeholder={t("cleanup.scope.advancedPathPlaceholder")}
              aria-label={t("cleanup.scope.addExclusion")}
              className="h-8 min-w-[180px] flex-1 rounded-md border border-border bg-bg px-2 font-mono text-xs"
            />
            <Button
              kind="ghost"
              disabled={!exclusionInput.trim()}
              onClick={() => void addExclusion(exclusionInput)}
            >
              <Plus className="size-3.5" />
              {t("cleanup.dev.path_confirm")}
            </Button>
          </div>
          <div className="mt-1 text-[11px] text-text-muted">
            {t("cleanup.scope.exclusionsImpact", { n: exclusionCount })}
          </div>
        </div>
      )}
    </div>
  );
}
