import { useEffect, useId, useState } from "react";
import { Check, Eye, EyeOff, Minus, X } from "lucide-react";
import { useNavigate } from "react-router-dom";
import { readText } from "@tauri-apps/plugin-clipboard-manager";
import * as api from "@/lib/api";
import { CopyButton } from "@/components/common/CopyButton";
import { Button, IconButton, Loading, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { detectProvider } from "@/lib/keyDetection";
import { resolveProviderPresetForKey } from "@/data/providerPresets";
import { firstRequestCommandsFor } from "@/lib/firstRequestCommands";
import { cn } from "@/lib/utils";
import {
  CUSTOM_PROVIDER,
  PROVIDER_TYPES,
  providerTypeLabel,
} from "@/types/provider";
import { FileChange } from "./lines/ClientChangeDialog";
import {
  SETUP_STEPS,
  type ProviderDraft,
  type SetupTarget,
} from "./setup/runSetup";
import {
  useSetupRun,
  type SetupRun,
  type StepState,
} from "./setup/useSetupRun";

type Stage = "key" | "tools" | "run";

const EMPTY_DRAFT: ProviderDraft = {
  type: "",
  name: "",
  apiKey: "",
  baseUrl: "",
  model: "",
};

/// 首次引导：密钥 → 工具 → 真的走通。能随时跳过，什么都没点之前不写任何文件。
export function SetupPage() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [stage, setStage] = useState<Stage>("key");
  const [draft, setDraft] = useState<ProviderDraft>(EMPTY_DRAFT);
  const [targets, setTargets] = useState<SetupTarget[]>([]);
  const { run, start } = useSetupRun();

  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto w-full max-w-[760px] px-8 pb-10 pt-6">
        <div className="flex justify-end">
          <Button kind="ghost" onClick={() => navigate("/")}>
            {t(run.isDone ? "setup.see_lines" : "setup.skip")}
          </Button>
        </div>
        <Progress stage={stage} draft={draft} targets={targets} run={run} />
        <div className="flex flex-col gap-5 rounded-lg p-6 shadow-hairline">
          {stage === "key" && (
            <KeyStage
              draft={draft}
              onChange={setDraft}
              onNext={() => setStage("tools")}
            />
          )}
          {stage === "tools" && (
            <ToolsStage
              onBack={() => setStage("key")}
              onRun={(chosen) => {
                setTargets(chosen);
                setStage("run");
                void start(draft, chosen);
              }}
            />
          )}
          {stage === "run" && (
            <RunStage
              run={run}
              targets={targets}
              onRetry={(step) => void start(draft, targets, step)}
              onChangeKey={() => setStage("key")}
            />
          )}
        </div>
      </div>
    </div>
  );
}

function Progress({
  stage,
  draft,
  targets,
  run,
}: {
  stage: Stage;
  draft: ProviderDraft;
  targets: SetupTarget[];
  run: SetupRun;
}) {
  const { t } = useI18n();
  const parts = [
    ["provider", stage !== "key" ? draft.name : "", stage !== "key"],
    [
      "tools",
      stage === "run"
        ? targets.map((x) => x.entry.display_name).join("、")
        : "",
      run.steps.clients === "ok",
    ],
    ["done", run.isDone ? t("setup.ready") : "", run.isDone],
  ] as const;
  const current = stage === "key" ? 0 : stage === "tools" ? 1 : 2;
  return (
    <ol
      aria-label={t("setup.progress")}
      className="mb-1 flex flex-wrap items-center gap-x-6 border-b border-border"
    >
      {parts.map(([key, detail, isDone], index) => {
        const isCurrent = index === current;
        return (
          <li
            key={key}
            className={cn(
              "relative flex h-[42px] min-w-0 items-center gap-2 text-sm",
              isCurrent ? "font-semibold text-accent" : "text-text-secondary"
            )}
          >
            <span className="tabular-nums">
              {String(index + 1).padStart(2, "0")}
            </span>
            <span className="truncate">{t(`setup.part.${key}`)}</span>
            {detail && (
              <span className="truncate text-xs text-text-secondary">
                {isDone ? (
                  <Check className="h-3.5 w-3.5" aria-hidden="true" />
                ) : (
                  detail
                )}
              </span>
            )}
            {isCurrent && (
              <span
                aria-hidden="true"
                className="absolute inset-x-0 -bottom-px h-0.5 bg-accent"
              />
            )}
          </li>
        );
      })}
    </ol>
  );
}

function KeyStage({
  draft,
  onChange,
  onNext,
}: {
  draft: ProviderDraft;
  onChange: (draft: ProviderDraft) => void;
  onNext: () => void;
}) {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const [isVisible, setVisible] = useState(false);
  const [clipboardKey, setClipboardKey] = useState<string | null>(null);
  const detected = detectProvider(draft.apiKey.trim(), locale);
  const detectedClipboard = clipboardKey
    ? detectProvider(clipboardKey, locale)
    : null;
  const isCustom = draft.type === CUSTOM_PROVIDER;

  // 只提示，不擅自填入；读不到剪贴板就当没有这个功能。
  useEffect(() => {
    let isCurrent = true;
    readText()
      .then((text) => {
        const candidate = (text ?? "").trim();
        if (
          isCurrent &&
          candidate.length <= 200 &&
          detectProvider(candidate, locale)
        ) {
          setClipboardKey(candidate);
        }
      })
      .catch(() => {});
    return () => {
      isCurrent = false;
    };
  }, [locale]);

  const nameOf = (type: string) => providerTypeLabel(type, locale);
  const setKey = (apiKey: string) => {
    const match = detectProvider(apiKey.trim(), locale);
    onChange({
      ...draft,
      apiKey,
      type: match?.type ?? "",
      name: match?.label ?? "",
    });
  };
  const isReady =
    draft.apiKey.trim().length > 0 &&
    draft.type !== "" &&
    (!isCustom ||
      (/^https?:\/\/\S+/.test(draft.baseUrl.trim()) && !!draft.model.trim()));
  const preset =
    !isCustom && draft.type
      ? resolveProviderPresetForKey(draft.type, draft.apiKey.trim())
      : null;
  const baseValue = draft.baseUrl || preset?.baseUrl || "";
  const modelValue = draft.model || preset?.defaultModel || "";

  return (
    <form
      className="flex flex-col gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        if (isReady) onNext();
      }}
    >
      <h2 className="text-base font-semibold tracking-[-0.02em]">
        {t("setup.key_title")}
      </h2>
      {clipboardKey && !draft.apiKey && (
        <Notice
          action={
            <Button onClick={() => setKey(clipboardKey)}>
              {t("setup.clipboard_use")}
            </Button>
          }
        >
          {t("setup.clipboard", {
            name: detectedClipboard?.label ?? "",
          })}
        </Notice>
      )}
      <div className="grid grid-cols-1 gap-4 @min-[600px]/main:grid-cols-2">
        <StackField label={t("setup.provider")}>
          {(id) => (
            <select
              id={id}
              className="form-input"
              value={draft.type}
              onChange={(event) =>
                onChange({
                  ...draft,
                  type: event.target.value,
                  name: nameOf(event.target.value),
                })
              }
            >
              <option value="" disabled>
                {t("setup.choose")}
              </option>
              {PROVIDER_TYPES.map((p) => (
                <option key={p.value} value={p.value}>
                  {p.value === CUSTOM_PROVIDER
                    ? t("prov.type_custom")
                    : nameOf(p.value)}
                </option>
              ))}
            </select>
          )}
        </StackField>
        <StackField label={t("setup.key")} hint={t("setup.key_local")}>
          {(id) => (
            <div className="relative">
              <input
                id={id}
                type={isVisible ? "text" : "password"}
                autoComplete="off"
                spellCheck={false}
                autoFocus
                className="form-input pr-10 font-mono"
                placeholder="sk-…"
                value={draft.apiKey}
                onChange={(event) => setKey(event.target.value)}
              />
              <span className="absolute inset-y-0 right-1 flex items-center">
                <IconButton
                  icon={isVisible ? EyeOff : Eye}
                  label={t(isVisible ? "setup.key_hide" : "setup.key_show")}
                  onClick={() => setVisible(!isVisible)}
                />
              </span>
            </div>
          )}
        </StackField>
        <StackField label={t("setup.address")}>
          {(id) => (
            <input
              id={id}
              className="form-input font-mono"
              placeholder="https://…/v1"
              readOnly={!isCustom}
              value={baseValue}
              onChange={(event) =>
                onChange({ ...draft, baseUrl: event.target.value })
              }
            />
          )}
        </StackField>
        <StackField label={t("setup.model")}>
          {(id) => (
            <input
              id={id}
              className="form-input font-mono"
              readOnly={!isCustom}
              value={modelValue}
              onChange={(event) =>
                onChange({ ...draft, model: event.target.value })
              }
            />
          )}
        </StackField>
      </div>
      {draft.apiKey.trim() && (
        <p className="text-text-secondary" role="status">
          {detected
            ? t("setup.recognised", { name: detected.label })
            : t("setup.unrecognised")}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" kind="primary" disabled={!isReady}>
          {t("setup.next")}
        </Button>
        <Button kind="ghost" onClick={() => navigate("/providers?new=1")}>
          {t("setup.use_local")}
        </Button>
      </div>
    </form>
  );
}

/// 只列出装了、能接入的工具，并且当场读出每个要改什么。
async function readTargets(): Promise<{
  ready: SetupTarget[];
  unreadable: { name: string; message: string }[];
}> {
  const entries = await api.listClients();
  const usable = entries.filter(
    (entry) =>
      entry.install.state !== "not_installed" &&
      entry.connect_support === "supported"
  );
  const previews = await Promise.allSettled(
    usable.map((entry) =>
      api.previewClientChange({ kind: "connect", client: entry.id })
    )
  );
  return {
    ready: usable.flatMap((entry, index) => {
      const result = previews[index];
      return result.status === "fulfilled"
        ? [{ entry, preview: result.value }]
        : [];
    }),
    unreadable: usable.flatMap((entry, index) => {
      const result = previews[index];
      if (result.status === "fulfilled") return [];
      const { message } = result.reason as api.AppError;
      return [{ name: entry.display_name, message }];
    }),
  };
}

function ToolsStage({
  onBack,
  onRun,
}: {
  onBack: () => void;
  onRun: (targets: SetupTarget[]) => void;
}) {
  const { t } = useI18n();
  const [targets, setTargets] = useState<SetupTarget[] | null>(null);
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [unreadable, setUnreadable] = useState<
    { name: string; message: string }[]
  >([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let isCurrent = true;
    readTargets()
      .then((found) => {
        if (!isCurrent) return;
        setTargets(found.ready);
        setUnreadable(found.unreadable);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, []);

  const toggle = (id: string) => {
    const next = new Set(chosen);
    if (!next.delete(id)) next.add(id);
    setChosen(next);
  };
  const picked = targets?.filter((x) => chosen.has(x.entry.id)) ?? [];
  return (
    <>
      <h2 className="text-base font-semibold tracking-[-0.02em]">
        {t("setup.tools_title")}
      </h2>
      {error && <Notice tone="bad">{error}</Notice>}
      {!targets && !error && <Loading className="px-0" />}
      {unreadable.map(({ name, message }) => (
        <Notice key={name} tone="warn">
          {t("setup.unreadable", { name, why: message })}
        </Notice>
      ))}
      {targets?.length === 0 && unreadable.length === 0 && (
        <Notice>{t("setup.tools_none")}</Notice>
      )}
      <ul className="grid grid-cols-1 gap-x-8 @min-[640px]/main:grid-cols-2">
        {targets?.map(({ entry, preview }) => {
          const files = preview.files.filter(
            (f) => f.operation !== "unchanged"
          );
          return (
            <li key={entry.id} className="border-b border-border py-2.5">
              <label className="flex items-center gap-2.5">
                <input
                  type="checkbox"
                  checked={chosen.has(entry.id)}
                  onChange={() => toggle(entry.id)}
                />
                <span className="font-semibold">{entry.display_name}</span>
              </label>
              <div className="pl-6 pt-1">
                {preview.has_changes ? (
                  <details>
                    <summary className="cursor-pointer text-text-secondary">
                      {t("setup.tool_changes")}
                    </summary>
                    <div className="flex flex-col gap-2 pt-2">
                      {files.map((file) => (
                        <FileChange key={file.path} file={file} />
                      ))}
                    </div>
                  </details>
                ) : (
                  <span className="text-text-muted">
                    {t("setup.tool_no_change")}
                  </span>
                )}
                {preview.warnings.map((warning) => (
                  <p key={warning} className="text-warning">
                    {warning}
                  </p>
                ))}
              </div>
            </li>
          );
        })}
      </ul>
      <p className="text-text-secondary">{t("setup.tools_note")}</p>
      <div className="flex flex-wrap items-center gap-2">
        <Button
          kind="primary"
          disabled={picked.length === 0}
          onClick={() => onRun(picked)}
        >
          {t("setup.run")}
        </Button>
        <Button kind="ghost" onClick={onBack}>
          {t("setup.back")}
        </Button>
        {targets && targets.length > 0 && picked.length === 0 && (
          <span className="text-text-muted">{t("setup.tools_needed")}</span>
        )}
      </div>
    </>
  );
}

function RunStage({
  run,
  targets,
  onRetry,
  onChangeKey,
}: {
  run: SetupRun;
  targets: SetupTarget[];
  onRetry: (step: (typeof SETUP_STEPS)[number]) => void;
  onChangeKey: () => void;
}) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { failure } = run;
  const isKeyRelated = failure?.step === "models" || failure?.step === "verify";
  const commands = firstRequestCommandsFor(targets.map((x) => x.entry.id));
  return (
    <>
      <h2
        className="text-base font-semibold tracking-[-0.02em]"
        aria-live="polite"
      >
        {t(
          run.isDone ? "setup.done" : failure ? "setup.failed" : "setup.running"
        )}
      </h2>
      <ol className="flex flex-col gap-2">
        {SETUP_STEPS.map((step) => (
          <li key={step} className="flex items-center gap-2.5">
            <StepIcon state={run.steps[step]} />
            <span
              className={cn(run.steps[step] === "waiting" && "text-text-muted")}
            >
              {t(`setup.step.${step}`)}
            </span>
            {run.steps[step] === "skipped" && (
              <span className="text-xs text-text-muted">
                {t("setup.step_skipped")}
              </span>
            )}
          </li>
        ))}
      </ol>
      {failure && (
        <>
          <Notice tone="bad">
            {failure.messageKey && (
              <div>
                {t(failure.messageKey, { status: failure.status ?? "" })}
              </div>
            )}
            {failure.detail && (
              <div className="break-words">{failure.detail}</div>
            )}
          </Notice>
          <p className="text-text-secondary">{t("setup.kept")}</p>
          <div className="flex flex-wrap gap-2">
            <Button kind="primary" onClick={() => onRetry(failure.step)}>
              {t("setup.retry")}
            </Button>
            {isKeyRelated && (
              <Button onClick={onChangeKey}>{t("setup.change_key")}</Button>
            )}
            {failure.step === "models" && (
              <Button onClick={() => onRetry("gateway")}>
                {t("setup.skip_models")}
              </Button>
            )}
          </div>
        </>
      )}
      {run.isDone && (
        <>
          <p className="text-text-secondary">{t("setup.try_it")}</p>
          <ul className="flex flex-col gap-2">
            {commands.map((item) => (
              <li key={item.clientId} className="flex items-center gap-2">
                <code className="min-w-0 flex-1 rounded-md bg-hover px-2.5 py-1.5">
                  {item.command}
                </code>
                <CopyButton text={item.command} />
              </li>
            ))}
          </ul>
          <p className="text-xs text-text-muted">{t("setup.restart_hint")}</p>
          {commands.some((item) => item.clientId === "gemini") && (
            <p className="text-xs text-text-muted">
              {t("client.gemini_trust")}
            </p>
          )}
          <div>
            <Button kind="primary" onClick={() => navigate("/")}>
              {t("setup.see_lines")}
            </Button>
          </div>
        </>
      )}
    </>
  );
}

function StepIcon({ state }: { state: StepState }) {
  if (state === "running")
    return <span className="spinner" aria-hidden="true" />;
  const look = {
    ok: [Check, "text-success"],
    failed: [X, "text-error"],
    skipped: [Minus, "text-text-muted"],
  } as const;
  if (state === "waiting") {
    return (
      <span
        aria-hidden="true"
        className="mx-1 h-2 w-2 rounded-full border border-border-strong"
      />
    );
  }
  const [Icon, color] = look[state];
  return <Icon aria-hidden="true" className={cn("h-4 w-4", color)} />;
}

function StackField({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: (id: string) => React.ReactNode;
}) {
  const id = useId();
  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <label htmlFor={id} className="text-text-secondary">
        {label}
      </label>
      {children(id)}
      {hint && <p className="text-xs text-text-muted">{hint}</p>}
    </div>
  );
}
