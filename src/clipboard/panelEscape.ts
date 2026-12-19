/** Esc 分层退出（ui.md）；窗口失焦时不处理，避免误伤系统设置等前台应用。 */
export type EscapeAction =
  | "ignore"
  | "close-preview"
  | "leave-search"
  | "clear-selection"
  | "clear-search"
  | "hide-panel";

export function escapeActionForPanel(input: {
  windowFocused: boolean;
  previewOpen: boolean;
  searchFocused: boolean;
  pickedCount: number;
  search: string;
}): EscapeAction {
  if (!input.windowFocused) return "ignore";
  if (input.previewOpen) return "close-preview";
  if (input.searchFocused) return "leave-search";
  if (input.pickedCount > 0) return "clear-selection";
  if (input.search.trim().length > 0) return "clear-search";
  return "hide-panel";
}
