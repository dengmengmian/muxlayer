import { WorktreesPanel } from "./WorktreesPanel";
import { CleanupLayout } from "./CleanupLayout";
import { DevCleanupPage } from "./DevCleanupPage";
import { RustArtifactsPage } from "./RustArtifactsPage";
import { DiskBasicPage } from "./DiskBasicPage";
import { HistoryPage } from "./HistoryPage";
import { SettingsPage } from "./SettingsPage";
import { OverviewPage } from "./OverviewPage";
import { SmartCleanupPage } from "./SmartCleanupPage";
import { AppsPage } from "./AppsPage";
import { LeftoversPage } from "./LeftoversPage";
import { StartupPage } from "./StartupPage";
import { DiskAnalysisPage } from "./DiskAnalysisPage";
import { LargeFilesPage } from "./LargeFilesPage";
import { DuplicatesPage } from "./DuplicatesPage";
import { QuarantinePage } from "./QuarantinePage";
import { GlobalCandidatesPage } from "./GlobalCandidatesPage";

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
  OverviewPage,
  SmartCleanupPage,
  AppsPage,
  LeftoversPage,
  StartupPage,
  DiskAnalysisPage,
  LargeFilesPage,
  DuplicatesPage,
  QuarantinePage,
  GlobalCandidatesPage,
};
