import { commands } from "@/lib/bindings";
import type {
  CleanupPreview,
  CleanupPreviewRequest,
  CleanupScope,
  ClipboardGroupView,
  ClipboardSettings,
  ClipboardSettingsPatch,
  ClipboardStatus,
  HistoryPage,
  HistoryPageQuery,
  HistoryPreview,
  HistoryPreviewQuery,
  MutateOp,
  MutateRequest,
  MutateResult,
  PanelChrome,
  PerformRequest,
  PerformResult,
  Result,
  StorageStats,
} from "@/lib/bindings";

function unwrap<T>(result: Result<T, unknown>): T {
  if (result.status === "ok") return result.data;
  throw result.error;
}

export type ClipboardPatch = Partial<ClipboardSettingsPatch>;

export async function fetchClipboardStatus(): Promise<ClipboardStatus> {
  return unwrap(await commands.clipboardStatus());
}

export async function setClipboardEnabled(enabled: boolean): Promise<boolean> {
  return unwrap(await commands.clipboardSetEnabled(enabled));
}

export async function fetchIgnoredAppIcons() {
  return unwrap(await commands.clipboardIgnoredAppIcons());
}

export async function fetchSourceIcons(names: string[]) {
  return unwrap(await commands.clipboardSourceIcons(names));
}

export async function pickIgnoredApplication() {
  return unwrap(await commands.clipboardPickApplication());
}

export async function fetchClipboardSettings(): Promise<ClipboardSettings> {
  return unwrap(await commands.clipboardSettingsRead());
}

export async function applyClipboardSettings(
  patch: ClipboardPatch
): Promise<ClipboardSettings> {
  return unwrap(
    await commands.clipboardSettingsApply(patch as ClipboardSettingsPatch)
  );
}

export async function fetchHistoryPage(
  query: HistoryPageQuery
): Promise<HistoryPage> {
  return unwrap(await commands.clipboardHistoryPage(query));
}

export async function performClipboard(
  request: PerformRequest
): Promise<PerformResult> {
  return unwrap(await commands.clipboardPerform(request));
}

export async function fetchStorageStats(): Promise<StorageStats> {
  return unwrap(await commands.clipboardStorageStats());
}

export async function openClipboardSettings(): Promise<void> {
  unwrap(await commands.clipboardOpenSettings());
}

export async function fetchPanelChrome(preview?: {
  card_size: number;
  card_width: number;
  card_height: number;
}): Promise<PanelChrome> {
  return unwrap(
    await commands.clipboardPanelChrome(
      preview ? { visible_items: null, ...preview } : null
    )
  );
}

export async function syncPanelGeometry(
  visibleItems: number,
  previewHeight: number | null = null
): Promise<void> {
  unwrap(
    await commands.clipboardSyncPanelGeometry(visibleItems, previewHeight)
  );
}

export async function fetchHistoryPreview(
  query: HistoryPreviewQuery
): Promise<HistoryPreview> {
  return unwrap(await commands.clipboardHistoryPreview(query));
}

export async function fetchClipboardGroups(): Promise<ClipboardGroupView[]> {
  return unwrap(await commands.clipboardGroupsList());
}

export async function mutateClipboard(
  body: MutateOp,
  expectedHistoryRevision?: string
): Promise<MutateResult> {
  const request: MutateRequest = {
    expected_history_revision: expectedHistoryRevision ?? null,
    body,
  };
  return unwrap(await commands.clipboardMutate(request));
}

export async function previewClipboardCleanup(
  scope: CleanupScope,
  includeFavorites: boolean
): Promise<CleanupPreview> {
  const request: CleanupPreviewRequest = {
    scope,
    include_favorites: includeFavorites,
  };
  return unwrap(await commands.clipboardCleanupPreview(request));
}

export async function confirmClipboardCleanup(
  token: string
): Promise<MutateResult> {
  return unwrap(await commands.clipboardCleanupConfirm({ token }));
}

export async function requestPasteAccessibility(): Promise<boolean> {
  return unwrap(await commands.clipboardRequestPasteAccessibility());
}

export async function openAccessibilitySettings(): Promise<void> {
  unwrap(await commands.clipboardOpenAccessibilitySettings());
}

export async function resetClipboardHistory(): Promise<void> {
  unwrap(await commands.clipboardResetHistory());
}
