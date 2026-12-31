import type { ComponentType, ReactNode } from "react";
import { RefreshCw, Search, X } from "lucide-react";
import { Button } from "@/components/ui";
import { cn } from "@/lib/utils";

export type CleanupTone =
  | "neutral"
  | "blue"
  | "violet"
  | "amber"
  | "green"
  | "red";

const TONE_CLASS: Record<CleanupTone, string> = {
  neutral: "cleanup-tint-neutral",
  blue: "cleanup-tint-blue",
  violet: "cleanup-tint-violet",
  amber: "cleanup-tint-amber",
  green: "cleanup-tint-green",
  red: "cleanup-tint-red",
};

type IconType = ComponentType<{ className?: string; "aria-hidden"?: boolean }>;

export function IconBadge({
  icon: Icon,
  tone = "neutral",
  className,
}: {
  icon: IconType;
  tone?: CleanupTone;
  className?: string;
}) {
  return (
    <span
      className={cn("cleanup-icon-badge", TONE_CLASS[tone], className)}
      aria-hidden="true"
    >
      <Icon className="size-[19px]" />
    </span>
  );
}

/** Page skeleton: scrollable body + optional fixed bottom action bar. */
export function CleanupPageShell({
  children,
  footer,
  className,
}: {
  children: ReactNode;
  footer?: ReactNode;
  className?: string;
}) {
  return (
    <div className={cn("flex min-h-0 flex-1 flex-col", className)}>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto w-full max-w-[1260px] px-6 pb-8 pt-6 max-[820px]:px-4">
          {children}
        </div>
      </div>
      {footer ? <div className="flex-none">{footer}</div> : null}
    </div>
  );
}

export function PageHeader({
  title,
  subtitle,
  actions,
}: {
  title: string;
  subtitle?: string;
  actions?: ReactNode;
}) {
  return (
    <div className="mb-5 flex flex-wrap items-center justify-between gap-3">
      <div className="min-w-0">
        <h1 className="text-[19px] font-semibold tracking-[-0.3px]">{title}</h1>
        {subtitle ? (
          <p className="mt-1.5 text-xs text-text-secondary">{subtitle}</p>
        ) : null}
      </div>
      {actions ? (
        <div className="flex items-center gap-2">{actions}</div>
      ) : null}
    </div>
  );
}

export function SectionTitle({
  children,
  right,
}: {
  children: ReactNode;
  right?: ReactNode;
}) {
  return (
    <div className="mb-3 mt-6 flex items-center justify-between gap-2 first:mt-0">
      <h2 className="text-[15px] font-semibold">{children}</h2>
      {right ? (
        <span className="text-xs text-text-secondary">{right}</span>
      ) : null}
    </div>
  );
}

export function EmptyState({
  icon: Icon,
  title,
  description,
  actionLabel,
  onAction,
  busy,
  disabled,
  footnote,
}: {
  icon: IconType;
  title: string;
  description: string;
  actionLabel?: string;
  onAction?: () => void;
  busy?: boolean;
  disabled?: boolean;
  footnote?: string;
}) {
  return (
    <div className="cleanup-empty">
      <div className="cleanup-empty-graphic">
        <Icon className="size-10" aria-hidden />
        <span className="absolute -bottom-1 -right-1 grid size-7 place-items-center rounded-full border-[3px] border-card bg-accent text-on-accent">
          <Search className="size-3" aria-hidden />
        </span>
      </div>
      <h2 className="text-[19px] font-semibold tracking-[-0.3px]">{title}</h2>
      <p className="mt-2.5 max-w-[380px] text-[13px] leading-relaxed text-text-secondary">
        {description}
      </p>
      {actionLabel && onAction ? (
        <Button
          kind="primary"
          busy={busy}
          disabled={disabled}
          className="mt-5 h-10 px-6 text-[13px]"
          onClick={onAction}
        >
          {actionLabel}
        </Button>
      ) : null}
      {footnote ? (
        <small className="mt-3.5 text-[11px] text-text-muted">{footnote}</small>
      ) : null}
    </div>
  );
}

export function ScanningView({
  title,
  phase,
  detail,
  cancelLabel,
  cancellingLabel,
  cancelRequested,
  onCancel,
  footnote,
}: {
  title: string;
  phase?: string;
  detail?: string;
  cancelLabel: string;
  cancellingLabel: string;
  cancelRequested?: boolean;
  onCancel: () => void;
  footnote?: string;
}) {
  return (
    <div className="cleanup-empty">
      <div className="cleanup-empty-graphic">
        <RefreshCw className="size-9 animate-spin" aria-hidden />
      </div>
      <h2 className="text-[19px] font-semibold tracking-[-0.3px]">{title}</h2>
      <div
        role="progressbar"
        aria-label={title}
        className="mt-5 h-1.5 w-[280px] max-w-full overflow-hidden rounded-full bg-hover"
      >
        <div className="h-full w-1/3 animate-pulse rounded-full bg-accent" />
      </div>
      {phase ? (
        <p className="mt-3 text-[13px] text-text-secondary">{phase}</p>
      ) : null}
      {detail ? <p className="mt-1 text-xs text-text-muted">{detail}</p> : null}
      <Button
        kind="default"
        disabled={cancelRequested}
        onClick={onCancel}
        className="mt-4"
      >
        {cancelRequested ? cancellingLabel : cancelLabel}
      </Button>
      {footnote ? (
        <small className="mt-3 text-[11px] text-text-muted">{footnote}</small>
      ) : null}
    </div>
  );
}

/** Inline scanning strip used on list pages that keep showing previous data. */
export function ScanStrip({
  text,
  detail,
  cancelLabel,
  cancellingLabel,
  cancelRequested,
  onCancel,
}: {
  text: string;
  detail?: string;
  cancelLabel: string;
  cancellingLabel: string;
  cancelRequested?: boolean;
  onCancel: () => void;
}) {
  return (
    <div className="mb-3 flex flex-wrap items-center gap-2 rounded-lg border border-border bg-card px-3.5 py-2.5 text-sm">
      <RefreshCw
        className="size-3.5 animate-spin text-text-secondary"
        aria-hidden
      />
      <span className="font-medium">{text}</span>
      {detail ? (
        <span className="text-xs text-text-secondary">{detail}</span>
      ) : null}
      <Button
        kind="default"
        className="ml-auto"
        disabled={cancelRequested}
        onClick={onCancel}
      >
        {cancelRequested ? cancellingLabel : cancelLabel}
      </Button>
    </div>
  );
}

export function SummaryBar({
  main,
  label,
  hint,
  parts = [],
  icon,
  tone = "blue",
}: {
  main: string;
  label: string;
  hint?: string;
  parts?: { value: string; label: string }[];
  icon?: IconType;
  tone?: CleanupTone;
}) {
  return (
    <div className="cleanup-summary-bar">
      {icon ? <IconBadge icon={icon} tone={tone} /> : null}
      <div className="min-w-0 flex-1">
        <div className="text-[27px] font-semibold leading-tight tracking-[-0.6px] tabular-nums">
          {main}
        </div>
        <div className="mt-1 text-xs text-text-secondary">
          {label}
          {hint ? ` · ${hint}` : ""}
        </div>
      </div>
      {parts.map((p) => (
        <div key={p.label} className="cleanup-summary-part">
          <strong className="block text-[19px] font-semibold tabular-nums">
            {p.value}
          </strong>
          <span className="mt-0.5 block text-xs text-text-secondary">
            {p.label}
          </span>
        </div>
      ))}
    </div>
  );
}

export function SelectionBar({
  selectedText,
  hint,
  onClear,
  clearLabel,
  actionLabel,
  onAction,
  busy,
  disabled,
  danger,
}: {
  selectedText: string;
  hint?: string;
  onClear: () => void;
  clearLabel: string;
  actionLabel: string;
  onAction: () => void;
  busy?: boolean;
  disabled?: boolean;
  danger?: boolean;
}) {
  return (
    <div className="cleanup-bottom-bar">
      <div className="min-w-0">
        <div className="text-[14px] font-semibold tabular-nums">
          {selectedText}
        </div>
        {hint ? (
          <div className="mt-0.5 text-[11px] text-text-secondary">{hint}</div>
        ) : null}
      </div>
      <div className="ml-auto flex items-center gap-2">
        <button
          type="button"
          className="rounded-md px-2.5 py-1.5 text-xs text-text-secondary hover:bg-hover"
          onClick={onClear}
          disabled={disabled}
        >
          {clearLabel}
        </button>
        <Button
          kind={danger ? "danger" : "primary"}
          busy={busy}
          disabled={disabled}
          onClick={onAction}
        >
          {actionLabel}
        </Button>
      </div>
    </div>
  );
}

export function SearchInput({
  value,
  onChange,
  placeholder,
}: {
  value: string;
  onChange: (value: string) => void;
  placeholder: string;
}) {
  return (
    <label className="cleanup-search">
      <Search className="size-3.5 flex-none" aria-hidden />
      <input
        type="search"
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        aria-label={placeholder}
      />
      {value ? (
        <button
          type="button"
          aria-label="Clear"
          className="text-text-muted hover:text-text-primary"
          onClick={() => onChange("")}
        >
          <X className="size-3.5" />
        </button>
      ) : null}
    </label>
  );
}

export function Toolbar({ children }: { children: ReactNode }) {
  return <div className="cleanup-toolbar">{children}</div>;
}

export function ClearButton({
  children,
  onClick,
}: {
  children: ReactNode;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="rounded-md px-2 py-1.5 text-xs text-text-secondary hover:bg-hover hover:text-text-primary"
    >
      {children}
    </button>
  );
}

export function DetailRow({
  label,
  value,
}: {
  label: string;
  value: ReactNode;
}) {
  return (
    <div className="flex items-start justify-between gap-4 border-b border-border py-2.5 text-xs last:border-b-0">
      <span className="text-text-secondary">{label}</span>
      <span className="min-w-0 break-words text-right font-medium">
        {value}
      </span>
    </div>
  );
}

export function Metric({ value, sub }: { value: string; sub?: string }) {
  return (
    <div className="cleanup-num">
      <div className="text-[13px] font-semibold">{value}</div>
      {sub ? <div className="text-[11px] text-text-muted">{sub}</div> : null}
    </div>
  );
}

export function ArrowIcon({ icon: Icon }: { icon: IconType }) {
  return (
    <span className="text-text-muted" aria-hidden="true">
      <Icon className="size-4" />
    </span>
  );
}
