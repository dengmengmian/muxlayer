import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import {
  Button,
  Dialog,
  LoadFailed,
  Loading,
  Segmented,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { RequestLogDetail } from "@/lib/bindings";
import { prettyJson } from "./model";
import { useCopy } from "./useCopy";

type Part = "request" | "response" | "events" | "tools" | "trace";
type Side = "raw" | "converted" | "both";

interface PartContent {
  raw: string | null;
  converted?: string | null;
}

function partsOf(detail: RequestLogDetail): [Part, PartContent][] {
  const all: [Part, PartContent][] = [
    [
      "request",
      { raw: detail.raw_request, converted: detail.converted_request },
    ],
    [
      "response",
      { raw: detail.raw_response, converted: detail.converted_response },
    ],
    ["events", { raw: detail.sse_events }],
    ["tools", { raw: detail.tool_calls }],
    ["trace", { raw: detail.trace_json }],
  ];
  return all.filter(([, content]) => content.raw || content.converted);
}

/// 一次调用的原始内容：工具发来的和转给供应商的可以并排对照。
export function ContentDialog({
  logId,
  onClose,
}: {
  logId: string;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const copy = useCopy();
  const [detail, setDetail] = useState<RequestLogDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  const [part, setPart] = useState<Part | null>(null);
  const [side, setSide] = useState<Side>("raw");

  useEffect(() => {
    let isCurrent = true;
    setError(null);
    api
      .getRequestLogDetail(logId)
      .then((value) => isCurrent && setDetail(value))
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [logId, version]);

  const parts = detail ? partsOf(detail) : [];
  const [name, content] = parts.find(([key]) => key === part) ??
    parts[0] ?? [null, null];
  const hasBoth = Boolean(content?.raw && content.converted);
  const shownSide = hasBoth ? side : content?.raw ? "raw" : "converted";
  const blocks = (["raw", "converted"] as const).filter(
    (key) => shownSide === "both" || shownSide === key
  );

  return (
    <Dialog
      open
      wide
      title={t("req.content")}
      onClose={onClose}
      footer={<Button onClick={onClose}>{t("ui.close")}</Button>}
    >
      {error ? (
        <LoadFailed message={error} onRetry={() => setVersion(version + 1)} />
      ) : !detail ? (
        <Loading />
      ) : !name || !content ? (
        <p className="text-text-secondary">{t("req.content_none")}</p>
      ) : (
        <>
          <div className="flex flex-wrap gap-2">
            <Segmented
              label={t("req.content_part")}
              value={name}
              options={parts.map(([key]) => [key, t(`req.part.${key}`)])}
              onChange={setPart}
            />
            {hasBoth && (
              <Segmented
                label={t("req.content_side")}
                value={side}
                options={(["raw", "converted", "both"] as const).map((key) => [
                  key,
                  t(`req.side.${name}.${key}`),
                ])}
                onChange={setSide}
              />
            )}
          </div>
          <div className="flex min-h-0 gap-3">
            {blocks.map((key) => (
              <TextBlock
                key={key}
                title={
                  content.converted === undefined
                    ? t(`req.part.${name}`)
                    : t(`req.side.${name}.${key}`)
                }
                text={content[key] ?? ""}
                onCopy={(text) => void copy(text)}
              />
            ))}
          </div>
        </>
      )}
    </Dialog>
  );
}

function TextBlock({
  title,
  text,
  onCopy,
}: {
  title: string;
  text: string;
  onCopy: (text: string) => void;
}) {
  const { t } = useI18n();
  return (
    <section
      className="flex min-w-0 flex-1 flex-col gap-1.5"
      aria-label={title}
    >
      <div className="flex items-center gap-2">
        <h3 className="flex-1 text-text-secondary">{title}</h3>
        <Button onClick={() => onCopy(text)}>{t("req.copy")}</Button>
      </div>
      <pre
        tabIndex={0}
        className="max-h-[50vh] overflow-auto whitespace-pre-wrap rounded-md bg-hover p-3 font-mono text-xs [overflow-wrap:anywhere]"
      >
        {prettyJson(text)}
      </pre>
    </section>
  );
}
