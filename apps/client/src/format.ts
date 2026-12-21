import type { Dict } from "./copy";
import { isMeshError, isSshError } from "./api";

export function formatBytes(value: number): string {
  if (!Number.isFinite(value) || value < 0) return "—";
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KiB`;
  if (value < 1024 * 1024 * 1024) return `${(value / (1024 * 1024)).toFixed(1)} MiB`;
  return `${(value / (1024 * 1024 * 1024)).toFixed(2)} GiB`;
}

export function formatTime(ms?: number | null): string {
  if (!ms) return "—";
  return new Date(ms).toLocaleString();
}

export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "—";
  const seconds = Math.floor(ms / 1000);
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ${seconds % 60}s`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ${minutes % 60}m`;
  return `${Math.floor(hours / 24)}d ${hours % 24}h`;
}

export function errorText(error: unknown, copy: Dict): string {
  if (isSshError(error)) {
    const base = copy.errors.sshKinds[error.kind] ?? error.message;
    return error.message && error.message !== base ? `${base}：${error.message}` : base;
  }
  if (isMeshError(error)) {
    // A mapped product message is the whole user-facing answer. The backend
    // context is diagnostic English and must not leak into the primary flow.
    if (error.code === 4111 && /HTTP 404\b/.test(error.context ?? "")) {
      return copy.errors.controllerTooOld;
    }
    const base = copy.errors.meshCodes[error.code];
    if (base) return base;
    return error.context
      ? `${copy.errors.code} ${error.code}（${error.context}）`
      : `${copy.errors.code} ${error.code}`;
  }
  if (typeof error === "string") return error;
  return copy.common.error;
}

export function shortId(value: string, length = 12): string {
  return value.length > length ? `${value.slice(0, length)}…` : value;
}

export function sameId(left: string, right: string | null | undefined): boolean {
  return right !== null && right !== undefined && left.toLowerCase() === right.toLowerCase();
}
