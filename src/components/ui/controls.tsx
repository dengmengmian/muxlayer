import {
  useId,
  type ButtonHTMLAttributes,
  type ComponentType,
  type ReactNode,
} from "react";
import { cn } from "@/lib/utils";

type ButtonKind = "default" | "primary" | "danger" | "danger-solid" | "ghost";

interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  kind?: ButtonKind;
  /// 正在执行：显示转圈并禁止再次点击，防止重复提交。
  busy?: boolean;
}

export function Button({
  kind = "default",
  busy = false,
  disabled,
  className,
  children,
  ...rest
}: ButtonProps) {
  return (
    <button
      type="button"
      data-kind={kind}
      aria-busy={busy || undefined}
      disabled={disabled || busy}
      className={cn("btn", className)}
      {...rest}
    >
      {busy && <span className="spinner" aria-hidden="true" />}
      {children}
    </button>
  );
}

interface IconButtonProps extends Omit<ButtonProps, "children"> {
  label: string;
  icon: ComponentType<{ className?: string }>;
}

export function IconButton({
  label,
  icon: Icon,
  busy,
  kind = "ghost",
  disabled,
  className,
  ...rest
}: IconButtonProps) {
  return (
    <button
      type="button"
      data-kind={kind}
      data-icon="true"
      aria-label={label}
      title={label}
      aria-busy={busy || undefined}
      disabled={disabled || busy}
      className={cn("btn", className)}
      {...rest}
    >
      {busy ? (
        <span className="spinner" aria-hidden="true" />
      ) : (
        <Icon className="h-4 w-4" />
      )}
    </button>
  );
}

interface SegmentedProps<T extends string> {
  label: string;
  value: T;
  options: readonly (readonly [value: T, label: string])[];
  onChange: (value: T) => void;
  disabled?: boolean;
}

export function Segmented<T extends string>({
  label,
  value,
  options,
  onChange,
  disabled,
}: SegmentedProps<T>) {
  return (
    <div
      role="group"
      aria-label={label}
      className="inline-flex flex-none rounded-md bg-hover p-0.5"
    >
      {options.map(([key, text]) => (
        <button
          key={key}
          type="button"
          aria-pressed={key === value}
          disabled={disabled}
          onClick={() => key !== value && onChange(key)}
          className={cn(
            "h-6 whitespace-nowrap rounded px-2.5 disabled:opacity-50",
            key === value
              ? "bg-card font-semibold text-text-primary shadow-[0_1px_2px_rgba(0,0,0,.12)]"
              : "text-text-secondary hover:text-text-primary"
          )}
        >
          {text}
        </button>
      ))}
    </div>
  );
}

interface SwitchProps {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
}

export function Switch({ label, checked, onChange, disabled }: SwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={cn(
        "relative h-[18px] w-8 flex-none rounded-full transition-colors disabled:opacity-50",
        checked ? "bg-accent" : "bg-border-strong"
      )}
    >
      <span
        className={cn(
          "absolute top-0.5 h-3.5 w-3.5 rounded-full transition-[left]",
          checked ? "left-4 bg-on-accent" : "left-0.5 bg-card"
        )}
      />
    </button>
  );
}

export type Tone = "neutral" | "live" | "warn" | "bad" | "wait";

const TONE_SURFACE: Record<Tone, string> = {
  neutral: "bg-hover text-text-secondary",
  live: "bg-success-soft text-success",
  warn: "bg-warning-soft text-warning",
  bad: "bg-error-soft text-error",
  wait: "bg-info-soft text-info",
};

const TONE_DOT: Record<Tone, string> = {
  neutral: "bg-border-strong",
  live: "bg-success",
  warn: "bg-warning",
  bad: "bg-error",
  wait: "bg-info",
};

export const TONE_TEXT: Record<Tone, string> = {
  neutral: "text-text-secondary",
  live: "text-success",
  warn: "text-warning",
  bad: "text-error",
  wait: "text-info",
};

export function Tag({
  tone = "neutral",
  children,
}: {
  tone?: Tone;
  children: ReactNode;
}) {
  return (
    <span
      className={cn(
        "flex-none whitespace-nowrap rounded px-1.5 text-xs leading-[18px]",
        TONE_SURFACE[tone]
      )}
    >
      {children}
    </span>
  );
}

/// 圆点只是文字的配角，不单独承担含义，所以对读屏隐藏。
export function Dot({ tone = "neutral" }: { tone?: Tone }) {
  return (
    <span
      aria-hidden="true"
      className={cn("h-2 w-2 flex-none rounded-full", TONE_DOT[tone])}
    />
  );
}

export function Notice({
  tone = "neutral",
  children,
  action,
}: {
  tone?: Tone;
  children: ReactNode;
  action?: ReactNode;
}) {
  return (
    <div
      role={tone === "bad" ? "alert" : "status"}
      className={cn(
        "flex items-center gap-2.5 rounded-md px-3 py-2",
        TONE_SURFACE[tone]
      )}
    >
      <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">{children}</div>
      {action}
    </div>
  );
}

/// 左边标签、右边控件的一行。控件用 `id` 和标签关联，读屏能念出名字。
export function Field({
  label,
  hint,
  error,
  children,
}: {
  label: string;
  hint?: ReactNode;
  error?: string | null;
  children: (ids: { id: string; describedBy?: string }) => ReactNode;
}) {
  const id = useId();
  const noteId = `${id}-note`;
  const hasNote = Boolean(hint || error);
  return (
    <div className="grid grid-cols-[116px_minmax(0,1fr)] items-baseline gap-x-3 gap-y-1">
      <label htmlFor={id} className="text-text-secondary">
        {label}
      </label>
      <div className="flex min-w-0 items-center gap-2">
        {children({ id, describedBy: hasNote ? noteId : undefined })}
      </div>
      {hasNote && (
        <div
          id={noteId}
          className={cn(
            "col-start-2 text-xs",
            error ? "text-error" : "text-text-muted"
          )}
        >
          {error || hint}
        </div>
      )}
    </div>
  );
}

/// 设置页的一行：说明在左，控件在右。
export function SettingRow({
  title,
  hint,
  children,
}: {
  title: string;
  hint?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="flex items-center gap-6 border-t border-border py-3 first:border-t-0">
      <div className="min-w-0 flex-1">
        <div>{title}</div>
        {hint && <div className="text-xs text-text-secondary">{hint}</div>}
      </div>
      <div className="flex flex-none items-center gap-2">{children}</div>
    </div>
  );
}
