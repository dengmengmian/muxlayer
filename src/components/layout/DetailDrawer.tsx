import { useRef } from "react";
import { X } from "lucide-react";
import { cn } from "@/lib/utils";
import { useI18n } from "@/lib/i18n";
import { useDialogA11y } from "@/lib/useDialogA11y";

interface DetailDrawerProps {
  open: boolean;
  onClose: () => void;
  title?: string;
  children: React.ReactNode;
}

export function DetailDrawer({
  open,
  onClose,
  title,
  children,
}: DetailDrawerProps) {
  const { t } = useI18n();
  const drawerRef = useRef<HTMLDivElement>(null);
  useDialogA11y(open, onClose, drawerRef);

  return (
    <>
      {/* Backdrop */}
      {open && (
        <div
          className="fixed inset-0 z-40 bg-black/40 backdrop-blur-sm"
          onClick={onClose}
        />
      )}

      {/* Drawer */}
      <div
        ref={drawerRef}
        role="dialog"
        aria-modal={open ? "true" : undefined}
        aria-hidden={!open}
        inert={!open}
        aria-label={title ?? t("common.details")}
        tabIndex={-1}
        className={cn(
          "fixed right-0 top-0 z-50 flex h-full w-[480px] flex-col border-l border-border bg-card outline-none transition-transform duration-200",
          open ? "translate-x-0" : "translate-x-full"
        )}
        style={{ boxShadow: open ? "var(--shadow-lg)" : "none" }}
      >
        {/* Header */}
        <div className="flex h-14 items-center justify-between border-b border-border px-5">
          <h2 className="text-sm font-semibold text-text-primary">
            {title ?? t("common.details")}
          </h2>
          <button
            type="button"
            aria-label={t("common.close")}
            title={t("common.close")}
            onClick={onClose}
            className="rounded-lg p-1.5 text-text-muted transition-colors hover:bg-hover hover:text-text-primary"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Content */}
        <div className="flex-1 overflow-y-auto p-5">{children}</div>
      </div>
    </>
  );
}
