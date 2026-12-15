export type AppTheme = "light" | "dark";
/// 用户的选择；"system" 表示跟随操作系统。
export type ThemePreference = AppTheme | "system";

const STORAGE_KEY = "agentgate_theme";
const CHANGED_EVENT = "agentgate-theme-changed";
const LEGACY_DARK_THEMES = new Set(["dark", "slate", "forest", "violet"]);

/// 旧版本存过的配色名归并到深浅两种；从没选过的新用户跟随系统。
export function normalizeTheme(stored: string | null): ThemePreference {
  if (stored === null || stored === "system") return "system";
  return LEGACY_DARK_THEMES.has(stored) ? "dark" : "light";
}

export function readStoredTheme(
  storage: Storage = localStorage
): ThemePreference {
  const stored = storage.getItem(STORAGE_KEY);
  const normalized = normalizeTheme(stored);
  if (stored !== null && stored !== normalized) {
    storage.setItem(STORAGE_KEY, normalized);
  }
  return normalized;
}

function systemQuery(): MediaQueryList | null {
  return typeof window.matchMedia === "function"
    ? window.matchMedia("(prefers-color-scheme: dark)")
    : null;
}

export function resolveTheme(preference: ThemePreference): AppTheme {
  if (preference !== "system") return preference;
  return systemQuery()?.matches ? "dark" : "light";
}

export function applyStoredTheme(
  root: HTMLElement = document.documentElement,
  storage: Storage = localStorage
): AppTheme {
  const theme = resolveTheme(readStoredTheme(storage));
  root.setAttribute("data-theme", theme);
  return theme;
}

export function setThemePreference(preference: ThemePreference) {
  localStorage.setItem(STORAGE_KEY, preference);
  applyStoredTheme();
  window.dispatchEvent(new Event(CHANGED_EVENT));
}

/// 系统切换深浅色时，选了「跟随系统」的窗口要立刻跟上。
export function watchSystemTheme(): () => void {
  const query = systemQuery();
  if (!query) return () => {};
  const onChange = () => applyStoredTheme();
  query.addEventListener("change", onChange);
  return () => query.removeEventListener("change", onChange);
}
