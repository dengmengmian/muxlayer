import { useEffect, useRef, type ReactNode, type SVGProps } from "react";

export type IconName =
  | "network"
  | "networks"
  | "exit"
  | "remote"
  | "voice"
  | "publish"
  | "settings"
  | "local"
  | "peer";

export function Icon(props: { name: IconName; size?: number }) {
  const svg: SVGProps<SVGSVGElement> = {
    width: props.size ?? 16,
    height: props.size ?? 16,
    viewBox: "0 0 16 16",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.5,
    strokeLinecap: "round",
    strokeLinejoin: "round",
    "aria-hidden": true,
  };
  switch (props.name) {
    case "network":
      return (
        <svg {...svg}>
          <circle cx="8" cy="8" r="5.25" />
          <path d="M2.75 8h10.5" />
          <path d="M8 2.75c1.35 1.5 2.05 3.25 2.05 5.25S9.35 11.75 8 13.25C6.65 11.75 5.95 10 5.95 8S6.65 4.25 8 2.75z" />
        </svg>
      );
    case "networks":
      return (
        <svg {...svg}>
          <circle cx="4" cy="8" r="1.7" />
          <circle cx="12" cy="4.25" r="1.7" />
          <circle cx="12" cy="11.75" r="1.7" />
          <path d="M5.6 7.2 10.3 5M5.7 8.8l4.6 2.1" />
        </svg>
      );
    case "exit":
      return (
        <svg {...svg}>
          <path d="M2.75 5.25h7.2M7.7 2.9 10.2 5.25 7.7 7.6" />
          <path d="M13.25 10.75H6.05M8.3 8.4 5.8 10.75 8.3 13.1" />
        </svg>
      );
    case "voice":
      return (
        <svg {...svg}>
          <rect x="6" y="2" width="4" height="7" rx="2" />
          <path d="M4 7v1a4 4 0 0 0 8 0V7M8 12v2" />
        </svg>
      );
    case "remote":
      return (
        <svg {...svg}>
          <rect x="2.25" y="3" width="11.5" height="7.5" rx="1.25" />
          <path d="M5.75 12.75h4.5M8 10.5v2.25" />
        </svg>
      );
    case "publish":
      return (
        <svg {...svg}>
          <path d="M6.25 3.5H3.5v9h9V9.75" />
          <path d="M8.75 3.25H12.8V7.3" />
          <path d="M12.55 3.5 7.4 8.65" />
        </svg>
      );
    case "settings":
      return (
        <svg {...svg}>
          <path d="M2.5 4.5h11M2.5 8h11M2.5 11.5h11" />
          <circle cx="6" cy="4.5" r="1.35" fill="currentColor" stroke="none" />
          <circle cx="10.25" cy="8" r="1.35" fill="currentColor" stroke="none" />
          <circle cx="7" cy="11.5" r="1.35" fill="currentColor" stroke="none" />
        </svg>
      );
    case "local":
      return (
        <svg {...svg}>
          <rect x="3" y="2.5" width="10" height="7.6" rx="1.2" />
          <path d="M6 13.1h4M8 10.1v3" />
        </svg>
      );
    case "peer":
      return (
        <svg {...svg}>
          <rect x="2.4" y="3.4" width="11.2" height="7.4" rx="1.2" />
          <path d="M5.4 13.1h5.2" />
        </svg>
      );
  }
}

export type Tone = "ok" | "idle" | "warn" | "danger";

export function Badge(props: { tone?: Tone; children: ReactNode }) {
  return <span className={`badge ${props.tone ?? "idle"}`}>{props.children}</span>;
}

export function Card(props: {
  title?: ReactNode;
  subtitle?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <section className={props.className ? `card ${props.className}` : "card"}>
      {(props.title || props.actions) && (
        <div className="card-header">
          <div>
            {props.title && <h2>{props.title}</h2>}
            {props.subtitle && <p>{props.subtitle}</p>}
          </div>
          {props.actions && <div className="card-actions">{props.actions}</div>}
        </div>
      )}
      {props.children}
    </section>
  );
}

export function Field(props: {
  label: string;
  hint?: string;
  children: ReactNode;
  mono?: boolean;
}) {
  return (
    <label className={`field${props.mono ? " mono" : ""}`}>
      <span>{props.label}</span>
      {props.children}
      {props.hint && <small className="field-hint">{props.hint}</small>}
    </label>
  );
}

export function ReadField(props: { label: string; value: ReactNode; mono?: boolean }) {
  return (
    <div className="field readonly">
      <span>{props.label}</span>
      <div className={props.mono ? "mono value" : "value"}>{props.value}</div>
    </div>
  );
}

export function Toggle(props: {
  checked: boolean;
  onChange: (value: boolean) => void;
  label: string;
  hint?: string;
  disabled?: boolean;
}) {
  return (
    <label className={props.disabled ? "toggle disabled" : "toggle"}>
      <input
        type="checkbox"
        checked={props.checked}
        disabled={props.disabled}
        onChange={(event) => props.onChange(event.target.checked)}
      />
      <span className="toggle-track" aria-hidden="true">
        <span className="toggle-dot" />
      </span>
      <span className="toggle-text">
        <strong>{props.label}</strong>
        {props.hint && <small>{props.hint}</small>}
      </span>
    </label>
  );
}

const focusableSelector = [
  "button:not(:disabled)",
  "input:not(:disabled):not([type='hidden'])",
  "select:not(:disabled)",
  "textarea:not(:disabled)",
  "a[href]",
  "[tabindex]:not([tabindex='-1'])",
].join(",");

function focusable(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(focusableSelector)].filter((element) => {
    if (element.closest("details:not([open])")) return false;
    return element.getClientRects().length > 0;
  });
}

function trapFocus(root: HTMLElement, event: KeyboardEvent) {
  const items = focusable(root);
  if (items.length === 0) {
    event.preventDefault();
    return;
  }
  const first = items[0];
  const last = items[items.length - 1];
  const active = document.activeElement;
  if (event.shiftKey && (active === first || !root.contains(active))) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && active === last) {
    event.preventDefault();
    first.focus();
  }
}

export function useDialog(onClose: () => void) {
  const ref = useRef<HTMLDivElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    const root = ref.current;
    if (!root) return;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const field = root.querySelector<HTMLElement>(
      "input:not([type='hidden']), textarea, select",
    );
    const marked = root.querySelector<HTMLElement>("[data-initial-focus]");
    const dialog = root.querySelector<HTMLElement>("[role='dialog']");
    (field ?? marked ?? dialog)?.focus();
    const onKey = (event: KeyboardEvent) => {
      const open = document.querySelectorAll(".modal-backdrop");
      if (open[open.length - 1] !== root) return;
      if (event.key === "Escape") {
        event.preventDefault();
        closeRef.current();
        return;
      }
      if (event.key === "Tab") trapFocus(root, event);
    };
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", onKey);
      if (previous && document.contains(previous)) previous.focus();
    };
  }, []);
  return ref;
}

export function DialogFrame(props: {
  onClose: () => void;
  children: ReactNode;
  wide?: boolean;
  className?: string;
  panelClassName?: string;
  dismissOnBackdrop?: boolean;
  label?: string;
}) {
  const ref = useDialog(props.onClose);
  return (
    <div
      ref={ref}
      className={props.className ? `modal-backdrop ${props.className}` : "modal-backdrop"}
      role="presentation"
      onMouseDown={props.dismissOnBackdrop === false ? undefined : props.onClose}
    >
      <div
        className={`modal${props.wide ? " wide" : ""}${props.panelClassName ? ` ${props.panelClassName}` : ""}`}
        role="dialog"
        aria-modal="true"
        aria-label={props.label}
        tabIndex={-1}
        onMouseDown={(event) => event.stopPropagation()}
      >
        {props.children}
      </div>
    </div>
  );
}

export function Modal(props: {
  title: string;
  subtitle?: string;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  wide?: boolean;
  closeLabel?: string;
}) {
  return (
    <DialogFrame onClose={props.onClose} wide={props.wide} label={props.title}>
      <header className="modal-header">
        <div>
          <h2>{props.title}</h2>
          {props.subtitle && <p>{props.subtitle}</p>}
        </div>
        <button
          type="button"
          className="icon-button"
          onClick={props.onClose}
          aria-label={props.closeLabel ?? "关闭"}
        >
          ×
        </button>
      </header>
      <div className="modal-body">{props.children}</div>
      {props.footer && <footer className="modal-footer">{props.footer}</footer>}
    </DialogFrame>
  );
}

export function PromptDialog(props: {
  title: string;
  label: string;
  initial?: string;
  confirmLabel: string;
  onCancel: () => void;
  onConfirm: (value: string) => void;
}) {
  const [value, setValue] = useStateSafe(props.initial ?? "");
  const valid = value.trim().length > 0 && !value.includes("/") && !value.includes("\0");
  return (
    <Modal
      title={props.title}
      onClose={props.onCancel}
      footer={
        <>
          <button type="button" className="button ghost" onClick={props.onCancel}>
            取消
          </button>
          <button
            type="button"
            className="button primary"
            disabled={!valid}
            onClick={() => props.onConfirm(value.trim())}
          >
            {props.confirmLabel}
          </button>
        </>
      }
    >
      <Field label={props.label}>
        <input value={value} onChange={(event) => setValue(event.target.value)} autoFocus />
      </Field>
    </Modal>
  );
}

import { useState as useStateSafe } from "react";
