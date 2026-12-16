import { useCallback, useEffect, useRef, useState } from "react";
import { BookOpen, ChevronDown, Download, Plus, Trash2 } from "lucide-react";
import { useSearchParams } from "react-router-dom";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import {
  Blank,
  Button,
  Dialog,
  Dot,
  IconButton,
  LoadFailed,
  Loading,
  Menu,
  MenuItem,
  Notice,
  Segmented,
  Tag,
  useConfirm,
} from "@/components/ui";
import { fileStamp, useFiles } from "@/lib/files";
import { useI18n } from "@/lib/i18n";
import { usePolling } from "@/lib/usePolling";
import { cn } from "@/lib/utils";
import type { Skill, SkillsImportResult, SkillsOverview } from "@/lib/bindings";
import { SkillInspector } from "./extensions/skills/SkillInspector";
import { SkillsResultDialog } from "./extensions/skills/SkillsResultDialog";
import { ZipInstallDialog } from "./extensions/skills/ZipInstallDialog";
import { sourceTone } from "./extensions/sourceTone";

const POLL_INTERVAL = 30_000;
const ALL = "all";
/** 原型里的顺序：Codex、Claude Code、OpenCode、Gemini CLI。 */
const SOURCE_ORDER = ["codex", "claude", "opencode", "gemini"];

const skillKey = (skill: Skill) => `${skill.source}/${skill.id}`;

const sourceRank = (source: string) => {
  const index = SOURCE_ORDER.indexOf(source);
  return index < 0 ? SOURCE_ORDER.length : index;
};

function useSkills() {
  const [overview, setOverview] = useState<SkillsOverview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const latest = useRef(0);
  const load = useCallback(async () => {
    const mine = ++latest.current;
    try {
      const value = await api.getSkillsOverview();
      if (mine !== latest.current) return;
      setOverview(value);
      setError(null);
    } catch (reason) {
      if (mine === latest.current) setError((reason as api.AppError).message);
    }
  }, []);
  useEffect(() => {
    void load();
  }, [load]);
  usePolling(load, POLL_INTERVAL);
  return { overview, error, load };
}

export function Skills() {
  const { t } = useI18n();
  const files = useFiles();
  const { overview, error, load } = useSkills();
  const [params, setParams] = useSearchParams();
  const [query, setQuery] = useState("");
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [isTransferring, setTransferring] = useState(false);
  const [isZipOpen, setZipOpen] = useState(false);
  const [result, setResult] = useState<SkillsImportResult | null>(null);
  const [leftOut, setLeftOut] = useState<string[]>([]);
  const [ask, confirmDialog] = useConfirm();
  const backupInput = useRef<HTMLInputElement>(null);

  if (!overview) {
    if (!error) return <Loading className="flex-1" />;
    return (
      <LoadFailed
        title={t("skills.load_failed")}
        message={error}
        onRetry={() => void load()}
      />
    );
  }

  const source = params.get("source") ?? ALL;
  const selectedKey = params.get("skill");
  const update = (next: Record<string, string | null>) => {
    const merged = new URLSearchParams(params);
    for (const [key, value] of Object.entries(next)) {
      if (value) merged.set(key, value);
      else merged.delete(key);
    }
    setParams(merged, { replace: true });
  };
  const needle = query.trim().toLowerCase();
  const visible = overview.skills.filter(
    (skill) =>
      (source === ALL || skill.source === source) &&
      `${skill.name} ${skill.description}`.toLowerCase().includes(needle)
  );
  const selected = overview.skills.find((s) => skillKey(s) === selectedKey);
  const sourceName = (key: string) => t(`skills.source.${key}`, key);
  const orderedSources = [...overview.sources].sort(
    (a, b) => sourceRank(a.source) - sourceRank(b.source)
  );

  const toggle = async (skill: Skill, isOn: boolean) => {
    if (busyKey) return;
    setBusyKey(skillKey(skill));
    try {
      await api.setSkillEnabled(skill.source, skill.id, isOn);
      toast(
        "success",
        t(isOn ? "skills.turned_on" : "skills.turned_off", { name: skill.name })
      );
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
    }
    await load();
    setBusyKey(null);
  };

  const transfer = async (run: () => Promise<void>) => {
    if (isTransferring) return;
    setTransferring(true);
    try {
      await run();
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
    } finally {
      setTransferring(false);
    }
  };
  const exportAll = () =>
    transfer(async () => {
      const backup = await api.exportSkills();
      await files.save(
        `muxlayer-skills-${fileStamp()}.json`,
        JSON.stringify(backup, null, 2)
      );
      setLeftOut(backup.skipped_files ?? []);
    });
  const restore = (file: File) =>
    transfer(async () => {
      setResult(await api.importSkills(await file.text()));
      await load();
    });
  const askDelete = (skill: Skill) =>
    ask({
      title: t("skills.delete_title", { name: skill.name }),
      body: skill.link_target
        ? t("skills.delete_link_body", {
            path: skill.path,
            target: skill.link_target,
          })
        : t("skills.delete_body", { path: skill.path }),
      confirmLabel: t("skills.delete_run"),
      danger: true,
      run: async () => {
        const isDeleted = await api.deleteSkill(skill.source, skill.id);
        toast(
          isDeleted ? "success" : "warning",
          t(isDeleted ? "skills.deleted" : "skills.gone", { name: skill.name })
        );
        if (selectedKey === skillKey(skill)) update({ skill: null });
        await load();
      },
    });

  return (
    <>
      <div className="flex min-w-0 flex-1 flex-col gap-3 overflow-y-auto px-[34px] pb-8 pt-4">
        <div className="flex flex-wrap items-center gap-2">
          <Segmented
            label={t("skills.filter")}
            value={source}
            options={[
              [ALL, t("skills.all")] as const,
              ...orderedSources.map(
                (item) => [item.source, sourceName(item.source)] as const
              ),
            ]}
            onChange={(next) => update({ source: next === ALL ? null : next })}
          />
          <div className="ml-auto flex flex-wrap items-center justify-end gap-2">
            {overview.skills.length > 0 && (
              <div className="w-44 flex-none">
                <input
                  type="search"
                  aria-label={t("skills.search")}
                  placeholder={t("skills.search")}
                  value={query}
                  onChange={(event) => setQuery(event.target.value)}
                  className="form-input"
                />
              </div>
            )}
            <Menu
              label={t("skills.backup")}
              width={220}
              trigger={(props) => (
                <Button {...props} disabled={isTransferring}>
                  <Download className="h-4 w-4" aria-hidden="true" />
                  {t("skills.backup")}
                  <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
                </Button>
              )}
            >
              {(close) => (
                <>
                  <MenuItem
                    disabled={isTransferring || overview.skills.length === 0}
                    onClick={() => {
                      close();
                      void exportAll();
                    }}
                  >
                    {t("skills.export")}
                  </MenuItem>
                  <MenuItem
                    disabled={isTransferring}
                    onClick={() => {
                      close();
                      backupInput.current?.click();
                    }}
                  >
                    {t("skills.import_backup")}
                  </MenuItem>
                </>
              )}
            </Menu>
            <Button kind="primary" onClick={() => setZipOpen(true)}>
              <Plus className="h-4 w-4" aria-hidden="true" />
              {t("skills.import_zip")}
            </Button>
          </div>
        </div>
        {error && <Notice tone="warn">{t("skills.stale", { error })}</Notice>}
        {overview.sources
          .filter((item) => item.state === "unreadable")
          .map((item) => (
            <Notice key={item.path} tone="bad">
              {t("skills.source_unreadable", {
                path: item.path,
                error: item.error ?? "",
              })}
            </Notice>
          ))}
        {overview.skills.length === 0 ? (
          <Blank title={t("skills.empty")}>
            {t("skills.empty_body")}
            <ul className="mt-2 flex flex-col gap-1">
              {orderedSources.map((item) => (
                <li key={item.path} className="break-all font-mono text-xs">
                  {item.path}
                </li>
              ))}
            </ul>
          </Blank>
        ) : visible.length === 0 ? (
          <Blank
            title={t("skills.none_found")}
            actions={
              <Button
                onClick={() => {
                  setQuery("");
                  update({ source: null });
                }}
              >
                {t("skills.clear_filter")}
              </Button>
            }
          />
        ) : (
          <>
            <ul className="flex flex-col">
              {visible.map((skill) => (
                <SkillRow
                  key={skillKey(skill)}
                  skill={skill}
                  sourceName={sourceName(skill.source)}
                  isSelected={skillKey(skill) === selectedKey}
                  isBusy={busyKey !== null}
                  onSelect={() => update({ skill: skillKey(skill) })}
                  onToggle={(isOn) => void toggle(skill, isOn)}
                  onDelete={() => askDelete(skill)}
                />
              ))}
            </ul>
            <p className="text-xs text-text-muted">{t("skills.note")}</p>
          </>
        )}
      </div>
      {selected && (
        <SkillInspector
          key={skillKey(selected)}
          skill={selected}
          sourceName={sourceName(selected.source)}
          isBusy={busyKey !== null}
          onToggle={(isOn) => void toggle(selected, isOn)}
          onDelete={() => askDelete(selected)}
          onClose={() => update({ skill: null })}
        />
      )}
      {isZipOpen && (
        <ZipInstallDialog
          sources={overview.sources}
          sourceName={sourceName}
          onInstalled={async (skill) => {
            setZipOpen(false);
            await load();
            update({ source: null, skill: skillKey(skill) });
          }}
          onClose={() => setZipOpen(false)}
        />
      )}
      {result && (
        <SkillsResultDialog
          result={result}
          sourceName={sourceName}
          onClose={() => setResult(null)}
        />
      )}
      <Dialog
        open={leftOut.length > 0}
        title={t("skills.export_skipped_title")}
        onClose={() => setLeftOut([])}
        footer={
          <Button kind="primary" onClick={() => setLeftOut([])}>
            {t("ui.close")}
          </Button>
        }
      >
        <p>{t("skills.export_skipped", { n: leftOut.length })}</p>
        <ul className="max-h-52 overflow-y-auto font-mono text-xs">
          {leftOut.map((path, index) => (
            <li key={`${path}-${index}`} className="break-all">
              {path}
            </li>
          ))}
        </ul>
      </Dialog>
      <input
        ref={backupInput}
        type="file"
        accept="application/json,.json"
        aria-label={t("skills.import_backup")}
        tabIndex={-1}
        className="hidden"
        onChange={(event) => {
          const picked = event.target.files?.[0];
          event.target.value = "";
          if (picked) void restore(picked);
        }}
      />
      {confirmDialog}
    </>
  );
}

function SkillRow({
  skill,
  sourceName,
  isSelected,
  isBusy,
  onSelect,
  onToggle,
  onDelete,
}: {
  skill: Skill;
  sourceName: string;
  isSelected: boolean;
  isBusy: boolean;
  onSelect: () => void;
  onToggle: (isOn: boolean) => void;
  onDelete: () => void;
}) {
  const { t } = useI18n();
  return (
    <li
      className={cn(
        "flex items-center gap-3 border-b border-border py-3",
        isSelected && "bg-selected"
      )}
    >
      <span
        aria-hidden="true"
        className={cn("tile", `tone-${sourceTone(skill.source)}`)}
      >
        <BookOpen className="h-[18px] w-[18px]" />
      </span>
      <button
        type="button"
        aria-label={skill.name}
        aria-pressed={isSelected}
        onClick={onSelect}
        className="min-w-0 flex-1 rounded-sm text-left"
      >
        <span className="flex min-w-0 items-center gap-2">
          <span className="truncate font-semibold">{skill.name}</span>
          {skill.read_error && <Tag tone="bad">{t("skills.broken")}</Tag>}
        </span>
        <span className="mt-0.5 block truncate text-[13px] text-text-secondary">
          <span>{sourceName}</span>
          <span className="px-2 text-text-muted">·</span>
          <span>{skill.description || t("skills.detail.no_description")}</span>
        </span>
      </button>
      <span className="flex flex-none items-center gap-2">
        <span className="flex items-center gap-1.5 text-xs text-text-secondary">
          <Dot tone={skill.enabled ? "live" : "neutral"} />
          {t(skill.enabled ? "skills.state.on" : "skills.state.off")}
        </span>
        <Button
          aria-label={t(
            skill.enabled ? "skills.disable_label" : "skills.enable_label",
            { name: skill.name }
          )}
          disabled={isBusy}
          onClick={() => onToggle(!skill.enabled)}
        >
          {t(skill.enabled ? "skills.disable" : "skills.enable")}
        </Button>
        <IconButton
          label={t("skills.delete_label", { name: skill.name })}
          icon={Trash2}
          disabled={isBusy}
          onClick={onDelete}
        />
      </span>
    </li>
  );
}
