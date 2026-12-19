import { commands } from "@/lib/bindings";
import type {
  ClipboardSettings,
  ClipboardSettingsPatch,
  ClipboardStatus,
  HistoryPage,
  HistoryPageQuery,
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

export async function fetchClipboardSettings(): Promise<ClipboardSettings> {
  return unwrap(await commands.clipboardSettingsRead());
}

export async function applyClipboardSettings(
  patch: ClipboardPatch,
): Promise<ClipboardSettings> {
  return unwrap(
    await commands.clipboardSettingsApply(patch as ClipboardSettingsPatch),
  );
}

export async function fetchHistoryPage(
  query: HistoryPageQuery,
): Promise<HistoryPage> {
  return unwrap(await commands.clipboardHistoryPage(query));
}

export async function performClipboard(
  request: PerformRequest,
): Promise<PerformResult> {
  return unwrap(await commands.clipboardPerform(request));
}

export async function fetchStorageStats(): Promise<StorageStats> {
  return unwrap(await commands.clipboardStorageStats());
}

export async function openClipboardSettings(): Promise<void> {
  unwrap(await commands.clipboardOpenSettings());
}