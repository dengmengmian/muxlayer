import { useEffect, useRef, type ReactNode } from "react";
import { X } from "lucide-react";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { Button, IconButton } from "./controls";

/// 右侧详情。宽窗口占一栏，窄窗口浮在内容上方；ESC 关闭。
export function Inspector({
  title,
  subtitle,
  onClose,
  actions,
  narrow = false,
  children,
}: {
  title: ReactNode;
  subtitle?: ReactNode;
  onClose: () => void;
  actions?: ReactNode;
  /// 主内容更需要宽度时用窄栏，例如会话。
  narrow?: boolean;
  children: ReactNode;
}) {
  const { t } = useI18n();
  const ref = useRef<HTMLElement>(null);
  const closeRef = useRef(onClose);
  useEffect(() => {
    closeRef.current = onClose;
  });
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      // 上面还有弹窗或菜单时，ESC 先归它们。
      if (document.querySelector('[role="dialog"], [role="menu"]')) return;
      closeRef.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  return (
    <aside
      ref={ref}
      aria-label={typeof title === "string" ? title : undefined}
      className={cn(
        "inspector min-w-0 flex-none overflow-y-auto border-l border-border bg-card",
        narrow ? "w-[288px]" : "w-[372px]"
      )}
    >
      <div className="sticky top-0 z-[2] flex items-start gap-2 border-b border-border bg-bg px-5 pb-3 pt-4">
        <div className="min-w-0 flex-1">
          <h2 className="text-[15px] font-semibold">{title}</h2>
          {subtitle && (
            <div className="text-xs tabular-nums text-text-secondary">
              {subtitle}
            </div>
          )}
        </div>
        {actions}
        <IconButton label={t("ui.close")} icon={X} onClick={onClose} />
      </div>
      {children}
    </aside>
  );
}

export function InspectorSection({
  title,
  action,
  children,
  flush = false,
}: {
  title?: string;
  action?: ReactNode;
  children: ReactNode;
  /// 放在弹窗里时由弹窗负责左右留白。
  flush?: boolean;
}) {
  return (
    <section
      className={cn(
        "flex flex-col gap-2.5 border-t border-border py-3.5 first:border-t-0",
        flush ? "px-0" : "px-5"
      )}
    >
      {(title || action) && (
        <div className="flex items-center gap-2">
          {title && (
            <h3 className="flex-1 text-[15px] font-semibold">{title}</h3>
          )}
          {action}
        </div>
      )}
      {children}
    </section>
  );
}

export function Blank({
  title,
  children,
  actions,
}: {
  title: string;
  children?: ReactNode;
  actions?: ReactNode;
}) {
  return (
    <div className="mx-auto flex max-w-[480px] flex-col items-center gap-3 px-6 py-16 text-center">
      <h2 className="text-base font-semibold">{title}</h2>
      {children && <div className="text-text-secondary">{children}</div>}
      {actions && <div className="flex flex-wrap gap-2">{actions}</div>}
    </div>
  );
}

const SKELETON_WIDTHS = [70, 92, 58, 84, 66];

export function Loading({ className }: { className?: string }) {
  const { t } = useI18n();
  return (
    <div
      role="status"
      aria-busy="true"
      aria-label={t("ui.loading")}
      className={cn("flex flex-col gap-5 px-6 py-4", className)}
    >
      {SKELETON_WIDTHS.map((width) => (
        <div key={width} className="flex flex-col gap-2">
          <div className="skeleton h-3" style={{ width: `${width * 0.35}%` }} />
          <div className="skeleton h-3" style={{ width: `${width}%` }} />
        </div>
      ))}
    </div>
  );
}

export function LoadFailed({
  title,
  message,
  onRetry,
  busy,
}: {
  title?: string;
  message: string;
  onRetry: () => void;
  busy?: boolean;
}) {
  const { t } = useI18n();
  return (
    <div role="alert">
      <Blank
        title={title ?? t("ui.load_failed")}
        actions={
          <Button kind="primary" busy={busy} onClick={onRetry}>
            {t("ui.retry")}
          </Button>
        }
      >
        <p className="[overflow-wrap:anywhere]">{message}</p>
      </Blank>
    </div>
  );
}
