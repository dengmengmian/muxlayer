import { useLayoutEffect, useRef, useState } from "react";
import { Button } from "@/components/ui";
import { CircleHelp } from "lucide-react";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useSessionDrafts } from "@/store/sessionDrafts";
import type { LiveClarification, LiveQuestion } from "@/lib/bindings";
import { missingQuestions, questionsOf } from "./model";
import type { LiveSession } from "./useLiveSession";

const NO_ANSWERS: string[] = [];

/// 每一题单独作答，按题目顺序提交。有没有漏答由后端判断，返回的题号用来定位。
export function ClarificationCard({
  clarification,
  session,
}: {
  clarification: LiveClarification;
  session: LiveSession;
}) {
  const { t } = useI18n();
  const requestId = clarification.request_id;
  const questions = questionsOf(clarification);
  const saved = useSessionDrafts((s) => s.answers[requestId]) ?? NO_ANSWERS;
  const answers = questions.map((_, index) => saved[index] ?? "");
  const [missing, setMissing] = useState<number[]>([]);
  const rootRef = useRef<HTMLFormElement>(null);

  // 和红字同一帧跳过去，不让用户先看到红字、光标还在别处。
  useLayoutEffect(() => {
    if (missing.length === 0) return;
    rootRef.current
      ?.querySelector<HTMLElement>(
        `[data-question="${missing[0]}"] :is(button, input)`
      )
      ?.focus();
  }, [missing]);

  const setAnswer = (index: number, value: string) => {
    useSessionDrafts.getState().setAnswers(
      requestId,
      answers.map((answer, i) => (i === index ? value : answer))
    );
    setMissing((current) => current.filter((i) => i !== index));
  };

  const submit = async () => {
    const failure = await session.clarify(requestId, answers);
    if (failure) setMissing(missingQuestions(failure));
    else useSessionDrafts.getState().clearAnswers(requestId);
  };

  return (
    <form
      ref={rootRef}
      aria-label={t("sess.clarify.title")}
      className="flex max-h-[58%] flex-none flex-col gap-4 overflow-y-auto border-l-[3px] border-l-warning bg-warning-soft px-5 py-4"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <h2 className="flex items-center gap-2 font-semibold text-warning">
        <CircleHelp aria-hidden="true" className="h-4 w-4" />
        {t("sess.clarify.title")}
      </h2>
      {questions.map((question, index) => (
        <Question
          key={index}
          index={index}
          question={question}
          isNumbered={questions.length > 1}
          answer={answers[index]}
          isMissing={missing.includes(index)}
          onAnswer={(value) => setAnswer(index, value)}
        />
      ))}
      <div className="flex flex-wrap items-center gap-3">
        <Button
          type="submit"
          kind="primary"
          busy={session.busy === "clarify"}
          disabled={session.busy !== null}
        >
          {t("sess.clarify.submit")}
        </Button>
        {questions.length > 1 && (
          <span className="text-xs text-text-secondary">
            {t("sess.clarify.count", { n: questions.length })}
          </span>
        )}
      </div>
    </form>
  );
}

const JOIN = ", ";

/// 多选题的答案用逗号连成一句，再点一次就去掉。
function toggled(answer: string, option: string, options: string[]): string {
  const picked = new Set(answer.split(JOIN).filter(Boolean));
  if (picked.has(option)) picked.delete(option);
  else picked.add(option);
  return options.filter((item) => picked.has(item)).join(JOIN);
}

function Question({
  index,
  question,
  isNumbered,
  answer,
  isMissing,
  onAnswer,
}: {
  index: number;
  question: LiveQuestion;
  isNumbered: boolean;
  answer: string;
  isMissing: boolean;
  onAnswer: (value: string) => void;
}) {
  const { t } = useI18n();
  const { options } = question;
  const isMultiple = question.kind.startsWith("multi");
  const picked = isMultiple ? answer.split(JOIN) : [answer];
  const isOwnWords =
    answer !== "" && !picked.every((item) => options.includes(item));
  const canWrite = question.allow_other || options.length === 0;
  return (
    <fieldset data-question={index} className="flex min-w-0 flex-col gap-2">
      <legend className="pb-1 font-semibold">
        {isNumbered ? `${index + 1}. ` : ""}
        {question.question || question.header}
      </legend>
      {options.length > 0 && (
        <div className="flex flex-wrap gap-2">
          {options.map((option) => {
            const isPicked = !isOwnWords && picked.includes(option);
            return (
              <button
                key={option}
                type="button"
                aria-pressed={isPicked}
                onClick={() =>
                  onAnswer(
                    isMultiple
                      ? toggled(isOwnWords ? "" : answer, option, options)
                      : option
                  )
                }
                className={cn(
                  "max-w-full rounded-md border px-3 py-1 text-left [overflow-wrap:anywhere]",
                  isPicked
                    ? "border-accent bg-accent text-on-accent"
                    : "border-border-strong bg-card hover:bg-hover"
                )}
              >
                {option}
              </button>
            );
          })}
        </div>
      )}
      {canWrite && (
        <input
          className="form-input"
          aria-label={`${question.question || question.header} ${t(
            options.length > 0 ? "sess.clarify.other" : "sess.clarify.write"
          )}`}
          aria-invalid={isMissing || undefined}
          placeholder={t(
            options.length > 0 ? "sess.clarify.other" : "sess.clarify.write"
          )}
          value={isOwnWords || options.length === 0 ? answer : ""}
          onChange={(event) => onAnswer(event.target.value)}
          onKeyDown={(event) => {
            // 回车常用来选输入法的词，也容易漏掉后面的题，这里不拿它提交。
            if (event.key === "Enter") event.preventDefault();
          }}
        />
      )}
      {isMissing && (
        <p role="alert" className="text-xs text-error">
          {t("sess.clarify.missing")}
        </p>
      )}
    </fieldset>
  );
}
