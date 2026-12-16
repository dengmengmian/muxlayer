import { useEffect, useState } from "react";
import { create } from "zustand";

const STORAGE_KEY = "agentgate_sidebar_collapsed";
export const NARROW_QUERY = "(max-width: 1000px)";

interface SidebarState {
  /// 没手动选过时为 null，按窗口宽度决定。
  choice: string | null;
  setChoice: (next: "0" | "1") => void;
}

export const useSidebar = create<SidebarState>()((set) => ({
  choice:
    typeof localStorage === "undefined"
      ? null
      : localStorage.getItem(STORAGE_KEY),
  setChoice: (next) => {
    localStorage.setItem(STORAGE_KEY, next);
    set({ choice: next });
  },
}));

export function useNarrowWindow(): boolean {
  const [narrow, setNarrow] = useState(
    () => window.matchMedia?.(NARROW_QUERY).matches ?? false
  );
  useEffect(() => {
    const query = window.matchMedia?.(NARROW_QUERY);
    if (!query) return;
    const onChange = () => setNarrow(query.matches);
    query.addEventListener("change", onChange);
    return () => query.removeEventListener("change", onChange);
  }, []);
  return narrow;
}

/// 侧栏是否收成图标条：手动选择优先，没选过看窗口宽度。
export function useSidebarCompact(): boolean {
  const choice = useSidebar((state) => state.choice);
  const narrow = useNarrowWindow();
  return choice === null ? narrow : choice === "1";
}
