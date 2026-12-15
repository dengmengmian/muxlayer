import { useI18n } from "@/lib/i18n";
import type { Place } from "./model";

/// 「Codex」「Claude Code（仅项目 /a/b）」。
export function usePlaceText() {
  const { t } = useI18n();
  return (place: Place) =>
    place.projectPath
      ? `${place.clientName} · ${t("mcp.project_scope", { path: place.projectPath })}`
      : place.clientName;
}
