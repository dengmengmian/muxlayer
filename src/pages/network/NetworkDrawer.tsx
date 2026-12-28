import { useEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { IconButton } from "@/components/ui";
import { useDialogA11y } from "@/lib/useDialogA11y";
import { useI18n } from "@/lib/i18n";

export function NetworkDrawer({
  title,
  children,
  close,
}: {
  title: string;
  children: ReactNode;
  close: () => void;
}) {
  const { t } = useI18n();
  const ref = useRef<HTMLDivElement>(null);
  useDialogA11y(true, close, ref);
  useEffect(() => {
    ref.current?.focus();
  }, []);
  return createPortal(
    <div className="fixed inset-0 z-[120] flex justify-end">
      <div className="absolute inset-0 bg-shade" onClick={close} />
      <div
        role="dialog"
        aria-modal="true"
        aria-label={title}
        ref={ref}
        tabIndex={-1}
        className="relative flex h-full w-full max-w-[500px] flex-col rounded-l-xl border-l border-border bg-card shadow-pop outline-none"
      >
        <header className="flex items-center justify-between gap-3 px-6 py-5">
          <h2 className="truncate text-base font-semibold">{title}</h2>
          <IconButton label={t("ui.close")} icon={X} onClick={close} />
        </header>
        <div className="surface-scroll min-h-0 flex-1 overflow-y-auto px-6 pb-6 [overflow-wrap:anywhere]">
          {children}
        </div>
      </div>
    </div>,
    document.body
  );
}
