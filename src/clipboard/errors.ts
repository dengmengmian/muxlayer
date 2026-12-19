/** Tauri invoke 抛出的 AppError 是普通对象，不是 Error 实例。 */
export function formatInvokeError(e: unknown): string {
  if (e && typeof e === "object" && "message" in e) {
    const o = e as { message?: string; detail?: string; code?: string };
    const parts = [o.message, o.detail].filter(
      (s): s is string => typeof s === "string" && s.length > 0
    );
    if (parts.length > 0) return parts.join(" — ");
    if (o.code) return o.code;
  }
  if (e instanceof Error) return e.message;
  if (typeof e === "string") return e;
  return "操作失败";
}
