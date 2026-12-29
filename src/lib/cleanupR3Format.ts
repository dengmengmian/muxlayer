// Shared label maps for R3–R6 cleanup views (i18n keys + tone helpers).

import type { Tone } from "@/components/ui";

export function riskTone(risk: string): Tone {
  switch (risk) {
    case "low":
      return "live";
    case "medium":
      return "warn";
    case "high":
      return "bad";
    default:
      return "neutral";
  }
}

export function outcomeStatusTone(status: string): Tone {
  switch (status.toLowerCase()) {
    case "completed":
      return "live";
    case "partially_completed":
    case "skipped":
    case "blocked":
      return "warn";
    case "failed":
    case "interrupted":
      return "bad";
    case "cancelled":
      return "wait";
    default:
      return "neutral";
  }
}

export function historyKindKey(kind: string): string {
  switch (kind) {
    case "smart":
      return "cleanup.r3.source.smart";
    case "app_uninstall":
      return "cleanup.r3.source.appUninstall";
    case "app_related_files":
      return "cleanup.r3.source.appRelated";
    case "leftovers":
      return "cleanup.r3.source.leftovers";
    case "large_files":
      return "cleanup.r3.source.largeFiles";
    case "duplicates":
      return "cleanup.r3.source.duplicates";
    case "quarantine_purge":
      return "cleanup.r3.source.quarantinePurge";
    case "trash_purge":
      return "cleanup.r3.source.trashPurge";
    case "restore":
      return "cleanup.r3.source.restore";
    case "rust_incremental":
    case "rust_build":
      return "cleanup.history.kind.dev";
    case "mixed_cleanup":
    case "ecosystem_cleanup":
      return "cleanup.history.kind.ecosystem";
    case "worktree_remove":
      return "cleanup.history.kind.worktreeRemove";
    case "worktree_prune":
      return "cleanup.history.kind.worktreePrune";
    default:
      return "cleanup.history.kind.other";
  }
}

export function sourceKey(source: string): string {
  return historyKindKey(source);
}

export function smartCategoryKey(category: string): string {
  return `cleanup.smart.cat.${category}`;
}

export function appCategoryKey(category: string): string {
  return `cleanup.apps.cat.${category}`;
}

export function evidenceKey(evidence: string): string {
  return `cleanup.apps.evidence.${evidence}`;
}

export function appBlockedKey(reason: string): string {
  return `cleanup.apps.blocked.${reason}`;
}

export function associatedReasonKey(reason: string): string {
  return `cleanup.apps.reason.${reason}`;
}

export function blockedReasonKey(reason: string): string {
  return `cleanup.r3.blocked.${reason}`;
}

export function startupKindKey(kind: string): string {
  return `cleanup.startup.kind.${kind}`;
}

export function startupStateKey(state: string): string {
  return `cleanup.startup.state.${state}`;
}

export function startupAttentionKey(reason: string): string {
  return `cleanup.startup.attention.${reason}`;
}

export function capabilityStatusKey(status: string): string {
  return `cleanup.startup.capStatus.${status}`;
}

export function quarantineStateKey(state: string): string {
  return `cleanup.quarantine.state.${state}`;
}

export function fileTypeKey(type: string): string {
  return `cleanup.large.type.${type}`;
}

export function tagKey(tag: string): string {
  return `cleanup.r3.tag.${tag}`;
}

export function largeTagKey(tag: string): string {
  return `cleanup.large.tag.${tag}`;
}

export function appSourceKey(source: string): string {
  return `cleanup.apps.source.${source}`;
}

export function officialReasonKey(reason: string): string {
  return `cleanup.apps.official.${reason}`;
}

export function folderName(path: string): string {
  if (!path) return path;
  const parts = path.split("/").filter(Boolean);
  return parts.length ? parts[parts.length - 1] : path;
}
