import type { MessageTable } from "../define";

export const cleanup: MessageTable = {
  "cleanup.title": ["清理中心", "Cleanup Center"],
  "cleanup.tab.dev": ["开发清理", "Developer Cleanup"],
  "cleanup.tab.disk": ["磁盘占用", "Disk Usage"],
  "cleanup.tab.history": ["历史", "History"],
  "cleanup.tab.settings": ["设置", "Settings"],
  "cleanup.sub.projects": ["项目", "Projects"],
  "cleanup.sub.worktrees": ["Worktree", "Worktrees"],
  "cleanup.unknown": ["未知", "Unknown"],
  "cleanup.close": ["关闭", "Close"],
  "cleanup.refresh": ["重新扫描", "Rescan"],
  "cleanup.scanning": ["正在扫描…", "Scanning…"],
  "cleanup.last_scan": ["最近扫描：{time}", "Last scan: {time}"],
  "cleanup.not_scanned": ["尚未扫描", "Not scanned"],
  "cleanup.scan_cancel": ["取消扫描", "Cancel scan"],
  "cleanup.scan_cancelling": ["正在取消…", "Cancelling…"],
  "cleanup.scan_cancelled": ["扫描已取消", "Scan cancelled"],
  "cleanup.scan_phase.discovering": ["正在发现项目", "Discovering projects"],
  "cleanup.scan_phase.inspecting": [
    "正在识别构建目录",
    "Inspecting build directories",
  ],
  "cleanup.scan_phase.sizing": ["正在统计占用", "Sizing projects"],
  "cleanup.scan_phase.worktrees": [
    "正在分析 Git Worktree",
    "Analyzing Git worktrees",
  ],
  "cleanup.scan_phase.finalizing": ["正在整理结果", "Finalizing results"],
  "cleanup.scan_phase.starting": ["正在准备扫描", "Preparing scan"],
  "cleanup.scan_entries": ["已扫描 {n} 项", "{n} entries scanned"],
  "cleanup.scan_projects": ["已发现 {n} 个项目", "{n} projects found"],
  "cleanup.scan_denied": ["无法访问 {n} 处", "{n} inaccessible"],
  "cleanup.scan_incomplete": [
    "部分目录无法访问或元数据读取失败，结果可能不完整。",
    "Some directories were inaccessible or metadata failed; results may be incomplete.",
  ],
  "cleanup.scan_errors_more": ["另有 {n} 条错误", "{n} more errors"],

  "cleanup.error.EMPTY_SELECTION": [
    "未选择任何可清理对象",
    "No cleanup target selected",
  ],
  "cleanup.error.CLEANUP_PLAN_INVALID_ITEM": [
    "候选对象不存在或已失效",
    "The selected candidate is invalid or stale",
  ],
  "cleanup.error.PLAN_EXPIRED": [
    "清理计划已过期，请重新扫描后生成计划",
    "The plan expired; rescan and generate a new plan",
  ],
  "cleanup.error.PLAN_ALREADY_EXECUTED": [
    "该计划已执行，不能重复执行",
    "This plan was already executed",
  ],
  "cleanup.error.CLEANUP_PLAN_ALREADY_STARTED": [
    "已有清理任务正在执行，请等待完成",
    "Another cleanup execution is already running",
  ],
  "cleanup.error.SCAN_CANCELLED": [
    "扫描已取消，请重新扫描",
    "The scan was cancelled; rescan first",
  ],
  "cleanup.error.CLEANUP_SCAN_IN_PROGRESS": [
    "扫描进行中，请等待完成",
    "A scan is still running",
  ],
  "cleanup.error.PROTECTED": [
    "目标命中保护规则，已阻止",
    "Blocked by a protection rule",
  ],
  "cleanup.error.BUILD_IN_PROGRESS": [
    "目标正在构建中，已跳过",
    "Target is building; skipped",
  ],
  "cleanup.error.BUILD_STATE_UNKNOWN": [
    "无法确认构建状态，已跳过",
    "Build state is unknown; skipped",
  ],
  "cleanup.error.DIR_CHANGED": [
    "目录或内容已变化，请重新扫描",
    "The directory or content changed; rescan",
  ],
  "cleanup.error.PERMISSION_DENIED": ["没有权限访问目标", "Permission denied"],
  "cleanup.error.NOT_FOUND": [
    "对象不存在或已失效",
    "Not found or no longer valid",
  ],
  "cleanup.error.INVALID_INPUT": ["输入无效", "Invalid input"],
  "cleanup.error.INTERNAL": ["内部错误", "Internal error"],
  "cleanup.error.PATH_NOT_ALLOWED": [
    "目标不在授权扫描范围内",
    "Target is outside the authorized scan scope",
  ],
  "cleanup.error.INTERNAL_ERROR": [
    "内部错误，请稍后重试",
    "Internal error; please retry",
  ],
  "cleanup.error.DATABASE_ERROR": [
    "数据库操作失败，请稍后重试",
    "Database operation failed; please retry",
  ],
  "cleanup.error.FAILED": ["操作失败", "Operation failed"],
  "cleanup.error.COMMAND_FAILED": [
    "官方清理命令执行失败",
    "Official cleanup command failed",
  ],
  "cleanup.error.UNSUPPORTED_PLATFORM": [
    "当前平台暂不支持该操作",
    "Not supported on this platform",
  ],
  "cleanup.error.PAYLOAD_INVALID": [
    "清理中心返回了无法解析的数据",
    "Cleanup Center returned unreadable data",
  ],
  "cleanup.error.VALIDATION_ERROR": ["输入无效", "Invalid input"],
  "cleanup.error.NETWORK_ERROR": ["网络操作失败", "Network operation failed"],
  "cleanup.error.UNKNOWN": ["未知错误", "Unknown error"],

  "cleanup.dev.subtitle": [
    "多项目占用分析、Rust 构建产物清理、Worktree 安全管理与多语言缓存清理。",
    "Multi-project size analysis, Rust build cleanup, worktree management and multi-ecosystem cache cleanup.",
  ],
  "cleanup.dev.add_root": ["添加开发目录", "Add dev folder"],
  "cleanup.dev.first_title": ["还没有扫描范围", "No scan scope yet"],
  "cleanup.dev.first_desc": [
    "添加存放代码的开发目录后，清理中心只会扫描你授权的目录，不会默认扫描整个磁盘或主目录。",
    "Add folders that contain your code. Cleanup Center only scans folders you authorize — never your whole disk or home directory by default.",
  ],
  "cleanup.dev.roots": ["开发根目录", "Dev roots"],
  "cleanup.dev.remove_root": ["移除开发目录 {path}", "Remove dev root {path}"],
  "cleanup.dev.add_root_hint": ["添加目录", "Add folder"],
  "cleanup.dev.manual_path": ["手动输入路径", "Enter path manually"],
  "cleanup.dev.path_placeholder": ["/Users/you/Develop", "/Users/you/Develop"],
  "cleanup.dev.path_confirm": ["添加", "Add"],
  "cleanup.dev.stat.projects": ["发现的项目", "Projects"],
  "cleanup.dev.stat.projects_hint": ["{n} 个开发根目录", "{n} dev roots"],
  "cleanup.dev.stat.total": ["已识别项目总占用", "Total project usage"],
  "cleanup.dev.stat.total_hint": [
    "含源码、构建产物、依赖与其他文件",
    "Source, build output, dependencies and other files",
  ],
  "cleanup.dev.stat.cleanable": ["当前可清理（估算）", "Cleanable (estimate)"],
  "cleanup.dev.stat.cleanable_hint": [
    "含 Rust 构建产物、依赖与可再生缓存（保守估算）",
    "Rust build output, dependencies and regenerable caches (conservative)",
  ],
  "cleanup.dev.stat.state": ["正在构建 / 受保护", "Building / Protected"],
  "cleanup.dev.stat.state_hint": [
    "正在构建 {building} 个 · 受保护 {protected} 个",
    "{building} building · {protected} protected",
  ],
  "cleanup.dev.search_placeholder": [
    "搜索项目名称、路径或仓库…",
    "Search project name, path or repo…",
  ],
  "cleanup.dev.filter.kind": ["全部语言", "All languages"],
  "cleanup.dev.filter.status": ["全部状态", "All statuses"],
  "cleanup.dev.filter.sort_label": ["排序", "Sort"],
  "cleanup.dev.sort.size": ["按总占用", "By total size"],
  "cleanup.dev.sort.build": ["按构建产物", "By build output"],
  "cleanup.dev.sort.cleanable": ["按可清理空间", "By cleanable space"],
  "cleanup.dev.sort.name": ["按名称", "By name"],
  "cleanup.dev.sort.activity": ["按最近活动", "By recent activity"],
  "cleanup.dev.only_cleanable": ["仅显示可清理", "Cleanable only"],
  "cleanup.dev.only_protected": ["仅显示受保护", "Protected only"],
  "cleanup.dev.clear_filters": ["清除筛选", "Clear filters"],
  "cleanup.dev.shown": [
    "当前筛选 {shown} · 可选 {eligible}",
    "Showing {shown} · selectable {eligible}",
  ],
  "cleanup.dev.col.project": ["项目", "Project"],
  "cleanup.dev.col.kind": ["类型", "Type"],
  "cleanup.dev.col.total": ["总占用", "Total"],
  "cleanup.dev.col.build": ["构建产物", "Build output"],
  "cleanup.dev.col.cleanable": ["可清理", "Cleanable"],
  "cleanup.dev.col.activity": ["最近活动", "Recent activity"],
  "cleanup.dev.col.status": ["状态", "Status"],
  "cleanup.dev.tag.workspace": ["Workspace", "Workspace"],
  "cleanup.dev.tag.custom": ["自定义目录", "Custom dir"],
  "cleanup.dev.activity_evidence": [
    "来自源码文件修改时间（mtime），非使用频率",
    "Source file mtime evidence, not usage frequency",
  ],
  "cleanup.dev.select_project": ["选择项目 {name}", "Select project {name}"],
  "cleanup.dev.selected_summary": [
    "已选 {projects} 个项目 · 将清理 {objects} 个对象 · 预计释放 {bytes}",
    "{projects} projects selected · {objects} items to clean · about {bytes} reclaimable",
  ],
  "cleanup.dev.skipped_summary": [
    "暂不可清理/受保护 {n} 个",
    "{n} unavailable or protected",
  ],
  "cleanup.dev.hidden_selected": [
    "另有 {n} 个已选项目不在当前筛选结果中",
    "{n} selected projects are hidden by the current filters",
  ],
  "cleanup.dev.cancel_hidden": ["取消隐藏已选", "Deselect hidden"],
  "cleanup.dev.select_all_projects": [
    "选择当前筛选结果中的全部可清理项目",
    "Select all cleanable projects in the filtered results",
  ],
  "cleanup.dev.bulk_protect": ["批量保护", "Protect selected"],
  "cleanup.dev.bulk_protect_note": ["批量保护", "Bulk protection"],
  "cleanup.dev.protect_done": [
    "已为 {n} 个项目添加保护规则",
    "Added protection rules for {n} projects",
  ],
  "cleanup.dev.protect_done_dup": [
    "已为 {added} 个项目添加保护规则（{duplicates} 个已存在）",
    "Added protection rules for {added} projects ({duplicates} already existed)",
  ],
  "cleanup.dev.protect_failed": [
    "批量保护失败：{msg}",
    "Protect failed: {msg}",
  ],
  "cleanup.dev.clear_selection": ["取消选择", "Clear selection"],
  "cleanup.dev.view_plan": ["生成清理计划", "Generate cleanup plan"],
  "cleanup.dev.no_selection": [
    "选择项目后可批量生成清理计划（Rust 构建产物、依赖与可再生缓存），仅通过安全复核的对象会进入计划。",
    "Select projects to build a cleanup plan (Rust build output, dependencies and regenerable caches); only objects passing safety checks are included.",
  ],
  "cleanup.dev.inspector.title": ["项目详情", "Project details"],
  "cleanup.dev.inspector.path": ["完整路径", "Full path"],
  "cleanup.dev.inspector.repo": ["仓库", "Repository"],
  "cleanup.dev.inspector.branch": ["分支", "Branch"],
  "cleanup.dev.inspector.worktree": ["Worktree 身份", "Worktree identity"],
  "cleanup.dev.inspector.main_worktree": ["主工作树", "Main worktree"],
  "cleanup.dev.inspector.linked_worktree": [
    "Linked Worktree",
    "Linked worktree",
  ],
  "cleanup.dev.inspector.components": ["占用构成", "Size breakdown"],
  "cleanup.dev.inspector.source": ["源码", "Source"],
  "cleanup.dev.inspector.build": ["构建产物", "Build output"],
  "cleanup.dev.inspector.deps": ["依赖", "Dependencies"],
  "cleanup.dev.inspector.other": ["其他", "Other"],
  "cleanup.dev.inspector.cleanable": ["可清理（估算）", "Cleanable (estimate)"],
  "cleanup.dev.inspector.protected": ["受保护/保留", "Protected / kept"],
  "cleanup.dev.inspector.impact": ["清理影响", "Cleanup impact"],
  "cleanup.dev.inspector.impact_text": [
    "仅清理经校验的构建缓存、依赖与可再生缓存（Rust 增量/Profile/构建单元与多语言依赖缓存）；直接删除且不可恢复，下次构建或安装可能需要重新下载或编译。不会删除源代码、最终二进制、受保护内容或计划之外的文件。",
    "Only verified build caches, dependencies and regenerable caches are removed (Rust incremental/profile/build units and multi-ecosystem dependency caches). Deletion is permanent; the next build or install may take longer or need network access. Source code, final binaries, protected content and out-of-plan files are never deleted.",
  ],
  "cleanup.dev.inspector.reasons": ["原因说明", "Notes"],
  "cleanup.dev.inspector.open_rust": [
    "查看 Rust 构建产物",
    "View Rust artifacts",
  ],
  "cleanup.dev.inspector.reveal": ["在访达中显示", "Reveal in Finder"],
  "cleanup.dev.status.cleanable": ["可清理", "Cleanable"],
  "cleanup.dev.status.building": ["正在构建", "Building"],
  "cleanup.dev.status.protected": ["受保护", "Protected"],
  "cleanup.dev.status.unknown": ["状态未知", "Unknown"],
  "cleanup.dev.status.idle": ["暂无可清理", "No cache"],
  "cleanup.dev.statusfilter.all": ["全部状态", "All statuses"],
  "cleanup.dev.statusfilter.cleanable": ["可清理", "Cleanable"],
  "cleanup.dev.statusfilter.building": ["正在构建", "Building"],
  "cleanup.dev.statusfilter.protected": ["受保护", "Protected"],
  "cleanup.dev.statusfilter.unknown": ["状态未知", "Unknown"],
  "cleanup.dev.statusfilter.idle": ["暂无可清理", "No cache"],
  "cleanup.dev.kindfilter.all": ["全部语言", "All types"],
  "cleanup.dev.filters.count": [
    "显示第 {from}–{to} 项，共 {total} 项",
    "Showing {from}–{to} of {total}",
  ],
  "cleanup.dev.prev": ["上一页", "Previous"],
  "cleanup.dev.next": ["下一页", "Next"],
  "cleanup.dev.page": ["第 {page} / {pages} 页", "Page {page} of {pages}"],
  "cleanup.dev.only_rust_note": [
    "当前可清理对象按生态与安全状态判定",
    "Cleanable objects are determined per ecosystem and safety checks",
  ],
  "cleanup.dev.picker_failed": [
    "无法打开目录选择器，请手动输入路径：{msg}",
    "Could not open the folder picker; enter a path manually: {msg}",
  ],

  "cleanup.rust.title": ["Rust 构建产物", "Rust build artifacts"],
  "cleanup.rust.subtitle": [
    "基于 cargo metadata 识别 target / build 目录；清理前会重新验证构建状态与目录内容。",
    "target / build directories come from cargo metadata; build state and directory contents are re-verified before cleanup.",
  ],
  "cleanup.rust.target_dir": ["target 目录", "target dir"],
  "cleanup.rust.build_dir": ["build-dir", "build dir"],
  "cleanup.rust.same_dir": [
    "build_directory 与 target 相同",
    "build_directory equals target",
  ],
  "cleanup.rust.workspace": ["Workspace", "Workspace"],
  "cleanup.rust.cargo_version": ["Cargo 版本", "Cargo version"],
  "cleanup.rust.verified": ["已验证", "Verified"],
  "cleanup.rust.unverified": [
    "未验证，暂不清理",
    "Unverified — cleanup disabled",
  ],
  "cleanup.rust.build_state.idle": ["未在编译", "Not building"],
  "cleanup.rust.build_state.building": ["正在构建", "Building"],
  "cleanup.rust.build_state.unknown": ["构建状态未知", "Build state unknown"],
  "cleanup.rust.build_state.not_applicable": [
    "无 Rust 构建目录",
    "No Rust build dir",
  ],
  "cleanup.rust.shared_notice": [
    "共享构建目录：多个项目共用同一 target，默认保护，不提供清理。",
    "Shared build directory: several projects use this target; protected and not cleanable.",
  ],
  "cleanup.rust.outside_notice": [
    "构建目录位于授权扫描范围之外，不会自动扩大扫描范围。",
    "The build directory is outside the authorized scan scope; the scope is never expanded automatically.",
  ],
  "cleanup.rust.section_protected": [
    "受保护/保留 {n} 项",
    "{n} protected / kept",
  ],
  "cleanup.rust.section_unknown": ["状态未知 {n} 项", "{n} unknown"],
  "cleanup.rust.mode_suffix": [
    "仅清理增量缓存单元",
    "Incremental cache units only",
  ],
  "cleanup.rust.col.profile": ["Profile", "Profile"],
  "cleanup.rust.col.size": ["占用", "Size"],
  "cleanup.rust.row.reclaimable": [
    "预计释放 {bytes}",
    "About {bytes} reclaimable",
  ],
  "cleanup.rust.row.shared_hardlink": [
    "其中 {bytes} 为共享硬链接占用，删除本目录不会释放这些块",
    "{bytes} is shared hardlink usage; deleting this directory does not free those blocks",
  ],
  "cleanup.rust.expand_details": ["技术详情", "Technical details"],
  "cleanup.rust.detail_path": ["路径", "Path"],
  "cleanup.rust.detail_files": ["文件数", "Files"],
  "cleanup.rust.detail_mtime": ["最近文件修改", "Newest file mtime"],
  "cleanup.rust.detail_lock": ["构建锁", "Build lock"],
  "cleanup.rust.detail_lock_present": ["已读取并验证", "Read and verified"],
  "cleanup.rust.detail_logical": ["{n} 字节（逻辑大小）", "{n} bytes logical"],
  "cleanup.rust.selected_summary": [
    "已选 {n} 项 · 预计释放 {bytes}（直接删除；可重新构建，不可恢复）",
    "{n} selected · about {bytes} reclaimable (permanent delete; regenerable, not recoverable)",
  ],
  "cleanup.rust.select_all": ["全选可清理", "Select all cleanable"],
  "cleanup.rust.clear_selection": ["取消全选", "Clear selection"],
  "cleanup.rust.back_projects": ["返回项目", "Back to projects"],
  "cleanup.rust.generate_plan": ["生成清理计划", "Generate cleanup plan"],
  "cleanup.rust.empty_title": [
    "该项目不是 Rust 项目或没有 Cargo.toml",
    "Not a Rust project or no Cargo.toml",
  ],
  "cleanup.rust.empty_desc": [
    "当前深度清理支持 Rust 项目构建产物。",
    "Deep build cleanup currently supports Rust projects.",
  ],
  "cleanup.rust.no_profiles": [
    "没有发现 Cargo 构建目录（可能尚未构建）。",
    "No Cargo build profile found (the project may not be built yet).",
  ],
  "cleanup.rust.project_not_found": [
    "项目不存在或已被移除",
    "Project not found or removed",
  ],
  "cleanup.rust.status.cleanable": ["可清理", "Cleanable"],
  "cleanup.rust.status.stat": ["仅统计", "Stats only"],
  "cleanup.rust.status.protected": ["受保护", "Protected"],
  "cleanup.rust.status.blocked": ["已阻止", "Blocked"],
  "cleanup.rust.status.unknown": ["未知", "Unknown"],
  "cleanup.rust.custom_dir_note": ["自定义构建目录", "Custom build directory"],
  "cleanup.rust.selection_cleared": [
    "当前没有可清理的对象",
    "No cleanable objects currently",
  ],

  "cleanup.wt.title": ["Git Worktree", "Git Worktree"],
  "cleanup.wt.subtitle": [
    "按仓库查看 Worktree 的占用、合并状态与保护原因；可仅清理构建产物，或安全移除已确认安全的工作树并保留分支。",
    "Inspect worktree usage, integration state and protection reasons by repository; clean build artifacts only, or safely remove confirmed worktrees while keeping branches.",
  ],
  "cleanup.wt.search": [
    "搜索 Worktree、分支或仓库…",
    "Search worktree, branch or repo…",
  ],
  "cleanup.wt.status.all": ["全部状态", "All"],
  "cleanup.wt.status.integrated": ["明确已集成", "Integrated"],
  "cleanup.wt.status.suspect": [
    "疑似已集成（仅内容证据）",
    "Suspected (content evidence only)",
  ],
  "cleanup.wt.status.unmerged": ["未合并", "Unmerged"],
  "cleanup.wt.status.unknown": ["无法确认", "Unknown"],
  "cleanup.wt.status.protected": ["受保护/阻止", "Protected"],
  "cleanup.wt.sort.size": ["按占用排序", "By size"],
  "cleanup.wt.sort.name": ["按名称排序", "By name"],
  "cleanup.wt.expand_all": ["全部展开", "Expand all"],
  "cleanup.wt.collapse_all": ["全部折叠", "Collapse all"],
  "cleanup.wt.repo_summary": [
    "{count} 个 Worktree · 总占用 {total} · 可清理构建产物 {cleanable}",
    "{count} worktrees · {total} total · {cleanable} cleanable build cache",
  ],
  "cleanup.wt.col.worktree": ["Worktree / 分支", "Worktree / branch"],
  "cleanup.wt.col.total": ["总占用", "Total"],
  "cleanup.wt.col.build": ["构建产物", "Build output"],
  "cleanup.wt.col.git": ["Git 状态", "Git state"],
  "cleanup.wt.col.integration": ["合并状态", "Integration"],
  "cleanup.wt.col.action": ["说明", "Notes"],
  "cleanup.wt.main": ["主工作树", "Main worktree"],
  "cleanup.wt.git.clean": ["干净", "Clean"],
  "cleanup.wt.git.dirty": ["已修改 {n}", "{n} modified"],
  "cleanup.wt.git.staged": ["暂存 {n}", "{n} staged"],
  "cleanup.wt.git.untracked": ["未跟踪 {n}", "{n} untracked"],
  "cleanup.wt.git.conflict": ["冲突 {n}", "{n} conflicted"],
  "cleanup.wt.git.protected": ["受保护文件 {n}", "{n} protected files"],
  "cleanup.wt.git.building": ["正在编译", "Building"],
  "cleanup.wt.git.unknown": ["状态未知", "Status unknown"],
  "cleanup.wt.git.locked": ["已锁定", "Locked"],
  "cleanup.wt.git.detached": ["分离 HEAD", "Detached HEAD"],
  "cleanup.wt.git.prunable": ["失效注册记录", "Prunable"],
  "cleanup.wt.action.clean_build": ["仅清理构建产物", "Clean build cache"],
  "cleanup.wt.action.readonly": ["只读分析", "Read-only"],
  "cleanup.wt.detail.repo": ["所属仓库", "Repository"],
  "cleanup.wt.detail.branch": ["分支", "Branch"],
  "cleanup.wt.detail.head": ["HEAD", "HEAD"],
  "cleanup.wt.detail.main": ["主工作树", "Main worktree"],
  "cleanup.wt.detail.yes": ["是", "Yes"],
  "cleanup.wt.detail.no": ["否", "No"],
  "cleanup.wt.detail.locked": ["已锁定", "Locked"],
  "cleanup.wt.detail.evidence": ["合并依据", "Integration evidence"],
  "cleanup.wt.detail.changes": ["未提交修改", "Local changes"],
  "cleanup.wt.detail.changes_value": [
    "{dirty} 处修改 · {staged} 处暂存 · {untracked} 个未跟踪",
    "{dirty} modified · {staged} staged · {untracked} untracked",
  ],
  "cleanup.wt.detail.activity": ["活动任务", "Active tasks"],
  "cleanup.wt.detail.protected_files": [
    "受保护本地文件",
    "Protected local files",
  ],
  "cleanup.wt.detail.protected_none": ["无", "None"],
  "cleanup.wt.detail.reasons": ["保护与阻止原因", "Protection notes"],
  "cleanup.wt.detail.size": ["占用构成", "Size breakdown"],
  "cleanup.wt.detail.build": ["构建产物", "Build"],
  "cleanup.wt.detail.source": ["源码", "Source"],
  "cleanup.wt.detail.other": ["依赖与其他", "Deps & other"],
  "cleanup.wt.detail.cleanable": [
    "可清理构建产物（估算）",
    "Cleanable build cache (estimate)",
  ],
  "cleanup.wt.detail.clean_build": [
    "仅清理构建产物（{bytes}）",
    "Clean build cache only ({bytes})",
  ],
  "cleanup.wt.detail.reveal": ["在访达中显示", "Reveal in Finder"],
  "cleanup.wt.detail.r2_note": [
    "工作树移除使用 Git 官方命令且不带 --force；仅在合并证据、dirty/ignored/活跃状态等全部复核通过后可执行，分支始终保留。",
    "Worktree removal uses official Git without --force only after ancestry, dirty/ignored/active checks pass; branches are always preserved.",
  ],
  "cleanup.wt.detail.outside": [
    "该 Worktree 不在授权扫描范围内，仅显示 Git 注册信息，不读取内容，不提供清理。",
    "This worktree is outside the authorized scan scope: only Git registry info is shown; contents are not read and cleanup is disabled.",
  ],
  "cleanup.wt.detail.inaccessible": ["目录不可访问", "Directory unavailable"],
  "cleanup.wt.reveal_failed": [
    "无法在访达中定位：{msg}",
    "Could not reveal in Finder: {msg}",
  ],
  "cleanup.wt.empty": [
    "扫描范围内没有发现 Git Worktree",
    "No Git worktree found in the scan scope",
  ],
  "cleanup.wt.empty_desc": [
    "添加包含 Git 仓库的开发目录后重新扫描。",
    "Add a dev folder containing Git repositories and rescan.",
  ],
  "cleanup.wt.select_all_visible": [
    "选择当前筛选结果中可安全处理的工作树",
    "Select all safely actionable worktrees in the filtered results",
  ],
  "cleanup.wt.hidden_selected": [
    "另有 {n} 个已选工作树不在当前筛选结果中",
    "{n} selected worktrees are hidden by the current filters",
  ],
  "cleanup.wt.selected_summary": [
    "已选 {n} 项 · 预计释放 {bytes}",
    "{n} selected · about {bytes} reclaimable",
  ],
  "cleanup.wt.generate_plan": ["生成清理计划", "Generate cleanup plan"],
  "cleanup.wt.open_rust": ["查看 Rust 构建产物", "View Rust artifacts"],

  "cleanup.disk.title": ["磁盘占用", "Disk usage"],
  "cleanup.disk.subtitle": [
    "与开发项目 / Worktree 同源的基础占用汇总（不额外全盘扫描）。",
    "Basic usage summary from the same scan as projects and worktrees (no extra full-disk scan).",
  ],
  "cleanup.disk.total": ["已识别项目总占用", "Total project usage"],
  "cleanup.disk.build": ["构建产物", "Build output"],
  "cleanup.disk.cleanable": ["可清理（估算）", "Cleanable (estimate)"],
  "cleanup.disk.worktrees": ["Worktree 总占用", "Worktree total"],
  "cleanup.disk.projects_panel": ["项目占用", "Projects by size"],
  "cleanup.disk.repos_panel": ["Worktree 仓库汇总", "Worktree repos"],
  "cleanup.disk.col.project": ["项目", "Project"],
  "cleanup.disk.col.total": ["总占用", "Total"],
  "cleanup.disk.col.source": ["源码", "Source"],
  "cleanup.disk.col.build": ["构建产物", "Build output"],
  "cleanup.disk.col.deps": ["依赖", "Deps"],
  "cleanup.disk.col.other": ["其他", "Other"],
  "cleanup.disk.col.cleanable": ["可清理", "Cleanable"],
  "cleanup.disk.view_rust": ["查看 Rust", "View Rust"],
  "cleanup.disk.view_wt": ["查看", "View"],
  "cleanup.disk.no_scan": ["尚无扫描结果", "No scan result yet"],
  "cleanup.disk.no_scan_desc": [
    "请先在「开发清理」中添加开发目录并扫描。",
    "Add dev folders and scan in Developer Cleanup first.",
  ],
  "cleanup.disk.goto_dev": ["前往开发清理", "Open Developer Cleanup"],
  "cleanup.disk.note": [
    "占用按实际分配块（st_blocks）统计；APFS 克隆/快照共享空间可能使实际释放小于估算；硬链接按 inode 去重。",
    "Usage is based on allocated blocks (st_blocks); APFS clones/snapshots may make actual freeing lower than estimates; hardlinks are deduplicated by inode.",
  ],
  "cleanup.disk.worktree_count": ["{n} 个 Worktree", "{n} worktrees"],
  "cleanup.disk.wt_total": ["总占用 {total}", "{total} total"],
  "cleanup.disk.wt_cleanable": [
    "可清理构建产物 {bytes}",
    "{cleanable} cleanable build cache",
  ],

  "cleanup.history.title": ["清理历史", "Cleanup history"],
  "cleanup.history.subtitle": [
    "每次清理的计划范围、实际结果与错误都会记录；只保存必要元数据，不保存文件内容或凭据。",
    "Each cleanup records its plan scope, actual outcomes and errors. Only metadata is stored — never file contents or credentials.",
  ],
  "cleanup.history.empty": ["暂无清理记录", "No cleanup history yet"],
  "cleanup.history.empty_desc": [
    "完成一次清理后，结果会显示在这里。",
    "Results will appear here after a cleanup finishes.",
  ],
  "cleanup.history.col.time": ["时间", "Time"],
  "cleanup.history.col.status": ["状态", "Status"],
  "cleanup.history.col.items": ["对象", "Items"],
  "cleanup.history.col.freed": [
    "已清理文件占用（估算）",
    "Cleaned usage (est.)",
  ],
  "cleanup.history.col.delta": ["卷可用空间变化", "Volume delta"],
  "cleanup.history.col.skipped": ["跳过/失败", "Skipped / failed"],
  "cleanup.history.detail.title": ["历史详情", "History detail"],
  "cleanup.history.detail.started": ["开始时间", "Started"],
  "cleanup.history.detail.finished": ["结束时间", "Finished"],
  "cleanup.history.detail.kind.rust_incremental": [
    "Rust 增量缓存清理",
    "Rust incremental cleanup",
  ],
  "cleanup.history.detail.total_items": ["对象数量", "Total items"],
  "cleanup.history.detail.completed": ["完成", "Completed"],
  "cleanup.history.detail.partially_completed": [
    "部分完成",
    "Partially completed",
  ],
  "cleanup.history.detail.cancelled_items": ["已取消", "Cancelled"],
  "cleanup.history.detail.skipped_items": ["跳过", "Skipped"],
  "cleanup.history.detail.failed_items": ["失败", "Failed"],
  "cleanup.history.detail.interrupted_items": [
    "已中断（结果需复核）",
    "Interrupted (needs review)",
  ],
  "cleanup.history.detail.freed_bytes": [
    "已清理文件计入空间（累计分配估算）",
    "Cleaned file usage (cumulative allocated estimate)",
  ],
  "cleanup.history.detail.observed": [
    "观察到的卷可用空间变化（仅供参考）",
    "Observed volume free-space change (reference only)",
  ],
  "cleanup.history.detail.hardlink": [
    "删除时仍与其他链接共享的硬链接块",
    "Hardlink blocks still shared when unlinked",
  ],
  "cleanup.history.detail.note": [
    "卷可用空间受其他进程、系统快照与未释放句柄影响，不作为本次释放的保证。",
    "Volume free space is affected by other processes, snapshots and open handles; it is not a guarantee of freed bytes.",
  ],
  "cleanup.history.detail.no_items": ["无明细", "No items"],
  "cleanup.history.detail.config_unavailable": [
    "该历史记录缺少逐项明细",
    "Item details are unavailable for this record",
  ],
  "cleanup.history.detail.pending_items": [
    "执行开始时已记录意图，但未写入结果（应用可能异常退出；不会自动继续）",
    "Intent was recorded but no result was written (the app may have exited; execution is never resumed automatically)",
  ],
  "cleanup.history.reload": ["刷新", "Refresh"],

  "cleanup.status.pending": ["等待中", "Pending"],
  "cleanup.status.running": ["执行中", "Running"],
  "cleanup.status.completed": ["全部完成", "All completed"],
  "cleanup.status.partially_completed": ["部分完成", "Partially completed"],
  "cleanup.status.skipped": [
    "已跳过（未删除任何对象）",
    "Skipped — nothing deleted",
  ],
  "cleanup.status.cancelled": ["已取消", "Cancelled"],
  "cleanup.status.failed": ["失败", "Failed"],
  "cleanup.status.expired": ["已过期", "Expired"],
  "cleanup.status.recovery_required": ["上次执行被中断", "Interrupted"],

  "cleanup.outcome.completed": ["已完成", "Completed"],
  "cleanup.outcome.partially_completed": ["部分完成", "Partially completed"],
  "cleanup.outcome.skipped": ["已跳过", "Skipped"],
  "cleanup.outcome.blocked": ["已阻止", "Blocked"],
  "cleanup.outcome.failed": ["失败", "Failed"],
  "cleanup.outcome.cancelled": ["已取消", "Cancelled"],
  "cleanup.outcome.interrupted": ["已中断", "Interrupted"],
  "cleanup.outcome.pending": ["待执行", "Pending"],
  "cleanup.outcome.running": ["执行中", "Running"],
  "cleanup.outcome.unknown": ["未知", "Unknown"],

  "cleanup.plan.title.confirm": ["确认清理计划", "Confirm cleanup plan"],
  "cleanup.plan.title.running": ["正在清理", "Cleaning"],
  "cleanup.plan.title.result": ["清理结果", "Cleanup result"],
  "cleanup.plan.title.lost": ["执行结果无法确认", "Execution result unknown"],
  "cleanup.plan.lost_desc": [
    "无法确认清理计划的执行结果（轮询持续失败或计划已失效）。请关闭后重新扫描查看当前状态；不会再次提供确认按钮。",
    "The cleanup result could not be confirmed (polling kept failing or the plan expired). Close and rescan to inspect the current state; confirmation is disabled.",
  ],
  "cleanup.plan.summary": [
    "将清理 {items} 个对象 · 预计释放 {bytes}",
    "{items} items · about {bytes} reclaimable",
  ],
  "cleanup.plan.size": ["预计释放", "Est. reclaimable"],
  "cleanup.plan.action": ["处理方式", "Action"],
  "cleanup.plan.action.direct_delete": ["直接删除", "Delete permanently"],
  "cleanup.plan.type": ["清理类型", "Cleanup type"],
  "cleanup.plan.type.incremental": [
    "Rust 增量编译缓存（可重新构建）",
    "Rust incremental build cache (regenerable)",
  ],
  "cleanup.plan.warning_irreversible": [
    "直接删除不可恢复。",
    "Deletion is permanent and cannot be undone.",
  ],
  "cleanup.plan.warning_rebuild": [
    "下次构建可能需要更长时间。",
    "The next build may take longer.",
  ],
  "cleanup.plan.warning_safe": [
    "不会删除源代码、最终二进制、未知文件或受保护内容。",
    "Source code, final binaries, unknown files and protected content are never deleted.",
  ],
  "cleanup.plan.warning_safe_assets": [
    "不会删除项目源代码、受保护内容或计划之外的文件；仅清理计划列出的缓存与依赖。",
    "Project source code, protected content and out-of-plan files are never deleted; only listed caches and dependencies are cleaned.",
  ],
  "cleanup.plan.warning_reinstall": [
    "依赖需要重新安装，恢复时可能需要联网并受离线/私有源影响。",
    "Dependencies must be reinstalled; recovery may need network access and can be affected by offline/private registries.",
  ],
  "cleanup.plan.warning_network": [
    "部分操作需要联网重新下载。",
    "Some actions require network access to download content again.",
  ],
  "cleanup.plan.warning_estimate": [
    "预计释放不含与其他位置共享的硬链接块；卷可用空间变化仅作参考，不保证等于本次清理计入的空间。",
    "The estimate excludes shared hardlink blocks; the observed volume delta is reference only, not a guarantee of cleaned file usage.",
  ],
  "cleanup.plan.skipped_title": ["已跳过 / 不可清理 {n} 项", "{n} skipped"],
  "cleanup.plan.skipped_hint": [
    "这些对象已从计划中排除，不会执行删除。",
    "These objects were excluded from the plan and will not be deleted.",
  ],
  "cleanup.plan.running_current": [
    "当前项目：{name}",
    "Current project: {name}",
  ],
  "cleanup.plan.running_current_path": [
    "当前路径：{path}",
    "Current path: {path}",
  ],
  "cleanup.plan.running_stats": [
    "已完成 {completed} · 已跳过 {skipped} · 失败 {failed}",
    "{completed} completed · {skipped} skipped · {failed} failed",
  ],
  "cleanup.plan.running_cancel": ["取消清理", "Cancel cleanup"],
  "cleanup.plan.running_cancelling": [
    "正在取消，已删除的对象不会恢复…",
    "Cancelling; already deleted items are not restored…",
  ],
  "cleanup.plan.expires": ["计划有效期至 {time}", "Plan expires at {time}"],
  "cleanup.plan.result.completed": ["全部完成", "All completed"],
  "cleanup.plan.result.partially": ["部分完成", "Partially completed"],
  "cleanup.plan.result.cancelled": ["清理已取消", "Cleanup cancelled"],
  "cleanup.plan.result.failed": ["执行失败", "Execution failed"],
  "cleanup.plan.result.interrupted": [
    "上次执行被中断，结果需复核",
    "Execution was interrupted; results need review",
  ],
  "cleanup.plan.result.interrupted_items": [
    "{n} 项结果不确定，未计入成功或失败",
    "{n} items have uncertain results and are not counted as succeeded or failed",
  ],
  "cleanup.plan.result.skipped_all": [
    "已跳过（未执行任何删除）",
    "Skipped — nothing was deleted",
  ],
  "cleanup.plan.result.deleted_items": ["已完成对象", "Completed items"],
  "cleanup.plan.result.partial_note": [
    "另有 {n} 项部分完成",
    "{n} partially completed",
  ],
  "cleanup.plan.result.cancelled_items": ["另有 {n} 项已取消", "{n} cancelled"],
  "cleanup.plan.result.deleted_bytes": [
    "已清理文件计入空间（累计分配估算）",
    "Cleaned file usage (cumulative allocated estimate)",
  ],
  "cleanup.plan.result.volume_delta": [
    "观察到的卷可用空间变化（参考）",
    "Observed volume available change (reference)",
  ],
  "cleanup.plan.result.hardlink": [
    "删除时仍与其他链接共享的硬链接块：{bytes}（若其他链接随后也被清理，这些空间会按最后一个链接计入已清理空间）",
    "Hardlink blocks still shared when unlinked: {bytes} (if other links are cleaned later, they are counted as cleaned usage when the last link is removed)",
  ],
  "cleanup.plan.result.skipped": ["跳过 {n}", "{n} skipped"],
  "cleanup.plan.result.failed_count": ["失败 {n}", "{n} failed"],
  "cleanup.plan.result.volume_note": [
    "卷可用空间受其他进程、系统快照与未释放句柄影响，仅作对照，不保证等于本次清理文件计入的空间。",
    "Volume free space is affected by other processes, snapshots and open handles; it is reference only and not a guarantee of cleaned file usage.",
  ],
  "cleanup.plan.result.cancel_note": [
    "取消前已删除的对象不会恢复。",
    "Items deleted before cancellation are not restored.",
  ],
  "cleanup.plan.result.reasons_title": [
    "逐项结果与原因",
    "Per-item outcomes and reasons",
  ],
  "cleanup.plan.planned_shared": [
    "共享硬链接占用 {bytes} 不计入预计释放",
    "Shared hardlink usage {bytes} is excluded from the estimate",
  ],

  "cleanup.settings.title": ["清理中心设置", "Cleanup Center settings"],
  "cleanup.settings.subtitle": [
    "配置扫描范围、排除与永久保护；只扫描你明确授权的目录。",
    "Configure scan scope, exclusions and permanent protections; only folders you explicitly authorize are scanned.",
  ],
  "cleanup.settings.scope": ["扫描范围", "Scan scope"],
  "cleanup.settings.scope_hint": [
    "清理中心不会默认扫描整个磁盘或主目录。",
    "Cleanup Center never scans the whole disk or home directory by default.",
  ],
  "cleanup.settings.add_folder": ["添加开发目录", "Add dev folder"],
  "cleanup.settings.add_path": ["输入路径", "Enter path"],
  "cleanup.settings.roots_empty": [
    "尚未配置开发目录",
    "No dev folders configured",
  ],
  "cleanup.settings.remove": ["移除", "Remove"],
  "cleanup.settings.scan": ["重新扫描", "Rescan"],
  "cleanup.settings.options": ["清理选项", "Cleanup options"],
  "cleanup.settings.keep_days": [
    "默认勾选保留期（天）",
    "Default selection retention (days)",
  ],
  "cleanup.settings.keep_days_hint": [
    "仅影响默认勾选：最近 N 天内有更新的增量缓存默认不勾选；0 表示全部可默认勾选。",
    "Affects default selection only: incremental caches newer than N days are not preselected; 0 preselects all cleanable units.",
  ],
  "cleanup.settings.concurrency": ["扫描并发", "Scan concurrency"],
  "cleanup.settings.concurrency_hint": [
    "同时统计的项目数量（1–4）。",
    "Number of projects sized concurrently (1–4).",
  ],
  "cleanup.settings.ttl": ["计划有效期（分钟）", "Plan validity (minutes)"],
  "cleanup.settings.ttl_hint": [
    "过期计划不可执行（5–60 分钟）。",
    "Expired plans cannot be executed (5–60 minutes).",
  ],
  "cleanup.settings.save": ["保存设置", "Save settings"],
  "cleanup.settings.saved": [
    "设置已保存，重新扫描后默认勾选会按新保留期计算。",
    "Settings saved; rescan to apply the new retention to default selection.",
  ],
  "cleanup.settings.exclude_title": ["排除路径", "Excluded paths"],
  "cleanup.settings.exclude_hint": [
    "排除的目录不会被扫描，也不会成为清理对象。",
    "Excluded folders are not scanned and never become cleanup targets.",
  ],
  "cleanup.settings.exclude_placeholder": [
    "绝对路径，例如 /Users/you/Develop/old",
    "Absolute path, e.g. /Users/you/Develop/old",
  ],
  "cleanup.settings.exclude_add": ["添加排除", "Add exclusion"],
  "cleanup.settings.protect_title": ["保护规则", "Protection rules"],
  "cleanup.settings.protect_hint": [
    "保护规则优先级最高：命中路径及其子路径在任何入口都不可清理。内置保护不可关闭。",
    "Protection rules have the highest priority: matching paths and descendants can never be cleaned. Built-ins cannot be disabled.",
  ],
  "cleanup.settings.protect_kind.path": ["路径", "Path"],
  "cleanup.settings.protect_kind.pattern": ["模式（glob）", "Pattern (glob)"],
  "cleanup.settings.protect_kind_label": ["规则类型", "Rule type"],
  "cleanup.settings.protect_placeholder": [
    "绝对路径，或模式（如 **/*.secret）",
    "Absolute path or pattern (e.g. **/*.secret)",
  ],
  "cleanup.settings.protect_note_placeholder": [
    "备注（可选）",
    "Note (optional)",
  ],
  "cleanup.settings.protect_add": ["添加保护", "Add protection"],
  "cleanup.settings.protect_builtin": [
    "内置保护（只读）",
    "Built-in protections (read-only)",
  ],
  "cleanup.settings.protect_empty": ["暂无自定义规则", "No custom rules"],
  "cleanup.settings.kind.path": ["路径", "Path"],
  "cleanup.settings.kind.pattern": ["模式", "Pattern"],
  "cleanup.settings.kind.exclude": ["排除", "Exclude"],
  "cleanup.settings.remove_rule": ["移除规则", "Remove rule"],
  "cleanup.settings.permissions_title": [
    "权限与安全说明",
    "Permissions & safety",
  ],
  "cleanup.settings.perm1": [
    "全部能力使用普通用户权限，不请求管理员权限、不安装 Helper、不修改系统网络或其他应用。",
    "Everything runs with normal user privileges: no admin rights, no helper, no changes to system network or other apps.",
  ],
  "cleanup.settings.perm2": [
    "无法访问的目录会如实显示，不会计为 0 B 或已清理。",
    "Inaccessible directories are reported honestly and never counted as 0 B or cleaned.",
  ],
  "cleanup.settings.perm3": [
    "清理前重新验证保护规则、Cargo 构建锁与目录内容；复核只会跳过或缩小范围。",
    "Protection rules, Cargo build locks and directory contents are re-verified before deletion; revalidation can only skip or shrink the plan.",
  ],
  "cleanup.settings.perm4": [
    "没有后台常驻服务、定时清理或 MCP 清理入口；应用退出后不留扫描进程。",
    "No daemon, scheduled cleanup or MCP cleanup entry; closing the app leaves no scan processes.",
  ],
  "cleanup.settings.perm5": [
    "历史记录只保存必要元数据，不保存文件内容、密钥、.env 或会话数据。",
    "History stores only required metadata — never file contents, secrets, .env or session data.",
  ],
  "cleanup.settings.add_rule_failed": ["添加失败", "Failed to add"],
  "cleanup.settings.picker_failed": [
    "无法打开目录选择器，请手动输入路径。",
    "Could not open the folder picker; enter a path manually.",
  ],

  "cleanup.reason.COMPLETED": ["已删除增量缓存", "Incremental cache deleted"],
  "cleanup.reason.ASSET_CLEANED": ["已清理所选资源", "Selected asset cleaned"],
  "cleanup.reason.WORKTREE_REMOVED": [
    "工作树已移除，关联分支已保留",
    "Worktree removed; branch preserved",
  ],
  "cleanup.reason.WORKTREE_PRUNED": [
    "已移除失效注册记录，其他注册与分支保持不变",
    "Stale registration removed; other worktrees and branches unchanged",
  ],
  "cleanup.reason.CANCELLED": ["已取消", "Cancelled"],
  "cleanup.reason.DIR_CHANGED": [
    "目录或内容已变化，已跳过",
    "Directory or contents changed — skipped",
  ],
  "cleanup.reason.BUILD_IN_PROGRESS": [
    "目标正在构建，已跳过",
    "Target is building — skipped",
  ],
  "cleanup.reason.BUILD_STATE_UNKNOWN": [
    "构建状态未知，已跳过",
    "Build state unknown — skipped",
  ],
  "cleanup.reason.PROTECTED": [
    "命中保护规则，已跳过",
    "Blocked by protection rule — skipped",
  ],
  "cleanup.reason.PERMISSION_DENIED": [
    "没有权限，已跳过",
    "Permission denied — skipped",
  ],
  "cleanup.reason.PATH_NOT_ALLOWED": [
    "不在授权扫描范围，已跳过",
    "Outside authorized scan scope — skipped",
  ],
  "cleanup.reason.INTERRUPTED": [
    "执行被中断，不会自动继续",
    "Interrupted — never resumed automatically",
  ],
  "cleanup.rust.other_projects": [
    "另有 {n} 项已选来自其他项目",
    "{n} selected items belong to other projects",
  ],
  "cleanup.history.view_details": ["查看详情", "View details"],
  "cleanup.settings.builtin.system.value": [
    "/System, /usr（除 /usr/local）、/Library、/private/etc、/bin、/sbin、/dev",
    "/System, /usr (except /usr/local), /Library, /private/etc, /bin, /sbin, /dev",
  ],
  "cleanup.settings.builtin.system.note": [
    "系统关键路径，永不扫描清理",
    "Critical system paths — never scanned or cleaned",
  ],
  "cleanup.settings.builtin.secrets.value": [
    "**/.env*, **/*.pem, **/*.key, **/*.p12, **/*.p8, **/*.jks, **/*.keystore, **/id_rsa*, **/id_ed25519*, **/credentials*",
    "**/.env*, **/*.pem, **/*.key, **/*.p12, **/*.p8, **/*.jks, **/*.keystore, **/id_rsa*, **/id_ed25519*, **/credentials*",
  ],
  "cleanup.settings.builtin.secrets.note": [
    "环境变量、密钥与凭据",
    "Environment files, keys and credentials",
  ],
  "cleanup.settings.builtin.ssh.value": [
    "**/.ssh/**, **/.gnupg/**",
    "**/.ssh/**, **/.gnupg/**",
  ],
  "cleanup.settings.builtin.ssh.note": [
    "SSH / GPG 目录",
    "SSH / GPG directories",
  ],
  "cleanup.settings.builtin.git.value": ["**/.git/**", "**/.git/**"],
  "cleanup.settings.builtin.git.note": [
    "Git 管理目录",
    "Git metadata directories",
  ],
  "cleanup.settings.builtin.agent.value": [
    "**/.claude/**, **/.codex/**, **/.cursor/**, **/.muxlayer/**, **/CLAUDE.md, **/AGENTS.md, **/MindSpace/**",
    "**/.claude/**, **/.codex/**, **/.cursor/**, **/.muxlayer/**, **/CLAUDE.md, **/AGENTS.md, **/MindSpace/**",
  ],
  "cleanup.settings.builtin.agent.note": [
    "AI Agent 会话、配置与记忆数据（永久保护）",
    "AI agent sessions, config and memory (permanently protected)",
  ],
  "cleanup.settings.builtin.self.value": [
    "MuxLayer 应用数据与运行目录",
    "MuxLayer app data and runtime directories",
  ],
  "cleanup.settings.builtin.self.note": [
    "不清理 MuxLayer 自身的数据与安装目录",
    "MuxLayer's own data and installation are never cleaned",
  ],
  "cleanup.settings.builtin.locked.value": [
    "保护规则优先级最高，内置保护不可关闭",
    "Protection rules have the highest priority; built-ins cannot be disabled",
  ],
  "cleanup.settings.builtin.locked.note": [
    "仅可增加保护，不能关闭或通过批量/全选绕过",
    "Protection can only be added — never bypassed by bulk selection",
  ],
  "cleanup.sub.caches": ["全局缓存", "Global Caches"],
  "cleanup.dev.inspector.assets": [
    "可清理依赖与缓存",
    "Cleanable dependencies & caches",
  ],
  "cleanup.dev.no_cleanable_note": [
    "当前没有可自动清理的对象，或状态未确认",
    "No auto-cleanable object, or state unconfirmed",
  ],
  "cleanup.asset.risk.low": ["低风险", "Low risk"],
  "cleanup.asset.risk.medium": ["中等影响", "Moderate impact"],
  "cleanup.asset.risk.high": ["高成本", "High cost"],
  "cleanup.asset.reinstall": ["需重新安装", "Reinstall"],
  "cleanup.asset.rebuild": ["需重新构建", "Rebuild"],
  "cleanup.asset.network": ["需要联网", "Needs network"],
  "cleanup.cache.empty_title": [
    "尚无全局缓存扫描结果",
    "No global cache scan yet",
  ],
  "cleanup.cache.empty_desc": [
    "扫描后会按开发生态列出可确认的全局缓存；不可安全清理的缓存仅只读展示。",
    "After scanning, confirmed global caches are grouped by ecosystem; unsafe caches are shown read-only.",
  ],
  "cleanup.cache.summary": [
    "缓存总占用 {total} · 可清理估算 {cleanable}（{n} 项）",
    "Total {total} · cleanable estimate {cleanable} ({n})",
  ],
  "cleanup.cache.summary_scope": [
    "共检测 {n} 项缓存记录",
    "{n} cache records detected",
  ],
  "cleanup.cache.tool_missing_tag": [
    "部分工具未安装",
    "Some tools not installed",
  ],
  "cleanup.cache.not_auto_note": [
    "不同风险等级不会默认全选；全局操作需要单独确认。",
    "Different risk levels are never auto-selected together; global actions need explicit confirmation.",
  ],
  "cleanup.cache.none_detected": [
    "未检测到可识别的全局开发缓存。",
    "No recognizable global development caches detected.",
  ],
  "cleanup.cache.eco.rust": ["Rust / Cargo", "Rust / Cargo"],
  "cleanup.cache.eco.npm": ["npm", "npm"],
  "cleanup.cache.eco.pnpm": ["pnpm", "pnpm"],
  "cleanup.cache.eco.yarn": ["Yarn", "Yarn"],
  "cleanup.cache.eco.go": ["Go", "Go"],
  "cleanup.cache.eco.python": ["Python", "Python"],
  "cleanup.cache.eco.pip": ["pip", "pip"],
  "cleanup.cache.eco.uv": ["uv", "uv"],
  "cleanup.cache.eco.electron": ["Electron", "Electron"],
  "cleanup.cache.eco.swift": ["Swift", "Swift"],
  "cleanup.cache.eco.xcode": ["Xcode", "Xcode"],
  "cleanup.cache.state.available": ["可用", "Available"],
  "cleanup.cache.state.tool_missing": ["工具未安装", "Tool not installed"],
  "cleanup.cache.state.unsupported": ["仅只读", "Read-only"],
  "cleanup.cache.state.unknown": ["路径未知", "Unknown path"],
  "cleanup.cache.action.official": ["官方命令", "Official command"],
  "cleanup.cache.action.tree": ["结构快照清理", "Snapshot delete"],
  "cleanup.cache.action.readonly": ["只读", "Read-only"],
  "cleanup.cache.select_hint": [
    "选择后生成计划，执行前会再次检查路径与工具状态",
    "Select to plan; path and tool state are rechecked before execution",
  ],
  "cleanup.cache.readonly": [
    "该缓存当前仅支持查看统计，不开放自动清理",
    "This cache is stats-only; automatic cleanup is not enabled",
  ],
  "cleanup.cache.path_unknown": ["无法确认缓存路径", "Cache path unknown"],
  "cleanup.cache.tool_version": ["工具版本", "Tool version"],
  "cleanup.cache.est": ["可释放约 {bytes}", "About {bytes} reclaimable"],
  "cleanup.cache.not_installed": [
    "未安装或未发现缓存",
    "Not installed / no cache",
  ],
  "cleanup.cache.safety_note": [
    "不会清空 ~/.cargo、~/.npm 根目录或凭据；Cargo Registry/Git、npm 内容缓存、Go Module Cache、Yarn Berry 受保护内容保持只读。",
    "~/.cargo, ~/.npm and credentials are never wiped; Cargo registry/git, npm content cache, Go module cache and Yarn Berry tracked content stay read-only.",
  ],
  "cleanup.cache.selected": [
    "已选择 {n} 项 · 估算 {bytes}",
    "{n} selected · {bytes} estimated",
  ],
  "cleanup.cache.no_selection": [
    "选择可清理的全局缓存后生成计划",
    "Select cleanable global caches to create a plan",
  ],
  "cleanup.cache.generate_plan": ["生成全局缓存计划", "Create cache plan"],
  "cleanup.rust.kind.profile_artifacts": [
    "Profile 构建产物（deps / fingerprint / build）",
    "Profile build output (deps / fingerprint / build)",
  ],
  "cleanup.rust.kind.unit_artifacts": [
    "已验证的构建单元产物",
    "Verified build units",
  ],
  "cleanup.rust.unit_row_name": [
    "已验证构建产物 · {n} 个构建单元",
    "Verified build artifacts · {n} build units",
  ],
  "cleanup.rust.stale_bundle": ["满足保留期", "Stale"],
  "cleanup.rust.mode_label": ["Rust 清理模式", "Rust cleanup mode"],
  "cleanup.rust.mode.light": ["轻量", "Light"],
  "cleanup.rust.mode.standard": ["标准", "Standard"],
  "cleanup.rust.mode.full": ["完整构建", "Full build"],
  "cleanup.rust.mode.custom": ["自定义", "Custom"],
  "cleanup.rust.mode_desc.light": [
    "仅选择经结构校验的增量会话缓存，尽量保持编译速度。",
    "Selects only structure-verified incremental session caches to keep builds fast.",
  ],
  "cleanup.rust.mode_desc.standard": [
    "选择超过保留期的 Profile 构建产物与增量缓存，减少长期积累。",
    "Selects stale profile build artifacts and incremental caches older than the retention window.",
  ],
  "cleanup.rust.mode_desc.full": [
    "选择整个 Profile 中通过归属校验的构建产物（按构建单元逐个校验；未归属文件、受保护内容与最终二进制保持不动）；下一次构建需要重新编译。",
    "Selects all ownership-verified artifacts of the profile (validated per build unit; unattributed files, protected content and final binaries stay untouched); the next build must recompile.",
  ],
  "cleanup.rust.mode_desc.custom": [
    "手动勾选任意可清理对象；不会自动展开其他候选项。",
    "Manually pick any cleanable object; nothing else is auto-added.",
  ],
  "cleanup.rust.mode_counts": [
    "当前可选项：增量 {incremental} · Profile 产物 {profile} · 标准模式候选 {standard}",
    "Available: incremental {incremental} · profile artifacts {profile} · standard candidates {standard}",
  ],
  "cleanup.rust.section_cleanable_r2": [
    "可清理对象（{n}）",
    "Cleanable objects ({n})",
  ],
  "cleanup.wt.mode_label": ["Worktree 操作", "Worktree action"],
  "cleanup.wt.mode.clean": ["仅清理缓存/依赖", "Clean caches/deps only"],
  "cleanup.wt.mode.remove": [
    "移除工作树（保留分支）",
    "Remove worktree (keep branch)",
  ],
  "cleanup.wt.mode.prune": ["清理失效注册", "Prune stale registrations"],
  "cleanup.wt.mode_desc.clean": [
    "只删除所选项目经校验的构建缓存与依赖，不改动 Git 注册、分支或源码。",
    "Removes verified build caches/dependencies only; Git registration, branches and source stay intact.",
  ],
  "cleanup.wt.mode_desc.remove": [
    "使用 git worktree remove（不带 --force）移除已完成并满足全部安全条件的工作树，分支永远保留。",
    "Uses git worktree remove (no --force) for completed worktrees meeting every safety check; branches are always kept.",
  ],
  "cleanup.wt.mode_desc.prune": [
    "清理已确认目录缺失的失效注册；按仓库整体确认，不把暂时未挂载的卷当作已删除。",
    "Prunes registrations whose directories are confirmed missing; repo-level confirmation, mounts are never treated as deleted.",
  ],
  "cleanup.wt.remove_warning": [
    "高风险操作：会删除整个工作树目录。必须先清理或保留 ignored 文件，且不能存在未提交/未跟踪/未合并内容；分支与提交保留。",
    "High-risk: deletes the whole worktree directory. Ignored files must be cleaned or kept; no dirty/untracked/unmerged content is allowed. Branches and commits are preserved.",
  ],
  "cleanup.wt.prune_warning": [
    "失效注册清理按仓库整体执行：同一仓库内所有失效注册都必须一起选择，外部卷/网络挂载与仍存在的目录会被拒绝。",
    "Prune runs per repository: every stale registration in a repo must be selected together; external mounts and existing paths are refused.",
  ],
  "cleanup.wt.selected_remove": [
    "已选择 {n} 个工作树 · 预计释放 {bytes}（保留分支）",
    "{n} worktrees selected · {bytes} to free (branches kept)",
  ],
  "cleanup.wt.selected_prune": [
    "已选择 {n} 条失效注册",
    "{n} stale registrations selected",
  ],
  "cleanup.wt.no_remove_selection": [
    "选择已集成、干净且无 ignored 内容的工作树",
    "Select integrated, clean worktrees with no ignored content",
  ],
  "cleanup.wt.no_prune_selection": [
    "选择同一仓库的全部失效注册",
    "Select all stale registrations of one repository",
  ],
  "cleanup.wt.generate_remove_plan": [
    "生成移除计划（{n}）· 保留分支",
    "Create removal plan ({n}) · keep branches",
  ],
  "cleanup.wt.generate_prune_plan": [
    "生成失效注册清理计划（{n}）",
    "Create prune plan ({n})",
  ],
  "cleanup.wt.action.remove": ["移除工作树 {name}", "Remove worktree {name}"],
  "cleanup.wt.action.prune": [
    "清理失效注册 {name}",
    "Prune stale registration {name}",
  ],
  "cleanup.wt.action.prune_size": ["无目录占用", "No directory size"],
  "cleanup.wt.active.active": [
    "MuxLayer 已知活跃任务：{agent}",
    "Active MuxLayer-managed task: {agent}",
  ],
  "cleanup.wt.active.managed_idle": [
    "MuxLayer 管理的任务：无活跃（外部 Agent 仍未知）",
    "MuxLayer-managed tasks: none active (external agents still unknown)",
  ],
  "cleanup.wt.active.unknown": [
    "活跃状态未知（Agent Gateway 状态不可用）",
    "Activity unknown (Agent Gateway state unavailable)",
  ],
  "cleanup.wt.detail.active_state": ["活跃判断边界", "Activity boundary"],
  "cleanup.wt.detail.external_unknown": [
    "仅检查 MuxLayer 管理的任务；外部进程/Agent 未发现不等同于安全",
    "Checks MuxLayer-managed tasks only; absence of external activity is not assumed",
  ],
  "cleanup.wt.detail.remove_worktree": [
    "移除此工作树并保留分支",
    "Remove this worktree, keep branch",
  ],
  "cleanup.wt.block.prunable": [
    "失效注册请用注册清理",
    "Stale registration — use prune",
  ],
  "cleanup.wt.block.main": [
    "主工作树不能移除",
    "Main worktree cannot be removed",
  ],
  "cleanup.wt.block.locked": ["工作树已锁定", "Worktree is locked"],
  "cleanup.wt.block.detached": [
    "分离 HEAD（detached）不能移除",
    "Detached HEAD cannot be removed",
  ],
  "cleanup.wt.block.outside": [
    "不在授权扫描范围",
    "Outside authorized scan scope",
  ],
  "cleanup.wt.block.inaccessible": ["目录不可访问", "Directory inaccessible"],
  "cleanup.wt.block.git_unknown": ["Git 状态未知", "Git status unknown"],
  "cleanup.wt.block.building": ["正在构建", "Build in progress"],
  "cleanup.wt.block.active": ["存在已知活跃任务", "Known active task"],
  "cleanup.wt.block.active_unknown": [
    "活跃任务状态未知",
    "Active-task state unknown",
  ],
  "cleanup.wt.block.conflict": ["存在冲突文件", "Conflicted files present"],
  "cleanup.wt.block.dirty": [
    "存在未提交或已暂存修改",
    "Uncommitted or staged changes present",
  ],
  "cleanup.wt.block.untracked": ["存在未跟踪文件", "Untracked files present"],
  "cleanup.wt.block.suspect": [
    "疑似已集成，仅人工审查",
    "Likely integrated — requires manual review only",
  ],
  "cleanup.wt.block.not_integrated": [
    "未合并或集成状态未知",
    "Unmerged or integration unknown",
  ],
  "cleanup.wt.block.unmerged": [
    "存在未合并提交，不能移除",
    "Unmerged commits present — cannot remove",
  ],
  "cleanup.wt.block.base_unknown": [
    "基准分支/HEAD 无法确认",
    "Base branch or HEAD unconfirmed",
  ],
  "cleanup.wt.block.not_prunable": ["不是失效注册", "Not a stale registration"],
  "cleanup.wt.block.mount": [
    "外部卷/网络挂载禁止 prune",
    "External volume/network mount cannot be pruned",
  ],
  "cleanup.wt.block.pre_clean": [
    "含可再生的构建产物，请先清理构建产物后再移除",
    "Contains regenerable build output — clean build artifacts before removal",
  ],
  "cleanup.wt.block.not_applicable": [
    "该工作树不适用移除操作",
    "Removal is not applicable to this worktree",
  ],
  "cleanup.wt.block.needs_review": [
    "需要人工复核后才能移除",
    "Manual review required before removal",
  ],
  "cleanup.wt.block.blocked": [
    "当前不满足安全移除条件",
    "Current state does not meet safe removal criteria",
  ],
  "cleanup.plan.confirm.remove": [
    "移除 {n} 个工作树并保留分支",
    "Remove {n} worktrees, keep branches",
  ],
  "cleanup.plan.confirm.prune": [
    "清理 {n} 条失效注册",
    "Prune {n} stale registrations",
  ],
  "cleanup.plan.confirm.clean": [
    "确认清理 {n} 项",
    "Confirm cleanup of {n} items",
  ],
  "cleanup.plan.type.worktree_remove": ["Worktree 移除", "Worktree removal"],
  "cleanup.plan.type.worktree_prune": [
    "失效注册清理",
    "Stale registration prune",
  ],
  "cleanup.plan.type.ecosystem": ["多语言依赖/缓存", "Multi-ecosystem assets"],
  "cleanup.plan.type.rust_full": ["Rust 构建产物", "Rust build output"],
  "cleanup.plan.type.rust_profile": [
    "Rust Profile 构建产物",
    "Rust profile artifacts",
  ],
  "cleanup.plan.type.mixed": [
    "混合清理（Rust + 多语言）",
    "Mixed cleanup (Rust + ecosystems)",
  ],
  "cleanup.plan.action.remove_keep_branch": [
    "移除目录，保留分支",
    "Delete directory, keep branch",
  ],
  "cleanup.plan.action.prune_registration": [
    "仅移除失效 Git 注册",
    "Remove stale Git registrations only",
  ],
  "cleanup.plan.action.verified_delete": [
    "校验快照后删除",
    "Delete after snapshot verification",
  ],
  "cleanup.plan.warning_wt_remove": [
    "将使用 Git 官方 worktree remove（无 --force）删除工作树目录；目录内容不会保留。",
    "Runs official git worktree remove (no --force) and deletes the worktree directory; directory contents are not preserved.",
  ],
  "cleanup.plan.warning_wt_branch": [
    "关联分支与提交会被保留；不会执行 git branch -d/-D。",
    "Branches and commits are preserved; git branch -d/-D is never run.",
  ],
  "cleanup.plan.warning_wt_other": [
    "仅处理已通过复核的工作树，其他工作树、主工作树和仓库注册不受影响。",
    "Only revalidated worktrees are processed; other worktrees, main worktree and repository registrations remain untouched.",
  ],
  "cleanup.plan.warning_wt_revalidate": [
    "执行前会再次检查 dirty、未跟踪、ignored、合并证据与活跃任务；任何变化都会跳过。",
    "Dirty/untracked/ignored files, integration evidence and active tasks are rechecked before execution; changes skip the item.",
  ],
  "cleanup.plan.ack.remove": [
    "我确认移除这些工作树，并理解目录会被删除、分支会保留；执行前条件变化会被跳过。",
    "I understand these worktree directories will be deleted, branches kept, and changed items will be skipped.",
  ],
  "cleanup.plan.ack.prune": [
    "我确认仅清理同一仓库内已确认缺失目录的失效注册；仍存在的目录和外部卷不会被清理。",
    "I confirm pruning only confirmed-missing registrations in this repository; existing paths and external mounts are never touched.",
  ],
  "cleanup.plan.ack.high_risk": [
    "我确认执行这些高成本操作（需要重新安装、重新构建或联网下载）",
    "I understand these high-cost actions require reinstall, rebuild or network access",
  ],
  "cleanup.plan.high_risk_note": [
    "本计划包含需要重新安装/重新构建或需联网的高成本操作，执行前请查看每项影响。",
    "This plan includes high-cost reinstall/rebuild or network-dependent actions; review each impact before executing.",
  ],
  "cleanup.plan.assets_title": [
    "依赖与缓存（{n}）",
    "Dependencies & caches ({n})",
  ],
  "cleanup.plan.worktrees_title": [
    "Worktree 操作（{n}）",
    "Worktree actions ({n})",
  ],
  "cleanup.plan.wt_remove_tag": ["移除并保留分支", "Remove, keep branch"],
  "cleanup.plan.wt_prune_tag": ["失效注册", "Stale registration"],
  "cleanup.plan.wt_identity": [
    "分支 {branch} · HEAD {head} · 基准 {base}",
    "Branch {branch} · HEAD {head} · base {base}",
  ],
  "cleanup.plan.wt_branch_kept": [
    "关联分支将保留（不删除分支）",
    "Associated branch will be preserved",
  ],
  "cleanup.plan.wt_branch_unknown": [
    "分支保留状态未确认",
    "Branch preservation unconfirmed",
  ],
  "cleanup.plan.wt_prune_desc": [
    "只移除 Git 管理目录中的失效注册，不删除分支或目录",
    "Removes only stale Git admin registration; branches and directories are untouched",
  ],
  "cleanup.history.detail.kind.worktree_remove": [
    "Worktree 移除",
    "Worktree removal",
  ],
  "cleanup.history.detail.kind.worktree_prune": [
    "失效注册清理",
    "Stale registration prune",
  ],
  "cleanup.history.detail.kind.mixed_cleanup": ["混合清理", "Mixed cleanup"],
  "cleanup.history.detail.kind.rust_build": [
    "Rust 构建产物清理",
    "Rust build cleanup",
  ],
  "cleanup.history.detail.kind.ecosystem_cleanup": [
    "多语言依赖/缓存",
    "Multi-ecosystem cleanup",
  ],
  "cleanup.reason.DIRTY": [
    "存在未提交或已暂存修改",
    "Uncommitted or staged changes present",
  ],
  "cleanup.reason.UNTRACKED": ["存在未跟踪文件", "Untracked files present"],
  "cleanup.reason.IGNORED_PRESENT": [
    "存在 Git ignored 内容，可能包含重要数据",
    "Ignored content present; may contain important data",
  ],
  "cleanup.reason.ACTIVE_TASK": [
    "MuxLayer 已知活跃任务正在使用该工作树",
    "A MuxLayer-managed task is active in this worktree",
  ],
  "cleanup.reason.ACTIVE_UNKNOWN": [
    "无法确认 MuxLayer 活跃任务状态",
    "MuxLayer managed-task state could not be confirmed",
  ],
  "cleanup.reason.SUSPECT_INTEGRATION": [
    "疑似已集成，仅人工审查",
    "Likely integrated — manual review only",
  ],
  "cleanup.reason.UNMERGED": ["存在未合并提交", "Unmerged commits present"],
  "cleanup.reason.INTEGRATION_UNKNOWN": [
    "合并状态无法确认",
    "Integration state unknown",
  ],
  "cleanup.reason.BASE_UNKNOWN": [
    "无法确定基准分支",
    "Base branch unconfirmed",
  ],
  "cleanup.reason.HEAD_UNKNOWN": ["无法确认 HEAD", "HEAD unconfirmed"],
  "cleanup.reason.GIT_STATUS_UNKNOWN": [
    "无法确认 Git 状态",
    "Git status unconfirmed",
  ],
  "cleanup.reason.COVERED_BY_PARENT": [
    "已被更上层所选对象覆盖，已跳过",
    "Covered by a selected parent target; skipped",
  ],
  "cleanup.reason.COMMAND_NOT_ALLOWED": [
    "命令动作不在允许清单内",
    "Command action is not allow-listed",
  ],
  "cleanup.reason.COMMAND_FAILED": [
    "官方清理命令执行失败",
    "Official cleanup command failed",
  ],
  "cleanup.reason.TIMEOUT": ["命令执行超时", "Command timed out"],
  "cleanup.reason.CANCELLED_UNCERTAIN": [
    "命令已取消，目标状态需重新检查",
    "Command cancelled; target state needs recheck",
  ],
  "cleanup.reason.GIT_REMOVE_FAILED": [
    "git worktree remove 失败",
    "git worktree remove failed",
  ],
  "cleanup.reason.GIT_PRUNE_FAILED": [
    "git worktree prune 失败",
    "git worktree prune failed",
  ],
  "cleanup.reason.VERIFY_FAILED": [
    "执行后复核未通过，请重新扫描检查",
    "Post-execution verification failed; rescan to check",
  ],
  "cleanup.reason.BRANCH_CHANGED": [
    "分支仍存在但指向已变化，请复核",
    "Branch still exists but moved; review required",
  ],
  "cleanup.reason.MOUNT_UNAVAILABLE": [
    "可能为外部卷未挂载，禁止清理",
    "Volume may be temporarily unmounted; cleanup refused",
  ],
  "cleanup.reason.PATH_STILL_EXISTS": [
    "目录仍然存在，不能当作失效注册",
    "Directory still exists; not a stale registration",
  ],
  "cleanup.reason.PARENT_UNAVAILABLE": [
    "上级目录不可用或不在授权范围",
    "Parent directory unavailable or outside scope",
  ],
  "cleanup.reason.NOT_PRUNABLE": [
    "不是失效注册记录",
    "Not a stale registration",
  ],
  "cleanup.error.MIXED_HIGH_RISK_PLAN": [
    "工作树移除必须与普通清理分开计划并分别确认",
    "Worktree removal must be planned and confirmed separately from file cleanup",
  ],
  "cleanup.error.MIXED_WORKTREE_ACTIONS": [
    "工作树移除与失效注册清理请分开计划",
    "Plan worktree removal and stale-registration prune separately",
  ],
  "cleanup.error.PRUNE_REQUIRES_REPO_SELECTION": [
    "请选择该仓库的全部失效注册后再生成 prune 计划",
    "Select every stale registration in the repository before pruning",
  ],
  "cleanup.error.DIRTY": [
    "存在未提交修改，已阻止",
    "Uncommitted changes present; blocked",
  ],
  "cleanup.error.UNTRACKED": [
    "存在未跟踪文件，已阻止",
    "Untracked files present; blocked",
  ],
  "cleanup.error.IGNORED_PRESENT": [
    "存在 ignored 内容，已阻止",
    "Ignored content present; blocked",
  ],
  "cleanup.error.IGNORED_PROTECTED": [
    "存在受保护的 Git ignored 内容（.env、密钥或个人文件）；永久阻止移除，不会自动备份或移动",
    "Protected Git ignored content (.env, keys or personal files) present; removal permanently blocked",
  ],
  "cleanup.error.IGNORED_UNKNOWN": [
    "存在无法确认是否可再生的 Git ignored 内容；请检查这些文件后重新扫描",
    "Git ignored content that cannot be proven regenerable; inspect the files and rescan",
  ],
  "cleanup.error.ACTIVE_TASK": [
    "存在活跃任务，已阻止",
    "Active task present; blocked",
  ],
  "cleanup.error.ACTIVE_UNKNOWN": [
    "活跃任务状态未知，已阻止",
    "Active-task state unknown; blocked",
  ],
  "cleanup.error.SUSPECT_INTEGRATION": [
    "疑似已集成，仅人工审查",
    "Likely integrated — manual review only",
  ],
  "cleanup.error.UNMERGED": [
    "存在未合并提交，已阻止",
    "Unmerged commits present; blocked",
  ],
  "cleanup.error.INTEGRATION_UNKNOWN": [
    "合并状态未知，已阻止",
    "Integration state unknown; blocked",
  ],
  "cleanup.error.BASE_UNKNOWN": [
    "基准分支未知，已阻止",
    "Base branch unknown; blocked",
  ],
  "cleanup.error.HEAD_UNKNOWN": ["HEAD 未知，已阻止", "HEAD unknown; blocked"],
  "cleanup.error.GIT_STATUS_UNKNOWN": [
    "Git 状态未知，已阻止",
    "Git status unknown; blocked",
  ],
  "cleanup.error.COVERED_BY_PARENT": [
    "目标被更上层对象覆盖",
    "Target covered by parent selection",
  ],
  "cleanup.error.COMMAND_NOT_ALLOWED": [
    "命令动作不允许",
    "Command action not allowed",
  ],
  "cleanup.error.GIT_REMOVE_FAILED": [
    "Git 工作树移除失败",
    "Git worktree removal failed",
  ],
  "cleanup.error.GIT_PRUNE_FAILED": [
    "Git 失效注册清理失败",
    "Git worktree prune failed",
  ],
  "cleanup.error.TIMEOUT": ["操作超时", "Operation timed out"],
  "cleanup.error.VERIFY_FAILED": [
    "执行后复核失败",
    "Post-execution verification failed",
  ],
  "cleanup.error.MOUNT_UNAVAILABLE": [
    "外部卷可能未挂载，已阻止",
    "Volume may be unmounted; blocked",
  ],
  "cleanup.error.PATH_STILL_EXISTS": [
    "目录仍然存在，已阻止",
    "Directory still exists; blocked",
  ],
  "cleanup.error.PARENT_UNAVAILABLE": [
    "上级目录不可用，已阻止",
    "Parent directory unavailable; blocked",
  ],
  "cleanup.error.NOT_PRUNABLE": [
    "不是失效注册记录",
    "Not a stale registration",
  ],
  "cleanup.error.BRANCH_CHANGED": [
    "分支指向已变化，请复核",
    "Branch moved; review required",
  ],
  "cleanup.error.CANCELLED_UNCERTAIN": [
    "命令已取消，状态需重新检查",
    "Cancelled; state needs recheck",
  ],
  "cleanup.dev.tag.protected": ["受保护", "Protected"],
  "cleanup.dev.empty": ["没有符合条件的项目", "No matching projects"],
  "cleanup.dev.empty_hint": [
    "尝试清除筛选条件或重新扫描。",
    "Try clearing filters or rescanning.",
  ],
  "cleanup.rust.section_stat": [
    "仅统计（当前模式不清理）{n} 项",
    "{n} statistics only",
  ],
  "cleanup.plan.close": ["关闭", "Close"],
  "cleanup.plan.rescan": ["重新扫描", "Rescan"],
  "cleanup.plan.view_history": ["查看历史", "View history"],
  "cleanup.plan.running_progress": [
    "已处理 {done} / {total} 项",
    "{done} of {total} processed",
  ],
  "cleanup.reason.FAILED": ["执行失败", "Execution failed"],
  "cleanup.reason.IGNORED_PROTECTED": [
    "存在受保护的 Git ignored 内容，永久阻止移除",
    "Protected Git ignored content present; removal permanently blocked",
  ],
  "cleanup.reason.IGNORED_UNKNOWN": [
    "存在无法确认是否可再生的 Git ignored 内容",
    "Git ignored content cannot be proven regenerable",
  ],
  "cleanup.reason.INTERNAL": ["内部错误", "Internal error"],
  "cleanup.reason.UNSUPPORTED_PLATFORM": [
    "当前平台不支持该操作",
    "Unsupported on this platform",
  ],
  "cleanup.reason.PRUNE_REQUIRES_REPO_SELECTION": [
    "请选择该仓库的全部失效注册后再执行 prune",
    "Select every stale registration in the repository before pruning",
  ],
  "cleanup.reason.INVALID_INPUT": ["输入无效", "Invalid input"],

  "cleanup.scan_phase.analyzing": ["正在分析项目", "Analyzing projects"],
  "cleanup.scan_partial_ready": [
    "已有 {n} 个项目可查看",
    "{n} projects ready to view",
  ],
  "cleanup.scan_partial_note": [
    "扫描尚未完成：概览卡片基于上次完整扫描，项目列表与候选数为扫描中的部分结果，完成后会统一刷新。",
    "Scan still running: summary cards use the previous full scan while the project list and candidate counts are partial until completion.",
  ],
  "cleanup.snapshot.stale": [
    "扫描结果已过期（开发目录、保护规则或设置已变化），仅用于查看；请重新扫描后再清理。",
    "This scan result is stale (roots, protection rules or settings changed) and is display-only; rescan before cleaning.",
  ],
  "cleanup.snapshot.historical": [
    "显示的是上次扫描保存的结果（{time}），仅用于查看；请重新扫描后再清理。",
    "Showing the last saved scan ({time}); display-only. Rescan before cleaning.",
  ],
  "cleanup.snapshot.full_scan_meta": [
    "上次完整扫描：{time}（用时 {elapsed}）",
    "Last full scan: {time} ({elapsed})",
  ],
  "cleanup.snapshot.refresh_meta": [
    "最近局部刷新：{time} · 范围 {scope}（用时 {elapsed}，不代表完整扫描）",
    "Last local refresh: {time} · scope {scope} ({elapsed}; not a full-scan timing)",
  ],
  "cleanup.snapshot.refresh_meta_no_elapsed": [
    "最近局部刷新：{time} · 范围 {scope}（不代表完整扫描）",
    "Last local refresh: {time} · scope {scope} (not a full-scan timing)",
  ],
  "cleanup.snapshot.meta.metadata_failed": [
    "元数据失败 {n}",
    "{n} metadata failures",
  ],
  "cleanup.snapshot.meta.not_found": ["路径不存在 {n}", "{n} not found"],
  "cleanup.snapshot.meta.other": ["其他错误 {n}", "{n} other errors"],
  "cleanup.snapshot.readonly_tip": [
    "当前为历史/过期快照，仅可查看；请先重新扫描",
    "Historical/stale snapshot is view-only; rescan first",
  ],
  "cleanup.dev.status.analyzing": ["正在分析…", "Analyzing…"],
  "cleanup.dev.refresh_project": ["刷新项目 {name}", "Refresh project {name}"],
  "cleanup.dev.refresh_root": ["刷新目录 {path}", "Refresh root {path}"],
  "cleanup.dev.refresh_root_disabled": [
    "请先完成扫描后再刷新此目录",
    "Finish the first scan before refreshing this root",
  ],
  "cleanup.cache.refresh": ["刷新全局缓存", "Refresh global caches"],
  "cleanup.wt.filter.removable": ["明确可推荐移除", "Safe to remove"],
  "cleanup.wt.filter.review": ["需要人工确认", "Needs review"],
  "cleanup.wt.filter.blocked": ["当前不可移除", "Currently blocked"],
  "cleanup.wt.filter.inaccessible": ["当前不可访问", "Inaccessible"],
  "cleanup.wt.filter.preclean": [
    "可先清理构建产物",
    "Clean build artifacts first",
  ],
  "cleanup.wt.filter.unknown_ignored": [
    "含未知 ignored 内容",
    "Unknown ignored content",
  ],
  "cleanup.wt.status.not_applicable": ["主工作树", "Main worktree"],
  "cleanup.wt.git.regen": [
    "可再生构建产物 {n}",
    "{n} regenerable build outputs",
  ],
  "cleanup.wt.git.unknown_ignored": ["未知 ignored {n}", "{n} unknown ignored"],
  "cleanup.wt.scope.linked": [
    "只看额外工作树（{n}）",
    "Linked worktrees only ({n})",
  ],
  "cleanup.wt.scope.all": [
    "全部工作树（额外 {linked} · 主 {main}）",
    "All worktrees ({linked} linked · {main} main)",
  ],
  "cleanup.wt.metrics.repos": ["仓库 {n}", "{n} repos"],
  "cleanup.wt.metrics.linked": ["额外工作树 {n}", "{n} linked worktrees"],
  "cleanup.wt.metrics.removable": ["可推荐移除 {n}", "{n} removable"],
  "cleanup.wt.metrics.preclean": ["可先清理构建产物 {n}", "{n} clean-first"],
  "cleanup.wt.metrics.review": ["需要人工确认 {n}", "{n} need review"],
  "cleanup.wt.metrics.prunable": ["失效注册 {n}", "{n} prunable"],
  "cleanup.wt.metrics.blocked": ["当前不可移除 {n}", "{n} blocked"],
  "cleanup.wt.metrics.inaccessible": ["当前不可访问 {n}", "{n} inaccessible"],
  "cleanup.wt.metrics.exclusive_tip": [
    "按单一主要操作结论互斥统计，合计等于额外工作树数",
    "Mutually exclusive primary actions; the counts sum to linked worktrees",
  ],
  "cleanup.wt.metrics.size": [
    "额外工作树占用 {total} · 可清理构建产物 {cleanable}",
    "Linked worktrees {total} · cleanable build artifacts {cleanable}",
  ],
  "cleanup.wt.block.ignored_protected": [
    "含受保护的 ignored 文件（.env/密钥/个人文件），永久阻止移除",
    "Protected ignored files (.env/keys/personal data) permanently block removal",
  ],
  "cleanup.wt.block.ignored_unknown": [
    "含无法确认是否可再生的 ignored 内容，请检查后重新扫描",
    "Ignored content that cannot be proven regenerable blocks removal; inspect and rescan",
  ],
  "cleanup.wt.detail.regen_ignored": [
    "可再生的 ignored 构建产物：{n} 项",
    "{n} regenerable ignored build artifacts",
  ],
  "cleanup.wt.detail.regen_ignored_desc": [
    "已通过构建布局/产物归属校验，可先清理或随工作树一并移除；不会删除受保护文件。",
    "Verified from build layout/ownership evidence; can be pre-cleaned or removed with the worktree. Protected files are never deleted.",
  ],
  "cleanup.wt.class.protected": ["永久保护", "Permanently protected"],
  "cleanup.wt.class.unknown": ["无法确认可再生", "Not proven regenerable"],
  "cleanup.wt.refresh_repo": [
    "刷新仓库 {name} 及其工作树",
    "Refresh repository {name} and its worktrees",
  ],
  "cleanup.wt.refresh_worktree": [
    "刷新工作树 {name}",
    "Refresh worktree {name}",
  ],
  "cleanup.wt.remove_preclean_hint": [
    "ignored 中仅含已验证可再生的构建产物：建议先在“清理缓存”模式清理构建产物，复核后再移除；移除会删除剩余可再生构建输出并保留分支。",
    "Ignored content is only verified regenerable build output: clean build artifacts in Clean mode first, recheck, then remove. Removal deletes remaining regenerable outputs and keeps the branch.",
  ],
};
