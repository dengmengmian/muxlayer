import { useEffect, useRef } from "react";
import type { PanelChrome } from "@/lib/bindings";
import { syncPanelGeometry } from "./api";
import { GRID_GAP } from "./panelLayout";

type Drag = {
  pointer: number;
  startY: number;
  height: number;
  frame: number;
  sent?: number;
  pending?: Promise<void>;
};

export function PanelResize({
  layout,
  busy,
  onDrag,
  save,
  onError,
}: {
  layout: PanelChrome;
  busy: boolean;
  onDrag: (single: boolean | null) => void;
  save: (height: number) => Promise<void>;
  onError: (error: unknown) => void;
}) {
  const resizing = useRef(false);
  const drag = useRef<Drag | null>(null);
  const { panel_height: height, min_height: min, max_height: max } = layout;
  const step = layout.row_height + GRID_GAP;
  const clamp = (value: number) =>
    Math.round(Math.max(min, Math.min(max, value)));
  const restore = () => syncPanelGeometry(0).catch(onError);

  useEffect(
    () => () => {
      if (drag.current) cancelAnimationFrame(drag.current.frame);
      drag.current = null;
      resizing.current = false;
      onDrag(null);
    },
    [onDrag]
  );

  // Coalesce pointer events. Never queue a second native resize behind a slow one.
  const preview = (d: Drag) => {
    if (d.frame || d.pending) return;
    d.frame = requestAnimationFrame(() => {
      d.frame = 0;
      const requested = d.height;
      d.sent = requested;
      d.pending = syncPanelGeometry(0, requested)
        .then(() => {
          d.pending = undefined;
          if (drag.current === d && d.height !== requested) preview(d);
        })
        .catch((err) => {
          if (drag.current === d) {
            drag.current = null;
            resizing.current = false;
            onDrag(null);
            void restore();
          }
          onError(err);
        });
    });
  };
  const finish = async (pointer: number, y?: number) => {
    const d = drag.current;
    if (!d || d.pointer !== pointer) return;
    drag.current = null;
    cancelAnimationFrame(d.frame);
    try {
      await d.pending;
      const next = y == null ? height : clamp(height + d.startY - y);
      if (next !== height) await save(next);
      else if (d.sent != null && d.sent !== height) await restore();
    } finally {
      resizing.current = false;
      onDrag(null);
    }
  };
  return (
    <div
      className="clipboard-resize"
      role="separator"
      aria-orientation="horizontal"
      aria-label="面板高度"
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={height}
      aria-valuetext={height + " 像素"}
      title="拖动调整面板高度，或按 ↑ ↓ 逐行调整"
      tabIndex={0}
      onPointerDown={(e) => {
        if (busy || resizing.current || e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture?.(e.pointerId);
        resizing.current = true;
        onDrag(layout.visible_rows === 1);
        drag.current = {
          pointer: e.pointerId,
          startY: e.screenY,
          height,
          frame: 0,
        };
      }}
      onPointerMove={(e) => {
        const d = drag.current;
        if (!d || e.pointerId !== d.pointer) return;
        const next = clamp(height + d.startY - e.screenY);
        if (next === d.height) return;
        const wasSingle = d.height <= min + GRID_GAP;
        const single = next <= min + GRID_GAP;
        if (wasSingle !== single) onDrag(single);
        d.height = next;
        preview(d);
      }}
      onPointerUp={(e) => void finish(e.pointerId, e.screenY)}
      onLostPointerCapture={(e) => void finish(e.pointerId)}
      onPointerCancel={(e) => void finish(e.pointerId)}
      onKeyDown={(e) => {
        if (e.metaKey || e.ctrlKey || e.altKey) return;
        if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
        e.preventDefault();
        e.stopPropagation();
        if (busy || resizing.current || e.repeat) return;
        const rows = (height - min) / step;
        const next = clamp(
          min +
            (e.key === "ArrowUp" ? Math.floor(rows) + 1 : Math.ceil(rows) - 1) *
              step
        );
        if (next !== height) void save(next);
      }}
    />
  );
}
