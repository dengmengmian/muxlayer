import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { useI18n } from "@/lib/i18n";

/// 2026-12-15T09:30:00 → 2026-12-15-0930，用在导出文件名里。按本机时间。
export function fileStamp(date = new Date()): string {
  const two = (value: number) => String(value).padStart(2, "0");
  const day = `${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())}`;
  return `${day}-${two(date.getHours())}${two(date.getMinutes())}`;
}

/// 存文件、打开位置、复制，以及它们的结果提示。
export function useFiles() {
  const { t } = useI18n();

  const reveal = async (path: string) => {
    try {
      await revealItemInDir(path);
    } catch {
      toast("error", t("file.reveal_failed"));
    }
  };

  /// 失败时抛出，由调用方在原地显示原因。
  const save = async (fileName: string, content: string) => {
    const path = await api.saveExportFile(fileName, content);
    toast("success", t("file.saved", { path }), {
      action: { label: t("file.reveal"), onClick: () => void reveal(path) },
    });
    return path;
  };

  const copy = async (text: string) => {
    try {
      await writeText(text);
      toast("success", t("copy.done"));
    } catch {
      toast("error", t("copy.failed"));
    }
  };

  return { reveal, save, copy };
}
