import { useEffect, useState } from "react";
import { FolderPlus, Plus, RefreshCw, Shield, Trash2, X } from "lucide-react";
import { Button, Notice, Tag } from "@/components/ui";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import { localizeBackendText } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";

export function SettingsPage() {
  const { t, locale } = useI18n();
  const settings = useCleanup((s) => s.settings);
  const protections = useCleanup((s) => s.protections);
  const settingsError = useCleanup((s) => s.settingsError);
  const status = useCleanup((s) => s.status);
  const refreshing = useCleanup((s) => s.refreshing);
  const saveSettings = useCleanup((s) => s.saveSettings);
  const saveDevRoots = useCleanup((s) => s.saveDevRoots);
  const addProtection = useCleanup((s) => s.addProtection);
  const removeProtection = useCleanup((s) => s.removeProtection);
  const startScan = useCleanup((s) => s.startScan);
  const loadSettings = useCleanup((s) => s.loadSettings);

  const [keepDays, setKeepDays] = useState("7");
  const [concurrency, setConcurrency] = useState("2");
  const [ttl, setTtl] = useState("10");
  const [dirty, setDirty] = useState(false);
  const [rootInput, setRootInput] = useState("");
  const [excludeInput, setExcludeInput] = useState("");
  const [protectKind, setProtectKind] = useState("path");
  const [largeMb, setLargeMb] = useState("100");
  const [dupMb, setDupMb] = useState("4");
  const [scope, setScope] = useState<Record<string, boolean>>({
    temp: true,
    appCache: true,
    cacheGeneric: true,
    logs: true,
    crashReports: true,
    browserCache: true,
    installers: true,
    leftovers: true,
  });
  const [extraDirInput, setExtraDirInput] = useState("");
  const [protectValue, setProtectValue] = useState("");
  const [protectNote, setProtectNote] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    // Refresh settings + custom protection/exclusion rules on mount so rules
    // created by other modules (e.g. large-file exclude) are visible here.
    void loadSettings();
  }, [loadSettings]);

  useEffect(() => {
    if (!settings || dirty) return;
    setKeepDays(String(settings.keepDays));
    setConcurrency(String(settings.scanConcurrency));
    setTtl(String(settings.planTtlMinutes));
    setLargeMb(String(settings.largeFileThresholdMb ?? 100));
    setDupMb(String(settings.duplicateMinSizeMb ?? 4));
    if (settings.smartScopeJson) {
      try {
        const parsed = JSON.parse(settings.smartScopeJson) as Record<
          string,
          boolean
        >;
        setScope((cur) => ({ ...cur, ...parsed }));
      } catch {
        // ignore malformed legacy value; defaults remain
      }
    }
  }, [settings, dirty]);

  const roots = settings?.devRoots ?? [];
  const userRules = protections?.user ?? [];
  const excludeRules = userRules.filter((r) => r.kind === "exclude");
  const protectRules = userRules.filter((r) => r.kind !== "exclude");
  const scanning = status?.state === "running";

  const pickRoot = async () => {
    setLocalError(null);
    setBusy(true);
    try {
      const picked = await cleanupApi.pickFolder();
      if (picked) await saveDevRoots([...roots, picked]);
    } catch {
      setLocalError(t("cleanup.settings.picker_failed"));
    } finally {
      setBusy(false);
    }
  };

  const addRoot = async () => {
    const value = rootInput.trim();
    if (!value) return;
    setLocalError(null);
    setBusy(true);
    const ok = await saveDevRoots([...roots, value]);
    setBusy(false);
    if (ok) setRootInput("");
  };

  const removeRoot = async (path: string) => {
    setLocalError(null);
    setBusy(true);
    await saveDevRoots(roots.filter((r) => r !== path));
    setBusy(false);
  };

  const submitSettings = async () => {
    const kd = Number(keepDays);
    const sc = Number(concurrency);
    const ttlMinutes = Number(ttl);
    if (!Number.isInteger(kd) || kd < 0 || kd > 365) {
      setLocalError(t("cleanup.error.INVALID_INPUT"));
      return;
    }
    if (!Number.isInteger(sc) || sc < 1 || sc > 4) {
      setLocalError(t("cleanup.error.INVALID_INPUT"));
      return;
    }
    if (!Number.isInteger(ttlMinutes) || ttlMinutes < 5 || ttlMinutes > 60) {
      setLocalError(t("cleanup.error.INVALID_INPUT"));
      return;
    }
    const large = Number(largeMb);
    const dup = Number(dupMb);
    if (!Number.isInteger(large) || large < 1 || large > 102400) {
      setLocalError(t("cleanup.error.INVALID_INPUT"));
      return;
    }
    if (!Number.isInteger(dup) || dup < 0 || dup > 102400) {
      setLocalError(t("cleanup.error.INVALID_INPUT"));
      return;
    }
    setLocalError(null);
    setBusy(true);
    const ok = await saveSettings({
      keepDays: kd,
      scanConcurrency: sc,
      planTtlMinutes: ttlMinutes,
      largeFileThresholdMb: large,
      duplicateMinSizeMb: dup,
      smartScopeJson: JSON.stringify(scope),
      appExtraDirs: settings?.appExtraDirs ?? [],
    });
    setBusy(false);
    if (ok) {
      setDirty(false);
      toast("success", t("cleanup.settings.saved"));
    }
  };

  const submitExclude = async () => {
    const value = excludeInput.trim();
    if (!value) return;
    setLocalError(null);
    setBusy(true);
    const ok = await addProtection("exclude", value, undefined);
    setBusy(false);
    if (ok) setExcludeInput("");
    else setLocalError(t("cleanup.settings.add_rule_failed"));
  };

  const submitProtect = async () => {
    const value = protectValue.trim();
    if (!value) return;
    setLocalError(null);
    setBusy(true);
    const ok = await addProtection(
      protectKind,
      value,
      protectNote.trim() || undefined
    );
    setBusy(false);
    if (ok) {
      setProtectValue("");
      setProtectNote("");
    } else setLocalError(t("cleanup.settings.add_rule_failed"));
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
      <div className="mx-auto w-full max-w-[960px] px-5 pb-10 pt-4">
        <h2 className="text-[17px] font-semibold">
          {t("cleanup.settings.title")}
        </h2>
        <p className="mt-0.5 text-xs text-text-secondary">
          {t("cleanup.settings.subtitle")}
        </p>

        {settingsError && (
          <div className="mt-3">
            <Notice tone="bad">
              {localizeBackendText(settingsError, locale)}
            </Notice>
          </div>
        )}
        {localError && (
          <div className="mt-3">
            <Notice tone="bad">
              {localizeBackendText(localError, locale)}
            </Notice>
          </div>
        )}

        <section className="mt-4 rounded-lg border border-border bg-card p-4">
          <div className="flex items-start justify-between gap-2">
            <div>
              <h3 className="text-sm font-semibold">
                {t("cleanup.settings.scope")}
              </h3>
              <p className="text-xs text-text-secondary">
                {t("cleanup.settings.scope_hint")}
              </p>
            </div>
            <Button
              kind="default"
              busy={scanning}
              disabled={scanning || !!refreshing}
              onClick={() => void startScan()}
            >
              <RefreshCw className="size-3.5" />
              {t("cleanup.settings.scan")}
            </Button>
          </div>
          <div className="mt-3 flex flex-col gap-2">
            {roots.length === 0 && (
              <div className="text-xs text-text-muted">
                {t("cleanup.settings.roots_empty")}
              </div>
            )}
            {roots.map((root) => (
              <div
                key={root}
                className="flex items-center gap-2 rounded-md border border-border bg-card-secondary px-2.5 py-1.5"
              >
                <span className="min-w-0 flex-1 break-all font-mono text-xs">
                  {root}
                </span>
                <Button
                  kind="ghost"
                  disabled={busy || scanning}
                  onClick={() => void removeRoot(root)}
                >
                  <X className="size-3.5" />
                  {t("cleanup.settings.remove")}
                </Button>
              </div>
            ))}
            <div className="flex flex-wrap items-center gap-2">
              <Button
                kind="default"
                busy={busy}
                disabled={scanning || busy}
                onClick={() => void pickRoot()}
              >
                <FolderPlus className="size-3.5" />
                {t("cleanup.settings.add_folder")}
              </Button>
              <input
                value={rootInput}
                onChange={(e) => setRootInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void addRoot();
                }}
                placeholder={t("cleanup.dev.path_placeholder")}
                aria-label={t("cleanup.settings.add_path")}
                className="h-8 min-w-[220px] flex-1 rounded-md border border-border-strong bg-card px-2 font-mono text-xs outline-none focus:border-accent"
              />
              <Button
                kind="default"
                busy={busy}
                disabled={!rootInput.trim() || scanning || busy}
                onClick={() => void addRoot()}
              >
                <Plus className="size-3.5" />
                {t("cleanup.dev.path_confirm")}
              </Button>
            </div>
          </div>
        </section>

        <section className="mt-3 rounded-lg border border-border bg-card p-4">
          <h3 className="text-sm font-semibold">
            {t("cleanup.settings.options")}
          </h3>
          <div className="mt-3 flex flex-col gap-3">
            <SettingInput
              label={t("cleanup.settings.keep_days")}
              hint={t("cleanup.settings.keep_days_hint")}
              value={keepDays}
              min={0}
              max={365}
              onChange={(v) => {
                setKeepDays(v);
                setDirty(true);
              }}
            />
            <SettingInput
              label={t("cleanup.settings.concurrency")}
              hint={t("cleanup.settings.concurrency_hint")}
              value={concurrency}
              min={1}
              max={4}
              onChange={(v) => {
                setConcurrency(v);
                setDirty(true);
              }}
            />
            <SettingInput
              label={t("cleanup.settings.ttl")}
              hint={t("cleanup.settings.ttl_hint")}
              value={ttl}
              min={5}
              max={60}
              onChange={(v) => {
                setTtl(v);
                setDirty(true);
              }}
            />
            <div>
              <Button
                kind="primary"
                busy={busy}
                onClick={() => void submitSettings()}
              >
                {t("cleanup.settings.save")}
              </Button>
            </div>
          </div>
        </section>

        <section className="mt-3 rounded-lg border border-border bg-card p-4">
          <h3 className="text-sm font-semibold">
            {t("cleanup.settings.r3_title")}
          </h3>
          <p className="text-xs text-text-secondary">
            {t("cleanup.settings.r3_hint")}
          </p>
          <div className="mt-3 flex flex-col gap-3">
            <SettingInput
              label={t("cleanup.settings.large_threshold")}
              hint={t("cleanup.settings.large_threshold_hint")}
              value={largeMb}
              min={1}
              max={102400}
              onChange={(v) => {
                setLargeMb(v);
                setDirty(true);
              }}
            />
            <SettingInput
              label={t("cleanup.settings.duplicate_min")}
              hint={t("cleanup.settings.duplicate_min_hint")}
              value={dupMb}
              min={0}
              max={102400}
              onChange={(v) => {
                setDupMb(v);
                setDirty(true);
              }}
            />
            <div className="rounded-md border border-border bg-card-secondary px-2.5 py-2 text-xs">
              <div className="font-medium">
                {t("cleanup.quarantine.policy")}:{" "}
                {t("cleanup.quarantine.policyNever")}
              </div>
              <div className="mt-0.5 text-text-muted">
                {t("cleanup.settings.quarantine_policy_hint")}
              </div>
            </div>
            <div>
              <div className="text-xs font-medium">
                {t("cleanup.settings.smart_scope")}
              </div>
              <div className="mt-1.5 grid grid-cols-2 gap-1.5 sm:grid-cols-4">
                {(
                  [
                    ["temp", "cleanup.smart.cat.temp"],
                    ["appCache", "cleanup.smart.cat.app_cache"],
                    ["cacheGeneric", "cleanup.smart.cat.cache_generic"],
                    ["logs", "cleanup.smart.cat.logs"],
                    ["crashReports", "cleanup.smart.cat.crash_reports"],
                    ["browserCache", "cleanup.smart.cat.browser_cache"],
                    ["installers", "cleanup.smart.cat.installers"],
                    ["leftovers", "cleanup.smart.cat.leftovers"],
                  ] as const
                ).map(([key, label]) => (
                  <label
                    key={key}
                    className="flex cursor-pointer items-center gap-1.5 rounded-md border border-border bg-card-secondary px-2 py-1.5 text-xs"
                  >
                    <input
                      type="checkbox"
                      className="size-4 accent-[var(--color-accent)]"
                      checked={scope[key] !== false}
                      onChange={(e) => {
                        setScope((cur) => ({
                          ...cur,
                          [key]: e.target.checked,
                        }));
                        setDirty(true);
                      }}
                    />
                    {t(label)}
                  </label>
                ))}
              </div>
              <div className="mt-2">
                <Button
                  kind="primary"
                  busy={busy}
                  onClick={() => void submitSettings()}
                >
                  {t("cleanup.settings.save")}
                </Button>
              </div>
            </div>
            <div className="border-t border-border pt-3">
              <div className="text-xs font-medium">
                {t("cleanup.settings.app_extra_dirs")}
              </div>
              <div className="mt-1 text-[11px] text-text-muted">
                {t("cleanup.settings.app_extra_dirs_hint")}
              </div>
              <div className="mt-2 flex flex-col gap-1.5">
                {(settings?.appExtraDirs ?? []).map((dir) => (
                  <div
                    key={dir}
                    className="flex items-center gap-2 rounded-md border border-border bg-card-secondary px-2.5 py-1.5"
                  >
                    <span className="min-w-0 flex-1 break-all font-mono text-xs">
                      {dir}
                    </span>
                    <Button
                      kind="ghost"
                      disabled={busy || scanning}
                      onClick={() =>
                        void saveSettings({
                          appExtraDirs: (settings?.appExtraDirs ?? []).filter(
                            (d) => d !== dir
                          ),
                        })
                      }
                    >
                      <X className="size-3.5" />
                      {t("cleanup.settings.remove")}
                    </Button>
                  </div>
                ))}
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    kind="default"
                    busy={busy}
                    disabled={scanning || busy}
                    onClick={async () => {
                      try {
                        const picked = await cleanupApi.pickFolder();
                        if (picked) {
                          await saveSettings({
                            appExtraDirs: [
                              ...(settings?.appExtraDirs ?? []),
                              picked,
                            ],
                          });
                        }
                      } catch {
                        setLocalError(t("cleanup.settings.picker_failed"));
                      }
                    }}
                  >
                    <FolderPlus className="size-3.5" />
                    {t("cleanup.settings.add_folder")}
                  </Button>
                  <input
                    value={extraDirInput}
                    onChange={(e) => setExtraDirInput(e.target.value)}
                    placeholder={t("cleanup.dev.path_placeholder")}
                    aria-label={t("cleanup.settings.app_extra_dirs")}
                    className="h-8 min-w-[220px] flex-1 rounded-md border border-border-strong bg-card px-2 font-mono text-xs outline-none focus:border-accent"
                  />
                  <Button
                    kind="default"
                    busy={busy}
                    disabled={!extraDirInput.trim() || busy}
                    onClick={async () => {
                      const v = extraDirInput.trim();
                      if (!v) return;
                      const ok = await saveSettings({
                        appExtraDirs: [...(settings?.appExtraDirs ?? []), v],
                      });
                      if (ok) setExtraDirInput("");
                    }}
                  >
                    <Plus className="size-3.5" />
                    {t("cleanup.dev.path_confirm")}
                  </Button>
                </div>
              </div>
            </div>
          </div>
        </section>

        <section className="mt-3 rounded-lg border border-border bg-card p-4">
          <h3 className="text-sm font-semibold">
            {t("cleanup.settings.exclude_title")}
          </h3>
          <p className="text-xs text-text-secondary">
            {t("cleanup.settings.exclude_hint")}
          </p>
          <div className="mt-3 flex flex-col gap-2">
            {excludeRules.map((rule) => (
              <div
                key={rule.id}
                className="flex items-center gap-2 rounded-md border border-border bg-card-secondary px-2.5 py-1.5 text-xs"
              >
                <Tag>{t("cleanup.settings.kind.exclude")}</Tag>
                <span className="min-w-0 flex-1 break-all font-mono">
                  {rule.value}
                </span>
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
                  if (e.key === "Enter") void submitExclude();
                }}
                placeholder={t("cleanup.settings.exclude_placeholder")}
                aria-label={t("cleanup.settings.exclude_add")}
                className="h-8 min-w-[240px] flex-1 rounded-md border border-border-strong bg-card px-2 font-mono text-xs outline-none focus:border-accent"
              />
              <Button
                kind="default"
                busy={busy}
                disabled={!excludeInput.trim()}
                onClick={() => void submitExclude()}
              >
                <Plus className="size-3.5" />
                {t("cleanup.settings.exclude_add")}
              </Button>
            </div>
          </div>
        </section>

        <section className="mt-3 rounded-lg border border-border bg-card p-4">
          <h3 className="text-sm font-semibold">
            {t("cleanup.settings.protect_title")}
          </h3>
          <p className="text-xs text-text-secondary">
            {t("cleanup.settings.protect_hint")}
          </p>
          <div className="mt-3 flex flex-col gap-2">
            {protectRules.length === 0 && (
              <div className="text-xs text-text-muted">
                {t("cleanup.settings.protect_empty")}
              </div>
            )}
            {protectRules.map((rule) => (
              <div
                key={rule.id}
                className="flex items-start gap-2 rounded-md border border-border bg-card-secondary px-2.5 py-1.5 text-xs"
              >
                <Tag tone="wait">
                  {t(
                    rule.kind === "path"
                      ? "cleanup.settings.kind.path"
                      : rule.kind === "app"
                        ? "cleanup.settings.kind.app"
                        : "cleanup.settings.kind.pattern"
                  )}
                </Tag>
                <div className="min-w-0 flex-1">
                  <div className="break-all font-mono">{rule.value}</div>
                  {rule.note && (
                    <div className="text-text-muted">
                      {localizeBackendText(rule.note, locale)}
                    </div>
                  )}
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
              <select
                aria-label={t("cleanup.settings.protect_kind_label")}
                value={protectKind}
                onChange={(e) => setProtectKind(e.target.value)}
                className="h-8 rounded-md border border-border-strong bg-card px-2 text-sm"
              >
                <option value="path">
                  {t("cleanup.settings.protect_kind.path")}
                </option>
                <option value="pattern">
                  {t("cleanup.settings.protect_kind.pattern")}
                </option>
                <option value="app">
                  {t("cleanup.settings.protect_kind.app")}
                </option>
              </select>
              <input
                value={protectValue}
                onChange={(e) => setProtectValue(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void submitProtect();
                }}
                placeholder={t("cleanup.settings.protect_placeholder")}
                aria-label={t("cleanup.settings.protect_add")}
                className="h-8 min-w-[220px] flex-1 rounded-md border border-border-strong bg-card px-2 font-mono text-xs outline-none focus:border-accent"
              />
              <input
                value={protectNote}
                onChange={(e) => setProtectNote(e.target.value)}
                placeholder={t("cleanup.settings.protect_note_placeholder")}
                aria-label={t("cleanup.settings.protect_note_placeholder")}
                className="h-8 w-[180px] rounded-md border border-border-strong bg-card px-2 text-xs outline-none focus:border-accent"
              />
              <Button
                kind="default"
                busy={busy}
                disabled={!protectValue.trim()}
                onClick={() => void submitProtect()}
              >
                <Shield className="size-3.5" />
                {t("cleanup.settings.protect_add")}
              </Button>
            </div>
          </div>
          <div className="mt-4 border-t border-border pt-3">
            <h4 className="text-xs font-semibold text-text-secondary">
              {t("cleanup.settings.protect_builtin")}
            </h4>
            <ul className="mt-2 flex flex-col gap-1.5">
              {(protections?.builtin ?? []).map((rule) => (
                <li
                  key={rule.id}
                  className="rounded-md border border-border bg-card-secondary px-2.5 py-1.5 text-xs"
                >
                  <div className="flex items-center gap-2">
                    <Tag tone="wait">
                      {t(
                        `cleanup.settings.builtin.${rule.id.replace("builtin:", "")}.note`,
                        rule.note
                      )}
                    </Tag>
                  </div>
                  <div className="mt-1 break-all font-mono text-text-secondary">
                    {t(
                      `cleanup.settings.builtin.${rule.id.replace("builtin:", "")}.value`,
                      rule.value
                    )}
                  </div>
                </li>
              ))}
            </ul>
          </div>
        </section>

        <section className="mt-3 rounded-lg border border-border bg-card p-4">
          <h3 className="text-sm font-semibold">
            {t("cleanup.settings.permissions_title")}
          </h3>
          <ul className="mt-2 list-disc space-y-1 pl-5 text-xs text-text-secondary">
            <li>{t("cleanup.settings.perm1")}</li>
            <li>{t("cleanup.settings.perm2")}</li>
            <li>{t("cleanup.settings.perm3")}</li>
            <li>{t("cleanup.settings.perm4")}</li>
            <li>{t("cleanup.settings.perm5")}</li>
          </ul>
        </section>
      </div>
    </div>
  );
}

function SettingInput({
  label,
  hint,
  value,
  min,
  max,
  onChange,
}: {
  label: string;
  hint: string;
  value: string;
  min: number;
  max: number;
  onChange: (value: string) => void;
}) {
  return (
    <div className="flex flex-wrap items-center gap-3">
      <div className="min-w-[220px] flex-1">
        <div className="text-sm">{label}</div>
        <div className="text-xs text-text-secondary">{hint}</div>
      </div>
      <input
        type="number"
        min={min}
        max={max}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        aria-label={label}
        className="h-8 w-[96px] rounded-md border border-border-strong bg-card px-2 text-sm tabular-nums outline-none focus:border-accent"
      />
    </div>
  );
}
