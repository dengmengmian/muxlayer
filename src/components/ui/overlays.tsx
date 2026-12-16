import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ButtonHTMLAttributes,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { useI18n } from "@/lib/i18n";
import { useDialogA11y } from "@/lib/useDialogA11y";
import { cn } from "@/lib/utils";
import { IconButton } from "./controls";

interface DialogProps {
  open: boolean;
  title: string;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  wide?: boolean;
  /// 正在提交时不允许用 ESC / 遮罩关掉，避免不知道结果。
  locked?: boolean;
}

export function Dialog({ open, ...rest }: DialogProps) {
  if (!open) return null;
  return <DialogBody {...rest} />;
}

function DialogBody({
  title,
  onClose,
  children,
  footer,
  wide,
  locked = false,
}: Omit<DialogProps, "open">) {
  const { t } = useI18n();
  const ref = useRef<HTMLDivElement>(null);
  const close = () => {
    if (!locked) onClose();
  };
  useDialogA11y(true, close, ref);

  useEffect(() => {
    const node = ref.current;
    if (!node || node.contains(document.activeElement)) return;
    const target = node.querySelector<HTMLElement>(
      "[data-autofocus], input:not([disabled]), textarea:not([disabled]), select:not([disabled])"
    );
    (target ?? node).focus();
  }, []);

  return createPortal(
    <div className="fixed inset-0 z-[130] flex items-start justify-center px-4 pb-4 pt-[9vh]">
      <div className="absolute inset-0 bg-shade" onClick={close} />
      <div
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        tabIndex={-1}
        className={cn(
          "relative flex max-h-full w-full flex-col overflow-hidden rounded-xl border border-border-strong bg-card shadow-pop outline-none",
          wide ? "max-w-[680px]" : "max-w-[520px]"
        )}
      >
        <div className="flex items-start gap-2 px-[23px] pb-1 pt-[18px]">
          <h2 className="min-w-0 flex-1 text-[16px] font-semibold leading-snug">
            {title}
          </h2>
          <IconButton
            label={t("ui.close")}
            icon={X}
            onClick={close}
            disabled={locked}
          />
        </div>
        <div className="flex min-h-0 flex-col gap-3.5 overflow-y-auto px-[22px] py-3">
          {children}
        </div>
        {footer && (
          <div className="flex flex-none flex-wrap items-center justify-end gap-2 border-t border-border px-[23px] py-3">
            {footer}
          </div>
        )}
      </div>
    </div>,
    document.body
  );
}

interface MenuProps {
  label: string;
  trigger: (props: {
    onClick: () => void;
    "aria-haspopup": "menu";
    "aria-expanded": boolean;
    ref: React.Ref<HTMLButtonElement>;
  }) => ReactNode;
  children: (close: () => void) => ReactNode;
  width?: number;
}

const MENU_GAP = 4;
const EDGE = 8;

/// 点按钮弹出的小面板。自动避开窗口边缘；ESC、点外面、Tab 出去都会关。
export function Menu({ label, trigger, children, width = 208 }: MenuProps) {
  const [open, setOpen] = useState(false);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState({ left: 0, top: 0 });
  const close = () => setOpen(false);
  useDialogA11y(open, close, panelRef);

  useLayoutEffect(() => {
    if (!open) return;
    const place = () => {
      const anchor = buttonRef.current?.getBoundingClientRect();
      const panel = panelRef.current?.getBoundingClientRect();
      if (!anchor || !panel) return;
      const maxLeft = window.innerWidth - panel.width - EDGE;
      const below = anchor.bottom + MENU_GAP;
      const fitsBelow = below + panel.height <= window.innerHeight - EDGE;
      setPosition({
        left: Math.max(EDGE, Math.min(anchor.left, maxLeft)),
        top: fitsBelow
          ? below
          : Math.max(EDGE, anchor.top - panel.height - MENU_GAP),
      });
    };
    place();
    panelRef.current
      ?.querySelector<HTMLElement>("button:not([disabled]), input, a[href]")
      ?.focus();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, [open]);

  const onKeyDown = (event: React.KeyboardEvent) => {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    const items = Array.from(
      panelRef.current?.querySelectorAll<HTMLElement>(
        "button:not([disabled])"
      ) ?? []
    );
    if (items.length === 0) return;
    event.preventDefault();
    const step = event.key === "ArrowDown" ? 1 : items.length - 1;
    const current = items.indexOf(document.activeElement as HTMLElement);
    items[(Math.max(current, 0) + step) % items.length].focus();
  };

  return (
    <>
      {trigger({
        onClick: () => setOpen((value) => !value),
        "aria-haspopup": "menu",
        "aria-expanded": open,
        ref: buttonRef,
      })}
      {open &&
        createPortal(
          <>
            <div className="fixed inset-0 z-[140]" onClick={close} />
            <div
              ref={panelRef}
              role="menu"
              aria-label={label}
              tabIndex={-1}
              onKeyDown={onKeyDown}
              style={{ ...position, width, maxWidth: "calc(100vw - 16px)" }}
              className="fixed z-[141] max-h-[70vh] overflow-y-auto rounded-lg border border-border bg-card p-[5px] shadow-pop outline-none"
            >
              {children(close)}
            </div>
          </>,
          document.body
        )}
    </>
  );
}

export function MenuItem({
  danger,
  className,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { danger?: boolean }) {
  return (
    <button
      type="button"
      role="menuitem"
      className={cn(
        "flex w-full items-center gap-2.5 rounded-[5px] px-2.5 py-1.5 text-left hover:bg-hover focus-visible:bg-hover disabled:opacity-45",
        danger && "text-error",
        className
      )}
      {...rest}
    />
  );
}

export function MenuDivider() {
  return <hr className="my-[5px] border-0 border-t border-border" />;
}
