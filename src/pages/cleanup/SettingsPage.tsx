import { useEffect, useState, type ReactNode } from "react";
import { useNavigate } from "react-router-dom";
import { FolderPlus, Plus, Shield, Trash2 } from "lucide-react";
import { Button, Switch, Tag } from "@/components/ui";
import { CleanupPageShell, PageHeader } from "@/components/cleanup/r8";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import { localizeBackendText } from "@/lib/cleanupFormat";
import {
  preferRecommendedSelection,
  setPreferRecommendedSelection,
} from "@/lib/cleanupPrefs";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import { useCleanupDisk } from "@/store/cleanupDisk";

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="mb-6">
      <h2 className="mb-2 text-[14px] font-semibold">{title}</h2>
      <div className="cleanup-panel">{children}</div>
    </section>
  );
}

function Row({
  title,
  desc,
  children,
}: {
  title: string;
  desc?: string;
  children?: ReactNode;
}) {
  return (
    <div className="flex flex-wrap items-center gap-4 border-b border-border px-5 py-4 last:border-b-0">
      <div className="min-w-[200px] flex-1">
        <div className="text-[13px] font-medium">{title}</div>
        {desc ? (
          <p className="mt-1 text-xs leading-relaxed text-text-secondary">
            {desc}
          </p>
        ) : null}
      </div>
      {children ? (
        <div className="flex flex-wrap items-center gap-2">{children}</div>
      ) : null}
    </div>
  );
}

export function SettingsPage() {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const settings = useCleanup((s) => s.settings);
  const protections = useCleanup((s) => s.protections);
  const settingsError = useCleanup((s) => s.settingsError);
  const saveSettings = useCleanup((s) => s.saveSettings);
  const saveDevRoots = useCleanup((s) => s.saveDevRoots);
  const addProtection = useCleanup((s) => s.addProtection);
  const removeProtection = useCleanup((s) => s.removeProtection);
  const loadSettings = useCleanup((s) => s.loadSettings);

  const scanScope = useCleanupDisk((s) => s.scanScope);
  const scopeVolumes = useCleanupDisk((s) => s.scopeVolumes);
  const loadScope = useCleanupDisk((s) => s.loadScope);
  const saveScope = useCleanupDisk((s) => s.saveScope);
  const scopeLoading = useCleanupDisk((s) => s.scopeLoading);

  const [excludeInput, setExcludeInput] = useState("");
  const [protectInput, setProtectInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [scopeBusy, setScopeBusy] = useState(false);
  const [preferRecommended, setPreferRecommended] = useState(() =>
    preferRecommendedSelection()
  );

  useEffect(() => {
    void loadSettings();
    void loadScope();
  }, [loadSettings, loadScope]);

  const roots = settings?.devRoots ?? [];
  const userRules = protections?.user ?? [];
  const excludeRules = userRules.filter((r) => r.kind === "exclude");
  const appRules = userRules.filter((r) => r.kind === "app");
  const protectRules = userRules.filter(
    (r) => r.kind !== "exclude" && r.kind !== "app"
  );
  const externalVolumes = scopeVolumes.filter(
    (v) => v.selectable && v.external
  );
  const includeExternal =
    scanScope.kind === "volumes" &&
    scanScope.volumes.some((id) =>
      scopeVolumes.some((v) => v.id === id && v.external)
    );
  const customScope =
    scanScope.kind === "directories" || scanScope.kind === "home";

  const showError = (message: string) => {
    toast("error", localizeBackendText(message, locale));
  };

  const patchSettings = async (
    input: Parameters<typeof saveSettings>[0],
    successMessage?: string
  ) => {
    const ok = await saveSettings(input);
    if (ok) {
      if (successMessage) toast("success", successMessage);
    } else {
      showError(useCleanup.getState().settingsError ?? "");
    }
  };

  const toggleExternal = async (checked: boolean) => {
    if (customScope) return;
    setScopeBusy(true);
    const selectable = scopeVolumes.filter((v) => v.selectable);
    const scope = checked
      ? {
          kind: "volumes" as const,
          volumes: selectable.map((v) => v.id),
          directories: [],
          exclusions: scanScope.exclusions,
        }
      : {
          kind: "entireMac" as const,
          volumes: [],
          directories: [],
          exclusions: scanScope.exclusions,
        };
    const ok = await saveScope(scope);
    setScopeBusy(false);
    if (!ok) showError(useCleanupDisk.getState().scopeError ?? "");
  };

  const addExclude = async () => {
    const value = excludeInput.trim();
    if (!value) return;
    setBusy(true);
    const ok = await addProtection("exclude", value);
    setBusy(false);
    if (ok) setExcludeInput("");
    else showError(useCleanup.getState().settingsError ?? "");
  };

  const addProtect = async () => {
    const value = protectInput.trim();
    if (!value) return;
    setBusy(true);
    const ok = await addProtection("path", value);
    setBusy(false);
    if (ok) setProtectInput("");
    else showError(useCleanup.getState().settingsError ?? "");
  };

  const clearCustomRoots = async () => {
    setBusy(true);
    const ok = await saveDevRoots([]);
    setBusy(false);
    if (!ok) showError(useCleanup.getState().settingsError ?? "");
  };

  const addCustomRoot = async () => {
    setBusy(true);
    try {
      const picked = await cleanupApi.pickFolder();
      if (picked) {
        const ok = await saveDevRoots([...roots, picked]);
        if (!ok) showError(useCleanup.getState().settingsError ?? "");
      }
    } catch {
      showError(t("cleanup.settings.picker_failed"));
    } finally {
      setBusy(false);
    }
  };

  const keepDaysValue = settings?.keepDays ?? 7;
  const largeMbValue = settings?.largeFileThresholdMb ?? 100;
  const dupMbValue = settings?.duplicateMinSizeMb ?? 4;
  const keepOptions = Array.from(
    new Set([1, 3, 7, 14, 30, 90, keepDaysValue])
  ).sort((a, b) => a - b);

  return (
    <CleanupPageShell>
      <PageHeader title={t("cleanup.r8.settings.title")} />

      {settingsError ? (
        <div className="cleanup-notice" role="alert">
          {localizeBackendText(settingsError, locale)}
        </div>
      ) : null}

      <Section title={t("cleanup.r8.settings.scopeTitle")}>
        <Row
          title={t("cleanup.r8.settings.scopeRange")}
          desc={
            customScope
              ? t("cleanup.r8.settings.customScopeDesc")
              : t("cleanup.r8.settings.scopeRangeDesc")
          }
        >
          <span className="text-[13px] text-text-secondary">
            {customScope
              ? scanScope.kind === "home"
                ? t("cleanup.r8.settings.homeScope")
                : t("cleanup.r8.settings.customScope", {
                    n: scanScope.directories.length,
                  })
              : t("cleanup.r8.settings.wholeMac")}
          </span>
          {customScope ? (
            <Button
              kind="default"
              busy={scopeBusy}
              onClick={() => {
                setScopeBusy(true);
                void saveScope({
                  kind: "entireMac",
                  volumes: [],
                  directories: [],
                  exclusions: scanScope.exclusions,
                }).then((ok) => {
                  setScopeBusy(false);
                  if (!ok)
                    showError(useCleanupDisk.getState().scopeError ?? "");
                });
              }}
            >
              {t("cleanup.r8.settings.switchWholeMac")}
            </Button>
          ) : null}
        </Row>
        <Row
          title={t("cleanup.r8.settings.externalDisk")}
          desc={t("cleanup.r8.settings.externalDiskDesc")}
        >
          <Switch
            label={t("cleanup.r8.settings.externalDisk")}
            checked={includeExternal}
            disabled={
              scopeBusy ||
              scopeLoading ||
              customScope ||
              externalVolumes.length === 0
            }
            onChange={(checked) => void toggleExternal(checked)}
          />
        </Row>
        <Row
          title={t("cleanup.r8.settings.skippedFolders")}
          desc={t("cleanup.r8.settings.skippedFoldersDesc")}
        >
          <span className="text-xs text-text-secondary">
            {excludeRules.length}
          </span>
        </Row>
        <div className="border-t border-border px-5 py-3">
          <div className="flex flex-col gap-2">
            {excludeRules.map((rule) => (
              <div
                key={rule.id}
                className="flex items-center gap-2 rounded-md border border-border bg-card-secondary px-2.5 py-1.5 text-xs"
              >
                <span className="min-w-0 flex-1 break-all">{rule.value}</span>
                <Button
                  kind="ghost"
                  aria-label={t("cleanup.settings.remove_rule")}
                  onClick={() => void removeProtection(rule.id)}
                >
                  <Trash2 className="size-3.5" />
                </Button>
              </div>
            ))}
            <div className="flex flex-wrap items-center gap-2">
              <input
                value={excludeInput}
                onChange={(e) => setExcludeInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void addExclude();
                }}
                placeholder={t("cleanup.r8.settings.placeholderPath")}
                aria-label={t("cleanup.r8.settings.skippedFolders")}
                className="h-8 min-w-[200px] flex-1 rounded-md border border-border-strong bg-card px-2 text-xs outline-none focus:border-accent"
              />
              <Button
                kind="default"
                busy={busy}
                disabled={!excludeInput.trim()}
                onClick={() => void addExclude()}
              >
                <Plus className="size-3.5" aria-hidden />
                {t("cleanup.r8.settings.add")}
              </Button>
            </div>
          </div>
        </div>
      </Section>

      <Section title={t("cleanup.r8.settings.cleanProtect")}>
        <Row
          title={t("cleanup.r8.settings.keepRecent")}
          desc={t("cleanup.r8.settings.keepRecentDesc", { n: keepDaysValue })}
        >
          <select
            className="cleanup-select"
            aria-label={t("cleanup.r8.settings.keepRecent")}
            value={String(keepDaysValue)}
            onChange={(e) =>
              void patchSettings(
                { keepDays: Number(e.target.value) },
                t("cleanup.r8.settings.saved")
              )
            }
          >
            {keepOptions.map((d) => (
              <option key={d} value={String(d)}>
                {t("cleanup.r8.settings.keepDays")} {d}
              </option>
            ))}
          </select>
        </Row>
        <Row
          title={t("cleanup.r8.settings.preferRecommended")}
          desc={t("cleanup.r8.settings.preferRecommendedDesc")}
        >
          <Switch
            label={t("cleanup.r8.settings.preferRecommended")}
            checked={preferRecommended}
            onChange={(checked) => {
              setPreferRecommended(checked);
              setPreferRecommendedSelection(checked);
            }}
          />
        </Row>
        <Row title={t("cleanup.r8.settings.noCleanApps")}>
          <span className="text-xs text-text-secondary">{appRules.length}</span>
        </Row>
        {appRules.length > 0 ? (
          <div className="border-t border-border px-5 py-3">
            <div className="flex flex-col gap-2">
              {appRules.map((rule) => (
                <div
                  key={rule.id}
                  className="flex items-center gap-2 rounded-md border border-border bg-card-secondary px-2.5 py-1.5 text-xs"
                >
                  <Tag tone="wait">{t("cleanup.settings.kind.app")}</Tag>
                  <span className="min-w-0 flex-1 break-all">{rule.value}</span>
                  <Button
                    kind="ghost"
                    aria-label={t("cleanup.settings.remove_rule")}
                    onClick={() => void removeProtection(rule.id)}
                  >
                    <Trash2 className="size-3.5" />
                  </Button>
                </div>
              ))}
            </div>
          </div>
        ) : null}
        <Row title={t("cleanup.r8.settings.noCleanFiles")}>
          <span className="text-xs text-text-secondary">
            {protectRules.length}
          </span>
        </Row>
        <div className="border-t border-border px-5 py-3">
          <div className="flex flex-col gap-2">
            {protectRules.length === 0 ? (
              <div className="text-xs text-text-muted">
                {t("cleanup.settings.protect_empty")}
              </div>
            ) : null}
            {protectRules.map((rule) => (
              <div
                key={rule.id}
                className="flex items-center gap-2 rounded-md border border-border bg-card-secondary px-2.5 py-1.5 text-xs"
              >
                <Shield
                  className="size-3.5 flex-none text-text-muted"
                  aria-hidden
                />
                <div className="min-w-0 flex-1">
                  <div className="break-all">{rule.value}</div>
                  {rule.note ? (
                    <div className="text-text-muted">
                      {localizeBackendText(rule.note, locale)}
                    </div>
                  ) : null}
                </div>
                <Button
                  kind="ghost"
                  aria-label={t("cleanup.settings.remove_rule")}
                  onClick={() => void removeProtection(rule.id)}
                >
                  <Trash2 className="size-3.5" />
                </Button>
              </div>
            ))}
            <div className="flex flex-wrap items-center gap-2">
              <input
                value={protectInput}
                onChange={(e) => setProtectInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void addProtect();
                }}
                placeholder={t("cleanup.r8.settings.placeholderFile")}
                aria-label={t("cleanup.r8.settings.noCleanFiles")}
                className="h-8 min-w-[200px] flex-1 rounded-md border border-border-strong bg-card px-2 text-xs outline-none focus:border-accent"
              />
              <Button
                kind="default"
                busy={busy}
                disabled={!protectInput.trim()}
                onClick={() => void addProtect()}
              >
                <Shield className="size-3.5" aria-hidden />
                {t("cleanup.r8.settings.add")}
              </Button>
            </div>
          </div>
        </div>
        <details className="border-t border-border px-5 py-3 text-xs text-text-secondary">
          <summary className="cursor-pointer">
            {t("cleanup.r8.settings.builtin")}
          </summary>
          <ul className="mt-2 space-y-1">
            {(protections?.builtin ?? []).map((rule) => (
              <li key={rule.id} className="flex items-start gap-2">
                <Tag tone="wait">
                  {t(
                    `cleanup.settings.builtin.${rule.id.replace("builtin:", "")}.note`,
                    rule.note
                  )}
                </Tag>
              </li>
            ))}
          </ul>
        </details>
      </Section>

      <Section title={t("cleanup.r8.settings.fileFilters")}>
        <Row
          title={t("cleanup.r8.settings.largeThreshold")}
          desc={t("cleanup.r8.settings.largeThresholdDesc")}
        >
          <select
            className="cleanup-select"
            aria-label={t("cleanup.r8.settings.largeThreshold")}
            value={String(largeMbValue)}
            onChange={(e) =>
              void patchSettings(
                { largeFileThresholdMb: Number(e.target.value) },
                t("cleanup.r8.settings.saved")
              )
            }
          >
            {Array.from(new Set([50, 100, 500, 1024, largeMbValue]))
              .sort((a, b) => a - b)
              .map((mb) => (
                <option key={mb} value={String(mb)}>
                  {mb >= 1024 ? `${mb / 1024} GB` : `${mb} MB`}
                </option>
              ))}
          </select>
        </Row>
        <Row
          title={t("cleanup.r8.settings.dupeMin")}
          desc={t("cleanup.r8.settings.dupeMinDesc")}
        >
          <select
            className="cleanup-select"
            aria-label={t("cleanup.r8.settings.dupeMin")}
            value={String(dupMbValue)}
            onChange={(e) =>
              void patchSettings(
                { duplicateMinSizeMb: Number(e.target.value) },
                t("cleanup.r8.settings.saved")
              )
            }
          >
            {Array.from(new Set([1, 4, 10, 50, 100, dupMbValue]))
              .sort((a, b) => a - b)
              .map((mb) => (
                <option key={mb} value={String(mb)}>
                  {mb} MB
                </option>
              ))}
          </select>
        </Row>
      </Section>

      <Section title={t("cleanup.r8.settings.quarantine")}>
        <Row
          title={t("cleanup.r8.quarantine.title")}
          desc={t("cleanup.r8.settings.quarantineDesc")}
        >
          <Button
            kind="default"
            onClick={() => navigate("/cleanup/quarantine")}
          >
            {t("cleanup.r8.settings.viewQuarantine")}
          </Button>
        </Row>
      </Section>

      <Section title={t("cleanup.r8.settings.customDevRoots")}>
        <div className="px-5 py-4">
          <p className="text-xs leading-relaxed text-text-secondary">
            {t("cleanup.r8.settings.customDevRootsDesc")}
          </p>
          {roots.length > 0 ? (
            <div className="mt-3 flex flex-col gap-2">
              {roots.map((root) => (
                <div
                  key={root}
                  className="flex items-center gap-2 rounded-md border border-border bg-card-secondary px-2.5 py-1.5 text-xs"
                >
                  <span className="min-w-0 flex-1 break-all">{root}</span>
                  <Button
                    kind="ghost"
                    aria-label={t("cleanup.settings.remove_rule")}
                    onClick={() => {
                      setBusy(true);
                      void saveDevRoots(roots.filter((r) => r !== root)).then(
                        (ok) => {
                          setBusy(false);
                          if (!ok) {
                            showError(
                              useCleanup.getState().settingsError ?? ""
                            );
                          }
                        }
                      );
                    }}
                  >
                    <Trash2 className="size-3.5" />
                  </Button>
                </div>
              ))}
              <div className="mt-1 flex flex-wrap gap-2">
                <Button
                  kind="primary"
                  busy={busy}
                  onClick={() => void clearCustomRoots()}
                >
                  {t("cleanup.r8.settings.useWholeMac")}
                </Button>
                <Button
                  kind="default"
                  busy={busy}
                  onClick={() => void addCustomRoot()}
                >
                  <FolderPlus className="size-3.5" aria-hidden />
                  {t("cleanup.r8.settings.add")}
                </Button>
              </div>
            </div>
          ) : (
            <div className="mt-2 text-xs text-text-muted">
              {t("cleanup.r8.settings.wholeMac")}
            </div>
          )}
        </div>
      </Section>
    </CleanupPageShell>
  );
}

export default SettingsPage;
