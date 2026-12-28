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

export function projectKindLabel(kind: string): string {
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
      return "Other";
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
    "共享构建目录，默认保护": "Shared build directory — protected by default",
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
    "最终二进制，保留（R1 不清理候选二进制）":
      "Final binary — kept (R1 never deletes candidate binaries)",
    "构建产物附随文件，保留（R1 仅清理增量缓存）":
      "Build metadata file — kept (R1 cleans incremental cache only)",
    "未知文件，保留": "Unknown file — kept",
    "未知目录，保留": "Unknown directory — kept",
    "符号链接或特殊文件，保留": "Symlink or special file — kept",
    "仅统计，R1 不清理": "Statistics only — not cleaned in R1",
    "R1 仅支持 Rust 增量缓存清理，当前项目仅统计占用":
      "R1 only cleans Rust incremental cache; this project is statistics only",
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
  };
  if (s in exact) return exact[s];
  const rules: [RegExp, string][] = [
    [/^命中保护规则：(.+)$/, "Matches protection rule: $1"],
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
  ];
  for (const [re, rep] of rules) {
    if (re.test(s)) {
      s = s.replace(re, rep);
      break;
    }
  }
  // Translate embedded reason tokens (e.g. the captured reason after a prefix rule).
  const tokens = Object.entries(exact)
    .filter(([zh]) => zh.length > 2 && s.includes(zh))
    .sort((a, b) => b[0].length - a[0].length);
  for (const [zh, en] of tokens) s = s.split(zh).join(en);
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
  for (const item of items) {
    const s = normalizeStatus(item.status);
    if (s === "partially_completed") partial += 1;
    else if (s === "cancelled") cancelled += 1;
  }
  const completed = Math.max(0, summary.itemsCompleted - partial);
  const skipped = Math.max(0, summary.itemsSkipped - cancelled);
  return {
    completed,
    partial,
    cancelled,
    skipped,
    failed: summary.itemsFailed,
  };
}
