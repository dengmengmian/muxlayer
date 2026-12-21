import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { flushSync } from "react-dom";
import { panelWindow } from "./panelWindow";
import {
  BrushCleaning,
  Check,
  ChevronDown,
  ChevronRight,
  Folder,
  Eye,
  Pencil,
  Minus,
  SlidersHorizontal,
  Trash2,
  ClipboardPaste,
  History,
  Pause,
  Pin,
  Plus,
  Search,
  Settings,
  Play,
  Ellipsis,
  FolderPlus,
  Star,
} from "lucide-react";
import type {
  ClipboardGroupView,
  HistoryCard,
  HistoryPreview,
  PanelChrome,
  MutateOp,
  ClipboardSettings,
} from "@/lib/bindings";
import { events } from "@/lib/bindings";
import { applyStoredTheme } from "@/lib/theme";
import {
  applyClipboardSettings,
  fetchClipboardGroups,
  fetchClipboardSettings,
  fetchClipboardStatus,
  fetchHistoryPage,
  fetchHistoryPreview,
  fetchPanelChrome,
  syncPanelGeometry,
  mutateClipboard,
  openAccessibilitySettings,
  openClipboardSettings,
  performClipboard,
  requestPasteAccessibility,
} from "./api";
import { formatInvokeError } from "./errors";
import { escapeActionForPanel } from "./panelEscape";
import {
  CardHeader,
  CardPreviewBody,
  cardDetail,
  groupDotColor,
  kindLabel,
  relativeTime,
} from "./cardUi";
import { GroupName, GroupActions, defaultGroupName } from "./GroupControls";
import { PanelResize } from "./PanelResize";
import { GRID_GAP } from "./panelLayout";
import { PreviewOverlay } from "./PreviewOverlay";
import { QuickCleanupDialog } from "./QuickCleanupDialog";
import "./clipboard.css";

const windows = /Win/.test(navigator.platform);
const modifier = windows ? "Ctrl+" : "⌘";

function numberShortcut(ev: KeyboardEvent) {
  if (ev.shiftKey) return null;
  if (ev.metaKey && !ev.ctrlKey && !ev.altKey && !windows) return "groups";
  if (ev.ctrlKey && !ev.metaKey && !ev.altKey)
    return windows ? "groups" : "cards";
  if (windows && ev.altKey && !ev.ctrlKey && !ev.metaKey) return "cards";
  return null;
}
const kinds: Record<string, string> = {
  all: "全部类型",
  plain_text: "文本",
  rich_text: "富文本",
  code: "代码",
  url: "链接",
  hex_color: "颜色",
  image: "图片",
  file_paths: "文件路径",
};
type GroupEditor = {
  id?: string;
  name: string;
  remove?: boolean;
  entries?: string[];
};

function canEdit(card: HistoryCard) {
  return card.kind !== "image" && card.kind !== "file_paths";
}

// Keep menu coordinates relative to the panel, even mid-slide.
function menuAnchor(target: Element) {
  const { left, right, bottom } = target.getBoundingClientRect();
  const top =
    target.closest(".clipboard-panel")?.getBoundingClientRect().top ?? 0;
  return { left, right, bottom: bottom - top };
}

export function PanelApp({ nativeSlide = false }: { nativeSlide?: boolean }) {
  const [chrome, setChrome] = useState<PanelChrome>();
  const [layoutError, setLayoutError] = useState("");
  const rows = chrome?.visible_rows ?? 1;
  const resizing = useRef(false);
  const [previewStrip, setPreviewStrip] = useState<boolean | null>(null);
  const onDrag = useCallback((single: boolean | null) => {
    resizing.current = single !== null;
    setPreviewStrip(single);
  }, []);
  const [group, setGroup] = useState("history");
  const [groups, setGroups] = useState<ClipboardGroupView[]>([]);
  const [search, setSearch] = useState("");
  const [items, setItems] = useState<HistoryCard[]>([]);
  const [selected, setSelected] = useState(0);
  const followLatest = useRef(true);
  const pendingPaste = useRef<{ plain: boolean } | null>(null);
  const [picked, setPicked] = useState<Set<number>>(new Set());
  const [total, setTotal] = useState(0);
  const [historyRevision, setHistoryRevision] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [statusLine, setStatusLine] = useState("");
  const [cleanupOpen, setCleanupOpen] = useState(false);
  const [recording, setRecording] = useState(false);
  const [previewState, setPreviewState] = useState<{
    card: HistoryCard;
    data: HistoryPreview;
  } | null>(null);
  const [pinnedPanel, setPinnedPanel] = useState(false);
  const [open, setOpen] = useState(false);
  const [pageReady, setPageReady] = useState(false);
  const [hints, setHints] = useState<"groups" | "cards" | null>(null);
  const [a11yBusy, setA11yBusy] = useState(false);
  const [accessHint, setAccessHint] = useState<string | null>(null);
  const accessRequest = useRef(0);
  const [prefs, setPrefs] = useState<ClipboardSettings>();
  const [filter, setFilter] = useState("all");
  const [editor, setEditor] = useState<GroupEditor | null>(null);
  const [draft, setDraft] = useState<{
    card: HistoryCard;
    original: string;
    error?: string;
    copyOnly: boolean;
    value: string;
  } | null>(null);
  const [menu, setMenu] = useState<{
    x: number;
    y: number;
    ids: string[];
    single?: boolean;
    groupsOpen?: boolean;
    keyboard?: boolean;
    tab?: ClipboardGroupView;
    typeFilter?: boolean;
  } | null>(null);
  const [offset, setOffset] = useState(0);
  const [requestedOffset, requestOffset] = useState(0);
  const rail = useRef<HTMLDivElement>(null);
  const firstVisible = useRef(0);
  const [shortcutStart, setShortcutStart] = useState(0);
  const jumpTo = useRef<number | null>(null);
  const resetScroll = useCallback(() => {
    followLatest.current = true;
    pendingPaste.current = null;
    requestOffset(0);
    firstVisible.current = 0;
    setShortcutStart(0);
    jumpTo.current = null;
    if (rail.current) rail.current.scrollTop = 0;
  }, []);
  const [refresh, setRefresh] = useState(0);
  const [paused, setPaused] = useState(false);
  const [saving, setSaving] = useState(false);
  const windowFocusedRef = useRef(false);
  const panelRef = useRef<HTMLElement>(null);
  const session = useRef("");
  const epoch = useRef(0);
  const lastQuery = useRef("");
  const columns = chrome?.columns ?? 1;
  const cardMinHeight = chrome?.row_height ?? 0;
  const singleRow = previewStrip ?? rows === 1;
  // Prefer whole rows. Dense layouts still need one overscan row per side.
  const bufferRows = Math.max(
    1,
    Math.min(rows >= 4 ? 2 : 3, Math.floor((64 / columns - rows) / 2))
  );
  const buffer = columns * bufferRows;
  const pageSize = chrome ? columns * rows + buffer * 2 : 0;
  // Keep a full native scroll range. Only the cards around the viewport are mounted.
  const stride = cardMinHeight + GRID_GAP;
  // Advance in three-row batches while leaving a margin on both sides.
  const batch = columns * (bufferRows === 1 ? 1 : 3);
  const windowStart = (first: number) =>
    Math.max(0, Math.round((first - buffer) / batch) * batch);
  const showCard = useCallback((index: number) => {
    const node = rail.current?.querySelectorAll("article")[index];
    node?.focus({ preventScroll: true });
    node?.scrollIntoView?.({
      block: "nearest",
      inline: "nearest",
      behavior: window.matchMedia?.("(prefers-reduced-motion: reduce)").matches
        ? "instant"
        : "smooth",
    });
  }, []);
  const slice = items;
  const isVisibleCard = (index: number) =>
    offset + index >= shortcutStart &&
    offset + index < shortcutStart + columns * rows;
  const selection = useRef({ items, selected, picked, offset, total });
  useEffect(() => {
    selection.current = { items, selected, picked, offset, total };
  }, [items, selected, picked, offset, total]);
  const error = useCallback(
    (e: unknown) => setStatusLine(formatInvokeError(e)),
    []
  );
  const reload = useCallback(() => setRefresh((n) => n + 1), []);
  const switchGroup = useCallback(
    (key: string) => {
      setGroup(key);
      setSearch("");
      setFilter("all");
      resetScroll();
      setSelected(0);
      setPicked(new Set());
      setPreviewState(null);
      setMenu(null);
    },
    [resetScroll]
  );
  const applyPrefs = useCallback((settings: ClipboardSettings) => {
    setPrefs(settings);
    setRecording(settings.recording_enabled);
    setPinnedPanel(settings.pinned_panel);
    setPaused(
      settings.pause_until === "manual" ||
        Date.parse(settings.pause_until ?? "") > Date.now()
    );
  }, []);

  const refreshPasteAccess = useCallback(async () => {
    const request = ++accessRequest.current;
    try {
      const status = await fetchClipboardStatus();
      if (request !== accessRequest.current) return;
      setAccessHint(
        status.paste_auto_available
          ? null
          : status.paste_auto_hint || "自动粘贴需要辅助功能权限"
      );
    } catch (e) {
      if (request === accessRequest.current) error(e);
    }
  }, [error]);

  const surface = useRef<HTMLDivElement>(null);
  const firstSlide = useRef(true);
  const shown =
    open && (pageReady || !!layoutError || (!!prefs && !recording && !!chrome));
  useLayoutEffect(() => {
    if (
      !shown ||
      window.matchMedia?.("(prefers-reduced-motion: reduce)").matches
    )
      return;
    // WebKit can receive focus while the window is still hidden. Let the
    // rendering timeline start both animations instead of backdating to focus.
    // A new WebView takes longer to present its first frame. Ease in once
    // so the visible part of the slide is not reduced to the last few pixels.
    const cold = firstSlide.current;
    firstSlide.current = false;
    // On a cold macOS launch the native container is already sliding in.
    if (cold && nativeSlide) return;
    const slide = surface.current?.animate?.(
      [{ transform: "translateY(100%)" }, { transform: "translateY(0)" }],
      {
        duration: 150,
        easing: cold
          ? "cubic-bezier(0.55, 0.25, 0.2, 1)"
          : "cubic-bezier(0.25, 0.55, 0.32, 1)",
        fill: "backwards",
      }
    );
    if (!slide) return;
    // Share two shadow updates across visible cards instead of repainting every frame.
    const shadows = surface.current!.querySelectorAll<HTMLElement>(
      ".clipboard-card[data-visible]"
    );
    shadows.forEach((card) => {
      card.animate?.([{ boxShadow: "none", offset: 0 }], {
        duration: 96,
        easing: "steps(2, end)",
        fill: "backwards",
      });
    });
    return () => slide.cancel?.();
  }, [shown, nativeSlide]);

  const prefsRef = useRef(prefs);
  useEffect(() => {
    prefsRef.current = prefs;
  }, [prefs]);
  useEffect(() => {
    const w = panelWindow();
    applyStoredTheme();
    let live = true;
    let prefsFailed = false;
    const settings = () =>
      fetchClipboardSettings()
        .then((s) => {
          if (!live) return;
          if (prefsFailed) setLayoutError("");
          prefsFailed = false;
          applyPrefs(s);
        })
        .catch((err) => {
          if (!live) return;
          if (prefsRef.current) return error(err);
          prefsFailed = true;
          setLayoutError(formatInvokeError(err));
        });
    session.current = crypto.randomUUID();
    void settings();
    const parkPanel = () => {
      lastQuery.current = "";
      // The WebView preserves the active control across hide/show.
      const active = document.activeElement;
      if (
        active instanceof HTMLElement &&
        active.matches(".clipboard-search, .clipboard-select")
      )
        active.blur();
      // A warm WebView still contains the last session's cards.
      // Commit before a second focus callback can coalesce hide and show.
      flushSync(() => {
        setPageReady(false);
        setOpen(false);
      });
    };
    const parkIfHidden = () => {
      void w
        .isVisible()
        .then((visible) => {
          if (live && !visible && !windowFocusedRef.current) parkPanel();
        })
        .catch(error);
    };
    const onFocus = (focused: boolean) => {
      if (!live || windowFocusedRef.current === focused) return;
      windowFocusedRef.current = focused;
      setEditor(null);
      setMenu(null);
      setPreviewState(null);
      if (!focused) {
        pendingPaste.current = null;
        setCleanupOpen(false);
        setHints(null);
        epoch.current++;
        accessRequest.current++;
        // A pinned panel can lose focus without being hidden.
        const settings = prefsRef.current;
        if (settings?.pinned_panel) {
          parkIfHidden();
          return;
        }
        parkPanel();
        if (settings && !settings.remember_last_group) switchGroup("history");
        return;
      }
      if (prefsFailed) void settings();
      setOpen(true);
      session.current = crypto.randomUUID();
      setLayoutError("");
      reload();
      void refreshPasteAccess();
    };
    // A pinned panel may already be unfocused when the shortcut hides it.
    const visibilityChanged = () => {
      if (
        !document.hidden ||
        windowFocusedRef.current ||
        !prefsRef.current?.pinned_panel
      )
        return;
      parkIfHidden();
    };
    document.addEventListener("visibilitychange", visibilityChanged);
    let focusEventReceived = false;
    const listeners = [
      w.onFocusChanged(({ payload }) => {
        focusEventReceived = true;
        onFocus(payload);
      }),
      events.clipboardHistoryChanged.listen(() => {
        if (live && windowFocusedRef.current) reload();
      }),
      events.clipboardPreferencesChanged.listen(() => {
        if (live) void settings();
      }),
    ];
    void w
      .isFocused()
      .then((focused) => {
        if (!focusEventReceived) onFocus(focused);
      })
      .catch(error);
    return () => {
      live = false;
      document.removeEventListener("visibilitychange", visibilityChanged);
      windowFocusedRef.current = false;
      listeners.forEach((p) => void p.then((stop) => stop()).catch(error));
    };
  }, [applyPrefs, error, refreshPasteAccess, reload, switchGroup]);

  // The native window is positioned before show. History changes never resize it.
  const lastLayout = useRef("");
  const layoutKey = prefs
    ? [
        prefs.panel_rows,
        prefs.panel_height,
        prefs.card_size,
        prefs.card_width,
        prefs.card_height,
      ].join("/")
    : "";
  useEffect(() => {
    if (!layoutKey || layoutError) return;
    let live = true;
    let version = 0;
    const sync = async () => {
      const current = ++version;
      const changed = lastLayout.current && lastLayout.current !== layoutKey;
      lastLayout.current = layoutKey;
      if (changed) await syncPanelGeometry(0);
      if (!live || current !== version) return;
      const layout = await fetchPanelChrome();
      if (live && current === version) setChrome(layout);
    };
    const refreshLayout = () =>
      void sync().catch((err) => {
        if (live) setLayoutError(formatInvokeError(err));
      });
    refreshLayout();
    const resize = () => {
      if (!resizing.current) refreshLayout();
    };
    window.addEventListener("resize", resize);
    return () => {
      live = false;
      window.removeEventListener("resize", resize);
    };
  }, [layoutKey, layoutError]);

  const gridKey =
    chrome && [columns, rows, cardMinHeight, chrome.panel_width].join("/");
  const previousGrid = useRef(gridKey);
  useLayoutEffect(() => {
    if (previousGrid.current && previousGrid.current !== gridKey) {
      resetScroll();
      setMenu(null);
      setPicked(new Set());
      setSelected(0);
    }
    previousGrid.current = gridKey;
  }, [gridKey, resetScroll]);
  useEffect(() => {
    if (!recording) {
      setItems([]);
      setGroups([]);
      setTotal(0);
      setLoading(false);
      return;
    }
    // Prewarm the WebView only. Hidden group resets must not fetch history.
    if (!open || !pageSize) return;
    let cancelled = false;
    const id = ++epoch.current;
    const key = JSON.stringify([group, filter, search, pageSize, rows]);
    const changed = lastQuery.current !== key;
    // Keep the parked cards mounted for the entrance animation. pageReady
    // prevents acting on them until the new session's first query resolves.
    if (changed && lastQuery.current) setLoading(true);
    const run = async () => {
      try {
        const query = {
          session: session.current,
          query_id: id,
          group,
          search,
          kind_filter: filter,
          cursor: requestedOffset ? String(requestedOffset) : null,
          limit: Math.min(64, pageSize),
          revision: null,
        };
        const [page, list] = await Promise.all([
          fetchHistoryPage(query),
          requestedOffset === selection.current.offset || changed
            ? fetchClipboardGroups()
            : null,
        ]);
        if (cancelled || id !== epoch.current) return;
        // A large screen can show more than the 64-entry IPC limit at once.
        // Never combine pages from different clipboard revisions.
        let cursor = page.next_cursor;
        for (
          let remaining = pageSize - 64;
          remaining > 0 && cursor;
          remaining -= 64
        ) {
          const more = await fetchHistoryPage({
            ...query,
            cursor,
            revision: page.revision,
            limit: Math.min(64, remaining),
          });
          if (cancelled || id !== epoch.current) return;
          if (more.revision !== page.revision) {
            setStatusLine("历史已更新，请重新加载");
            break;
          }
          page.items = page.items.concat(more.items);
          page.skipped_corrupt += more.skipped_corrupt;
          cursor = more.next_cursor;
        }
        const count = Number(page.total_estimate);
        if (requestedOffset > 0 && requestedOffset >= count) {
          requestOffset(0);
          return;
        }
        lastQuery.current = key;
        const current = selection.current;
        // The default selection follows the head. Only an explicit choice
        // should follow its card when a newly captured item is prepended.
        const anchor =
          changed || followLatest.current
            ? undefined
            : current.items[current.selected]?.id;
        const keep = new Set(
          changed ? [] : [...current.picked].map((i) => current.items[i]?.id)
        );
        setItems(page.items);
        setOffset(requestedOffset);
        if (list) setGroups(list);
        setTotal(count);
        setHistoryRevision(page.revision);
        const previousIndex = page.items.findIndex((c) => c.id === anchor);
        const next = jumpTo.current;
        const fallback = (next ?? firstVisible.current) - requestedOffset;
        setSelected(
          page.items.length === 0
            ? -1
            : next === null && previousIndex >= 0
              ? previousIndex
              : Math.max(0, Math.min(fallback, page.items.length - 1))
        );
        setPicked(
          new Set(page.items.flatMap((c, i) => (keep.has(c.id) ? [i] : [])))
        );
        setPreviewState((prev) =>
          prev && page.items.some((c) => c.id === prev.card.id)
            ? { ...prev, card: page.items.find((c) => c.id === prev.card.id)! }
            : null
        );
        if (page.skipped_corrupt) setStatusLine("部分记录的预览损坏，已跳过。");
      } catch (e) {
        if (!cancelled && id === epoch.current) {
          pendingPaste.current = null;
          error(e);
          if (changed) setItems([]);
        }
      } finally {
        if (!cancelled && id === epoch.current) {
          setLoading(false);
          if (windowFocusedRef.current) setPageReady(true);
        }
      }
    };
    const timer =
      search && changed ? window.setTimeout(() => void run(), 120) : undefined;
    if (timer === undefined) void run();
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [
    error,
    filter,
    group,
    open,
    requestedOffset,
    pageSize,
    recording,
    refresh,
    search,
    rows,
  ]);
  useLayoutEffect(() => {
    if (jumpTo.current === null || offset !== requestedOffset) return;
    showCard(jumpTo.current - offset);
    jumpTo.current = null;
  }, [items, offset, requestedOffset, showCard]);
  useEffect(() => {
    const node = rail.current;
    if (!node) return;
    // Keep native trackpad momentum and smooth only discrete wheel ticks.
    const wheel = (event: WheelEvent) => {
      if (
        event.ctrlKey ||
        !event.deltaY ||
        Math.abs(event.deltaX) >= Math.abs(event.deltaY)
      )
        return;
      const discrete =
        event.deltaMode !== 0 ||
        (Math.abs(event.deltaY) >= 100 && event.deltaY % 50 === 0);
      if (!discrete || !node.scrollBy) return;
      event.preventDefault();
      const amount =
        event.deltaY *
        (event.deltaMode === 1
          ? 24
          : event.deltaMode === 2
            ? node.clientHeight
            : 1);
      node.scrollBy({
        top: amount,
        behavior: window.matchMedia?.("(prefers-reduced-motion: reduce)")
          .matches
          ? "instant"
          : "smooth",
      });
    };
    node.addEventListener("wheel", wheel, { passive: false });
    return () => node.removeEventListener("wheel", wheel);
  }, []);
  useEffect(() => {
    panelRef.current
      ?.querySelector('.clipboard-chip[data-active="true"]')
      ?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [group, groups]);
  useEffect(() => {
    if (!statusLine) return;
    const t = setTimeout(() => setStatusLine(""), 4000);
    return () => clearTimeout(t);
  }, [statusLine]);

  const activeCards = useCallback(() => {
    const indices =
      picked.size > 0
        ? [...picked].sort((a, b) => a - b)
        : selected >= 0
          ? [selected]
          : [];
    return indices
      .map((i) => slice[i])
      .filter((c): c is HistoryCard => Boolean(c));
  }, [picked, selected, slice]);

  const pasting = useRef(false);
  const pasteCards = useCallback(
    async (
      cards: HistoryCard[],
      plain?: boolean,
      copyOnly = false,
      edited?: string
    ) => {
      if (loading || !cards.length || pasting.current) return;
      pasting.current = true;
      try {
        const result = await performClipboard({
          session: session.current,
          write_id: crypto.randomUUID(),
          entry_ids: cards.map((c) => c.id),
          revisions: cards.map((c) => c.revision),
          action: copyOnly
            ? "copy_only"
            : plain ||
                (prefs?.plain_text_default &&
                  cards.every((c) => c.kind !== "image"))
              ? "paste_plain"
              : "paste",
          draft: edited ?? null,
        });
        if (result.outcome === "copied" || result.outcome === "dispatched")
          setDraft(null);
        if (copyOnly && result.outcome === "copied") {
          setStatusLine("已复制到系统剪贴板");
          if (!pinnedPanel) await panelWindow().hide();
          return;
        }
        if (result.outcome !== "dispatched") {
          void refreshPasteAccess();
          setStatusLine(result.message ?? "未能自动粘贴");
          return;
        } else {
          setStatusLine("");
        }
        setPreviewState(null);
        if (!pinnedPanel && prefs?.collapse_after_paste !== false) {
          await panelWindow().hide();
        }
      } catch (e) {
        setStatusLine(formatInvokeError(e));
      } finally {
        pasting.current = false;
      }
    },
    [pinnedPanel, prefs, refreshPasteAccess, loading]
  );

  const onPaste = useCallback(
    async (plain?: boolean) => {
      await pasteCards(activeCards(), plain);
    },
    [activeCards, pasteCards]
  );

  useLayoutEffect(() => {
    if (!pageReady || loading || !pendingPaste.current) return;
    const { plain } = pendingPaste.current;
    pendingPaste.current = null;
    if (windowFocusedRef.current) void onPaste(plain);
  }, [loading, onPaste, pageReady]);

  const toggleFavorite = useCallback(
    async (cards = activeCards()) => {
      if (loading || !cards.length) return;
      try {
        await mutateClipboard(
          { op: "toggle_favorite", entry_ids: cards.map((c) => c.id) },
          historyRevision ?? undefined
        );
        reload();
      } catch (e) {
        setStatusLine(formatInvokeError(e));
      }
    },
    [activeCards, historyRevision, loading, reload]
  );

  const undoDelete = useCallback(() => {
    void mutateClipboard({ op: "undo_delete" })
      .then(() => {
        setStatusLine("已撤销删除");
        reload();
      })
      .catch(error);
  }, [error, reload]);

  const deleteSelected = useCallback(
    async (cards = activeCards()) => {
      if (loading || !cards.length) return;
      try {
        const result = await mutateClipboard(
          { op: "delete_entries", entry_ids: cards.map((c) => c.id) },
          historyRevision ?? undefined
        );
        if (result.undo_token) setStatusLine("已删除记录");
        reload();
      } catch (e) {
        setStatusLine(formatInvokeError(e));
      }
    },
    [activeCards, historyRevision, loading, reload]
  );

  const beginEdit = useCallback(
    async (card: HistoryCard, copyOnly = false) => {
      if (card.kind === "image" || (!copyOnly && !canEdit(card))) return;
      const current = session.current;
      try {
        const data = await fetchHistoryPreview({
          id: card.id,
          revision: card.revision,
        });
        if (!windowFocusedRef.current || current !== session.current) return;
        setPreviewState(null);
        setDraft({ card, copyOnly, value: data.text, original: data.text });
      } catch (e) {
        error(e);
      }
    },
    [error]
  );

  const saveEdit = async () => {
    if (!draft || saving || !draft.value || draft.value === draft.original)
      return;
    setSaving(true);
    try {
      await mutateClipboard({
        op: "edit_entry",
        entry_id: draft.card.id,
        revision: draft.card.revision,
        text: draft.value,
      });
      setDraft(null);
      reload();
    } catch (e) {
      setDraft({ ...draft, error: formatInvokeError(e) });
    } finally {
      setSaving(false);
    }
  };

  const openPreview = useCallback(
    async (card = activeCards()[0]) => {
      if (!card) return;
      followLatest.current = false;
      try {
        const data = await fetchHistoryPreview({
          id: card.id,
          revision: card.revision,
        });
        setPreviewState({ card, data });
      } catch (e) {
        setStatusLine(formatInvokeError(e));
      }
    },
    [activeCards]
  );

  const selectRange = useCallback(
    (end: number) => {
      const start = Math.min(end, selected);
      setPicked(
        new Set(
          Array.from(
            { length: Math.abs(end - selected) + 1 },
            (_, i) => start + i
          )
        )
      );
    },
    [selected]
  );
  const stepSelection = useCallback(
    (delta: number, extend = false) => {
      if (!slice.length || loading) return;
      followLatest.current = false;
      if (!extend && picked.size) setPicked(new Set());
      const index = selected + delta;
      const target = Math.max(0, Math.min(total - 1, offset + index));
      const local = target - offset;
      if (local < 0 || local >= slice.length) {
        jumpTo.current = target;
        requestOffset(
          Math.floor(Math.max(0, target - buffer) / columns) * columns
        );
        return;
      }
      if (extend) setPicked((prev) => new Set([...prev, selected, local]));
      setSelected(local);
      showCard(local);
    },
    [
      loading,
      offset,
      selected,
      slice.length,
      total,
      buffer,
      columns,
      showCard,
      picked.size,
    ]
  );

  useEffect(() => {
    if (!previewState || picked.size > 0) return;
    const card = slice[selected];
    if (
      !card ||
      (card.id === previewState.card.id &&
        card.revision === previewState.card.revision)
    )
      return;
    let cancelled = false;
    void fetchHistoryPreview({ id: card.id, revision: card.revision }).then(
      (data) => {
        if (!cancelled) setPreviewState({ card, data });
      },
      (e) => {
        if (!cancelled) error(e);
      }
    );
    return () => {
      cancelled = true;
    };
  }, [selected, slice, previewState, picked.size, error]);

  const menuRef = useRef<HTMLDivElement>(null);
  const menuItem = useRef<HTMLButtonElement | null>(null);
  const groupTrigger = useRef<HTMLButtonElement>(null);
  const groupMenu = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const clear = () => setHints(null);
    const release = (ev: KeyboardEvent) => {
      if (ev.key === "Control" || ev.key === "Meta" || ev.key === "Alt")
        clear();
    };
    window.addEventListener("keyup", release);
    window.addEventListener("blur", clear);
    return () => {
      window.removeEventListener("keyup", release);
      window.removeEventListener("blur", clear);
    };
  }, []);

  const shortcutCount = Math.min(9, columns * rows);
  const returnToCards = useCallback((field?: HTMLElement) => {
    field?.blur();
    rail.current
      ?.querySelector<HTMLElement>('article[aria-current="true"]')
      ?.focus({ preventScroll: true });
  }, []);
  // Commit keyboard handlers with the visible results, before the first keystroke.
  useLayoutEffect(() => {
    if (cleanupOpen) return;
    const onKey = (ev: KeyboardEvent) => {
      if (ev.defaultPrevented || ev.isComposing || ev.keyCode === 229) return;
      if (ev.key === "Escape" && ev.repeat) return;
      const mod = ev.metaKey || ev.ctrlKey;
      if (draft) {
        if (ev.key === "Escape") {
          ev.preventDefault();
          if (!saving) setDraft(null);
        } else if (draft.copyOnly && mod && ev.key === "Enter") {
          ev.preventDefault();
          if (ev.repeat || saving || !draft.value) return;
          void pasteCards([draft.card], true, false, draft.value);
        }
        return;
      }
      if (menu?.groupsOpen && (ev.key === "ArrowLeft" || ev.key === "Escape")) {
        ev.preventDefault();
        setMenu({ ...menu, groupsOpen: false });
        groupTrigger.current?.focus({ preventScroll: true });
        return;
      }
      if (
        menu &&
        ev.key === "ArrowRight" &&
        groupTrigger.current &&
        menuItem.current === groupTrigger.current
      ) {
        ev.preventDefault();
        groupTrigger.current.click();
        return;
      }
      // WebKit can route the next key to the window instead of the focused button.
      if (
        menu &&
        menuRef.current &&
        ["ArrowDown", "ArrowUp", "Home", "End", "Tab", "Enter"].includes(ev.key)
      ) {
        ev.preventDefault();
        if (ev.repeat && (ev.key === "Enter" || ev.metaKey || ev.altKey))
          return;
        const buttons = Array.from(
          (
            groupMenu.current ?? menuRef.current
          ).querySelectorAll<HTMLButtonElement>("button:enabled")
        );
        if (!buttons.length) return;
        const index = menuItem.current ? buttons.indexOf(menuItem.current) : -1;
        if (ev.key === "Enter") {
          if (index >= 0) buttons[index]!.click();
          return;
        }
        const previous =
          ev.key === "ArrowUp" || (ev.key === "Tab" && ev.shiftKey);
        const next =
          ev.key === "Home"
            ? 0
            : ev.key === "End"
              ? buttons.length - 1
              : (index + (previous ? -1 : 1) + buttons.length) % buttons.length;
        buttons[next]?.focus();
        return;
      }
      if (editor || menu) {
        if (ev.key === "Escape") {
          ev.preventDefault();
          if (menu && !menu.tab) returnToCards();
          setEditor(null);
          setMenu(null);
        }
        return;
      }
      const source =
        ev.target instanceof HTMLElement ? ev.target : document.activeElement;
      const target = source instanceof HTMLElement ? source : null;
      const searchField = target?.matches(".clipboard-search");
      const typeFilter = target?.matches(".clipboard-select");
      const arrowShortcut =
        !ev.shiftKey &&
        !ev.ctrlKey &&
        (windows ? ev.altKey && !ev.metaKey : ev.metaKey && !ev.altKey);
      const menuShortcut =
        (arrowShortcut && ev.key === "ArrowDown") ||
        (windows && ev.shiftKey && ev.key === "F10") ||
        ev.key === "ContextMenu";
      const shortcut = numberShortcut(ev);
      const digit = /^[1-9]$/.test(ev.key)
        ? Number(ev.key)
        : /^Digit[1-9]$/.test(ev.code)
          ? Number(ev.code.slice(-1))
          : 0;
      const groupShortcut = shortcut === "groups" && digit !== 0;
      const editing = target?.closest(
        "input,textarea,select,[contenteditable]"
      );
      if (["Meta", "Control", "Alt", "Shift"].includes(ev.key)) {
        setHints(editing && shortcut === "cards" ? null : shortcut);
      }
      if (target?.closest("button") && ["Backspace", "Delete"].includes(ev.key))
        return;
      if (
        editing &&
        !groupShortcut &&
        !(
          searchField &&
          (ev.key === "Escape" ||
            ev.key === "F6" ||
            ev.key === "Enter" ||
            (arrowShortcut && menuShortcut))
        )
      )
        return;
      if (target?.closest("button") && (ev.key === "Enter" || ev.key === " "))
        return;
      if (ev.key === "F6") {
        ev.preventDefault();
        const area =
          searchField && selected >= 0
            ? 'article[aria-current="true"]'
            : ".clipboard-search";
        panelRef.current?.querySelector<HTMLElement>(area)?.focus();
        return;
      }
      if (ev.repeat && ["Enter", "Backspace", "Delete", " "].includes(ev.key))
        return;
      if (!previewState && mod && ev.key.toLowerCase() === "f") {
        ev.preventDefault();
        const field =
          panelRef.current?.querySelector<HTMLInputElement>(
            ".clipboard-search"
          );
        field?.focus();
        field?.select();
        return;
      }
      if (
        !previewState &&
        !mod &&
        !ev.altKey &&
        ev.key.length === 1 &&
        ev.key !== " "
      ) {
        ev.preventDefault();
        panelRef.current
          ?.querySelector<HTMLInputElement>(".clipboard-search")
          ?.focus();
        setSearch(ev.key);
        resetScroll();
        return;
      }
      const switchTab =
        arrowShortcut && (ev.key === "ArrowLeft" || ev.key === "ArrowRight");
      if (
        !previewState &&
        (switchTab || (ev.key === "Tab" && !target?.closest("button")))
      ) {
        ev.preventDefault();
        const keys = [
          "history",
          "favorites",
          ...groups.map((g) => "group:" + g.id),
        ];
        if (switchTab && target?.closest("button")) target.blur();
        switchGroup(
          keys[
            (keys.indexOf(group) +
              (ev.shiftKey || ev.key === "ArrowLeft" ? -1 : 1) +
              keys.length) %
              keys.length
          ]!
        );
        return;
      }
      if (previewState && ev.key === " ") {
        ev.preventDefault();
        setPreviewState(null);
        return;
      }
      if (ev.key === "Escape") {
        pendingPaste.current = null;
        const action = escapeActionForPanel({
          windowFocused: windowFocusedRef.current,
          previewOpen: previewState != null,
          fieldFocused: !!(searchField || typeFilter),
          pickedCount: picked.size,
          search,
        });
        if (action === "ignore") return;
        ev.preventDefault();
        ev.stopPropagation();
        if (action === "close-preview") {
          setPreviewState(null);
          return;
        }
        if (action === "leave-field" && target) {
          returnToCards(target);
          return;
        }
        if (action === "clear-selection") {
          setPicked(new Set());
          return;
        }
        if (action === "clear-search") {
          resetScroll();
          setSearch("");
          return;
        }
        void panelWindow().hide();
        return;
      }
      if (
        !pageReady &&
        ev.key === "Enter" &&
        windowFocusedRef.current &&
        !mod &&
        !ev.altKey
      ) {
        ev.preventDefault();
        pendingPaste.current ??= { plain: ev.shiftKey };
        return;
      }
      if ((!pageReady || loading) && !groupShortcut) return;
      if (
        mod &&
        ev.key.toLowerCase() === "c" &&
        !window.getSelection()?.toString()
      ) {
        ev.preventDefault();
        void pasteCards(activeCards(), false, true);
        return;
      }
      if (mod && ev.key.toLowerCase() === "e") {
        ev.preventDefault();
        const cards = activeCards(),
          card = cards[0];
        if (cards.length === 1 && card) void beginEdit(card, true);
        return;
      }
      if (!previewState && selected >= 0 && menuShortcut) {
        ev.preventDefault();
        followLatest.current = false;
        const trigger = rail.current?.querySelector(
          'article[aria-current="true"] .clipboard-more'
        );
        const anchor = trigger && menuAnchor(trigger);
        const ids = activeCards().map((c) => c.id);
        if (ids.length)
          setMenu({
            ids,
            single: ids.length === 1,
            keyboard: true,
            x: anchor?.right ?? 220,
            y: anchor?.bottom ?? 56,
          });
        return;
      }
      if (ev.shiftKey && ev.key === " " && selected >= 0) {
        ev.preventDefault();
        followLatest.current = false;
        setPicked((prev) => {
          const n = new Set(prev);
          if (n.has(selected)) n.delete(selected);
          else n.add(selected);
          return n;
        });
        return;
      }
      if (ev.key === "Enter" && ev.shiftKey) {
        ev.preventDefault();
        void onPaste(true);
        return;
      }
      if (ev.key === "Enter" && !ev.shiftKey) {
        ev.preventDefault();
        void onPaste(false);
        return;
      }
      if (
        ev.key === " " &&
        !ev.shiftKey &&
        document.activeElement?.tagName !== "INPUT"
      ) {
        ev.preventDefault();
        void openPreview();
        return;
      }
      if ((ev.key === "d" || ev.key === "D") && (ev.metaKey || ev.ctrlKey)) {
        ev.preventDefault();
        void toggleFavorite();
        return;
      }
      if (ev.key === "Backspace" || ev.key === "Delete") {
        ev.preventDefault();
        if (!previewState) void deleteSelected();
        return;
      }
      if (ev.key === "z" && (ev.metaKey || ev.ctrlKey)) {
        ev.preventDefault();
        undoDelete();
        return;
      }
      if (ev.key === "," && (ev.metaKey || ev.ctrlKey)) {
        ev.preventDefault();
        void openClipboardSettings();
        return;
      }
      if (groupShortcut) {
        ev.preventDefault();
        if (ev.repeat) return;
        const n = digit;
        const g = groups[n - 3];
        if (n <= 2 || g)
          switchGroup(
            n === 1 ? "history" : n === 2 ? "favorites" : "group:" + g!.id
          );
        return;
      }
      if (shortcut === "cards" && digit) {
        if (ev.repeat || digit > shortcutCount) return;
        const idx = digit - 1 + shortcutStart - offset;
        const card = slice[idx];
        if (card) {
          ev.preventDefault();
          followLatest.current = false;
          setPicked(new Set());
          setSelected(idx);
          void pasteCards([card], false);
        }
        return;
      }
      if (slice.length === 0 || ev.altKey || mod) return;
      if (ev.key === "ArrowRight") {
        ev.preventDefault();
        stepSelection(1, ev.shiftKey);
      }
      if (ev.key === "ArrowLeft") {
        ev.preventDefault();
        stepSelection(-1, ev.shiftKey);
      }
      if (ev.key === "ArrowDown") {
        ev.preventDefault();
        stepSelection(columns, ev.shiftKey);
      }
      if (ev.key === "ArrowUp") {
        ev.preventDefault();
        stepSelection(-columns, ev.shiftKey);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [
    cleanupOpen,
    columns,
    returnToCards,
    deleteSelected,
    undoDelete,
    shortcutStart,
    shortcutCount,
    offset,
    resetScroll,
    group,
    items.length,
    onPaste,
    openPreview,
    picked.size,
    previewState,
    recording,
    reload,
    search,
    slice,
    stepSelection,
    pasteCards,
    toggleFavorite,
    groups,
    editor,
    menu,
    switchGroup,
    loading,
    pageReady,
    activeCards,
    draft,
    saving,
    beginEdit,
    error,
    selected,
  ]);

  const updateSettings = async (
    patch: Parameters<typeof applyClipboardSettings>[0]
  ) => {
    if (saving) return;
    setSaving(true);
    try {
      applyPrefs(await applyClipboardSettings(patch));
    } catch (e) {
      error(e);
      if (patch.panel_height != null) await syncPanelGeometry(0).catch(error);
    } finally {
      setSaving(false);
    }
  };
  const mutateGroup = async (op: MutateOp) => {
    if (saving) return;
    setSaving(true);
    try {
      await mutateClipboard(op, historyRevision ?? undefined);
      const updated = await fetchClipboardGroups();
      setGroups(updated);
      if (op.op === "create_group") {
        const created = updated.find((g) => g.name === op.name);
        if (created) {
          if (editor?.entries?.length)
            await mutateClipboard({
              op: "add_to_group",
              group_id: created.id,
              entry_ids: editor.entries,
            });
          switchGroup("group:" + created.id);
        }
      }
      if (op.op === "delete_group" && group === "group:" + op.group_id)
        switchGroup("history");
      if (op.op === "move_to_group")
        setStatusLine(op.group_id ? "已移至分组" : "已移出分组");
      if (op.op === "add_to_group") setStatusLine("已加入分组");
      setMenu(null);
      setEditor(null);
      reload();
    } catch (e) {
      error(e);
    } finally {
      setSaving(false);
    }
  };
  const groupInput =
    editor && !editor.remove ? (
      <GroupName
        key={editor.id ?? "new"}
        name={editor.name}
        groups={groups}
        id={editor.id}
        onCancel={() => setEditor(null)}
        onSave={(name) =>
          mutateGroup(
            editor.id
              ? { op: "rename_group", group_id: editor.id, name }
              : { op: "create_group", name }
          )
        }
      />
    ) : null;
  const entriesAt = (index: number) =>
    picked.has(index) ? activeCards().map((c) => c.id) : [slice[index]!.id];
  const showMenu = (x: number, y: number, index: number) => {
    // The ellipsis and right click always act on the indicated card.
    followLatest.current = false;
    setPicked(new Set());
    setSelected(index);
    setMenu({ x, y, ids: [slice[index]!.id], single: true });
  };
  const menuCards = menu
    ? slice.filter((card) => menu.ids.includes(card.id))
    : [];
  const menuCard = menu?.single ? menuCards[0] : undefined;
  const missingCard = menu && menuCards.length !== menu.ids.length;
  const allFavorites = menuCards.every((c) => c.favorite);
  useLayoutEffect(() => {
    if (!menu) {
      menuItem.current = null;
      return;
    }
    if (missingCard) {
      setMenu(null);
      return;
    }
    const node = menuRef.current;
    if (!node) return;
    node.style.left =
      Math.max(
        8,
        Math.min(
          window.innerWidth - node.offsetWidth - 8,
          menu.x - node.offsetWidth
        )
      ) + "px";
    const top =
      menu.y > node.offsetHeight + 36
        ? menu.y - node.offsetHeight - 34
        : menu.y + 6;
    node.style.top =
      Math.max(8, Math.min(innerHeight - node.offsetHeight - 8, top)) + "px";
    const sub = groupMenu.current;
    const trigger = groupTrigger.current;
    if (sub && trigger) {
      const right = node.offsetLeft + node.offsetWidth - 1;
      const left =
        right + sub.offsetWidth + 8 <= innerWidth
          ? right
          : node.offsetLeft - sub.offsetWidth + 1;
      sub.style.left = Math.max(8, left) + "px";
      const y = node.offsetTop + trigger.offsetTop - node.scrollTop - 5;
      sub.style.top =
        Math.max(8, Math.min(y, innerHeight - sub.offsetHeight - 8)) + "px";
    }
    const activeMenu = sub ?? node;
    if (!activeMenu.contains(menuItem.current) || menuItem.current?.disabled) {
      const item = activeMenu.querySelector<HTMLButtonElement>(
        menu.typeFilter ? 'button[aria-checked="true"]' : "button:enabled"
      );
      item?.focus({ preventScroll: true });
      if (menu.typeFilter) item?.scrollIntoView?.({ block: "nearest" });
    }
  }, [menu, missingCard, groups]);

  const selectType = (event: React.MouseEvent<HTMLButtonElement>) => {
    setFilter(event.currentTarget.value);
    resetScroll();
    setMenu(null);
    returnToCards();
  };

  const multi = picked.size > 0;
  const before = (offset / columns) * stride;
  const after =
    Math.ceil(Math.max(0, total - offset - items.length) / columns) * stride;

  const onRequestAccessibility = async () => {
    setA11yBusy(true);
    try {
      // 主进程里先取消置顶并 hide，再弹系统框；此处绝不能立刻再 show。
      await requestPasteAccessibility();
      await refreshPasteAccess();
    } catch (e) {
      error(e);
    } finally {
      setA11yBusy(false);
    }
  };

  const onOpenAccessibilitySettings = async () => {
    await openAccessibilitySettings().catch(error);
  };

  return (
    <div
      className="clipboard-root"
      ref={surface}
      data-open={shown}
      aria-label="剪贴板历史"
    >
      <section className="clipboard-panel" ref={panelRef} inert={cleanupOpen}>
        {chrome && (
          <PanelResize
            layout={chrome}
            busy={saving}
            onDrag={onDrag}
            save={(panel_height) =>
              updateSettings({
                panel_height,
                expected_revision: prefs?.revision ?? null,
              })
            }
            onError={error}
          />
        )}
        <header className="clipboard-toolbar">
          <div className="clipboard-search-wrap">
            <Search
              className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-text-muted"
              aria-hidden
            />
            <input
              className="clipboard-search"
              placeholder="搜索内容、应用…"
              value={search}
              onChange={(e) => {
                resetScroll();
                setSearch(e.target.value);
              }}
              aria-label="搜索"
            />
            <kbd>{modifier} F</kbd>
          </div>
          <div className="clipboard-toolbar-sep" aria-hidden />
          <div className="clipboard-group-scroll">
            <button
              type="button"
              className="clipboard-chip"
              data-active={group === "history"}
              title={"历史记录 " + modifier + "1"}
              onClick={() => switchGroup("history")}
            >
              <History className="clipboard-chip-icon" aria-hidden />
              {hints === "groups" && <kbd aria-hidden>1</kbd>}
              历史记录
            </button>
            <button
              type="button"
              className="clipboard-chip"
              data-active={group === "favorites"}
              title={"收藏 " + modifier + "2"}
              onClick={() => switchGroup("favorites")}
            >
              <Star className="clipboard-chip-icon" aria-hidden />
              {hints === "groups" && <kbd aria-hidden>2</kbd>}
              收藏
            </button>
            {groups.map((g, idx) =>
              editor?.id === g.id && !editor.remove ? (
                groupInput
              ) : (
                <button
                  key={g.id}
                  title={
                    g.name +
                    " · 右键管理分组" +
                    (idx < 7 ? " · " + modifier + (idx + 3) : "")
                  }
                  onContextMenu={(e) => {
                    e.preventDefault();
                    const bounds = menuAnchor(e.currentTarget);
                    setMenu({
                      tab: g,
                      x: bounds.left + 205,
                      y: bounds.bottom,
                      ids: [],
                    });
                  }}
                  onDragOver={(e) => e.preventDefault()}
                  onDrop={(e) => {
                    e.preventDefault();
                    const ids = e.dataTransfer
                      .getData("application/x-mux-entries")
                      .split(",")
                      .filter((id) => slice.some((c) => c.id === id));
                    if (ids.length)
                      void mutateGroup({
                        op: "add_to_group",
                        group_id: g.id,
                        entry_ids: ids,
                      });
                  }}
                  type="button"
                  className="clipboard-chip"
                  data-active={group === `group:${g.id}`}
                  onClick={() => switchGroup(`group:${g.id}`)}
                >
                  <span
                    className="clipboard-group-dot"
                    style={{ background: groupDotColor(g) }}
                    aria-hidden
                  />
                  {hints === "groups" && idx < 7 && (
                    <kbd aria-hidden>{idx + 3}</kbd>
                  )}
                  <span className="truncate">{g.name}</span>
                </button>
              )
            )}
            {!editor?.id && groupInput}
            <button
              type="button"
              disabled={!!editor || saving}
              className="clipboard-icon-btn clipboard-icon-btn--ghost"
              title="新建分组"
              aria-label="新建分组"
              onClick={() => setEditor({ name: defaultGroupName(groups) })}
            >
              <Plus className="size-4" />
            </button>
          </div>
          {multi && (
            <button
              type="button"
              className="clipboard-chip clipboard-multi"
              aria-label="所选加入分组"
              title="所选加入分组"
              onClick={(e) => {
                const r = menuAnchor(e.currentTarget);
                setMenu({
                  x: r.right,
                  y: r.bottom,
                  ids: activeCards().map((c) => c.id),
                  groupsOpen: true,
                });
              }}
            >
              <FolderPlus className="size-4" />
              已选 {picked.size}
            </button>
          )}
          <div className="clipboard-toolbar-sep" aria-hidden />
          <button
            type="button"
            className="clipboard-filter clipboard-select"
            aria-label="按类型筛选"
            aria-haspopup="menu"
            aria-expanded={!!menu?.typeFilter}
            title={kinds[filter]}
            onClick={(e) => {
              // WebKit consumes outside clicks when closing a native select.
              const { right, bottom } = menuAnchor(e.currentTarget);
              setMenu({ typeFilter: true, x: right, y: bottom, ids: [] });
            }}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                e.preventDefault();
                e.currentTarget.click();
              }
            }}
            onKeyUp={(e) => {
              if (
                e.key === "Escape" &&
                !e.nativeEvent.isComposing &&
                windowFocusedRef.current &&
                document.activeElement === e.currentTarget
              )
                returnToCards(e.currentTarget);
            }}
          >
            <SlidersHorizontal size={16} aria-hidden />
            <span>{kinds[filter]}</span>
            <ChevronDown size={13} aria-hidden />
          </button>
          <div className="clipboard-toolbar-sep" aria-hidden />
          <button
            type="button"
            className="clipboard-icon-btn"
            title="快速清理"
            aria-label="快速清理"
            aria-haspopup="dialog"
            disabled={!recording || saving}
            onClick={() => {
              setMenu(null);
              setCleanupOpen(true);
            }}
          >
            <BrushCleaning className="size-4" />
          </button>
          <button
            type="button"
            className="clipboard-icon-btn"
            data-active={pinnedPanel || undefined}
            title="粘贴后保持面板展开"
            aria-label="固定面板"
            aria-pressed={pinnedPanel}
            disabled={saving}
            onClick={() => void updateSettings({ pinned_panel: !pinnedPanel })}
          >
            <Pin className="size-4" />
          </button>
          <button
            type="button"
            className="clipboard-icon-btn"
            data-active={paused || undefined}
            disabled={saving || !recording}
            title={!recording ? "记录已关闭" : paused ? "恢复记录" : "暂停记录"}
            aria-label={paused ? "恢复记录" : "暂停记录"}
            aria-pressed={paused}
            onClick={() =>
              void updateSettings({ pause_until: paused ? "" : "manual" })
            }
          >
            {paused ? (
              <Play className="size-4" />
            ) : (
              <Pause className="size-4" />
            )}
          </button>
          {accessHint ? (
            <>
              <button
                type="button"
                className="clipboard-a11y-link"
                disabled={a11yBusy}
                title={accessHint}
                onClick={() => void onRequestAccessibility()}
              >
                {a11yBusy ? "…" : "去授权"}
              </button>
              <button
                type="button"
                className="clipboard-a11y-link"
                title={"打开辅助功能设置。" + accessHint}
                onClick={() => void onOpenAccessibilitySettings()}
              >
                系统设置
              </button>
            </>
          ) : null}
          <button
            type="button"
            className="clipboard-icon-btn"
            aria-label="设置"
            onClick={() => void openClipboardSettings()}
          >
            <Settings className="size-4" />
          </button>
        </header>

        <div
          className="clipboard-grid-wrap"
          ref={rail}
          // Include the rail's 11px top and 9px bottom padding, keeping the next row out of view.
          style={{
            maxHeight: singleRow && chrome ? cardMinHeight + 20 : undefined,
          }}
          onScroll={(e) => {
            if (menu) setMenu(null);
            if (!chrome || resizing.current) return;
            const pos = e.currentTarget.scrollTop;
            const first = Math.max(0, Math.round(pos / stride)) * columns;
            if (first === firstVisible.current) return;
            followLatest.current = false;
            firstVisible.current = first;
            setShortcutStart(first);
            // A wheel gesture can leave the selected card outside the viewport.
            // Never let Enter or Delete target a hidden card after scrolling.
            if (!multi && !previewState && selected >= 0) {
              const active = offset + selected;
              const end = Math.min(total, first + columns * rows);
              if (active < first || active >= end) {
                const line =
                  active < first ? first : first + columns * (rows - 1);
                const local =
                  Math.min(end - 1, line + (active % columns)) - offset;
                setSelected(local >= 0 && local < items.length ? local : -1);
              }
            }
            const next = windowStart(first);
            if (
              next !== requestedOffset &&
              (next < requestedOffset || requestedOffset + pageSize < total)
            )
              requestOffset(next);
          }}
        >
          {layoutError ? (
            <p className="clipboard-empty" role="alert">
              {layoutError}
            </p>
          ) : loading || !prefs || !chrome ? (
            <p className="clipboard-empty">加载中…</p>
          ) : slice.length === 0 ? (
            <p className="clipboard-empty">
              {recording
                ? "暂无记录。从任意应用复制文本后会出现在这里。"
                : "请先在设置中开启「记录剪贴板历史」，再复制内容。"}
            </p>
          ) : (
            <div
              className="clipboard-grid"
              data-compact={cardMinHeight <= 177 || undefined}
              style={{
                gridTemplateColumns: "repeat(" + columns + ", minmax(0, 1fr))",
                paddingBlockStart: before,
                paddingBlockEnd: after,
                gap: GRID_GAP,
              }}
            >
              {slice.map((card, index) => (
                <article
                  key={card.id}
                  className="clipboard-card"
                  aria-label={`第 ${offset + index + 1} 条，${kindLabel(card.kind)}`}
                  aria-current={selected === index}
                  data-visible={isVisibleCard(index) || undefined}
                  data-selected={multi ? picked.has(index) : selected === index}
                  style={{
                    height: cardMinHeight,
                  }}
                  draggable
                  onDragStart={(e) =>
                    e.dataTransfer.setData(
                      "application/x-mux-entries",
                      entriesAt(index).join(",")
                    )
                  }
                  onContextMenu={(e) => {
                    e.preventDefault();
                    const anchor = menuAnchor(
                      e.currentTarget.querySelector(".clipboard-more")!
                    );
                    showMenu(anchor.right, anchor.bottom, index);
                  }}
                  tabIndex={selected === index ? 0 : -1}
                  onClick={(ev) => {
                    followLatest.current = false;
                    ev.currentTarget.focus({ preventScroll: true });
                    if (ev.shiftKey) {
                      selectRange(index);
                      setSelected(index);
                      return;
                    }
                    if (ev.metaKey || ev.ctrlKey) {
                      const next = new Set(picked);
                      if (next.has(index)) next.delete(index);
                      else next.add(index);
                      setPicked(next);
                      setSelected(
                        next.has(index) ? index : ([...next].pop() ?? index)
                      );
                      return;
                    }
                    setPicked(new Set());
                    setSelected(index);
                  }}
                  onDoubleClick={() => void onPaste(false)}
                >
                  <button
                    className="clipboard-more"
                    aria-label="更多操作"
                    title={
                      windows
                        ? "卡片操作（Alt+↓ / Shift+F10）"
                        : "卡片操作（⌘↓）"
                    }
                    aria-keyshortcuts={
                      windows ? "Alt+ArrowDown Shift+F10" : "Meta+ArrowDown"
                    }
                    aria-haspopup="menu"
                    aria-expanded={menuCard?.id === card.id}
                    onClick={(e) => {
                      e.stopPropagation();
                      const r = menuAnchor(e.currentTarget);
                      showMenu(r.right, r.bottom, index);
                    }}
                    onDoubleClick={(e) => e.stopPropagation()}
                  >
                    <Ellipsis className="size-4" />
                  </button>
                  <CardHeader
                    name={card.source_app}
                    showSource={prefs?.show_source !== false}
                    visible={shown && isVisibleCard(index)}
                    favorite={card.favorite}
                    kind={card.kind}
                    time={relativeTime(card.copied_at)}
                  />
                  <div className="clipboard-card-body" data-kind={card.kind}>
                    <CardPreviewBody card={card} />
                  </div>
                  <footer className="clipboard-card-footer">
                    <span>
                      {kindLabel(card.kind)} · {cardDetail(card)}
                    </span>
                  </footer>
                  {hints === "cards" &&
                    index + offset >= shortcutStart &&
                    index + offset < shortcutStart + shortcutCount && (
                      <kbd className="clipboard-card-hotkey" aria-hidden>
                        {index + offset - shortcutStart + 1}
                      </kbd>
                    )}
                </article>
              ))}
            </div>
          )}
        </div>

        {draft && (
          <div className="clipboard-popover-bg clipboard-dim">
            <div
              className="clipboard-group-editor clipboard-draft"
              role="dialog"
              aria-label={draft.copyOnly ? "编辑副本" : "编辑卡片"}
              aria-modal="true"
            >
              <strong>
                {draft.copyOnly ? "编辑副本" : "编辑卡片"}
                {!draft.copyOnly && draft.card.kind === "rich_text" && (
                  <small>保存修改会转为纯文本</small>
                )}
              </strong>
              <textarea
                autoFocus
                readOnly={saving}
                aria-label="编辑内容"
                value={draft.value}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    value: e.target.value,
                    error: undefined,
                  })
                }
              />
              {draft.error && <p role="alert">{draft.error}</p>}
              <div>
                <button
                  type="button"
                  disabled={saving}
                  onClick={() => setDraft(null)}
                >
                  取消
                </button>
                {draft.copyOnly ? (
                  <button
                    type="submit"
                    disabled={!draft.value}
                    onClick={() =>
                      void pasteCards([draft.card], true, false, draft.value)
                    }
                  >
                    粘贴副本 {modifier}↵
                  </button>
                ) : (
                  <button
                    type="submit"
                    disabled={
                      saving || !draft.value || draft.value === draft.original
                    }
                    onClick={() => void saveEdit()}
                  >
                    保存
                  </button>
                )}
              </div>
            </div>
          </div>
        )}
        {menu && (
          <div
            className="clipboard-popover-bg"
            onMouseDown={(e) => {
              if (e.target !== e.currentTarget) return;
              if (menu.typeFilter) {
                e.preventDefault();
                returnToCards();
              }
              setMenu(null);
            }}
          >
            <div
              className="clipboard-menu"
              data-filter-menu={menu.typeFilter}
              ref={menuRef}
              onMouseMove={(e) => {
                // Opening a keyboard menu under a stationary pointer also fires mouseover.
                if (
                  (menu.keyboard && !e.movementX && !e.movementY) ||
                  !(e.target instanceof Element)
                )
                  return;
                const item = e.target.closest("button");
                if (!item) return;
                if (item === groupTrigger.current) {
                  if (!menu.groupsOpen) setMenu({ ...menu, groupsOpen: true });
                } else if (menu.groupsOpen) {
                  setMenu({ ...menu, groupsOpen: false });
                  item.focus({ preventScroll: true });
                }
              }}
              onScroll={() => {
                if (menu.groupsOpen) setMenu({ ...menu, groupsOpen: false });
              }}
              role="menu"
              aria-label={
                menu.typeFilter
                  ? "按类型筛选"
                  : menu.tab
                    ? "管理分组"
                    : "卡片操作"
              }
              onFocus={(e) => {
                if (e.target instanceof HTMLButtonElement)
                  menuItem.current = e.target;
              }}
            >
              {menu.typeFilter ? (
                Object.entries(kinds).map(([key, label]) => (
                  <button
                    key={key}
                    type="button"
                    role="menuitemradio"
                    value={key}
                    aria-checked={filter === key}
                    onClick={selectType}
                  >
                    {label}
                    {filter === key && <Check className="clipboard-checked" />}
                  </button>
                ))
              ) : menu.tab ? (
                <GroupActions
                  group={menu.tab}
                  onEdit={(remove) => {
                    setEditor({
                      id: menu.tab!.id,
                      name: menu.tab!.name,
                      remove,
                    });
                    setMenu(null);
                  }}
                  onColor={(color) =>
                    void mutateGroup({
                      op: "set_group_color",
                      group_id: menu.tab!.id,
                      color,
                    })
                  }
                />
              ) : (
                <>
                  <button
                    role="menuitem"
                    onClick={() => {
                      setMenu(null);
                      void toggleFavorite(
                        allFavorites
                          ? menuCards
                          : menuCards.filter((c) => !c.favorite)
                      );
                    }}
                  >
                    <Star />
                    {allFavorites ? "取消收藏" : "收藏"}
                  </button>
                  {!menuCards.some((c) => c.kind === "image") && (
                    <button
                      role="menuitem"
                      onClick={() => {
                        setMenu(null);
                        void pasteCards(menuCards, true);
                      }}
                    >
                      <ClipboardPaste />
                      粘贴为纯文本
                    </button>
                  )}
                  <button
                    role="menuitem"
                    onClick={() => {
                      setMenu(null);
                      void pasteCards(menuCards);
                    }}
                  >
                    <ClipboardPaste />
                    粘贴
                  </button>
                  {menuCard && (
                    <button
                      role="menuitem"
                      onClick={() => {
                        setMenu(null);
                        void openPreview(menuCard);
                      }}
                    >
                      <Eye />
                      预览
                    </button>
                  )}
                  {menuCard && canEdit(menuCard) && (
                    <button
                      role="menuitem"
                      onClick={() => {
                        setMenu(null);
                        void beginEdit(menuCard);
                      }}
                    >
                      <Pencil />
                      编辑
                    </button>
                  )}
                  <hr />
                  <button
                    ref={groupTrigger}
                    role="menuitem"
                    aria-haspopup="menu"
                    aria-expanded={!!menu.groupsOpen}
                    onClick={() => setMenu({ ...menu, groupsOpen: true })}
                  >
                    <Folder />
                    {menuCard ? "移至分组" : "加入分组"}
                    <ChevronRight className="clipboard-checked" />
                  </button>
                  <hr />
                  <button
                    className="clipboard-delete"
                    role="menuitem"
                    onClick={() => {
                      setMenu(null);
                      void deleteSelected(menuCards);
                    }}
                  >
                    <Trash2 />
                    删除记录
                  </button>
                </>
              )}
            </div>
            {menu.groupsOpen && (
              <div
                className="clipboard-menu clipboard-submenu"
                ref={groupMenu}
                role="menu"
                aria-label="选择分组"
                onFocus={(e) => {
                  if (e.target instanceof HTMLButtonElement)
                    menuItem.current = e.target;
                }}
              >
                {menuCard ? (
                  <button
                    role="menuitem"
                    disabled={saving || !menuCard.group_ids?.length}
                    onClick={() => {
                      void mutateGroup({
                        op: "move_to_group",
                        entry_id: menuCard.id,
                        group_id: null,
                      });
                    }}
                  >
                    <Minus />
                    {menuCard.group_ids?.length > 1
                      ? "移出所有分组"
                      : "移出分组"}
                  </button>
                ) : (
                  <strong>加入分组 · {menu.ids.length} 条</strong>
                )}
                {groups.map((g) => {
                  const checked = menuCard?.group_ids?.includes(g.id) ?? false;
                  return (
                    <button
                      key={g.id}
                      role="menuitem"
                      aria-current={checked}
                      disabled={saving}
                      onClick={() => {
                        if (checked && menuCard?.group_ids.length === 1)
                          return setMenu(null);
                        void mutateGroup(
                          menuCard?.group_ids?.length
                            ? {
                                op: "move_to_group",
                                entry_id: menuCard.id,
                                group_id: g.id,
                              }
                            : {
                                op: "add_to_group",
                                group_id: g.id,
                                entry_ids: menu.ids,
                              }
                        );
                      }}
                    >
                      <span
                        className="clipboard-group-dot"
                        style={{ background: groupDotColor(g) }}
                      />
                      <span className="truncate">{g.name}</span>
                      {checked && <Check className="clipboard-checked" />}
                    </button>
                  );
                })}
                <button
                  role="menuitem"
                  onClick={() => {
                    setEditor({
                      name: defaultGroupName(groups),
                      entries: menu.ids,
                    });
                    setMenu(null);
                  }}
                >
                  <FolderPlus />
                  新建分组
                </button>
                {!menuCard && group.startsWith("group:") && (
                  <button
                    role="menuitem"
                    onClick={() =>
                      void mutateGroup({
                        op: "remove_from_group",
                        group_id: group.slice(6),
                        entry_ids: menu.ids,
                      })
                    }
                  >
                    <Minus />
                    从当前分组移出
                  </button>
                )}
              </div>
            )}
          </div>
        )}
        {editor?.remove && (
          <div
            className="clipboard-popover-bg clipboard-dim"
            onMouseDown={(e) => {
              if (e.target === e.currentTarget && !saving) setEditor(null);
            }}
          >
            <form
              className="clipboard-group-editor"
              role="dialog"
              onSubmit={(e) => {
                e.preventDefault();
                if (editor.id)
                  void mutateGroup({ op: "delete_group", group_id: editor.id });
              }}
            >
              <strong>删除分组？</strong>
              <p>仅移除「{editor.name}」分组，保留历史记录。</p>
              <div>
                <button type="button" onClick={() => setEditor(null)}>
                  取消
                </button>
                <button disabled={saving || !editor.name.trim()} type="submit">
                  确认删除
                </button>
              </div>
            </form>
          </div>
        )}
        {statusLine ? (
          <p className="clipboard-status-error" role="alert">
            {statusLine}
            {statusLine === "已删除记录" && (
              <button onClick={undoDelete}>撤销</button>
            )}
          </p>
        ) : null}
      </section>

      {cleanupOpen && (
        <QuickCleanupDialog
          onClose={() => setCleanupOpen(false)}
          onDone={(count) => {
            setCleanupOpen(false);
            setStatusLine(`已删除 ${count} 条记录`);
            reload();
          }}
        />
      )}
      {previewState ? (
        <PreviewOverlay
          card={previewState.card}
          showSource={prefs?.show_source !== false}
          preview={previewState.data}
          onClose={() => setPreviewState(null)}
          onPaste={() => void onPaste(false)}
          onToggleFavorite={() => void toggleFavorite()}
        />
      ) : null}
    </div>
  );
}
