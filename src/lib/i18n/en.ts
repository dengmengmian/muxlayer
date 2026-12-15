// English UI strings. zh.ts must define exactly the same keys
// (enforced by its type and by i18n.test.tsx).
export const en = {
  "common.copy": "Copy",
  "common.copied": "Copied",
  "update.available": "New version available",
  "update.downloading": "Downloading...",
  "update.installing": "Installing...",
  "update.now": "Update",
  "update.later": "Later",
  "update.install_failed": "Failed to install update",
  "update.relaunching": "Installed. Relaunching...",
  "error_boundary.title": "This page failed to render",
  "error_boundary.back": "Back to overview",
  "error_boundary.retry": "Retry",
  "common.dismiss": "Dismiss",
};

export type TranslationKey = keyof typeof en;
