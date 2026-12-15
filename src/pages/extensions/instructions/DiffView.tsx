import { useMemo } from "react";
import { useI18n } from "@/lib/i18n";
import { diffBlocks, lineDiff, type DiffLine } from "@/lib/lineDiff";
import { cn } from "@/lib/utils";

const SIGN = { same: " ", added: "+", removed: "−" } as const;

/// 不用红绿：红在这个界面里表示失败，这里只是去掉和新增。
export function DiffView({ before, after }: { before: string; after: string }) {
  const { t } = useI18n();
  const blocks = useMemo(
    () => diffBlocks(lineDiff(before, after)),
    [before, after]
  );
  if (before === after) {
    return <p className="text-text-secondary">{t("instr.diff_same")}</p>;
  }
  return (
    <div className="max-h-72 flex-none overflow-y-auto rounded-md border border-border bg-card-secondary p-2.5 font-mono text-xs">
      {blocks.map((block, index) =>
        block.kind === "skipped" ? (
          <p key={index} className="py-1 text-text-muted">
            {t("instr.diff_skipped", { n: block.count })}
          </p>
        ) : (
          block.lines.map((line, lineIndex) => (
            <Line key={`${index}-${lineIndex}`} line={line} />
          ))
        )
      )}
    </div>
  );
}

function Line({ line }: { line: DiffLine }) {
  const { t } = useI18n();
  return (
    <p
      className={cn(
        "flex gap-2",
        line.kind === "added" && "bg-selected font-semibold",
        line.kind === "removed" && "text-text-secondary"
      )}
    >
      <span aria-hidden="true">{SIGN[line.kind]}</span>
      {line.kind !== "same" && (
        <span className="sr-only">{t(`instr.diff_${line.kind}`)}</span>
      )}
      <span className="min-w-0 flex-1 whitespace-pre-wrap [overflow-wrap:anywhere]">
        {line.text}
      </span>
    </p>
  );
}
