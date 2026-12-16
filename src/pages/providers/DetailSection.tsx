import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/// 供应商详情里的一段：标题在左，操作在右，下面是一组细线行。
export function ProviderSection({
  title,
  action,
  children,
  className,
}: {
  title?: string;
  action?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <section
      className={cn(
        "flex flex-col border-t border-border py-5 first:border-t-0",
        className
      )}
    >
      {(title || action) && (
        <div className="flex min-h-9 flex-wrap items-center gap-2 pb-1">
          {title && (
            <h2 className="min-w-0 flex-1 text-[18px] font-semibold tracking-[-0.02em]">
              {title}
            </h2>
          )}
          {action}
        </div>
      )}
      <div className="flex min-w-0 flex-col">{children}</div>
    </section>
  );
}

/// 只读详情的一行：标签在左，值靠右，用细线隔开。
export function ReadRow({
  label,
  children,
}: {
  label: string;
  children: ReactNode;
}) {
  return (
    <div className="flex min-h-14 min-w-0 flex-wrap items-center justify-between gap-x-4 gap-y-1 border-b border-border py-3">
      <span className="min-w-0 text-text-secondary">{label}</span>
      <span className="flex min-w-0 flex-wrap items-center justify-end gap-2 text-right">
        {children}
      </span>
    </div>
  );
}
