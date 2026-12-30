export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  if (unit === 0) return `${Math.round(value)} B`;
  const digits = value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${value.toFixed(digits)} ${units[unit]}`;
}

export function formatDateTime(
  ms: number | null | undefined,
  locale: string
): string {
  if (!ms) return "—";
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  return new Intl.DateTimeFormat(locale === "zh" ? "zh-CN" : "en-US", {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  }).format(date);
}

export function formatIso(
  iso: string | null | undefined,
  locale: string
): string {
  if (!iso) return "—";
  const ms = Date.parse(iso);
  return formatDateTime(Number.isNaN(ms) ? null : ms, locale);
}

/// Relies on mtime evidence only; returns null when there is no reliable
/// activity evidence (callers display "未知" / "Unknown").
export function relativeTime(
  ms: number | null | undefined,
  locale: string
): string | null {
  if (!ms) return null;
  const now = Date.now();
  const diff = Math.max(0, now - ms);
  const day = 86_400_000;
  if (diff < day) return locale === "zh" ? "今天" : "Today";
  if (diff < 2 * day) return locale === "zh" ? "昨天" : "Yesterday";
  if (diff < 30 * day) {
    const days = Math.floor(diff / day);
    return locale === "zh" ? `${days} 天前` : `${days} days ago`;
  }
  if (diff < 365 * day) {
    const months = Math.floor(diff / (30 * day));
    return locale === "zh" ? `${months} 个月前` : `${months} months ago`;
  }
  const years = Math.floor(diff / (365 * day));
  return locale === "zh" ? `${years} 年前` : `${years} years ago`;
}

export function formatElapsed(ms: number): string {
  if (ms < 1000) return `${Math.max(0, Math.round(ms))} ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(1)} s`;
  const minutes = Math.floor(seconds / 60);
  const rest = Math.round(seconds % 60);
  return `${minutes}m ${rest}s`;
}

/// Human-readable, localized refresh scope label ("project:<name>" etc.).
export function refreshScopeLabel(
  scope: string | null | undefined,
  locale: string
): string {
  if (!scope) return "—";
  if (scope.startsWith("project:")) {
    const name = scope.slice("project:".length);
    return locale === "zh" ? `项目：${name}` : `Project: ${name}`;
  }
  if (scope === "repository") return locale === "zh" ? "仓库" : "Repository";
  if (scope === "root") return locale === "zh" ? "开发目录" : "Dev root";
  if (scope === "global-caches")
    return locale === "zh" ? "全局缓存" : "Global caches";
  return scope;
}

/// Backend reason codes that can appear on plan items / history outcomes.
export const CLEANUP_REASON_CODES = [
  "COMPLETED",
  "ASSET_CLEANED",
  "WORKTREE_REMOVED",
  "WORKTREE_PRUNED",
  "CANCELLED",
  "DIR_CHANGED",
  "BUILD_IN_PROGRESS",
  "BUILD_STATE_UNKNOWN",
  "PROTECTED",
  "PERMISSION_DENIED",
  "PATH_NOT_ALLOWED",
  "INTERRUPTED",
  "DIRTY",
  "UNTRACKED",
  "IGNORED_PRESENT",
  "IGNORED_PROTECTED",
  "IGNORED_UNKNOWN",
  "ACTIVE_TASK",
  "ACTIVE_UNKNOWN",
  "SUSPECT_INTEGRATION",
  "UNMERGED",
  "INTEGRATION_UNKNOWN",
  "BASE_UNKNOWN",
  "HEAD_UNKNOWN",
  "GIT_STATUS_UNKNOWN",
  "COVERED_BY_PARENT",
  "COMMAND_NOT_ALLOWED",
  "COMMAND_FAILED",
  "TIMEOUT",
  "CANCELLED_UNCERTAIN",
  "GIT_REMOVE_FAILED",
  "GIT_PRUNE_FAILED",
  "VERIFY_FAILED",
  "BRANCH_CHANGED",
  "MOUNT_UNAVAILABLE",
  "PATH_STILL_EXISTS",
  "PARENT_UNAVAILABLE",
  "NOT_PRUNABLE",
  "FAILED",
  "INTERNAL",
  "UNSUPPORTED_PLATFORM",
  "PRUNE_REQUIRES_REPO_SELECTION",
  "INVALID_INPUT",
] as const;

/// Error codes produced by cleanup commands / shared app errors.
export const CLEANUP_ERROR_CODES = [
  "EMPTY_SELECTION",
  "CLEANUP_PLAN_INVALID_ITEM",
  "PLAN_EXPIRED",
  "PLAN_ALREADY_EXECUTED",
  "CLEANUP_PLAN_ALREADY_STARTED",
  "SCAN_CANCELLED",
  "CLEANUP_SCAN_IN_PROGRESS",
  "PROTECTED",
  "BUILD_IN_PROGRESS",
  "BUILD_STATE_UNKNOWN",
  "DIR_CHANGED",
  "PERMISSION_DENIED",
  "NOT_FOUND",
  "INVALID_INPUT",
  "INTERNAL",
  "PATH_NOT_ALLOWED",
  "MIXED_HIGH_RISK_PLAN",
  "MIXED_WORKTREE_ACTIONS",
  "PRUNE_REQUIRES_REPO_SELECTION",
  "DIRTY",
  "UNTRACKED",
  "IGNORED_PRESENT",
  "IGNORED_PROTECTED",
  "IGNORED_UNKNOWN",
  "ACTIVE_TASK",
  "ACTIVE_UNKNOWN",
  "SUSPECT_INTEGRATION",
  "UNMERGED",
  "INTEGRATION_UNKNOWN",
  "BASE_UNKNOWN",
  "HEAD_UNKNOWN",
  "GIT_STATUS_UNKNOWN",
  "COVERED_BY_PARENT",
  "COMMAND_NOT_ALLOWED",
  "COMMAND_FAILED",
  "GIT_REMOVE_FAILED",
  "GIT_PRUNE_FAILED",
  "TIMEOUT",
  "VERIFY_FAILED",
  "MOUNT_UNAVAILABLE",
  "PATH_STILL_EXISTS",
  "PARENT_UNAVAILABLE",
  "NOT_PRUNABLE",
  "BRANCH_CHANGED",
  "CANCELLED_UNCERTAIN",
  "FAILED",
  "INTERNAL_ERROR",
  "DATABASE_ERROR",
  "UNSUPPORTED_PLATFORM",
  "PAYLOAD_INVALID",
  "VALIDATION_ERROR",
  "NETWORK_ERROR",
  "UNKNOWN",
] as const;

export function projectKindLabel(kind: string, locale = "en"): string {
  switch (kind) {
    case "rust":
      return "Rust";
    case "node":
      return "Node";
    case "go":
      return "Go";
    case "python":
      return "Python";
    case "swift":
      return "Swift";
    case "git":
      return "Git";
    default:
      return locale === "zh" ? "其他" : "Other";
  }
}

function normalizeStatus(status: string): string {
  return status.replace(/([a-z])([A-Z])/g, "$1_$2").toLowerCase();
}

export function outcomeLabelKey(status: string): string {
  switch (normalizeStatus(status)) {
    case "completed":
      return "cleanup.outcome.completed";
    case "partially_completed":
      return "cleanup.outcome.partially_completed";
    case "skipped":
      return "cleanup.outcome.skipped";
    case "blocked":
      return "cleanup.outcome.blocked";
    case "failed":
      return "cleanup.outcome.failed";
    case "cancelled":
      return "cleanup.outcome.cancelled";
    case "interrupted":
      return "cleanup.outcome.interrupted";
    case "pending":
      return "cleanup.outcome.pending";
    case "running":
      return "cleanup.outcome.running";
    default:
      return "cleanup.outcome.unknown";
  }
}

export function outcomeTone(
  status: string
): "live" | "warn" | "bad" | "wait" | "neutral" {
  switch (normalizeStatus(status)) {
    case "completed":
      return "live";
    case "partially_completed":
    case "skipped":
    case "blocked":
    case "pending":
      return "warn";
    case "failed":
      return "bad";
    case "cancelled":
    case "interrupted":
      return "wait";
    default:
      return "neutral";
  }
}

/// History rows whose plan status is PartiallyCompleted but nothing was
/// completed (only skipped/blocked) are shown as "Skipped — nothing deleted".
export function historyDisplayStatus(
  status: string,
  itemsCompleted: number,
  itemsSkipped: number,
  itemsFailed = 0
): { key: string; tone: "live" | "warn" | "bad" | "wait" | "neutral" } {
  const normalized = normalizeStatus(status);
  if (
    normalized === "partially_completed" &&
    itemsCompleted === 0 &&
    itemsSkipped > 0 &&
    itemsFailed === 0
  ) {
    return { key: "cleanup.status.skipped", tone: "warn" };
  }
  return { key: historyStatusKey(status), tone: historyStatusTone(status) };
}
export function rowStatusLabelKey(status: string): string {
  switch (status) {
    case "cleanable":
      return "cleanup.rust.status.cleanable";
    case "stat":
      return "cleanup.rust.status.stat";
    case "protected":
      return "cleanup.rust.status.protected";
    case "blocked":
      return "cleanup.rust.status.blocked";
    default:
      return "cleanup.rust.status.unknown";
  }
}

export function historyStatusKey(status: string): string {
  const normalized = status.replace(/([a-z])([A-Z])/g, "$1_$2").toLowerCase();
  switch (normalized) {
    case "completed":
    case "partially_completed":
    case "cancelled":
    case "failed":
    case "running":
    case "pending":
    case "expired":
    case "recovery_required":
      return `cleanup.status.${normalized}`;
    default:
      return "cleanup.status.failed";
  }
}

export function historyStatusTone(
  status: string
): "live" | "warn" | "bad" | "wait" | "neutral" {
  const key = historyStatusKey(status);
  switch (key) {
    case "cleanup.status.completed":
      return "live";
    case "cleanup.status.partially_completed":
      return "warn";
    case "cleanup.status.failed":
      return "bad";
    case "cleanup.status.cancelled":
    case "cleanup.status.recovery_required":
      return "wait";
    default:
      return "neutral";
  }
}

/// Localize known backend reason strings for the English UI. The backend
/// remains authoritative; unknown strings fall through unchanged.
export function localizeBackendText(text: string, locale: string): string {
  if (locale === "zh" || !text) return text;
  let s = text;
  const exact: Record<string, string> = {
    清空隔离区: "Empty quarantine",
    "刷新已取消，已保留原有结果": "Refresh cancelled; previous results kept",
    "刷新已取消，已保留原有快照": "Refresh cancelled; previous snapshot kept",
    "刷新正在进行中，请稍候": "A refresh is already running; please wait",
    "扫描快照刷新正在进行中，请稍候":
      "Snapshot refresh is already running; please wait",
    "快照已被更新，请重试": "The snapshot changed; please retry",
    "快照已被其他扫描或刷新更新，请重试":
      "The snapshot was updated by another scan or refresh; please retry",
    "扫描快照已过期，请重新扫描": "Snapshot expired; rescan first",
    "尚无可用扫描快照，请先完成一次磁盘分析":
      "No scan snapshot yet; run disk analysis first",
    大文件排除规则: "Large-file exclusion",
    扫描排除: "Scan exclusion",
    "这些路径是同一文件的硬链接，不是重复副本；清理任一路径不会释放空间":
      "These paths are hard links to the same file, not duplicate copies; removing one path does not free space",
    "匹配文件数量超过上限，结果已截断；请提高最小大小或缩小范围":
      "Matched file count exceeds the limit; results were truncated. Raise the minimum size or narrow the scope",
    "重复文件分组数量超过上限，结果已截断；请缩小扫描范围":
      "Duplicate group count exceeds the limit; results were truncated. Narrow the scope",
    "云端占位文件（未下载）": "Cloud placeholder (not downloaded)",
    数据库文件: "Database file",
    "虚拟机/磁盘镜像": "Virtual machine / disk image",
    "云端占位/同步目录": "Cloud / sync directory",
    应用数据目录: "Application data directory",
    用户保护的应用: "User-protected app",
    扫描目录必须是绝对路径: "Scan directory must be an absolute path",
    "不能扫描整个磁盘根目录，请选择具体目录":
      "Cannot scan the entire disk root; choose a folder instead",
    扫描范围必须是目录: "Scan scope must be a directory",
    "重复文件扫描不包含 ~/Library 内部（应用数据与浏览器资料）":
      "Duplicate scanning does not include ~/Library (app data and browser profiles)",
    "路径包含无法可靠表示的字符，已拒绝清理操作":
      "Path contains characters that cannot be represented reliably; cleanup refused",
    "文件已移到隔离区，但隔离记录状态写入失败，需重启对账":
      "File moved to quarantine, but the quarantine record could not be updated; restart to reconcile",
    "保护规则不可用，已中止": "Protection rules unavailable; aborted",
    扫描范围为空或不可访问: "Scan scope is empty or inaccessible",
    所选磁盘当前不可用或不可访问:
      "Selected volume is unavailable or inaccessible",
    请选择至少一个磁盘: "Select at least one volume",
    请选择至少一个目录: "Select at least one folder",
    智能清理: "Smart cleanup",
    清理已卸载应用残留: "Clean up uninstalled app leftovers",
    大文件移入隔离区: "Move large files to quarantine",
    重复文件副本移入隔离区: "Move duplicate copies to quarantine",
    "所选内容将移入 MuxLayer 隔离区（同卷移动，不会立即释放空间），未清空前可恢复":
      "Selected items will be moved into the MuxLayer quarantine (same-volume move, no space freed until permanently deleted); recoverable until emptied",
    "未选中的个人数据、偏好与共享容器将保留；系统级路径与钥匙串永不处理":
      "Unselected personal data, preferences and shared containers are kept; system paths and keychains are never touched",
    "该应用包含特殊后台组件；即使清理相关文件，仍需使用官方卸载流程移除应用本体":
      "This app includes special background components; even after cleaning related files, remove the app bundle with its official uninstaller",
    "未找到对应已安装应用；可能来自已卸载、被移动或位于未挂载卷的应用":
      "No matching installed app found; it may come from an uninstalled, moved or unmounted app",
    "未找到对应已安装应用；可能包含用户配置":
      "No matching installed app found; it may contain user configuration",
    未找到对应已安装应用: "No matching installed app found",
    "启动配置文件存在不代表服务已加载或正在运行；状态来自 launchctl 只读查询":
      "A launch configuration file does not mean the service is loaded or running; status comes from read-only launchctl queries",
    "MuxLayer 不通过删除 plist 来禁用服务；请在应用内或系统设置中处理":
      "MuxLayer does not disable services by deleting plists; manage them in-app or in System Settings",
    "Apple 系统组件，仅只读展示": "Apple system component, shown read-only",
    "系统级配置需要管理员权限；请使用应用官方卸载器或系统设置处理":
      "System-level configuration needs administrator permission; use the app's official uninstaller or System Settings",
    "特权 Helper 通常由应用自身安装/卸载；请使用应用官方卸载器":
      "Privileged helpers are usually installed/removed by the app itself; use the app's official uninstaller",
    "由应用随包提供的辅助组件；删除应用不代表服务已卸载，请使用官方卸载流程":
      "Helper component bundled with the app; deleting the app does not uninstall the service; use the official uninstall flow",
    "系统登录项由 macOS Background Task Management 管理；请在 系统设置 › 通用 › 登录项与扩展 中开关":
      "Login items are managed by macOS Background Task Management; toggle them in System Settings › General › Login Items & Extensions",
    "系统登录项需在 系统设置 › 通用 › 登录项与扩展 中查看；MuxLayer 不会以管理员权限读取登录项数据库":
      "Login items are viewed in System Settings › General › Login Items & Extensions; MuxLayer does not read the login-items database with administrator privileges",
    "残留项未找到对应已安装应用，但可能来自未挂载卷或被移动的应用；全部默认不选中，需逐项确认":
      "No installed app matches these leftovers; they may belong to an unmounted or moved app. All are unselected by default and require per-item confirmation",
    "所选内容将移入隔离区（可恢复，不立即释放空间）；共享容器与系统级配置永不处理":
      "Selected items will be moved to quarantine (recoverable, no immediate space gain); shared containers and system-level configuration are never touched",
    "智能清理项将移入 MuxLayer 隔离区（不会立即释放空间），可在隔离区恢复":
      "Smart cleanup items will be moved into MuxLayer quarantine (no immediate space gain) and can be restored from there",
    "默认仅勾选低风险且归属明确的可重建缓存；日志、临时文件、安装包、残留需逐项确认":
      "Only low-risk, clearly owned, rebuildable caches are preselected; logs, temp files, installers and leftovers require per-item confirmation",
    "大文件不等于垃圾文件：仅处理你明确选择的文件，均移入隔离区（可恢复，不立即释放空间）":
      "Large files are not automatically junk: only explicitly selected files are moved to quarantine (recoverable, no immediate space gain)",
    "移入前会重新校验文件身份；扫描后已变化的文件会被跳过":
      "File identity is re-verified before moving; files changed since the scan are skipped",
    "每个重复组都会保留一份经重新校验的副本；若保留副本在执行前被修改、移动或删除，整组会停止处理":
      "Every duplicate group keeps one re-verified copy; if the kept copy changes, moves or disappears before execution, the whole group is stopped",
    "副本将移入隔离区（可恢复，不立即释放空间）；APFS 克隆/快照可能使实际释放空间小于估算":
      "Copies are moved to quarantine (recoverable, no immediate space gain); APFS clones/snapshots may make real freed space smaller than estimated",
    "硬链接不是重复副本，不会进入清理计划":
      "Hard links are not duplicate copies and never enter a cleanup plan",
    清空后将彻底删除所选隔离条目且不可恢复:
      "Emptying permanently deletes the selected quarantine entries; this cannot be undone",
    "已移入隔离区（尚未释放空间，可在隔离区恢复）":
      "Moved to quarantine (no space freed yet; recoverable from Quarantine)",
    "已彻底删除，不可恢复": "Permanently deleted; cannot be recovered",
    已恢复到原路径: "Restored to the original path",
    "保留副本已变化或不可用，整组停止清理":
      "Kept copy changed or became unavailable; group cleanup stopped",
    "待清理副本内容与扫描时不一致，已跳过":
      "Copy contents no longer match the scan; skipped",
    "待清理副本已变化，已跳过": "Copy changed since the scan; skipped",
    "清空中途取消，已删除部分内容，需人工检查":
      "Purge cancelled midway; some content was deleted and needs manual review",
    "已取消，已删除部分不恢复":
      "Cancelled; already deleted parts cannot be restored",
    "清空过程中部分完成，请检查隔离区":
      "Purge partially completed; check Quarantine",
    "原位置已存在同名文件或目录，未覆盖任何内容；隔离副本已保留":
      "A file or folder already exists at the original path; nothing was overwritten and the quarantined copy is kept",
    "原位置所在卷与隔离区不同，无法安全恢复":
      "The original location is on a different volume from quarantine; safe restore is not possible",
    "隔离文件身份与记录不一致，请人工检查":
      "Quarantined file identity does not match the record; manual review required",
    隔离文件身份与记录不一致:
      "Quarantined file identity does not match the record",
    "原路径与隔离区同时存在，需人工检查":
      "Both the original path and the quarantined copy exist; manual review required",
    原路径与隔离文件均不存在:
      "Neither the original path nor the quarantined file exists",
    隔离文件缺失: "Quarantined file is missing",
    隔离条目不存在: "Quarantine entry does not exist",
    隔离条目当前状态不可清空:
      "Quarantine entry cannot be emptied in its current state",
    "隔离条目状态已变化，未清空": "Quarantine entry state changed; not emptied",
    "上次移动未完成，原文件保持原样":
      "Previous move did not finish; original file is unchanged",
    计划已取消: "Plan cancelled",
    "清理计划已过期，请重新生成计划":
      "Cleanup plan expired; regenerate the plan",
    "已取消，未执行": "Cancelled; nothing executed",
    "MuxLayer 自身或内置保护路径":
      "MuxLayer itself or a built-in protected path",
    用户保护目录: "user-protected directory",
    用户保护规则: "user protection rule",
    路径已被排除: "path excluded",
    "环境变量/密钥文件": "environment / secret file",
    "密钥/证书文件": "key / certificate file",
    "密钥/凭据文件": "key / credential file",
    "Git 管理目录": "Git metadata directory",
    "SSH/GPG 目录": "SSH/GPG directory",
    "AI Agent 数据/记忆目录": "AI agent data directory",
    "AI Agent 指令/配置": "AI agent instructions/config",
    系统关键路径: "critical system path",
    "MuxLayer 自身数据或运行目录": "MuxLayer app data or runtime directory",
    "共享构建目录（多个项目共用），默认保护":
      "Shared build directory (used by several projects) — protected by default",
    "共享构建目录（被多个项目共用），默认保护":
      "Shared build directory (used by multiple projects) — protected by default",
    "共享构建目录（被多个项目共用）":
      "Shared build directory (used by multiple projects)",
    "共享构建目录，默认保护": "Shared build directory — protected by default",
    批量保护: "Bulk protection",
    "本版本不使用强制全量清理；离线安装会受影响":
      "This version never runs a forced full clean; offline installs may be affected",
    "重新编译生成，但可能耗时较长":
      "Regenerated by rebuilding, which may take a while",
    主工作树不参与移除判断: "Main worktree is not eligible for removal",
    主仓库不在授权扫描范围:
      "Main repository is outside the authorized scan scope",
    主仓库路径已被排除: "Main repository path excluded",
    "失效注册记录不存在或已失效，请重新扫描":
      "Stale registration no longer exists or is invalid — rescan",
    工作树正在构建: "Worktree is building",
    当前平台尚未支持清理: "Cleanup is not supported on this platform",
    当前平台尚未支持清理校验:
      "Cleanup verification is not supported on this platform",
    当前平台尚未支持清理锁: "Cleanup locking is not supported on this platform",
    当前平台尚未支持构建锁探测:
      "Build-lock probing is not supported on this platform",
    选中对象当前不可清理: "Selected objects are not currently cleanable",
    所选对象当前不可清理: "Selected objects are not currently cleanable",
    "构建目录已被排除，不纳入清理范围":
      "Build directory excluded from cleanup scope",
    "构建目录位于授权扫描范围之外，不自动扩大扫描范围":
      "Build directory is outside the authorized scan scope; scope is never expanded automatically",
    "正在编译（Cargo 构建锁被占用）": "Building now (Cargo build lock held)",
    "正在编译（Cargo 构建锁被占用），暂不可清理":
      "Building now (Cargo build lock held)",
    "构建锁缺失或不可读取（状态未知，保守跳过）":
      "Build lock missing or unreadable (state unknown — skipped conservatively)",
    "目标目录构建锁被占用（正在编译）": "Target-dir build lock held (building)",
    "目标目录构建锁缺失或不可读取（状态未知）":
      "Target-dir build lock missing or unreadable (state unknown)",
    "未找到可读取的 Cargo 构建锁": "No readable Cargo build lock found",
    "未验证的 Cargo 版本，暂不开放清理":
      "Unverified Cargo version — cleanup disabled",
    "未发现可识别的 Cargo profile 目录":
      "No recognizable Cargo profile directory found",
    "未知的增量缓存目录结构，保留":
      "Unknown incremental directory structure — kept",
    "未知的增量缓存内容，保留": "Unknown incremental content — kept",
    "incremental 下的未知文件，保留": "Unknown file under incremental — kept",
    "incremental 不是普通目录（符号链接等），保留":
      "incremental is not a regular directory (symlink etc.) — kept",
    "最终二进制，保留（不清理候选二进制）":
      "Final binary — kept (candidate binaries are never deleted)",
    "最终二进制，保留（R1 不清理候选二进制）":
      "Final binary — kept (candidate binaries are never deleted)",
    "构建产物附随文件，保留（不清理根目录 .d 文件）":
      "Build metadata file — root .d files are kept",
    "构建产物附随文件，保留（R1 仅清理增量缓存）": "Build metadata file — kept",
    "未知文件，保留": "Unknown file — kept",
    "未知目录，保留": "Unknown directory — kept",
    "符号链接或特殊文件，保留": "Symlink or special file — kept",
    "仅统计，当前版本不清理": "Statistics only — not cleaned in this version",
    "仅统计，R1 不清理": "Statistics only — not cleaned",
    "未发现可自动清理的项目级产物（或归属/状态未确认）":
      "No auto-cleanable project artifacts found (or ownership/state unconfirmed)",
    "R1 仅支持 Rust 增量缓存清理，当前项目仅统计占用": "Statistics only",
    "部分目录无法访问，占用统计可能不完整":
      "Some directories were inaccessible; usage may be incomplete",
    "路径不是有效 UTF-8，暂不清理":
      "Path is not valid UTF-8 — cleanup disabled",
    "主工作树，不移除": "Main worktree — never removed",
    已锁定: "Locked",
    "分离 HEAD（detached）": "Detached HEAD",
    "失效的 Worktree 注册记录（不自动 prune）":
      "Stale worktree registration (never auto-pruned)",
    "工作树路径不在授权扫描范围内，未读取内容":
      "Worktree path outside authorized scope; contents not read",
    目录不可访问: "Directory unavailable",
    "正在编译，暂不可清理构建缓存":
      "Building now — build cache cleanup unavailable",
    "Git 状态无法确认": "Git status unknown",
    "疑似已集成（仅内容证据，需人工审查，不移除）":
      "Suspected integrated (content evidence only; manual review; never removed)",
    "存在未合并提交，不移除": "Has unmerged commits — never removed",
    合并状态无法确认: "Integration state unknown",
    "受保护的本地文件（未跟踪）": "Protected local file (untracked)",
    "无法确认是否可再生，按保护处理":
      "Cannot confirm regenerable — treated as protected",
    "分离 HEAD（detached）或无分支信息": "Detached HEAD or no branch info",
    "无法确定基准分支（无 origin/HEAD、main 或 master）":
      "No base branch (no origin/HEAD, main or master)",
    "工作树不可访问或不在授权扫描范围，状态未知":
      "Worktree inaccessible or outside scope — status unknown",
    "无法确认合并状态（git 命令失败或超时）":
      "Integration unknown (git command failed or timed out)",
    "无法确认合并状态（git merge-base 失败）":
      "Integration unknown (git merge-base failed)",
    "存在 .yarn 目录；不触碰版本控制的缓存/PnP 文件":
      "A .yarn directory exists; version-controlled cache/PnP files are never touched",
    "保留；不直接清空 ~/.cargo，不删除 Cargo 配置、凭据或工具链":
      "Kept; ~/.cargo is never cleared wholesale, and Cargo config, credentials or toolchains are not deleted",
    "工具重新构建时自动生成缓存；源代码与 dist/build 不在此范围":
      "Regenerated automatically on rebuild; source and dist/build are out of scope",
    "检测到 editable/.pth 安装；重建环境后可能需要重新安装本地项目":
      "Editable/.pth install detected; local packages may need reinstalling after recreating the environment",
    "需要联网重新下载 Electron 二进制":
      "Network access is needed to download Electron binaries again",
    "重新打包 Electron 项目时会重新下载":
      "Downloaded again when packaging the Electron project",
    "检测到 Electron 项目；签名证书与打包产物不在此清理范围":
      "Electron project detected; signing certificates and packaging outputs are out of scope",
    "下一次 go build/test 需要重新编译，自动恢复":
      "Next go build/test recompiles automatically",
    "官方 go clean -cache；仅编译/测试缓存，不涉及源码与模块缓存":
      "Official go clean -cache; build/test cache only, not source or module cache",
    "保留；不执行 go clean -modcache":
      "Kept; go clean -modcache is not executed",
    "无法解析 GOCACHE": "Could not resolve GOCACHE",
    "不会清理 GOMODCACHE、GOPATH/bin 或项目 vendor":
      "GOMODCACHE, GOPATH/bin and project vendor are not cleaned",
    "仅删除下载缓存目录本身，不触碰项目 node_modules 与打包输出":
      "Only the download cache directory itself is deleted; project node_modules and packaging outputs are untouched",
    "保留；可通过 npm 官方缓存校验/维护命令处理":
      "Kept; use official npm cache verify/maintenance commands instead",
    "缺少 package.json，归属不完整":
      "package.json missing — ownership incomplete",
    "未发现 package.json，无法确认依赖归属":
      "No package.json found — dependency ownership cannot be confirmed",
    "项目含 Package.swift 与 .build": "Project has Package.swift and .build",
    "官方 pip cache purge；仅 wheel/http 缓存，不涉及虚拟环境":
      "Official pip cache purge; wheel/http cache only, not virtual environments",
    "当前默认 pnpm 解析到其他 Store 版本；此目录可能被项目 packageManager 使用，仅只读统计":
      "The default pnpm resolves to a different store version; this directory may be used by a project's packageManager — read-only statistics",
    "保留；如需维护请使用对应版本 pnpm 官方命令":
      "Kept; use the matching pnpm version's official command if maintenance is needed",
    "无法确认 pnpm Store 路径": "Could not confirm the pnpm store path",
    "官方 prune 只移除未被引用内容；估算值为整个 Store 上界":
      "Official prune only removes unreferenced content; the estimate is an upper bound for the whole store",
    "被 prune 的包在离线安装时需重新下载":
      "Pruned packages must be re-downloaded for offline installs",
    "不触碰虚拟环境、系统 Python 与项目源码":
      "Virtual environments, system Python and project source are untouched",
    "缺少 pyvenv.cfg，不能确认是 Python 虚拟环境":
      "pyvenv.cfg missing — cannot confirm this is a Python virtual environment",
    "缺少 pyvenv.cfg": "pyvenv.cfg missing",
    "可能包含私有 Registry / 私有 Git 依赖，离线与恢复影响未隔离验证":
      "May contain private registry or private Git dependencies; offline and recovery impact has not been verified in isolation",
    "仅执行官方 store prune（删除无用包）；不会删除项目依赖目录":
      "Runs only official store prune (removes unused packages); project dependency directories are not deleted",
    "包含 SwiftPM checkouts 依赖，需保留；请使用 SwiftPM 管理":
      "Contains SwiftPM checkouts dependencies that must be kept; manage with SwiftPM",
    "包含 SwiftPM repositories 缓存，归属未验证":
      "Contains SwiftPM repositories cache; ownership unverified",
    "保留；可通过 uv 官方缓存命令人工维护":
      "Kept; maintain manually with official uv cache commands",
    "离线安装需重新下载 wheel": "Offline installs need to re-download wheels",
    "未检测到 Yarn 或缓存目录":
      "No Yarn installation or cache directory detected",
    保留: "Kept",
    缺少源目录: "Source directory missing",
    缓存目录不存在: "Cache directory does not exist",
    无法读取缓存目录: "Cannot read cache directory",
    目标为空或不可读取: "Target is empty or unreadable",
    目录中没有字节码缓存: "No bytecode cache in the directory",
    路径位于已授权范围之外: "Path is outside the authorized scope",
    "保留；按项目磁盘分析处理": "Kept; inspect via project disk analysis",
    全局缓存路径由受控探测解析:
      "Global cache path resolved by a controlled probe",
    离线安装可能需要重新下载依赖:
      "Offline installs may need to re-download dependencies",
    "工具缓存路径已变化，请重新扫描":
      "Tool cache path changed — rescan required",
    全局缓存路径不在允许的清洁白名单内:
      "Global cache path is not on the cleanup allowlist",
    "当前环境未启用自动清理，保留离线可恢复性":
      "Automatic cleanup is not enabled in this environment to preserve offline recoverability",
    "未发现锁文件：重新安装的版本可能与当前不同":
      "No lockfile found: reinstalling may produce different versions",
    "仅下载缓存；不触碰签名证书、安装包和正式应用":
      "Download cache only; signing certificates, installers and released apps are untouched",
    "含第三方与私有模块；清理后需重新下载，禁止自动清理":
      "Contains third-party and private modules; re-download required after cleanup — automatic cleanup disabled",
    "删除后需重新创建虚拟环境并安装依赖；恢复可能依赖网络":
      "After deletion, recreate the virtual environment and reinstall dependencies; recovery may need network access",
    "需要重新安装依赖；可能访问网络并受离线/私有源影响":
      "Dependencies must be reinstalled; may need network access and can be affected by offline/private registries",
    "Conda 环境，不在虚拟环境清理范围":
      "Conda environment — out of scope for venv cleanup",
    "Go 不可用或 GOCACHE 目录不存在":
      "Go unavailable or GOCACHE directory missing",
    "pip 会按需重新下载": "pip downloads again on demand",
    "pip 不可用或缓存目录不存在": "pip unavailable or cache directory missing",
    "pnpm 链接布局（只删除链接与实际目录，不进入 Store）":
      "pnpm link layout (only links and real directories are deleted; the store is not entered)",
    "项目缺少依赖恢复依据（pyproject/requirements/lock），不默认清理":
      "Project lacks a dependency recovery basis (pyproject/requirements/lock) — not selected by default",
    "Python 工具会自动重建缓存":
      "Python tools regenerate this cache automatically",
    "pyvenv.cfg 缺少 home 信息": "pyvenv.cfg has no home entry",
    "Store 路径不存在或 pnpm 不可用": "Store path missing or pnpm unavailable",
    "SwiftPM 需重新解析并构建依赖；有 checkouts 时不会开放清理":
      "SwiftPM must resolve and build dependencies again; unavailable for cleanup when checkouts exist",
    "Workspace 根依赖：清理后需在根目录重新安装":
      "Workspace root dependencies: reinstall at the workspace root after cleanup",
    "Xcode 正在使用/索引状态与项目关联未能可靠确认；本轮只读":
      "Xcode in-use/indexing state and project association could not be reliably confirmed; read-only in this round",
    "Yarn Berry 项目内缓存可能受版本控制，不自动删除":
      "Yarn Berry in-project cache may be version-controlled — never deleted automatically",
    "Yarn PnP 项目不自动清理 node_modules":
      "Yarn PnP projects do not auto-clean node_modules",
    无法确认虚拟环境: "Cannot confirm virtual environment",
    "下一次 Cargo 构建将重新编译依赖与构建脚本（耗时取决于依赖规模）":
      "The next Cargo build recompiles dependencies and build scripts (time depends on dependency size)",
    "已验证的 Cargo 构建目录/构建锁/增量产物能力组合":
      "Verified Cargo build-dir / build-lock / artifact capability combination",
    "未验证的 Cargo 版本/能力组合，仅只读分析":
      "Unverified Cargo version/capability combination — read-only analysis",
    "未验证的 Cargo 版本或项目工具链配置，暂不开放 Profile 构建产物清理":
      "Unverified Cargo version or project toolchain config — profile artifact cleanup disabled",
    "项目包含 rust-toolchain 配置，可能使用其他工具链；已固定使用当前工具链只读分析，不自动切换/安装工具链，也不开放清理":
      "Project has rust-toolchain config and may use another toolchain; pinned to the current toolchain for read-only analysis — no auto switch/install, cleanup disabled",
    "Cargo Profile 生成的 deps/.fingerprint/build 目录":
      "Cargo profile-generated deps/.fingerprint/build directories",
    "Cargo .fingerprint 构建单元：哈希与目标名和 deps 产物交叉校验":
      "Cargo .fingerprint build units: hash and target name cross-checked against deps artifacts",
    "deps 产物按指纹哈希与目标名校验；.rcgu.o 校验目标文件头，dSYM 校验目录结构；未归属文件逐个保留":
      "deps artifacts checked by fingerprint hash + target name; .rcgu.o object header and dSYM structure validated; every unattributed file is kept",
    "cdylib/staticlib 增量对象须为有效目标文件且包含与文件名一致的内置 CGU 路径标识及项目工作区路径":
      "cdylib/staticlib incremental objects must be valid relocatable objects carrying an internal CGU path marker matching the filename and the project workspace path",
    "下一次 Cargo 构建将重新编译已验证构建单元；未归属文件与受保护内容保持不动":
      "The next Cargo build recompiles verified build units; unattributed and protected content stays untouched",
    未归属文件: "Unattributed files",
    "符号链接/特殊文件": "Symlinks / special files",
    子目录: "Subdirectory",
    "dSYM-无法归属": "dSYM (unattributed)",
    "哈希未匹配 .fingerprint": "Hash not in .fingerprint",
    非目录条目: "Non-directory entry",
    无法归属的构建目录: "Unattributed build dir",
    符号链接越界的构建目录: "Build dir with escaping symlink",
    无法确认的指纹目录: "Unrecognized fingerprint dirs",
    指纹目录命中保护规则: "Fingerprint dir matches protection rule",
    增量对象命中保护规则: "Incremental object matches protection rule",
    所属构建单元命中保护规则: "Owning build unit matches protection rule",
    未通过校验的增量对象: "Unverified incremental objects",
    构建脚本输出命中保护规则: "Build-script output matches protection rule",
    耦合保护构建目录: "Coupled protected build dir",
    "目录为空，无法确认构建产物归属":
      "Directory is empty — artifact ownership cannot be confirmed",
    "工作树已移除，关联分支已保留":
      "Worktree removed; its branch was preserved",
    "工作树已不在 Git 注册中，请重新扫描":
      "Worktree is no longer registered in Git — rescan",
    "存在 Git ignored 内容（可能包含 .env、密钥或个人文件）；请先仅清理构建产物或保留":
      "Git ignored content present (may include .env, secrets or personal files); clean build artifacts only or keep the worktree",
    "分离 HEAD 或无分支信息，不能移除":
      "Detached HEAD or no branch info — cannot remove",
    "工作树分支或 HEAD 已变化，请重新扫描":
      "Worktree branch or HEAD changed — rescan",
    "无法确认 MuxLayer 活跃任务状态，保守跳过":
      "Cannot confirm MuxLayer active-task state — skipped conservatively",
    "主工作树注册不能 prune": "Main worktree registration cannot be pruned",
    "该注册已锁定，不能 prune": "Registration is locked — cannot prune",
    "已锁定的工作树不会被 prune": "Locked worktrees are never pruned",
    "上级目录不存在或不在授权范围，可能为卷未挂载，禁止 prune":
      "Parent missing or outside authorized scope — volume may be unmounted; prune disabled",
    "失效的 Worktree 注册记录，不适用移除；请使用注册清理":
      "Stale worktree registration — not removable; use registration cleanup",
    "已移除失效的 Worktree 注册记录；其他注册与所有分支保持不变":
      "Stale registration removed; other registrations and all branches are unchanged",
    存在冲突文件: "Conflicting files present",
    工作树已被锁定: "Worktree is locked",
    主工作树不能移除: "Main worktree cannot be removed",
    工作树目录不可访问: "Worktree directory unavailable",
    注册路径不在授权范围: "Registration path outside authorized scope",
    工作树不在授权扫描范围: "Worktree outside authorized scan scope",
    同一批次只能操作一个仓库: "Only one repository per batch",
    "失效注册记录（目录不存在）": "Stale registration (directory missing)",
    "无法确定基准分支，不能自动移除":
      "Base branch unknown — cannot auto-remove",
    "目录仍然存在，不能按失效注册清理":
      "Directory still exists — cannot prune as stale",
    "目录仍然存在，不能当作失效注册清理":
      "Directory still exists — cannot treat as stale registration",
    "存在未选择的失效注册记录，已全部跳过":
      "Unselected stale registrations exist — all skipped",
    "上级目录不存在或不在授权范围，可能为卷未挂载":
      "Parent missing or outside authorized scope — volume may be unmounted",
    "工作树已移除并保留分支（命令取消发生在完成后）":
      "Worktree removed and branch preserved (cancel arrived after completion)",
    "移除命令被取消，目标状态需重新检查；不会自动重试":
      "Removal cancelled; target state must be rechecked and is not retried automatically",
    "疑似已集成（仅内容证据），需人工审查，不能自动移除":
      "Suspected integrated (content evidence only) — manual review required, cannot auto-remove",
    "工作树已移除且分支存在，但分支指向已被外部修改；请复核":
      "Worktree removed and branch exists, but its tip was changed externally — review",
    "路径位于外部卷/网络挂载，禁止 prune":
      "Path is on an external volume/network mount — prune disabled",
    "路径位于外部卷/网络挂载，可能只是暂时不可用，禁止 prune":
      "Path is on an external volume/network mount that may be temporarily unavailable — prune disabled",
    "位于外部卷/网络挂载，可能只是暂时不可用":
      "On an external volume/network mount that may be temporarily unavailable",
    "MuxLayer 已知活跃任务正在使用该工作树":
      "A known active MuxLayer task is using this worktree",
    "prune 命令被取消，结果需重新检查":
      "Prune cancelled — results must be rechecked",
    "prune 已执行，但移除后复核失败；请重新扫描检查":
      "Prune ran, but post-check failed — rescan to verify",
    "仓库中存在未选择的失效注册；prune 只能按仓库整体执行，已全部跳过":
      "Unselected stale registrations exist; prune is repository-wide only, so all were skipped",
    "清理已取消，此工作树未处理":
      "Cleanup cancelled — this worktree was not processed",
    复核路径与计划不一致: "Recheck path differs from the plan",

    // R7 final i18n audit: Smart / Apps / Leftovers / Scope / Disk templates.
    "Homebrew 缓存，清理后需要时会在下次安装时重新下载":
      "Homebrew cache; re-downloaded on the next install when needed",
    "MuxLayer 自身数据受保护": "MuxLayer's own data is protected",
    "安装包属于用户资产：默认不选，需逐项确认；ZIP 等其他归档不识别为安装包":
      "Installers are user assets: unselected by default and require per-item confirmation; ZIP and other archives are not treated as installers",
    "属于当前用户的临时目录；是否仍被其他进程引用无法确认":
      "User temp directory; whether another process still references it cannot be confirmed",
    "崩溃与诊断报告，若正在排查问题建议保留":
      "Crash and diagnostic reports; keep if troubleshooting",
    "应用正在运行，无法安全清理其缓存":
      "App is running; its cache cannot be safely cleaned",
    废纸篓不是可访问的目录: "Trash is not an accessible directory",
    无法建立目标快照: "Cannot create target snapshot",
    "无法确认应用是否正在运行，默认不勾选":
      "Cannot confirm whether the app is running; not selected by default",
    "无法确认浏览器是否正在运行，默认不勾选":
      "Cannot confirm whether the browser is running; not selected by default",
    无法读取目标: "Cannot read target",
    早于保留期的历史日志: "Logs older than the retention window",
    "浏览器正在运行，请先完全退出浏览器":
      "Browser is running; quit it completely first",
    符号链接或特殊文件已跳过: "Symlink or special file skipped",
    "超过过期阈值的临时目录；默认不选，逐项确认":
      "Temp directory older than the threshold; unselected by default and requires per-item confirmation",
    "跳过共享临时目录 /tmp 或无效的临时目录范围":
      "Skipping shared temp directory /tmp or invalid temp scope",
    "仅名称相似，未找到归属证据（建议保留）":
      "Name similarity only; no ownership evidence (keep recommended)",
    "可能来自已卸载、被移动或位于未挂载卷的应用，请确认后再处理":
      "May belong to an uninstalled, moved or unmounted app; confirm before cleaning",
    "容器元数据确认归属该 Bundle ID，但未找到对应应用":
      "Container metadata confirms this Bundle ID, but no matching app was found",
    容器元数据缺少标识: "Container metadata has no identifier",
    宿主应用不存在: "Host app does not exist",
    "应用正在运行：请先退出应用后再清理相关文件":
      "App is running: quit it before cleaning related files",
    "应用缺少有效的 Bundle ID，无法精确识别关联文件":
      "App has no valid Bundle ID; related files cannot be identified precisely",
    "敏感应用（密码/凭据类）：相关数据不会自动勾选":
      "Sensitive app (passwords/credentials): related data is not auto-selected",
    "无法确认其他已安装应用是否声明该 App Group":
      "Cannot confirm whether other installed apps declare this App Group",
    未能读取容器元数据: "Could not read container metadata",
    "移出 plist 不会停止已加载的后台服务；系统级条目需要管理员权限，仅只读展示":
      "Removing the plist does not stop a loaded background service; system-level entries need admin rights and are read-only",
    "移出 plist 不会停止已加载的后台服务；需用户自行退出登录或处理服务":
      "Removing the plist does not stop a loaded background service; sign out or manage the service manually",
    符号链接不跟随: "Symlinks are not followed",
    "系统级偏好设置（需要管理员权限，跳过）":
      "System-level preferences (needs admin rights; skipped)",
    "系统级启动配置（只读展示，需要管理员权限）":
      "System-level launch configuration (read-only; needs admin rights)",
    "系统级应用数据（需要管理员权限，跳过）":
      "System-level app data (needs admin rights; skipped)",
    "系统级缓存（需要管理员权限，跳过）":
      "System-level cache (needs admin rights; skipped)",
    非常规文件: "Non-regular file",
    所选目录不存在或不可访问:
      "Selected directory does not exist or is inaccessible",
    个人目录不存在或不可访问:
      "Home directory does not exist or is inaccessible",
    多目录: "Multiple folders",
    挂载点不单独刷新: "Mount points cannot be refreshed individually",
    没有可扫描的根目录: "No scannable root directory",
    节点不存在: "Node does not exist",
    节点已失效: "Node has expired",
    重新扫描失败: "Rescan failed",
    扫描目录不存在或不可访问:
      "Scan directory does not exist or is inaccessible",
    扫描失败: "Scan failed",
    扫描范围参数无效: "Invalid scan scope parameters",
    扫描快照状态不可用: "Snapshot state unavailable",
    "部分目录无权限访问，刷新已中止并保留原有快照":
      "Some folders are unreadable; refresh aborted and the previous snapshot was kept",
    "部分目录读取失败，刷新已中止并保留原有快照":
      "Failed to read some folders; refresh aborted and the previous snapshot was kept",
    "发现无法可靠表示的路径，刷新已中止并保留原有快照":
      "A path that cannot be represented reliably was found; refresh aborted and the previous snapshot was kept",
    "刷新后记录数将超过快照存储上限，请重新扫描":
      "Refreshed record count would exceed the snapshot storage limit; rescan",
    "快照不完整，无法增量刷新，请重新扫描":
      "Snapshot is incomplete; incremental refresh unavailable — rescan",
    "扫描根目录不可用或已变化，请重新扫描":
      "Scan root unavailable or changed; rescan",
    "扫描快照已变化，请重新扫描": "Snapshot changed; rescan",
    刷新目录不在已授权范围: "Refresh directory is outside the authorized scope",
    刷新目标目录不存在或不可访问:
      "Refresh target directory does not exist or is inaccessible",
    "扫描结果已过期（其他模块已改动文件或保护规则变化），请重新扫描":
      "Scan results expired (another module changed files or protection rules); rescan",
    "扫描结果已过期，请重新扫描": "Scan results expired; rescan",
    "扫描结果已过期，请重新扫描后再生成计划":
      "Scan results expired; rescan before generating a plan",
    "扫描结果不可用，请重新扫描": "Scan results unavailable; rescan",
    "扫描结果已变化，请重新扫描后生成计划":
      "Scan results changed; rescan before generating a plan",
    "应用不存在，请刷新应用列表": "App no longer exists; refresh the app list",
    "应用列表已过期，请刷新应用列表并重新扫描关联文件":
      "App list expired; refresh it and rescan associated files",
    "应用列表已过期，请刷新应用列表并重新扫描残留":
      "App list expired; refresh it and rescan leftovers",
    "关联文件扫描结果已过期，请重新扫描后再生成计划":
      "Associated-file scan expired; rescan before generating a plan",
    该保护规则已存在: "This protection rule already exists",
    "清理计划已过期，请重新扫描并生成计划":
      "Cleanup plan expired; rescan and generate a new plan",
    清理计划不存在或已失效: "Cleanup plan does not exist or is no longer valid",
    隔离记录写入失败: "Failed to record quarantine entry",
    操作失败: "Operation failed",
    清理操作失败: "Cleanup operation failed",
    清理功能返回了无法解析的数据:
      "Cleanup returned data that could not be parsed",
  };
  if (s in exact) return exact[s];
  const rules: [RegExp, string][] = [
    [/^命中保护规则：(.+)$/, "Matches protection rule: $1"],
    [
      /^主仓库命中保护规则：(.+)$/,
      "Main repository matches protection rule: $1",
    ],
    [/^路径已被排除（(.+)）$/, "Path excluded ($1)"],
    [/^无法验证目录结构：(.+)$/, "Cannot verify directory layout: $1"],
    [/^发现 (.+)$/, "Found $1"],
    [/^包含未知子目录 (.+)$/, "Contains unknown subdirectory $1"],
    [/^包含非字节码文件 (.+)$/, "Contains non-bytecode file $1"],
    [/^项目级已知缓存目录 (.+)$/, "Known project cache directory $1"],
    [/^无法确认 (.+) 的源文件$/, "Cannot confirm source file for $1"],
    [/^包含受保护内容：(.+)$/, "Contains protected content: $1"],
    [/^项目命中保护规则：(.+)$/, "Project matches protection rule: $1"],
    [
      /^构建目录命中保护规则：(.+)$/,
      "Build directory matches protection rule: $1",
    ],
    [
      /^未验证的 Cargo 版本（(.*)），仅支持已验证的 1\.95\.x；暂不开放清理$/,
      "Unverified Cargo version ($1) — only verified 1.95.x is supported; cleanup disabled",
    ],
    [
      /^未识别的增量缓存内容，保留：(.+)$/,
      "Unrecognized incremental cache content — kept: $1",
    ],
    [
      /^部分内容无法访问，统计可能不完整：(.+)$/,
      "Some content inaccessible; usage may be incomplete: $1",
    ],
    [
      /^cargo metadata 失败（退出码 (.*?)）：(.+)$/,
      "cargo metadata failed (exit $1): $2",
    ],
    [/^cargo metadata 超时（10 秒）$/, "cargo metadata timed out (10s)"],
    [/^无法启动 cargo metadata: (.+)$/, "Could not start cargo metadata: $1"],
    [/^未提交修改 (\d+) 处$/, "$1 uncommitted changes"],
    [/^暂存区修改 (\d+) 处$/, "$1 staged changes"],
    [/^未跟踪文件 (\d+) 个$/, "$1 untracked files"],
    [/^冲突 (\d+) 处$/, "$1 conflicts"],
    [/^含受保护本地文件（(\d+)）：(.*)$/, "$1 protected local files: $2"],
    [/^当前分支即基准分支（(.*)）$/, "On the base branch ($1)"],
    [
      /^分支尖端是 (.*) 的祖先（ancestry，明确已集成）$/,
      "Branch tip is an ancestor of $1 (ancestry — integrated)",
    ],
    [
      /^树对象与 (.*) 一致（仅内容证据，需人工审查，不自动处理）$/,
      "Tree matches $1 (content evidence only; manual review; not automated)",
    ],
    [
      /^patch-id 与 (.*) 上的提交等价（仅内容证据，需人工审查，不自动处理）$/,
      "Patch-id matches commits on $1 (content evidence only; manual review)",
    ],
    [/^存在未合并到 (.*) 的提交$/, "Has commits not merged into $1"],
    [
      /^存在受保护的 Git ignored 内容.*$/,
      "Protected Git ignored content present (.env, keys or personal files); removal is permanently blocked",
    ],
    [
      /^存在无法确认是否可再生的 Git ignored 内容；请检查这些文件后重新扫描$/,
      "Git ignored content that cannot be proven regenerable; inspect the files and rescan",
    ],
    [
      /^含受保护的 ignored 本地文件（(\d+)）：(.*)$/,
      "$1 protected ignored local files: $2",
    ],
    [
      /^含无法确认是否可再生的 ignored 内容（(\d+)）：(.*)$/,
      "$1 unverified ignored entries: $2",
    ],
    [
      /^无法确认是否可再生，按保护处理$/,
      "Cannot prove regenerable — treated as protected",
    ],
    [/^已验证可再生的构建产物$/, "Verified regenerable build artifacts"],
    [
      /^主工作树（不参与移除判断，目录不可访问）$/,
      "Main worktree (not eligible for removal; directory inaccessible)",
    ],
    [
      /^主工作树（不参与移除判断）$/,
      "Main worktree (not eligible for removal)",
    ],
    [/^正在分析项目…$/, "Analyzing project…"],
    [/^正在分析…$/, "Analyzing…"],
    [
      /^deps 对象 (.*) 未与已验证增量会话硬链接且不是有效目标文件，无法确认归属$/,
      "deps object $1 is not hardlinked to a verified incremental session and is not a valid object file; ownership unconfirmed",
    ],
    [
      /^deps 对象 (.*) 不是有效目标文件，无法确认归属$/,
      "deps object $1 is not a valid object file; ownership unconfirmed",
    ],
    [
      /^deps 对象 (.*) 未与已验证增量会话硬链接，无法确认归属$/,
      "deps object $1 is not hardlinked to a verified incremental session; ownership unconfirmed",
    ],
    [/^deps 中出现无法归属的对象 (.*)$/, "Unowned object in deps: $1"],
    [/^deps 结构无法确认：(.*)$/, "deps layout unconfirmed: $1"],
    [/^build 结构无法确认：(.*)$/, "build layout unconfirmed: $1"],
    [/^incremental 结构无法确认：(.*)$/, "incremental layout unconfirmed: $1"],
    [
      /^Cargo 版本可用性：项目固定工具链 (.*) 的实际 cargo --version 为 (.*)，无法确认构建布局与清理能力，仅只读分析$/,
      "Pinned toolchain $1 reports cargo --version $2; build layout and cleanup capability unconfirmed; read-only",
    ],
    [
      /^同一目录同时存在 rust-toolchain 与 rust-toolchain\.toml，无法安全判定实际生效工具链，仅只读$/,
      "Both rust-toolchain and rust-toolchain.toml exist in the same directory; active toolchain cannot be determined safely; read-only",
    ],
    [
      /^rust-toolchain\.toml 存在无法解析的行$/,
      "rust-toolchain.toml contains a line that cannot be parsed",
    ],
    [/^无法读取工具链配置文件$/, "Toolchain config file cannot be read"],
    [
      /^工具链配置不是普通文件（符号链接等），仅为只读$/,
      "Toolchain config is not a regular file (symlink etc.); read-only",
    ],
    [/^工具链配置文件过大$/, "Toolchain config file is too large"],
    [/^工具链配置文件无法读取$/, "Toolchain config file could not be read"],
    [/^未声明工具链通道$/, "No toolchain channel declared"],
    [
      /^无法确定 RUSTUP_HOME，仅只读$/,
      "RUSTUP_HOME cannot be determined; read-only",
    ],
    [
      /^项目声明了自定义路径工具链（path），无法安全确认构建布局，仅只读$/,
      "Project declares a custom toolchain path; build layout cannot be verified; read-only",
    ],
    [/^项目通过 (.+) 固定工具链$/, "Toolchain pinned via $1"],
    [
      /^Cargo 版本可用性：未验证的 Cargo 版本（(.*)），仅支持已验证的能力组合（.*）；暂不开放清理$/,
      "Unverified Cargo version ($1); verified capability combinations only; cleanup disabled",
    ],
    [
      /^Cargo 版本可用性：当前扫描工具链 (.*) 未验证，无法确认项目固定工具链 (.*) 的探测结果$/,
      "Active scan toolchain $1 is unverified; cannot confirm pinned toolchain $2 probe",
    ],
    [
      /^Cargo 版本可用性：项目固定工具链 (.*) 未列入已验证清理能力，仅只读分析$/,
      "Pinned toolchain $1 is not in the verified capability matrix; read-only",
    ],
    [
      /^Cargo 版本可用性：项目固定工具链 (.*) 不支持拆分 build-dir 布局，无法安全确认产物归属，仅只读分析$/,
      "Pinned toolchain $1 does not support split build-dir layout; read-only",
    ],
    [
      /^Cargo 版本可用性：项目指定的工具链 (.*) 未在本机已安装工具链中找到；扫描不会安装或切换工具链，仅只读分析$/,
      "Pinned toolchain $1 is not installed locally; scan never installs or switches toolchains; read-only",
    ],
    [
      /^Cargo 版本可用性：项目声明了自定义路径工具链（path），无法安全确认构建布局，仅只读$/,
      "Project declares a custom toolchain path; build layout cannot be verified; read-only",
    ],
    [/^Cargo 版本可用性：(.*)$/, "Cargo capability: $1"],
    [
      /^Cargo 根输出（库\/依赖信息），保留、可由源码重新构建$/,
      "Cargo root output (library/dep-info) — kept, rebuildable from source",
    ],
    [
      /^deps 产物哈希与 \.fingerprint 构建单元逐一交叉校验$/,
      "deps artifact hashes cross-checked against .fingerprint units",
    ],
    [
      /^项目包含 rust-toolchain 配置，但无法确认当前固定工具链；为避免触发工具链切换\/安装，跳过探测$/,
      "Project has rust-toolchain config but the pinned toolchain cannot be confirmed; probe skipped to avoid toolchain switching/installation",
    ],
    [
      /^已验证 (\d+) 个 Cargo 构建单元（(\d+) 个文件，(.+?)，可按单元清理；未归属内容保持不动）$/,
      "Verified $1 Cargo build units ($2 files, $3; cleaned per unit, unattributed content kept)",
    ],
    [
      /^(deps|\.fingerprint|build) 中保留未归属内容 (\d+) 个（(.+?)）：?(.*)$/,
      "$1 keeps $2 unattributed items ($3): $4",
    ],
    [/^保留受保护内容 (\d+) 个（(.+?)）$/, "Kept $1 protected items ($2)"],
    [
      /^保留未通过对象内部标识校验的增量对象 (\d+) 个（(.+?)）$/,
      "Kept $1 incremental objects that failed internal provenance validation ($2)",
    ],
    [/^无法确认构建状态：(.+)$/, "Cannot confirm build state: $1"],
    [/^构建锁缺失：(.+)$/, "Build lock missing: $1"],
    [/^已排除（(.+)）$/, "Excluded ($1)"],
    [/^deps 中出现无法归属的文件 (.+)$/, "Unowned file in deps: $1"],
    [/^deps 中出现无法归属的目录 (.+)$/, "Unowned directory in deps: $1"],
    [
      /^cargo metadata 失败（退出码 (.+?)）：(.+)$/,
      "cargo metadata failed (exit $1): $2",
    ],
    [
      /^工作树包含 Git submodule（(.+)），禁止自动移除$/,
      "Worktree contains a Git submodule ($1); automatic removal is refused",
    ],
    [
      /^工作树包含 Git submodule；(.+)$/,
      "Worktree contains a Git submodule; $1",
    ],
    [
      /^无法确认工作树是否包含 Git submodule$/,
      "Cannot confirm whether the worktree contains a Git submodule",
    ],
    [/^主仓库命中保护规则：(.+)$/, "Repository protected by rule: $1"],
    [
      /^失效注册路径命中保护规则：(.+)$/,
      "Stale registration path protected by rule: $1",
    ],
    [
      /^无法确认工作树构建锁状态：(.+)$/,
      "Cannot confirm worktree build lock state: $1",
    ],
    [
      /^工作树正在构建（检测到被占用的 Cargo 构建锁）$/,
      "Worktree is building (Cargo build lock is held)",
    ],
    [
      /^存在未归属内容或无法完整验证的条目，无法整组清理$/,
      "Unattributed or unverifiable entries exist; whole-profile cleanup is blocked",
    ],
    [/^内容校验未通过的文件$/, "Files that failed content validation"],
    [/^指纹 JSON 内容无效 (.+)$/, "Invalid fingerprint JSON content: $1"],
    [/^耦合保护构建目录$/, "Coupled build-script output kept protected"],
    [/^主仓库路径已被排除$/, "Repository path is excluded"],
    [
      /^仓库 Worktree 元数据身份已变化，请重新扫描$/,
      "Repository/worktree metadata identity changed; rescan",
    ],
    [
      /^工作树分支或 HEAD 已变化，请重新扫描$/,
      "Worktree branch or HEAD changed; rescan",
    ],
    [
      /^工作树已不在 Git 注册中，请重新扫描$/,
      "Worktree is no longer registered in Git; rescan",
    ],
    [/^(.+) 正在运行，缓存已阻止清理$/, "$1 is running; cache cleanup blocked"],
    [
      /^(.+) · 仅磁盘\/代码缓存，浏览器配置与用户数据不在此范围$/,
      "$1 · disk/code cache only; browser profiles and user data are out of scope",
    ],
    [
      /^其他已安装应用也声明该 App Group：(.+)$/,
      "Other installed apps also claim this App Group: $1",
    ],
    [
      /^存在其他同 Bundle ID 副本（(.+)），数据可能共享$/,
      "Another copy with the same Bundle ID exists ($1); data may be shared",
    ],
    [
      /^容器元数据标识为 (.+)，与目录名不一致$/,
      "Container metadata identifies $1, which does not match the directory name",
    ],
    [/^容器目录不可访问：(.+)$/, "Container directory is inaccessible: $1"],
    [/^宿主应用不存在：(.+)$/, "Host app does not exist: $1"],
    [/^无法解析启动配置：(.+)$/, "Cannot parse launch configuration: $1"],
    [/^未找到对应应用：(.+)$/, "No matching app found: $1"],
    [/^程序路径不存在：(.+)$/, "Program path does not exist: $1"],
    [/^跳过符号链接应用：(.+)$/, "Skipping symlink app: $1"],
    [/^单次最多选择 (\d+) 个目录$/, "Select at most $1 folders at once"],
    [
      /^SNAPSHOT_PARTIAL: (.+)$/,
      "SNAPSHOT_PARTIAL: snapshot incomplete; incremental refresh unavailable",
    ],
    [
      /^检测到 (.+)，保留整个缓存目录$/,
      "Detected $1; entire cache directory kept",
    ],
    [/^无法读取 (.+)$/, "Cannot read $1"],
    [/^git worktree prune 失败：(.+)$/, "git worktree prune failed: $1"],
    [/^git worktree remove 失败：(.+)$/, "git worktree remove failed: $1"],
    [/^已恢复：(.+) → (.+)$/, "Restored: $1 → $2"],
    [/^历史明细写入失败：(.+)$/, "Failed to write cleanup history details: $1"],
    [
      /^历史明细状态写入失败：(.+)$/,
      "Failed to update cleanup history detail status: $1",
    ],
    [
      /^文件已移入隔离区，但隔离记录状态写入失败，待对账确认：(.+)$/,
      "File moved to quarantine, but the quarantine record could not be updated (reconcile after restart): $1",
    ],
    [
      /^内容已删除，但隔离记录状态写入失败，待对账确认：(.+)$/,
      "Content deleted, but the quarantine record could not be updated (reconcile after restart): $1",
    ],
    [
      /^文件已恢复到原路径，但隔离记录状态写入失败，待对账确认：(.+)$/,
      "File restored, but the quarantine record could not be updated (reconcile after restart): $1",
    ],
    [
      /^文件已恢复到原路径，但恢复历史写入失败：(.+)$/,
      "File restored, but cleanup history could not be written: $1",
    ],
    [
      /^废纸篓已清空（永久释放 (.+) 字节），但清理历史写入失败：(.+)$/,
      "Trash emptied (permanently freed $1 bytes), but cleanup history could not be written: $2",
    ],
    [
      /^清空废纸篓：永久删除 (.+)，跳过 (\d+) 项，失败 (\d+) 项$/,
      "Empty Trash: permanently deleted $1, skipped $2 items, failed $3 items",
    ],
    [/^(.+)；状态写入失败：(.+)$/, "$1; failed to write status: $2"],
    [
      /^删除计划已过期，请重新生成计划$/,
      "Cleanup plan expired; regenerate the plan",
    ],
  ];

  const extraRules: [RegExp, string][] = [
    [/^卸载 (.+)$/, "Uninstall $1"],
    [/^清理 (.+) 的相关文件$/, "Clean related files of $1"],
    [
      /^所选项不可清理（(.+)）：(.+)$/,
      "Selected item cannot be cleaned ($1): $2",
    ],
    [
      /^所选文件受保护，不可移入隔离区：(.+)$/,
      "Selected file is protected and cannot be quarantined: $1",
    ],
    [/^受保护：(.+)$/, "Protected: $1"],
    [/^恢复失败：(.+)（(.+)）$/, "Restore failed: $1 ($2)"],
    [/^恢复失败：(.+)$/, "Restore failed: $1"],
    [/^包含已排除路径：(.+)$/, "Contains excluded path: $1"],
    [/^包含受保护路径（(.+)）：(.+)$/, "Contains protected path ($1): $2"],
    [/^隔离文件已变化：(.+)$/, "Quarantined file changed: $1"],
    [/^隔离记录写入失败：(.+)$/, "Failed to record quarantine entry: $1"],
    [/^隔离记录状态写入失败：(.+)$/, "Failed to update quarantine status: $1"],
    [/^清理历史写入失败：(.+)$/, "Failed to write cleanup history: $1"],
    [/^清理计划已过期，(.+)$/, "Cleanup plan expired; $1"],
    [/^请先刷新应用列表$/, "Refresh the app list first"],
    [/^请先扫描该应用的关联文件$/, "Scan this app's associated files first"],
    [/^请先选择要卸载或清理的内容$/, "Select what to uninstall or clean"],
    [/^请先选择要清理的项目$/, "Select items to clean first"],
    [/^请先选择要清理的残留项$/, "Select leftover items to clean first"],
    [
      /^请先选择要移入隔离区的大文件$/,
      "Select large files to quarantine first",
    ],
    [/^请先选择要清理的重复副本$/, "Select duplicate copies to clean first"],
    [/^请先选择要清空的隔离条目$/, "Select quarantine entries to empty first"],
    [/^请先选择要扫描的目录$/, "Select directories to scan first"],
    [/^单次最多选择 20 个目录$/, "Select at most 20 directories at once"],
    [
      /^大文件阈值必须在 1–102400 MB 之间$/,
      "Large-file threshold must be between 1 and 102400 MB",
    ],
    [
      /^重复文件最小大小必须在 0–102400 MB 之间$/,
      "Duplicate minimum size must be between 0 and 102400 MB",
    ],
    [
      /^应用 Bundle 不完整，无法安全卸载$/,
      "App bundle is incomplete; safe uninstall is not possible",
    ],
    [
      /^应用正在运行，请先完全退出应用后再卸载$/,
      "App is running; quit it completely before uninstalling",
    ],
    [
      /^无法确认应用是否正在运行，已保守阻止卸载$/,
      "Cannot confirm whether the app is running; uninstall blocked conservatively",
    ],
    [
      /^应用正在运行，请先完全退出应用后再清理相关文件$/,
      "App is running; quit it completely before cleaning related files",
    ],
    [
      /^无法确认应用是否正在运行，已保守阻止$/,
      "Cannot confirm whether the app is running; blocked conservatively",
    ],
    [
      /^隔离条目当前状态不可恢复$/,
      "Quarantine entry cannot be restored in its current state",
    ],
    [/^该条目已恢复$/, "Entry was already restored"],
    [
      /^该条目已彻底删除，无法恢复$/,
      "Entry was permanently deleted and cannot be restored",
    ],
    [
      /^该条目需要人工检查，禁止自动恢复$/,
      "Entry needs manual review; automatic restore is disabled",
    ],
    [
      /^该条目当前状态不可恢复$/,
      "Entry cannot be restored in its current state",
    ],
    [
      /^已有清理任务正在执行，请等待完成$/,
      "Another cleanup task is running; wait for it to finish",
    ],
    [/^清理计划不存在或已过期$/, "Cleanup plan does not exist or expired"],
    [/^没有可取消的清理计划$/, "No cleanup plan to cancel"],
    [/^应用受保护：(.+)$/, "App is protected: $1"],
    [
      /^所选项受保护或不可访问：(.+)$/,
      "Selected item is protected or inaccessible: $1",
    ],
    [
      /^所选项不可清理（受保护、共享或不可访问）$/,
      "Selected item cannot be cleaned (protected, shared or inaccessible)",
    ],
    [
      /^系统级路径需要管理员权限，本产品不会提权处理$/,
      "System-level paths need administrator rights; this app never elevates privileges",
    ],
    [
      /^系统级残留需要管理员权限，本产品不会提权处理$/,
      "System-level leftovers need administrator rights; this app never elevates privileges",
    ],
    [
      /^系统应用仅只读展示，不提供卸载或关联清理$/,
      "System apps are read-only; uninstall and related cleanup are not offered",
    ],
    [
      /^系统应用受保护，不可卸载$/,
      "System apps are protected and cannot be uninstalled",
    ],
    [/^用户保护：(.+)$/, "User protected: $1"],
    [
      /^文件已移入隔离区，但隔离记录状态写入失败，需重启对账：(.+)$/,
      "File moved to quarantine, but the quarantine record could not be updated (restart to reconcile): $1",
    ],
    [
      /^内容已删除，但隔离记录状态写入失败，需重启对账：(.+)$/,
      "Content deleted, but the quarantine record could not be updated (restart to reconcile): $1",
    ],
    [
      /^恢复已执行但结果校验失败，需重启对账$/,
      "Restore executed but verification failed; restart to reconcile",
    ],
    [
      /^保护规则读取失败，已中止执行：(.+)$/,
      "Failed to read protection rules; execution aborted: $1",
    ],
    [
      /^保护规则不可用，已中止扫描：(.+)$/,
      "Protection rules unavailable; scan aborted: $1",
    ],
    [
      /^文件已恢复到原路径，但隔离记录状态写入失败，需重启对账：(.+)$/,
      "File restored, but the quarantine record could not be updated (restart to reconcile): $1",
    ],
    [
      /^系统目录不可作为大文件扫描范围：(.+)$/,
      "System directory cannot be a large-file scan scope: $1",
    ],
    [
      /^系统目录不可作为重复文件扫描范围：(.+)$/,
      "System directory cannot be a duplicate scan scope: $1",
    ],
    [
      /^目录不存在或不可访问：(.+)$/,
      "Directory does not exist or is inaccessible: $1",
    ],
    [/^隔离记录写入失败：(.+)$/, "Failed to record quarantine entry: $1"],
    [
      /^无法写入恢复意图，已取消恢复：(.+)$/,
      "Failed to persist restore intent; restore cancelled: $1",
    ],
    [
      /^路径包含无法可靠表示的字符，已拒绝清理操作$/,
      "Path contains characters that cannot be represented reliably; cleanup refused",
    ],
  ];

  if (s.startsWith("无法整体清理：")) {
    return (
      "Whole-profile cleanup blocked: " +
      localizeBackendText(s.slice("无法整体清理：".length), locale)
    );
  }
  rules.push(...extraRules);
  for (const [re, rep] of rules) {
    if (re.test(s)) {
      s = s.replace(re, rep);
      break;
    }
  }
  // Translate embedded exact reason tokens (e.g. the captured reason after a
  // prefix rule) only when every CJK segment is a known token; otherwise keep
  // the original string rather than emitting a mixed Chinese/English sentence.
  if (/[\u4e00-\u9fff]/.test(s)) {
    const tokens = Object.entries(exact)
      .filter(([zh]) => zh.length > 2 && s.includes(zh))
      .sort((a, b) => b[0].length - a[0].length);
    let candidate = s;
    for (const [zh, en] of tokens) candidate = candidate.split(zh).join(en);
    if (!/[\u4e00-\u9fff]/.test(candidate)) s = candidate;
  }
  // English singular forms for count-prefixed reasons.
  s = s
    .replace(/^1 uncommitted changes$/, "1 uncommitted change")
    .replace(/^1 staged changes$/, "1 staged change")
    .replace(/^1 untracked files$/, "1 untracked file")
    .replace(/^1 conflicts$/, "1 conflict")
    .replace(/^1 protected local files: /, "1 protected local file: ");
  return s;
}

export interface HistoryItemBreakdown {
  completed: number;
  partial: number;
  cancelled: number;
  skipped: number;
  failed: number;
  interrupted: number;
}

/** Split stored summary counters using per-item statuses so partial/cancelled items
 * are never presented as fully completed or plain skipped. */
export function historyItemBreakdown(
  summary: {
    itemsCompleted: number;
    itemsSkipped: number;
    itemsFailed: number;
  },
  items: { status: string }[]
): HistoryItemBreakdown {
  let partial = 0;
  let cancelled = 0;
  let interrupted = 0;
  for (const item of items) {
    const s = normalizeStatus(item.status);
    if (s === "partially_completed") partial += 1;
    else if (s === "cancelled") cancelled += 1;
    else if (s === "interrupted") interrupted += 1;
  }
  const completed = Math.max(0, summary.itemsCompleted - partial);
  const skipped = Math.max(0, summary.itemsSkipped - cancelled);
  return {
    completed,
    partial,
    cancelled,
    skipped,
    failed: Math.max(0, summary.itemsFailed - interrupted),
    interrupted,
  };
}
