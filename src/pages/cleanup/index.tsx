import { WorktreesPanel } from "./WorktreesPanel";
import { CleanupLayout } from "./CleanupLayout";
import { DevCleanupPage } from "./DevCleanupPage";
import { RustArtifactsPage } from "./RustArtifactsPage";
import { DiskBasicPage } from "./DiskBasicPage";
import { HistoryPage } from "./HistoryPage";
import { SettingsPage } from "./SettingsPage";

export function WorktreesPage() {
  return <WorktreesPanel />;
}

export {
  CleanupLayout,
  DevCleanupPage,
  RustArtifactsPage,
  DiskBasicPage,
  HistoryPage,
  SettingsPage,
};
