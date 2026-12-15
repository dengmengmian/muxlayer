import { useEffect, useState } from "react";
import { Check, Eye, EyeOff, Minus, X } from "lucide-react";
import { useNavigate } from "react-router-dom";
import { readText } from "@tauri-apps/plugin-clipboard-manager";
import * as api from "@/lib/api";
import { CopyButton } from "@/components/common/CopyButton";
import {
  Button,
  Field,
  IconButton,
  Loading,
  Notice,
  PageHead,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { detectProvider } from "@/lib/keyDetection";
import { firstRequestCommandsFor } from "@/lib/firstRequestCommands";
import { cn } from "@/lib/utils";
import { CUSTOM_PROVIDER, PROVIDER_TYPES } from "@/types/provider";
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
      <PageHead
        title={t("setup.title")}
        actions={
          <Button kind="ghost" onClick={() => navigate("/")}>
            {t(run.isDone ? "setup.see_lines" : "setup.skip")}
          </Button>
        }
      />
      <Progress stage={stage} draft={draft} targets={targets} run={run} />
      <div className="flex max-w-[640px] flex-col gap-4 px-6 pb-10 pt-4">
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
  return (
    <ol
      aria-label={t("setup.progress")}
      className="flex max-w-[720px] px-6 pt-2"
    >
      {parts.map(([key, detail, isDone], index) => (
        <li key={key} className="relative min-w-0 flex-1 pr-3 pt-4">
          {index < parts.length - 1 && (
            <span
              aria-hidden="true"
              className={cn(
                "absolute left-0 top-[5px] h-0.5 w-full",
                isDone ? "bg-success" : "bg-border-strong"
              )}
            />
          )}
          <span
            aria-hidden="true"
            className={cn(
              "absolute left-0 top-0 h-3 w-3 rounded-full border-2",
              isDone
                ? "border-success bg-success"
                : "border-border-strong bg-bg"
            )}
          />
          <div className="font-semibold">{t(`setup.part.${key}`)}</div>
          <div className="truncate text-xs text-text-secondary">{detail}</div>
        </li>
      ))}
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
  const { t } = useI18n();
  const navigate = useNavigate();
  const [isVisible, setVisible] = useState(false);
  const [clipboardKey, setClipboardKey] = useState<string | null>(null);
  const detected = detectProvider(draft.apiKey.trim());
  const isCustom = draft.type === CUSTOM_PROVIDER;

  // 只提示，不擅自填入；读不到剪贴板就当没有这个功能。
  useEffect(() => {
    let isCurrent = true;
    readText()
      .then((text) => {
        const candidate = (text ?? "").trim();
        if (isCurrent && candidate.length <= 200 && detectProvider(candidate)) {
          setClipboardKey(candidate);
        }
      })
      .catch(() => {});
    return () => {
      isCurrent = false;
    };
  }, []);

  const nameOf = (type: string) =>
    PROVIDER_TYPES.find((p) => p.value === type)?.label ?? type;
  const setKey = (apiKey: string) => {
    const match = detectProvider(apiKey.trim());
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

  return (
    <form
      className="flex flex-col gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        if (isReady) onNext();
      }}
    >
      <h2 className="text-sm font-semibold">{t("setup.key_title")}</h2>
      {clipboardKey && !draft.apiKey && (
        <Notice
          action={
            <Button onClick={() => setKey(clipboardKey)}>
              {t("setup.clipboard_use")}
            </Button>
          }
        >
          {t("setup.clipboard", {
            name: detectProvider(clipboardKey)?.label ?? "",
          })}
        </Notice>
      )}
      <Field label={t("setup.key")} hint={t("setup.key_local")}>
        {({ id, describedBy }) => (
          <>
            <input
              id={id}
              aria-describedby={describedBy}
              type={isVisible ? "text" : "password"}
              autoComplete="off"
              spellCheck={false}
              autoFocus
              className="form-input min-w-0 flex-1 font-mono"
              placeholder="sk-…"
              value={draft.apiKey}
              onChange={(event) => setKey(event.target.value)}
            />
            <IconButton
              icon={isVisible ? EyeOff : Eye}
              label={t(isVisible ? "setup.key_hide" : "setup.key_show")}
              onClick={() => setVisible(!isVisible)}
            />
          </>
        )}
      </Field>
      {draft.apiKey.trim() && (
        <>
          <p className="text-text-secondary" role="status">
            {detected
              ? t("setup.recognised", { name: detected.label })
              : t("setup.unrecognised")}
          </p>
          <Field label={t("setup.provider")}>
            {({ id }) => (
              <select
                id={id}
                className="form-input min-w-0 flex-1"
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
                      : p.label}
                  </option>
                ))}
              </select>
            )}
          </Field>
        </>
      )}
      {isCustom && (
        <>
          <Field label={t("setup.address")}>
            {({ id }) => (
              <input
                id={id}
                className="form-input min-w-0 flex-1 font-mono"
                placeholder="https://…/v1"
                value={draft.baseUrl}
                onChange={(event) =>
                  onChange({ ...draft, baseUrl: event.target.value })
                }
              />
            )}
          </Field>
          <Field label={t("setup.model")}>
            {({ id }) => (
              <input
                id={id}
                className="form-input min-w-0 flex-1 font-mono"
                value={draft.model}
                onChange={(event) =>
                  onChange({ ...draft, model: event.target.value })
                }
              />
            )}
          </Field>
        </>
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
      <h2 className="text-sm font-semibold">{t("setup.tools_title")}</h2>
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
      <ul className="flex flex-col">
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
      <h2 className="text-sm font-semibold" aria-live="polite">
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
