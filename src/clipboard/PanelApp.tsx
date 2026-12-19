import { useCallback, useEffect, useMemo, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Search } from "lucide-react";
import type { HistoryCard } from "@/lib/bindings";
import { applyStoredTheme } from "@/lib/theme";
import {
  applyClipboardSettings,
  fetchClipboardSettings,
  fetchHistoryPage,
  openClipboardSettings,
  performClipboard,
} from "./api";
import "./clipboard.css";

const SESSION = "panel-session";

export function PanelApp() {
  const [rows, setRows] = useState(4);
  const [group, setGroup] = useState("history");
  const [search, setSearch] = useState("");
  const [items, setItems] = useState<HistoryCard[]>([]);
  const [selected, setSelected] = useState(0);
  const [total, setTotal] = useState(0);
  const [loading, setLoading] = useState(true);
  const [statusLine, setStatusLine] = useState("");

  const reload = useCallback(async (
    rowCount: number,
    activeGroup: string,
    query: string,
  ) => {
    setLoading(true);
    try {
      const page = await fetchHistoryPage({
        session: SESSION,
        query_id: Date.now(),
        group: activeGroup,
        search: query,
        kind_filter: "all",
        cursor: null,
        limit: rowCount * 8,
        revision: null,
      });
      setItems(page.items);
      setTotal(page.total_estimate);
      setSelected(0);
    } catch (e) {
      setStatusLine(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    applyStoredTheme();
    void (async () => {
      try {
        const settings = await fetchClipboardSettings();
        setRows(settings.panel_rows);
        await reload(settings.panel_rows, "history", "");
      } catch (e) {
        setStatusLine(e instanceof Error ? e.message : String(e));
      }
    })();
  }, [reload]);

  const visibleLimit = useMemo(() => rows * 8, [rows]);

  const onPaste = useCallback(async () => {
    const card = items[selected];
    if (!card) return;
  try {
      await performClipboard({
        session: SESSION,
        write_id: crypto.randomUUID(),
        entry_ids: [card.id],
        revisions: [card.revision],
        action: "paste",
        draft: null,
      });
      if (!(await fetchClipboardSettings()).pinned_panel) {
        await getCurrentWindow().hide();
      }
    } catch (e) {
      setStatusLine(e instanceof Error ? e.message : String(e));
    }
  }, [items, selected]);

  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") {
        void getCurrentWindow().hide();
        return;
      }
      if (ev.key === "Enter" && !ev.shiftKey) {
        ev.preventDefault();
        void onPaste();
        return;
      }
      if (ev.key === "," && (ev.metaKey || ev.ctrlKey)) {
        ev.preventDefault();
        void openClipboardSettings();
        return;
      }
      if (ev.key === "0" && (ev.metaKey || ev.ctrlKey)) {
        ev.preventDefault();
        setGroup("history");
        void reload(rows, "history", search);
        return;
      }
      if (ev.key === "1" && (ev.metaKey || ev.ctrlKey)) {
        ev.preventDefault();
        setGroup("favorites");
        void reload(rows, "favorites", search);
        return;
      }
      const cols = 6;
      if (ev.key === "ArrowRight") {
        setSelected((i) => Math.min(i + 1, items.length - 1));
      }
      if (ev.key === "ArrowLeft") {
        setSelected((i) => Math.max(i - 1, 0));
      }
      if (ev.key === "ArrowDown") {
        setSelected((i) => Math.min(i + cols, items.length - 1));
      }
      if (ev.key === "ArrowUp") {
        setSelected((i) => Math.max(i - cols, 0));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [items.length, onPaste, reload, rows, search]);

  const changeRows = async (n: number) => {
    setRows(n);
    try {
      await applyClipboardSettings({ panel_rows: n });
    } catch {
      /* ignore */
    }
    await reload(n, group, search);
  };

  return (
    <div className="clipboard-root flex flex-col justify-end p-0">
      <section className="clipboard-panel w-full max-w-[1680px]" aria-label="剪贴板历史">
        <header className="clipboard-toolbar">
          <div className="relative flex-1">
            <Search className="pointer-events-none absolute left-3 top-2 size-4 text-text-muted" />
            <input
              className="clipboard-search w-full"
              placeholder="搜索内容、应用…"
              value={search}
              onChange={(e) => {
                const v = e.target.value;
                setSearch(v);
                void reload(rows, group, v);
              }}
              aria-label="搜索"
            />
          </div>
          <Tab active={group === "history"} onClick={() => { setGroup("history"); void reload(rows, "history", search); }}>
            历史 ⌘0
          </Tab>
          <Tab active={group === "favorites"} onClick={() => { setGroup("favorites"); void reload(rows, "favorites", search); }}>
            收藏 ⌘1
          </Tab>
          <div className="flex items-center gap-1 text-xs">
            {[1, 2, 3, 4].map((n) => (
              <button
                key={n}
                type="button"
                className={`rounded-md px-2 py-1 ${rows === n ? "bg-selected" : ""}`}
                onClick={() => void changeRows(n)}
              >
                {n}排
              </button>
            ))}
          </div>
          <button type="button" className="rounded-md px-2 py-1 text-xs" onClick={() => void openClipboardSettings()}>
            设置
          </button>
        </header>
        <div className="clipboard-grid-wrap" style={{ maxHeight: 112 + rows * 132 + (rows - 1) * 12 }}>
          {loading ? (
            <p className="text-sm text-text-muted">加载中…</p>
          ) : items.length === 0 ? (
            <p className="text-sm text-text-muted">复制内容后将显示在这里。可在设置中开启记录。</p>
          ) : (
            <div className="clipboard-grid">
              {items.slice(0, visibleLimit).map((card, index) => (
                <article
                  key={card.id}
                  className="clipboard-card"
                  data-selected={selected === index}
                  tabIndex={0}
                  onClick={() => setSelected(index)}
                  onDoubleClick={() => void onPaste()}
                >
                  <header className="clipboard-card-header">
                    <span>{card.source_app ?? "未知"}</span>
                    <span className="ml-auto">{relativeTime(card.copied_at)}</span>
                  </header>
                  <div
                    className={`clipboard-card-body ${card.kind === "code" ? "mono" : ""}`}
                  >
                    {card.preview}
                  </div>
                </article>
              ))}
            </div>
          )}
        </div>
        <footer className="clipboard-footer">
          <span>
            {selected + 1} / {Math.min(items.length, visibleLimit)} · 共 {total} 条 · 仅保存在本机
          </span>
          <div className="flex items-center gap-3">
            <span>↵ 粘贴</span>
            <button
              type="button"
              className="rounded-lg bg-accent px-4 py-1.5 text-sm text-on-accent"
              onClick={() => void onPaste()}
            >
              粘贴
            </button>
          </div>
        </footer>
        {statusLine ? <p className="px-4 pb-2 text-xs text-error">{statusLine}</p> : null}
      </section>
    </div>
  );
}

function Tab({
  children,
  active,
  onClick,
}: {
  children: React.ReactNode;
  active: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      className={`rounded-lg px-3 py-1.5 text-xs ${active ? "bg-accent text-on-accent" : "bg-card-secondary"}`}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

function relativeTime(iso: string) {
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return "";
  const delta = Date.now() - t;
  if (delta < 60_000) return "刚刚";
  if (delta < 3_600_000) return `${Math.floor(delta / 60_000)} 分钟前`;
  if (delta < 86_400_000) return `${Math.floor(delta / 3_600_000)} 小时前`;
  return "较早";
}
