import { useEffect, useRef } from "react";
import type { LucideIcon } from "lucide-react";
import { Tag, type Tone } from "@/components/ui";
import { cn } from "@/lib/utils";
import type { IntegrationLevel, ProjectStatus } from "@/types/cleanup";

export function Checkbox({
  checked,
  indeterminate = false,
  disabled = false,
  label,
  title,
  onChange,
}: {
  checked: boolean;
  indeterminate?: boolean;
  disabled?: boolean;
  label: string;
  title?: string;
  onChange: (checked: boolean) => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = indeterminate;
  }, [indeterminate]);
  return (
    <input
      ref={ref}
      type="checkbox"
      aria-label={label}
      title={title ?? label}
      checked={checked}
      disabled={disabled}
      onChange={(event) => onChange(event.target.checked)}
      onClick={(event) => event.stopPropagation()}
      className="size-4 flex-none cursor-pointer accent-[var(--color-accent)] disabled:cursor-not-allowed disabled:opacity-40"
    />
  );
}

export function ProgressBar({
  value,
  label,
}: {
  value: number | null;
  label: string;
}) {
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={value === null ? undefined : Math.round(value)}
      className="h-1.5 w-full overflow-hidden rounded-full bg-hover"
    >
      <div
        className={cn(
          "h-full rounded-full bg-accent transition-[width] duration-200",
          value === null && "w-1/3 animate-pulse"
        )}
        style={
          value === null
            ? undefined
            : { width: `${Math.min(100, Math.max(0, value))}%` }
        }
      />
    </div>
  );
}

export function StatCard({
  label,
  value,
  hint,
}: {
  label: string;
  value: string;
  hint?: string;
}) {
  return (
    <div className="min-w-0 rounded-lg border border-border bg-card px-3.5 py-2.5 shadow-hairline">
      <div className="text-xs text-text-secondary">{label}</div>
      <div className="mt-0.5 truncate text-lg font-semibold tabular-nums">
        {value}
      </div>
      {hint && (
        <div className="truncate text-xs text-text-muted" title={hint}>
          {hint}
        </div>
      )}
    </div>
  );
}

export function projectStatusTone(status: ProjectStatus): Tone {
  switch (status) {
    case "cleanable":
      return "live";
    case "building":
      return "warn";
    case "protected":
      return "wait";
    case "unknown":
      return "warn";
    default:
      return "neutral";
  }
}

export function integrationTone(level: IntegrationLevel): Tone {
  switch (level) {
    case "integrated":
      return "live";
    case "suspect":
      return "warn";
    case "unmerged":
      return "bad";
    default:
      return "neutral";
  }
}

export function StatusTag({
  tone = "neutral",
  children,
}: {
  tone?: Tone;
  children: React.ReactNode;
}) {
  return <Tag tone={tone}>{children}</Tag>;
}

export function IconText({
  icon: Icon,
  children,
  className,
}: {
  icon: LucideIcon;
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <span className={cn("inline-flex items-center gap-1.5", className)}>
      <Icon className="size-3.5 flex-none" aria-hidden="true" />
      <span className="min-w-0">{children}</span>
    </span>
  );
}

export function Muted({ children }: { children: React.ReactNode }) {
  return <span className="text-text-muted">{children}</span>;
}
