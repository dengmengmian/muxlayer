import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";

type Props = {
  open: boolean;
  onClose: () => void;
  onOpenSettings: () => void;
  onRequestSystemPrompt: () => void | Promise<void>;
  busy?: boolean;
};

export function PasteAccessibilityDialog({
  open,
  onClose,
  onOpenSettings,
  onRequestSystemPrompt,
  busy = false,
}: Props) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    ref.current
      ?.querySelector<HTMLButtonElement>("button[data-primary]")
      ?.focus();
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape" && !busy) {
        ev.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose, open]);

  if (!open) return null;

  return createPortal(
    <div className="clipboard-a11y-overlay">
      <div
        ref={ref}
        className="clipboard-a11y-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="clipboard-a11y-title"
        aria-describedby="clipboard-a11y-desc"
      >
        <h2 id="clipboard-a11y-title" className="clipboard-a11y-title">
          需要辅助功能权限
        </h2>
        <p id="clipboard-a11y-desc" className="clipboard-a11y-desc">
          按 <strong>Enter</strong> 把历史内容贴回<strong>原来的应用</strong>
          （而不只是进剪贴板），macOS 要求你在「系统设置 → 隐私与安全性 →
          辅助功能」里允许 <strong>MuxLayer</strong>。
        </p>
        <ol className="clipboard-a11y-steps">
          <li>点下方「弹出系统授权」→ 在系统对话框里选打开 / 允许。</li>
          <li>若未出现对话框，点「打开系统设置」手动勾选 MuxLayer。</li>
          <li>授权后回到本面板再按 Enter 粘贴。</li>
        </ol>
        <div className="clipboard-a11y-actions">
          <button
            type="button"
            className="clipboard-a11y-btn secondary"
            disabled={busy}
            onClick={onClose}
          >
            稍后再说
          </button>
          <button
            type="button"
            className="clipboard-a11y-btn secondary"
            disabled={busy}
            onClick={() => onOpenSettings()}
          >
            打开系统设置
          </button>
          <button
            type="button"
            className="clipboard-a11y-btn primary"
            data-primary
            disabled={busy}
            onClick={() => void onRequestSystemPrompt()}
          >
            {busy ? "处理中…" : "弹出系统授权"}
          </button>
        </div>
      </div>
    </div>,
    document.body
  );
}
