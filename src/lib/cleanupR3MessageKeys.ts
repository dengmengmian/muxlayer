// Dynamic i18n keys produced by backend rule definitions (rendered via
// variable keys). Kept here as literals so the i18n coverage test can verify
// every dynamic key has zh/en translations.
export const SMART_REASON_MESSAGE_KEYS = [
  "cleanup.smart.why.appCache",
  "cleanup.smart.why.genericCache",
  "cleanup.smart.why.appLogs",
  "cleanup.smart.why.crashReports",
  "cleanup.smart.why.tempFiles",
  "cleanup.smart.why.tempDirs",
  "cleanup.smart.why.browserCache",
  "cleanup.smart.why.installers",
  "cleanup.smart.why.leftovers",
] as const;

export const SMART_IMPACT_MESSAGE_KEYS = [
  "cleanup.smart.impact.appCache",
  "cleanup.smart.impact.genericCache",
  "cleanup.smart.impact.appLogs",
  "cleanup.smart.impact.crashReports",
  "cleanup.smart.impact.tempFiles",
  "cleanup.smart.impact.tempDirs",
  "cleanup.smart.impact.browserCache",
  "cleanup.smart.impact.installers",
  "cleanup.smart.impact.leftovers",
] as const;

export const STARTUP_CAPABILITY_MESSAGE_KEYS = [
  "cleanup.startup.cap.view",
  "cleanup.startup.cap.reveal",
  "cleanup.startup.cap.loginItemSettings",
  "cleanup.startup.cap.toggleLoginItem",
  "cleanup.startup.cap.toggleUserAgent",
  "cleanup.startup.cap.removeAgentPlist",
  "cleanup.startup.cap.globalDaemon",
  "cleanup.startup.cap.privilegedHelper",
  "cleanup.startup.cap.systemExtension",
] as const;
