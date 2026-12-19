import { useEffect, useState } from "react";
import type { ClipboardSettings, PanelChrome } from "@/lib/bindings";
import { fetchPanelChrome, type ClipboardPatch } from "./api";
import { formatInvokeError } from "./errors";
import { columnStride, GRID_GAP } from "./panelLayout";

const labels = ["极小", "较小", "小", "适中", "大", "较大", "极大", "自定义"];

export function CardSizeSettings({
  settings,
  patch,
}: {
  settings: ClipboardSettings;
  patch: (change: ClipboardPatch) => Promise<void>;
}) {
  const [draft, setSize] = useState<number>();
  const size = draft ?? settings.card_size ?? 4;
  const [widthDraft, setWidth] = useState<string>();
  const width = widthDraft ?? String(settings.card_width ?? 232);
  const [heightDraft, setHeight] = useState<string>();
  const height = heightDraft ?? String(settings.card_height ?? 140);
  const [layout, setLayout] = useState<PanelChrome>();
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const custom = size === 8;
  const w = Number(width),
    h = Number(height);
  const valid =
    Number.isInteger(w) &&
    w >= 144 &&
    w <= 640 &&
    Number.isInteger(h) &&
    h >= 100 &&
    h <= 400;

  useEffect(() => {
    if (custom && !valid) return;
    let live = true;
    const timer = window.setTimeout(
      () => {
        void fetchPanelChrome({
          card_size: size,
          card_width: custom ? w : (settings.card_width ?? 232),
          card_height: custom ? h : (settings.card_height ?? 140),
        })
          .then((value) => {
            if (live) {
              setLayout(value);
              setError("");
            }
          })
          .catch((e) => {
            if (live) setError(formatInvokeError(e));
          });
      },
      custom ? 120 : 0
    );
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [size, custom, w, h, valid, settings]);

  const save = async (change: ClipboardPatch) => {
    if (saving) return;
    setSaving(true);
    try {
      await patch(change);
      setSize(undefined);
      setWidth(undefined);
      setHeight(undefined);
    } finally {
      setSaving(false);
    }
  };
  const commitPreset = () => {
    if (!custom && size !== settings.card_size) void save({ card_size: size });
  };

  return (
    <div className="clipboard-sizing rounded-xl border border-border bg-card p-4">
      <div className="flex items-center justify-between">
        <label htmlFor="clipboard-card-size" className="font-medium">
          卡片大小
        </label>
        <button
          type="button"
          className="text-xs text-text-secondary hover:underline"
          disabled={saving}
          onClick={() => {
            setSize(4);
            void save({ card_size: 4, panel_height: 329, panel_rows: 1 });
          }}
        >
          恢复默认大小
        </button>
      </div>
      <div className="clipboard-density-preview" aria-hidden>
        {layout &&
          Array.from({ length: layout.columns }, (_, i) => (
            <span
              key={i}
              style={{
                aspectRatio: String(
                  (columnStride(layout.panel_width, layout.columns) -
                    GRID_GAP) /
                    layout.row_height
                ),
              }}
            >
              <i />
              <i />
            </span>
          ))}
      </div>
      <div className="flex items-center justify-between text-xs">
        <strong>{labels[size - 1]}</strong>
        <span className="text-text-secondary" aria-live="polite">
          {custom && !valid
            ? "宽度 144–640，高度 100–400，均为整数"
            : error || (layout && "当前屏幕每行约 " + layout.columns + " 张")}
        </span>
      </div>
      <input
        id="clipboard-card-size"
        type="range"
        min={1}
        max={8}
        step={1}
        value={size}
        aria-valuetext={labels[size - 1]}
        aria-disabled={saving}
        onChange={(e) => {
          if (!saving) setSize(Number(e.currentTarget.value));
        }}
        onPointerUp={commitPreset}
        onKeyUp={commitPreset}
        onBlur={commitPreset}
      />
      <div className="clipboard-size-stops">
        {labels.map((name, i) => (
          <button
            key={name}
            type="button"
            disabled={saving}
            aria-pressed={size === i + 1}
            onClick={() => {
              setSize(i + 1);
              if (i < 7 && i + 1 !== settings.card_size)
                void save({ card_size: i + 1 });
            }}
          >
            {name}
          </button>
        ))}
      </div>
      {custom && (
        <form
          className="clipboard-custom-size"
          onSubmit={(e) => {
            e.preventDefault();
            if (valid)
              void save({ card_size: 8, card_width: w, card_height: h });
          }}
        >
          <label>
            宽{" "}
            <input
              type="number"
              aria-label="卡片宽度"
              min={144}
              max={640}
              required
              value={width}
              onChange={(e) => setWidth(e.target.value)}
            />{" "}
            px
          </label>
          <span aria-hidden>×</span>
          <label>
            高{" "}
            <input
              type="number"
              aria-label="卡片高度"
              min={100}
              max={400}
              required
              value={height}
              onChange={(e) => setHeight(e.target.value)}
            />{" "}
            px
          </label>
          <button className="clipboard-paste-btn" disabled={saving || !valid}>
            保存尺寸
          </button>
        </form>
      )}
      <p className="mt-3 text-xs text-text-muted">
        拖动面板顶部可调整高度，松手后自动记住。
      </p>
    </div>
  );
}
