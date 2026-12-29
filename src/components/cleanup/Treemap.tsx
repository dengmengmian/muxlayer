import { useEffect, useMemo, useRef, useState } from "react";
import { formatBytes } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import type { DiskChildView, DiskNodeView } from "@/types/cleanupR3";
import { cn } from "@/lib/utils";

interface TreemapProps {
  node: DiskNodeView;
  children: DiskChildView[];
  selectedPath: string | null;
  onSelect(path: string | null): void;
  onOpen(child: DiskChildView): void;
  onBack(): void;
}

interface Rect {
  key: string;
  label: string;
  bytes: number;
  share: number;
  x: number;
  y: number;
  w: number;
  h: number;
  child: DiskChildView | null;
  index: number;
  color: string;
  lightText: boolean;
}

const PALETTE = [
  "var(--color-chart-1)",
  "var(--color-chart-2)",
  "var(--color-chart-3)",
  "color-mix(in srgb, var(--color-chart-2) 62%, var(--color-card))",
  "color-mix(in srgb, var(--color-chart-3) 80%, var(--color-card))",
  "color-mix(in srgb, var(--color-chart-2) 40%, var(--color-card))",
];
// First two palette entries have good contrast with --color-card text in both
// light and dark themes; lighter fills use the primary text color.
const LIGHT_TEXT_INDEX = new Set([0, 1, 3]);

function worst(row: number[], side: number): number {
  const sum = row.reduce((a, b) => a + b, 0);
  if (sum <= 0) return Number.POSITIVE_INFINITY;
  const max = Math.max(...row);
  const min = Math.min(...row);
  return Math.max(
    (side * side * max) / (sum * sum),
    (sum * sum) / (side * side * min)
  );
}

function squarify(
  items: {
    key: string;
    label: string;
    bytes: number;
    area: number;
    child: DiskChildView | null;
  }[],
  x: number,
  y: number,
  w: number,
  h: number,
  out: {
    item: (typeof items)[number];
    x: number;
    y: number;
    w: number;
    h: number;
  }[],
  depth = 0
): void {
  if (items.length === 0 || w <= 0 || h <= 0 || depth > 200) return;
  if (items.length === 1) {
    out.push({ item: items[0], x, y, w, h });
    return;
  }
  const total = items.reduce((s, it) => s + it.area, 0);
  if (total <= 0) return;
  const row: number[] = [];
  const chosen: typeof items = [];
  for (const it of items) {
    if (row.length === 0) {
      row.push(it.area);
      chosen.push(it);
      continue;
    }
    const side = Math.min(w, h);
    const current = worst(row, side);
    const withNext = worst([...row, it.area], side);
    if (withNext <= current) {
      row.push(it.area);
      chosen.push(it);
    } else {
      break;
    }
  }
  const rowSum = row.reduce((a, b) => a + b, 0);
  const rest = items.slice(chosen.length);
  const areaShare = rowSum / total;
  if (w >= h) {
    const rw = w * areaShare;
    let yy = y;
    for (let i = 0; i < chosen.length; i++) {
      const rh = (row[i] / rowSum) * h;
      out.push({ item: chosen[i], x, y: yy, w: rw, h: rh });
      yy += rh;
    }
    squarify(rest, x + rw, y, w - rw, h, out, depth + 1);
  } else {
    const rh = h * areaShare;
    let xx = x;
    for (let i = 0; i < chosen.length; i++) {
      const rw = (row[i] / rowSum) * w;
      out.push({ item: chosen[i], x: xx, y, w: rw, h: rh });
      xx += rw;
    }
    squarify(rest, x, y + rh, w, h - rh, out, depth + 1);
  }
}

function truncateLabel(name: string, width: number): string {
  const max = Math.floor((width - 12) / 6.4);
  if (max <= 0) return "";
  if (name.length <= max) return name;
  if (max <= 1) return "…";
  return `${name.slice(0, max - 1)}…`;
}

export function Treemap({
  node,
  children,
  selectedPath,
  onSelect,
  onOpen,
  onBack,
}: TreemapProps) {
  const { t } = useI18n();
  const wrapRef = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ w: 800, h: 380 });
  const [hover, setHover] = useState<Rect | null>(null);
  const [focusIndex, setFocusIndex] = useState<number>(-1);

  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    const update = () => {
      const rect = el.getBoundingClientRect();
      setSize({
        w: Math.max(280, Math.floor(rect.width)),
        h: Math.max(220, Math.floor(rect.height)),
      });
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const { rects } = useMemo(() => {
    const totalBytes = node.allocatedBytes;
    const positives = children.filter((c) => c.allocatedBytes > 0);
    const sumChildren = positives.reduce((s, c) => s + c.allocatedBytes, 0);
    const otherBytes = Math.max(0, totalBytes - sumChildren);
    type Entry = {
      key: string;
      label: string;
      bytes: number;
      area: number;
      child: DiskChildView | null;
    };
    const entries: Entry[] = positives.map((c) => ({
      key: `c-${c.id}`,
      label: c.name,
      bytes: c.allocatedBytes,
      area: c.allocatedBytes,
      child: c,
    }));
    if (otherBytes > 0) {
      const hiddenChildren = node.childCount > children.length;
      entries.push({
        key: "other",
        label: hiddenChildren
          ? t("cleanup.disk.treemap.otherMore")
          : t("cleanup.disk.treemap.other"),
        bytes: otherBytes,
        area: otherBytes,
        child: null,
      });
    }
    if (entries.length === 0 || totalBytes <= 0) return { rects: [] as Rect[] };
    entries.sort((a, b) => b.area - a.area);
    const laid: { item: Entry; x: number; y: number; w: number; h: number }[] =
      [];
    squarify(entries, 0, 0, size.w, size.h - 4, laid);
    const out: Rect[] = laid.map((l, i) => ({
      key: l.item.key,
      label: l.item.label,
      bytes: l.item.bytes,
      share: totalBytes > 0 ? l.item.bytes / totalBytes : 0,
      x: l.x,
      y: l.y,
      w: l.w,
      h: l.h,
      child: l.item.child,
      index: i,
      color: PALETTE[i % PALETTE.length],
      lightText: LIGHT_TEXT_INDEX.has(i % PALETTE.length),
    }));
    return { rects: out };
  }, [children, node, size, t]);

  const hoveredPath =
    selectedPath ??
    (focusIndex >= 0 && rects[focusIndex]?.child
      ? rects[focusIndex].child!.path
      : null);
  const focusRect = focusIndex >= 0 ? rects[focusIndex] : null;

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (rects.length === 0) return;
    if (e.key === "ArrowRight" || e.key === "ArrowDown") {
      e.preventDefault();
      const next = focusIndex < 0 ? 0 : (focusIndex + 1) % rects.length;
      setFocusIndex(next);
      const r = rects[next];
      if (r?.child) onSelect(r.child.path);
    } else if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
      e.preventDefault();
      const next = focusIndex <= 0 ? rects.length - 1 : focusIndex - 1;
      setFocusIndex(next);
      const r = rects[next];
      if (r?.child) onSelect(r.child.path);
    } else if (e.key === "Enter") {
      e.preventDefault();
      const r = focusRect;
      if (r?.child && !r.child.package && !r.child.mountPoint) onOpen(r.child);
    } else if (e.key === "Backspace" || e.key === "Escape") {
      e.preventDefault();
      onBack();
    }
  };

  if (rects.length === 0) {
    return (
      <div className="flex h-[280px] items-center justify-center rounded-lg border border-border bg-card text-xs text-text-secondary">
        {t("cleanup.disk.treemap.empty")}
      </div>
    );
  }

  return (
    <div
      ref={wrapRef}
      role="group"
      aria-label={t("cleanup.disk.treemap.label", { name: node.name })}
      tabIndex={0}
      onKeyDown={onKeyDown}
      onMouseLeave={() => setHover(null)}
      className="relative h-[380px] w-full overflow-hidden rounded-lg border border-border bg-card outline-none focus-visible:outline-2 focus-visible:outline-accent"
    >
      <svg
        width={size.w}
        height={size.h}
        viewBox={`0 0 ${size.w} ${size.h}`}
        role="img"
        aria-label={t("cleanup.disk.treemap.summary", {
          name: node.name,
          size: formatBytes(node.allocatedBytes),
          n: children.length,
        })}
      >
        {rects.map((r, i) => {
          const isSelected = !!r.child && r.child.path === selectedPath;
          const isHover =
            !!hoveredPath && !!r.child && r.child.path === hoveredPath;
          const isFocus = i === focusIndex;
          const canDrill = !!r.child && !r.child.package && !r.child.mountPoint;
          const label = truncateLabel(r.label, r.w);
          return (
            <g
              key={r.key}
              transform={`translate(${r.x},${r.y})`}
              onMouseEnter={() => setHover(r)}
              onMouseMove={() => setHover(r)}
              onClick={(e) => {
                e.stopPropagation();
                if (r.child) {
                  onSelect(r.child.path);
                  setFocusIndex(i);
                } else {
                  onSelect(null);
                }
              }}
              onDoubleClick={(e) => {
                e.stopPropagation();
                if (r.child && canDrill) onOpen(r.child);
              }}
              style={{
                cursor:
                  r.child && canDrill
                    ? "pointer"
                    : r.child
                      ? "default"
                      : "default",
              }}
            >
              <title>
                {r.label} · {formatBytes(r.bytes)} ·{" "}
                {(r.share * 100).toFixed(1)}%
              </title>
              <rect
                x={0.5}
                y={0.5}
                width={Math.max(0, r.w - 1)}
                height={Math.max(0, r.h - 1)}
                fill={r.color}
                stroke={
                  isSelected || isFocus || isHover
                    ? "var(--color-text-primary)"
                    : "var(--color-card)"
                }
                strokeWidth={isSelected || isFocus ? 2 : isHover ? 1.5 : 1}
              />
              {r.w >= 46 && r.h >= 20 && label && (
                <text
                  x={6}
                  y={15}
                  fontSize={11}
                  fontWeight={600}
                  fill={
                    r.lightText
                      ? "var(--color-card)"
                      : "var(--color-text-primary)"
                  }
                  pointerEvents="none"
                >
                  {label}
                </text>
              )}
              {r.w >= 62 && r.h >= 34 && (
                <text
                  x={6}
                  y={29}
                  fontSize={10}
                  fill={
                    r.lightText
                      ? "var(--color-card)"
                      : "var(--color-text-secondary)"
                  }
                  pointerEvents="none"
                >
                  {formatBytes(r.bytes)}
                </text>
              )}
            </g>
          );
        })}
      </svg>
      {hover && (
        <div
          className={cn(
            "pointer-events-none absolute z-10 max-w-[320px] rounded-md border border-border bg-bg px-2.5 py-1.5 text-xs shadow-lg"
          )}
          style={{
            left: Math.min(size.w - 220, Math.max(6, hover.x + 8)),
            top: Math.min(size.h - 70, Math.max(6, hover.y + 8)),
          }}
        >
          <div className="truncate font-semibold" title={hover.label}>
            {hover.label}
          </div>
          <div className="tabular-nums text-text-secondary">
            {formatBytes(hover.bytes)} · {(hover.share * 100).toFixed(1)}%
          </div>
          {hover.child && !hover.child.package && !hover.child.mountPoint && (
            <div className="text-[11px] text-text-muted">
              {t("cleanup.disk.treemap.hintOpen")}
            </div>
          )}
        </div>
      )}
      <div className="pointer-events-none absolute right-2 bottom-1.5 rounded bg-bg/85 px-1.5 text-[11px] text-text-muted">
        {t("cleanup.disk.treemap.keyboardHint")}
      </div>
    </div>
  );
}
