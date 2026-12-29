import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";

const FOCUSABLE =
  'a[href], button:not([disabled]), textarea:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])';

/// 当前打开的弹窗栈；只有最顶层弹窗处理 ESC/Tab，避免嵌套弹窗（如
/// ConversationModal 叠在 DetailDrawer 上）一次 ESC 全被关掉。
const dialogStack: symbol[] = [];

/// 自绘弹窗共用的键盘可访问性：ESC 关闭、Tab 焦点循环、关闭后恢复原焦点。
/// 用法：给最外层 role="dialog" 容器一个 ref，并传入 open 与 onClose。
export function useDialogA11y(
  open: boolean,
  onClose: () => void,
  containerRef: RefObject<HTMLElement | null>
) {
  const onCloseRef = useRef(onClose);
  const previousRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    onCloseRef.current = onClose;
  });

  // Capture the previously focused element before dialog layers mark the
  // background inert, so focus restoration runs after inert is removed.
  useLayoutEffect(() => {
    if (!open) return;
    previousRef.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const stackId = Symbol("dialog");
    dialogStack.push(stackId);
    const previous = previousRef.current;
    const onKey = (event: KeyboardEvent) => {
      if (dialogStack[dialogStack.length - 1] !== stackId) return;
      if (event.key === "Escape") {
        event.stopPropagation();
        onCloseRef.current();
        return;
      }
      if (event.key !== "Tab") return;
      const container = containerRef.current;
      if (!container) return;
      const focusable = Array.from(
        container.querySelectorAll<HTMLElement>(FOCUSABLE)
      ).filter(
        (node) =>
          !node.hasAttribute("disabled") &&
          !node.closest("[inert]") &&
          node.getAttribute("aria-hidden") !== "true"
      );
      if (focusable.length === 0) {
        event.preventDefault();
        container.focus();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      const inside =
        active instanceof HTMLElement && container.contains(active);
      if (!inside) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
        return;
      }
      if (active === container) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
        return;
      }
      if (event.shiftKey && active === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", onKey);
      const index = dialogStack.indexOf(stackId);
      if (index >= 0) dialogStack.splice(index, 1);
      if (previous && document.contains(previous)) {
        previous.focus({ preventScroll: true });
      }
    };
  }, [open, containerRef]);
}
