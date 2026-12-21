import { useEffect, useState } from "react";
import { BrushCleaning } from "lucide-react";
import type { CleanupPreview } from "@/lib/bindings";
import { confirmClipboardCleanup, previewClipboardCleanup } from "./api";
import { formatInvokeError } from "./errors";

const RANGE_KEY = "agentgate_clipboard_quick_cleanup_range";
const ranges = [
  { scope: "older_than_1h", label: "1 小时" },
  { scope: "older_than_3h", label: "3 小时" },
  { scope: "older_than_6h", label: "6 小时" },
  { scope: "older_than_1d", label: "1 天" },
] as const;

type Props = {
  onClose: () => void;
  onDone: (count: number) => void;
};

export function QuickCleanupDialog({ onClose, onDone }: Props) {
  const [range, setRange] = useState(() => {
    const saved = localStorage.getItem(RANGE_KEY);
    return ranges.find((item) => item.scope === saved) ?? ranges[0];
  });
  const [preview, setPreview] = useState<CleanupPreview | null>(null);
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);
  const [deleting, setDeleting] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void previewClipboardCleanup(range.scope, false).then(
      (result) => {
        if (!cancelled) setPreview(result);
      },
      (e) => {
        if (!cancelled) setError(formatInvokeError(e));
      }
    );
    return () => {
      cancelled = true;
    };
  }, [range, retry]);

  useEffect(() => {
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing || event.repeat) return;
      event.preventDefault();
      if (!deleting) onClose();
    };
    window.addEventListener("keydown", escape);
    return () => window.removeEventListener("keydown", escape);
  }, [deleting, onClose]);

  const count = preview?.affected_entries ?? 0;
  const remove = async () => {
    if (!preview || !count || deleting) return;
    setDeleting(true);
    try {
      await confirmClipboardCleanup(preview.token);
      onDone(count);
    } catch (e) {
      setPreview(null);
      setDeleting(false);
      setError(
        e &&
          typeof e === "object" &&
          "code" in e &&
          e.code === "clipboard_cleanup"
          ? "清理范围已失效，请重新预览。"
          : formatInvokeError(e)
      );
    }
  };

  return (
    <div
      className="clipboard-preview-overlay clipboard-quick-overlay"
      onClick={(e) => {
        if (!deleting && e.target === e.currentTarget) onClose();
      }}
    >
      <section
        className="clipboard-quick-cleanup"
        role="dialog"
        aria-modal="true"
        aria-labelledby="quick-cleanup-title"
        aria-describedby="quick-cleanup-description"
      >
        <h2 id="quick-cleanup-title">
          <BrushCleaning size={17} aria-hidden />
          快速清理
        </h2>
        <p id="quick-cleanup-description">
          保留最近的记录和所有收藏，清理范围包括全部分组。
        </p>
        <fieldset disabled={deleting} className="clipboard-quick-ranges">
          <legend className="sr-only">保留最近</legend>
          {ranges.map((item) => (
            <label key={item.scope}>
              <input
                className="sr-only"
                type="radio"
                name="quick-cleanup-range"
                autoFocus={item === range}
                checked={range === item}
                onChange={() => {
                  setPreview(null);
                  setError("");
                  setRange(item);
                  localStorage.setItem(RANGE_KEY, item.scope);
                }}
              />
              <span>{item.label}</span>
            </label>
          ))}
        </fieldset>
        <p role="status" className={error ? "text-error" : undefined}>
          {error ||
            (!preview
              ? "正在统计…"
              : count
                ? `将删除 ${range.label}前的 ${count} 条记录，无法撤销。`
                : `${range.label}前没有可清理的记录。`)}
        </p>
        <div className="clipboard-quick-actions">
          <button type="button" disabled={deleting} onClick={onClose}>
            取消
          </button>
          {error ? (
            <button
              type="button"
              onClick={() => {
                setError("");
                setRetry((n) => n + 1);
              }}
            >
              重新预览
            </button>
          ) : (
            <button
              type="button"
              disabled={!count || deleting}
              onClick={() => void remove()}
            >
              {deleting ? "删除中…" : count ? `删除 ${count} 条` : "删除"}
            </button>
          )}
        </div>
      </section>
    </div>
  );
}
