import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";

export type BubbleType = "info" | "success" | "error" | "chat";

interface Props {
  text: string | string[];
  type: BubbleType;
  locale?: "zh" | "en";
  clickThrough?: boolean;
  duration?: number;
  onDone: () => void;
}

export function Bubble({
  text,
  type,
  locale = "en",
  clickThrough = false,
  duration = type === "chat" ? 10000 : 4000,
  onDone,
}: Props) {
  const [page, setPage] = useState(0);
  const wide = Array.isArray(text);
  const count = wide ? text.length : 1;
  const paged = count > 1;
  const manual = paged && !clickThrough;
  const zh = locale === "zh";
  const [leaving, setLeaving] = useState(false);
  const pausedRef = useRef(false);
  const leavingRef = useRef(false);
  const pressRef = useRef<{ x: number; y: number } | null>(null);

  // 键盘翻页/收起在提交后立即生效,避免首帧渲染与按键之间出现空窗。
  useLayoutEffect(() => {
    if (!manual) return;
    const navigate = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.target instanceof HTMLInputElement
      )
        return;
      if (event.key === "Escape") onDone();
      else if (event.key === "ArrowLeft") setPage((p) => Math.max(0, p - 1));
      else if (event.key === "ArrowRight")
        setPage((p) => Math.min(count - 1, p + 1));
      else return;
      event.preventDefault();
    };
    window.addEventListener("keydown", navigate);
    return () => window.removeEventListener("keydown", navigate);
  }, [manual, count, onDone]);

  useEffect(() => {
    if (manual) {
      leavingRef.current = false;
      setLeaving(false);
      return;
    }
    // 鼠标穿透时只能看，逐页停留后再收起。
    if (clickThrough && page < count - 1) {
      const timer = window.setTimeout(() => setPage(page + 1), duration);
      return () => window.clearTimeout(timer);
    }
    let elapsed = 0;
    let last = performance.now();
    let rafId = 0;
    const tick = (now: number) => {
      if (clickThrough || !pausedRef.current) elapsed += now - last;
      last = now;
      if (elapsed >= duration) {
        onDone();
        return;
      }
      if (!leavingRef.current && elapsed >= duration - 500) {
        leavingRef.current = true;
        setLeaving(true);
      }
      rafId = requestAnimationFrame(tick);
    };
    rafId = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(rafId);
  }, [duration, onDone, manual, clickThrough, page, count]);

  const borderColor =
    type === "error"
      ? "var(--color-error)"
      : type === "success"
        ? "var(--color-text-primary)"
        : type === "chat"
          ? "var(--color-accent)"
          : "var(--color-text-secondary)";

  return (
    <div
      className={`bubble ${leaving ? "bubble-out" : "bubble-in"}`}
      data-wide={wide}
      data-paged={paged}
      onMouseEnter={() => {
        pausedRef.current = true;
        leavingRef.current = false;
        setLeaving(false);
      }}
      onMouseLeave={() => {
        pausedRef.current = false;
      }}
      onMouseDown={(e) => {
        e.stopPropagation();
        pressRef.current = { x: e.clientX, y: e.clientY };
      }}
      onDoubleClick={(e) => e.stopPropagation()}
      onClick={(e) => {
        e.stopPropagation();
        // 只忽略本次拖选产生的 click，已有选区不影响下一次单击关闭。
        const press = pressRef.current;
        pressRef.current = null;
        if (
          paged &&
          press &&
          (press.x !== e.clientX || press.y !== e.clientY) &&
          window.getSelection()?.isCollapsed === false
        )
          return;
        onDone();
      }}
    >
      <div className="bubble-content" style={{ borderColor }}>
        <span className="bubble-text" aria-live="polite">
          {wide ? text[page] : text}
        </span>
        {paged && (
          <div className="bubble-pages" onClick={(e) => e.stopPropagation()}>
            {manual && (
              <button
                type="button"
                aria-label={zh ? "上一页" : "Previous page"}
                disabled={page === 0}
                onClick={() => setPage(page - 1)}
              >
                <ChevronLeft size={16} />
              </button>
            )}
            <span aria-live="polite">
              {page + 1} / {count}
            </span>
            {manual && (
              <button
                type="button"
                aria-label={zh ? "下一页" : "Next page"}
                disabled={page === count - 1}
                onClick={() => setPage(page + 1)}
              >
                <ChevronRight size={16} />
              </button>
            )}
          </div>
        )}
      </div>
      <div className="bubble-arrow" style={{ borderTopColor: borderColor }} />
    </div>
  );
}
