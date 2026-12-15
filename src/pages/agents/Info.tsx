import type { ReactNode } from "react";
import { CopyAction } from "@/components/common/CopyAction";
import { useI18n } from "@/lib/i18n";

export interface InfoItem {
  label: string;
  value: ReactNode;
  /// 填了就给复制按钮，并按路径或编号的样子显示。
  copy?: string | null;
}

/// 详情里的「名称 / 值」列表。没有值的行不显示。
export function Info({ items }: { items: InfoItem[] }) {
  const { t } = useI18n();
  return (
    <dl className="flex flex-col gap-2">
      {items
        .filter((item) => Boolean(item.value))
        .map((item) => (
          <div key={item.label} className="flex items-center gap-1">
            <div className="min-w-0 flex-1">
              <dt className="text-xs text-text-muted">{item.label}</dt>
              <dd
                className={
                  item.copy
                    ? "font-mono text-xs [overflow-wrap:anywhere]"
                    : "[overflow-wrap:anywhere]"
                }
              >
                {item.value}
              </dd>
            </div>
            {item.copy && (
              <CopyAction
                iconOnly
                text={item.copy}
                label={t("agents.copy", { what: item.label })}
              />
            )}
          </div>
        ))}
    </dl>
  );
}

/// 后端给的英文原文。平时收着，只在要排查时看。
export function Technical({ lines }: { lines: (string | null | undefined)[] }) {
  const { t } = useI18n();
  const text = lines.filter(Boolean).join("\n\n");
  if (!text) return null;
  return (
    <details className="min-w-0">
      <summary className="cursor-pointer text-xs text-text-secondary">
        {t("agents.technical")}
      </summary>
      <pre className="mt-1 max-h-60 overflow-auto whitespace-pre-wrap rounded-md bg-hover px-3 py-2 font-mono text-xs text-text-secondary [overflow-wrap:anywhere]">
        {text}
      </pre>
    </details>
  );
}
