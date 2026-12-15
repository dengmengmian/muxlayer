import { useCallback, useEffect, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { FileButton } from "@/components/common/FileButton";
import {
  Blank,
  Button,
  Dialog,
  LoadFailed,
  Loading,
  Notice,
  Segmented,
  Switch,
  Tag,
} from "@/components/ui";
import { fileStamp, useFiles } from "@/lib/files";
import { useI18n } from "@/lib/i18n";
import { usePolling } from "@/lib/usePolling";
import { cn } from "@/lib/utils";
import type { Skill, SkillsImportResult, SkillsOverview } from "@/lib/bindings";
import { SkillInspector } from "./extensions/skills/SkillInspector";
import { SkillsResultDialog } from "./extensions/skills/SkillsResultDialog";
import { ZipInstallDialog } from "./extensions/skills/ZipInstallDialog";

const POLL_INTERVAL = 30_000;
const ALL = "all";

const skillKey = (skill: Skill) => `${skill.source}/${skill.id}`;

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
  const enabled = overview.skills.filter((skill) => skill.enabled).length;
  const sourceName = (key: string) => t(`skills.source.${key}`, key);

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

  return (
    <>
      <div className="flex min-w-0 flex-1 flex-col gap-3 overflow-y-auto px-6 pb-8">
        <div className="flex flex-wrap items-center gap-2">
          <p className="min-w-40 flex-1 text-text-secondary">
            {t("skills.summary", { n: overview.skills.length, on: enabled })}
          </p>
          <FileButton
            label={t("skills.import_backup")}
            accept="application/json,.json"
            disabled={isTransferring}
            onPick={restore}
          />
          <Button
            disabled={isTransferring || overview.skills.length === 0}
            onClick={() => void exportAll()}
          >
            {t("skills.export")}
          </Button>
          <Button kind="primary" onClick={() => setZipOpen(true)}>
            {t("skills.import_zip")}
          </Button>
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
              {overview.sources.map((item) => (
                <li key={item.path} className="break-all font-mono text-xs">
                  {item.path}
                </li>
              ))}
            </ul>
          </Blank>
        ) : (
          <>
            <div className="flex flex-wrap items-center gap-2">
              <Segmented
                label={t("skills.filter")}
                value={source}
                options={[
                  [ALL, t("skills.all")] as const,
                  ...overview.sources.map(
                    (item) => [item.source, sourceName(item.source)] as const
                  ),
                ]}
                onChange={(next) =>
                  update({ source: next === ALL ? null : next })
                }
              />
              <input
                type="search"
                aria-label={t("skills.search")}
                placeholder={t("skills.search")}
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                className="form-input max-w-56"
              />
            </div>
            {visible.length === 0 ? (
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
              <ul className="border-t border-border">
                {visible.map((skill) => (
                  <SkillRow
                    key={skillKey(skill)}
                    skill={skill}
                    sourceName={sourceName(skill.source)}
                    isSelected={skillKey(skill) === selectedKey}
                    isBusy={busyKey !== null}
                    onSelect={() => update({ skill: skillKey(skill) })}
                    onToggle={(isOn) => void toggle(skill, isOn)}
                  />
                ))}
              </ul>
            )}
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
          onDeleted={async () => {
            update({ skill: null });
            await load();
          }}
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
}: {
  skill: Skill;
  sourceName: string;
  isSelected: boolean;
  isBusy: boolean;
  onSelect: () => void;
  onToggle: (isOn: boolean) => void;
}) {
  const { t } = useI18n();
  return (
    <li
      className={cn(
        "flex items-center gap-3 border-b border-border px-2",
        isSelected ? "bg-selected" : "hover:bg-hover"
      )}
    >
      <button
        type="button"
        aria-pressed={isSelected}
        onClick={onSelect}
        className="flex min-w-0 flex-1 flex-col py-2 text-left"
      >
        <span className="flex min-w-0 items-center gap-2">
          <span className="truncate font-semibold">{skill.name}</span>
          {skill.read_error && <Tag tone="bad">{t("skills.broken")}</Tag>}
        </span>
        <span className="truncate text-xs text-text-secondary">
          {skill.description || t("skills.detail.no_description")}
        </span>
      </button>
      <span className="w-24 flex-none text-xs text-text-secondary">
        {sourceName}
      </span>
      <Switch
        label={t("skills.toggle", { name: skill.name })}
        checked={skill.enabled}
        disabled={isBusy}
        onChange={onToggle}
      />
    </li>
  );
}
