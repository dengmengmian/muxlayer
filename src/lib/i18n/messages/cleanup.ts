import type { MessageTable } from "../define";

export const cleanup: MessageTable = {
  "cleanup.title": ["清理中心", "Cleanup Center"],
  "cleanup.tab.dev": ["开发清理", "Developer Cleanup"],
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
  "cleanup.history.kind.dev": ["开发清理", "Developer cleanup"],
  "cleanup.history.kind.ecosystem": ["生态清理", "Ecosystem cleanup"],
  "cleanup.history.kind.worktreeRemove": ["Worktree 移除", "Worktree removal"],
  "cleanup.history.kind.worktreePrune": ["Worktree 修剪", "Worktree prune"],
  "cleanup.history.kind.other": ["其他清理", "Other cleanup"],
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

  "cleanup.r3.tier.A": ["A 类 · 可再生缓存", "Tier A · regenerable cache"],
  "cleanup.r3.tier.C": ["C 类 · 可重新获取", "Tier C · re-downloadable"],
  "cleanup.r3.tier.D": [
    "D 类 · 配置/运行数据",
    "Tier D · settings/runtime data",
  ],
  "cleanup.r3.tier.E": ["E 类 · 用户数据/文件", "Tier E · user data/file"],
  "cleanup.r3.risk.low": ["低风险", "Low risk"],
  "cleanup.r3.risk.medium": ["中风险", "Medium risk"],
  "cleanup.r3.risk.high": ["高风险", "High risk"],
  "cleanup.r3.outcome.completed": ["已完成", "Completed"],
  "cleanup.r3.outcome.partially_completed": ["部分完成", "Partially completed"],
  "cleanup.r3.outcome.skipped": ["已跳过", "Skipped"],
  "cleanup.r3.outcome.blocked": ["已阻止", "Blocked"],
  "cleanup.r3.outcome.failed": ["失败", "Failed"],
  "cleanup.r3.outcome.cancelled": ["已取消", "Cancelled"],
  "cleanup.r3.planStatus.completed": ["全部完成", "Completed"],
  "cleanup.r3.planStatus.partially_completed": [
    "部分完成",
    "Partially completed",
  ],
  "cleanup.r3.planStatus.cancelled": ["已取消", "Cancelled"],
  "cleanup.r3.planStatus.failed": ["未完成", "Failed"],
  "cleanup.r3.code.INTERRUPTED": ["上次运行被中断", "Interrupted"],
  "cleanup.r3.code.QUARANTINED": [
    "已移入隔离区（未释放空间，可恢复）",
    "Moved to quarantine (space not freed, recoverable)",
  ],
  "cleanup.r3.code.PURGED": [
    "已彻底删除（不可恢复）",
    "Permanently deleted (not recoverable)",
  ],
  "cleanup.r3.code.PARTIAL": [
    "部分完成，剩余内容已保留",
    "Partially completed; remaining content kept",
  ],
  "cleanup.r3.code.DIR_CHANGED": [
    "目标在计划后发生变化，已跳过",
    "Target changed after planning; skipped",
  ],
  "cleanup.r3.code.CROSS_VOLUME_UNSUPPORTED": [
    "目标与隔离区不在同一卷，拒绝跨卷操作",
    "Target and quarantine are on different volumes; cross-volume operation refused",
  ],
  "cleanup.r3.code.PERMISSION_DENIED": [
    "没有权限操作目标",
    "Permission denied",
  ],
  "cleanup.r3.code.QUARANTINE_EXISTS": [
    "隔离区目标已存在，未覆盖",
    "Quarantine destination already exists; not overwritten",
  ],
  "cleanup.r3.code.QUARANTINE_FAILED": [
    "移入隔离区失败，原文件保持原样",
    "Failed to move to quarantine; original left untouched",
  ],
  "cleanup.r3.code.GROUP_KEEP_INVALID": [
    "保留副本已变化或不可用，整组停止清理",
    "Keep copy changed or unavailable; whole group stopped",
  ],
  "cleanup.r3.code.GROUP_KEEP_HASH_MISMATCH": [
    "保留副本内容已变化，整组停止清理",
    "Keep copy content changed; whole group stopped",
  ],
  "cleanup.r3.code.COPY_CHANGED": [
    "待清理副本已变化，已跳过",
    "Copy changed; skipped",
  ],
  "cleanup.r3.code.COPY_HASH_MISMATCH": [
    "待清理副本内容与扫描时不一致，已跳过",
    "Copy content no longer matches scan; skipped",
  ],
  "cleanup.r3.code.APP_RUNNING": [
    "应用正在运行，请先退出后重试",
    "Application is running; quit it and retry",
  ],
  "cleanup.r3.code.APP_STATUS_UNKNOWN": [
    "无法确认应用是否在运行，保守跳过",
    "Cannot confirm whether the app is running; skipped conservatively",
  ],
  "cleanup.r3.code.EXCLUDED": [
    "路径已被排除，跳过",
    "Path is excluded; skipped",
  ],
  "cleanup.r3.code.PROTECTED": [
    "目标受保护，跳过",
    "Target is protected; skipped",
  ],
  "cleanup.r3.code.CANCELLED": [
    "已取消，未完成内容保持原样",
    "Cancelled; unfinished items left untouched",
  ],
  "cleanup.r3.code.PURGE_FAILED": [
    "清空隔离条目失败",
    "Failed to purge quarantine entry",
  ],
  "cleanup.r3.code.ENTRY_CHANGED": [
    "隔离文件身份与记录不一致，已停止并标记人工检查",
    "Quarantine file identity mismatch; marked for manual inspection",
  ],
  "cleanup.r3.code.ENTRY_GONE": [
    "隔离条目不存在",
    "Quarantine entry not found",
  ],
  "cleanup.r3.code.ENTRY_STATE_CHANGED": [
    "隔离条目状态已变化，未清空",
    "Quarantine entry state changed; not purged",
  ],
  "cleanup.r3.code.ENTRY_MISSING": [
    "缺少隔离条目信息",
    "Missing quarantine entry information",
  ],
  "cleanup.r3.code.HISTORY_DB_FAILED": [
    "写入清理记录失败",
    "Failed to write cleanup history",
  ],
  "cleanup.r3.code.INVALID_PATH": ["路径不安全，已拒绝", "Unsafe path refused"],
  "cleanup.r3.code.UNSUPPORTED": ["不支持的操作", "Unsupported operation"],
  "cleanup.r3.code.RESTORED": ["已恢复到原路径", "Restored to original path"],
  "cleanup.r3.code.RESTORE_CONFLICT": [
    "原位置已存在同名文件或目录，未覆盖；隔离副本已保留",
    "Original location already has an item; nothing overwritten; quarantine copy kept",
  ],
  "cleanup.r3.code.RESTORE_PARENT_UNAVAILABLE": [
    "原位置的父目录不存在或不允许自动创建",
    "Original parent directory missing or not allowed to create",
  ],
  "cleanup.r3.code.RESTORE_UNSAFE_PATH": [
    "原位置路径不安全（疑似符号链接），已拒绝恢复",
    "Original path is unsafe (possible symlink); restore refused",
  ],
  "cleanup.r3.code.RESTORE_FAILED": ["恢复失败", "Restore failed"],
  "cleanup.r3.source.smart": ["智能清理", "Smart cleanup"],
  "cleanup.r3.source.appUninstall": ["应用卸载", "App uninstall"],
  "cleanup.r3.source.appRelated": ["清理应用相关文件", "App related files"],
  "cleanup.r3.source.leftovers": ["应用残留", "App leftovers"],
  "cleanup.r3.source.largeFiles": ["大文件", "Large files"],
  "cleanup.r3.source.duplicates": ["重复文件", "Duplicate files"],
  "cleanup.r3.source.quarantinePurge": ["清空隔离区", "Empty quarantine"],
  "cleanup.r3.source.trashPurge": ["清空废纸篓", "Empty Trash"],
  "cleanup.r3.source.restore": ["隔离区恢复", "Restore from quarantine"],
  "cleanup.r3.dialog.items": ["{n} 项", "{n} items"],
  "cleanup.r3.dialog.done": ["完成", "Done"],
  "cleanup.r3.dialog.cancelExecution": ["取消执行", "Cancel execution"],
  "cleanup.r3.dialog.executing": ["正在执行…", "Executing…"],
  "cleanup.r3.dialog.confirmPurge": ["确认永久删除", "Permanently delete"],
  "cleanup.r3.dialog.confirmQuarantine": [
    "确认移入隔离区",
    "Move to quarantine",
  ],
  "cleanup.r3.dialog.selectedItems": ["已选项目", "Selected items"],
  "cleanup.r3.dialog.toQuarantine": ["将移入隔离区", "To quarantine"],
  "cleanup.r3.dialog.notFreedYet": ["尚未释放空间", "Not freed yet"],
  "cleanup.r3.dialog.permanentDelete": ["将永久删除", "Permanent delete"],
  "cleanup.r3.dialog.freedAfterPurge": [
    "删除成功后释放",
    "Freed only if deletion succeeds",
  ],
  "cleanup.r3.dialog.quarantineGroup": [
    "将移入隔离区（{n} 项，可恢复）",
    "Move to quarantine ({n} items, recoverable)",
  ],
  "cleanup.r3.dialog.purgeGroup": [
    "将永久删除（{n} 项，不可恢复）",
    "Permanently delete ({n} items, irreversible)",
  ],
  "cleanup.r3.dialog.quarantineExplain": [
    "移入隔离区只是移动到 MuxLayer 隔离目录，磁盘空间尚未释放；可在“隔离区”页面恢复或清空。",
    "Moving to quarantine does not free disk space yet. Restore or empty it from the Quarantine page.",
  ],
  "cleanup.r3.dialog.purgeAcknowledge": [
    "我确认永久删除所选隔离内容，删除后无法恢复。",
    "I understand the selected quarantined content will be permanently deleted and cannot be recovered.",
  ],
  "cleanup.r3.dialog.executingHint": [
    "正在逐项复核并执行；执行前已变化的项目会被跳过。",
    "Revalidating and executing item by item; changed items are skipped.",
  ],
  "cleanup.r3.dialog.cancelRequested": [
    "正在取消：已完成的项目不会回滚，未开始的项目将保持原样。",
    "Cancelling: finished items are not rolled back; pending items stay untouched.",
  ],
  "cleanup.r3.dialog.moreItems": [
    "另有 {n} 项未展开显示，仍会全部处理",
    "{n} more items not expanded here; all will still be processed",
  ],
  "cleanup.r3.dialog.moreOutcomes": [
    "另有 {n} 条结果未展开显示",
    "{n} more results not expanded here",
  ],
  "cleanup.r3.dialog.groupHint": [
    "重复组 · 保留副本受保护",
    "Duplicate group · keep copy protected",
  ],
  "cleanup.r3.result.completedCount": [
    "完成 {done} / {total}",
    "{done} / {total} completed",
  ],
  "cleanup.r3.result.quarantined": ["已移入隔离区", "Quarantined"],
  "cleanup.r3.result.freed": ["永久释放", "Permanently freed"],
  "cleanup.r3.result.freedHint": [
    "按实际删除文件占用计",
    "Measured from actually deleted files",
  ],
  "cleanup.r3.result.skippedFailed": [
    "跳过/阻塞 / 失败",
    "Skipped/blocked / failed",
  ],
  "cleanup.r3.result.skippedFailedHint": [
    "保守跳过或出错的项目",
    "Conservatively skipped or failed items",
  ],
  "cleanup.r3.result.volumeDelta": [
    "卷可用空间变化",
    "Volume free-space change",
  ],
  "cleanup.r3.result.volumeDeltaHint": [
    "仅供参考，可能受其他进程影响",
    "Reference only; other processes may affect it",
  ],
  "cleanup.r3.result.qShort": ["隔离 {size}", "Quarantine {size}"],
  "cleanup.r3.result.fShort": ["释放 {size}", "Freed {size}"],
  "cleanup.r3.result.quarantineNext": [
    "隔离内容尚未释放空间：可在“隔离区”恢复，或确认后清空以实际释放。",
    "Quarantined items have not freed space yet. Restore them, or empty the quarantine to actually free space.",
  ],
  "cleanup.r3.history.col.quarantined": ["隔离区", "Quarantine"],
  "cleanup.r3.tag.user_document": ["用户文档目录", "User documents"],
  "cleanup.r3.tag.dev_repo": ["开发仓库文件", "Dev repository file"],
  "cleanup.r3.tag.installer": ["安装包", "Installer"],
  "cleanup.r3.blocked.app_running": ["应用正在运行", "App is running"],
  "cleanup.r3.blocked.browser_running": [
    "浏览器正在运行",
    "Browser is running",
  ],
  "cleanup.r3.blocked.protected": ["受保护", "Protected"],
  "cleanup.r3.blocked.protected_app": ["受保护应用", "Protected app"],
  "cleanup.r3.blocked.excluded": ["已排除", "Excluded"],
  "cleanup.r3.blocked.symlink_or_special": [
    "符号链接或特殊文件",
    "Symlink or special file",
  ],
  "cleanup.r3.blocked.permission_denied": ["无权限访问", "Permission denied"],
  "cleanup.r3.blocked.running_unknown": [
    "运行状态未知",
    "Running state unknown",
  ],
  "cleanup.overview.title": ["清理概览", "Cleanup overview"],
  "cleanup.overview.subtitle": [
    "查看磁盘空间、待清理事项与各清理模块状态",
    "Disk space, pending cleanup and module status at a glance",
  ],
  "cleanup.overview.disk": ["磁盘空间", "Disk space"],
  "cleanup.overview.availableOf": ["可用 · 共 {total}", "free of {total}"],
  "cleanup.overview.diskUsed": ["磁盘已用比例", "Disk used ratio"],
  "cleanup.overview.used": ["已用 {size}", "{size} used"],
  "cleanup.overview.apfsNote": [
    "APFS 共享容器、克隆文件与本地快照会影响可用空间的精确归属；这里显示卷级统计。",
    "APFS shared containers, clones and local snapshots affect exact attribution; this is volume-level accounting.",
  ],
  "cleanup.overview.diskUnavailable": [
    "无法读取卷空间信息",
    "Volume space information unavailable",
  ],
  "cleanup.overview.recommended": [
    "推荐清理（智能清理）",
    "Recommended (smart cleanup)",
  ],
  "cleanup.overview.recommendedHint": [
    "{n} 项低风险缓存",
    "{n} low-risk cache items",
  ],
  "cleanup.overview.notScannedYet": ["尚未扫描", "Not scanned yet"],
  "cleanup.overview.quarantine": ["隔离区占用", "Quarantine usage"],
  "cleanup.overview.quarantineHint": [
    "{n} 项，尚未释放空间",
    "{n} items, space not freed yet",
  ],
  "cleanup.overview.trash": ["废纸篓", "Trash"],
  "cleanup.overview.trashHint": ["清空前不释放空间", "Not freed until emptied"],
  "cleanup.overview.appsStat": ["已安装应用", "Installed apps"],
  "cleanup.overview.appsHint": [
    "可查看占用与卸载",
    "Review size and uninstall",
  ],
  "cleanup.overview.shortcuts": ["常用功能", "Shortcuts"],
  "cleanup.overview.smartHint": [
    "{n} 项候选 · 可确认项 {selectable}",
    "{n} candidates · {selectable} confirmable",
  ],
  "cleanup.overview.smartNotScanned": [
    "扫描后显示可清理缓存（不会自动扫描）",
    "Scan to see reclaimable caches (never scans automatically)",
  ],
  "cleanup.overview.devNotScanned": [
    "尚未扫描开发项目",
    "Developer projects not scanned yet",
  ],
  "cleanup.overview.devHint": [
    "Rust 构建产物、多生态缓存与 Git Worktree 清理",
    "Rust artifacts, ecosystem caches and Git worktrees",
  ],
  "cleanup.overview.appsCountN": ["已发现 {n} 个应用", "{n} apps discovered"],
  "cleanup.overview.appsNotScanned": [
    "尚未刷新应用列表",
    "App list not refreshed yet",
  ],
  "cleanup.overview.appsHint2": [
    "查看应用占用、关联文件与卸载",
    "App size, associated files and uninstall",
  ],
  "cleanup.overview.diskNotScanned": [
    "尚未分析目录",
    "No directory analyzed yet",
  ],
  "cleanup.overview.diskScanned": [
    "已统计 {size} · 不可访问 {n}",
    "{size} sized · {n} inaccessible",
  ],
  "cleanup.overview.diskHint": [
    "只读分析磁盘目录占用（不自动删除）",
    "Read-only directory size analysis (never deletes)",
  ],
  "cleanup.overview.largeCount": ["发现 {n} 个大文件", "{n} large files found"],
  "cleanup.overview.largeNotScanned": [
    "尚未扫描大文件",
    "Large files not scanned yet",
  ],
  "cleanup.overview.largeHint": [
    "按阈值查找大文件，默认不勾选",
    "Find large files by threshold; never auto-selected",
  ],
  "cleanup.overview.dupesCount": [
    "{n} 组 · 估算 {size}",
    "{n} groups · est. {size}",
  ],
  "cleanup.overview.dupesNotScanned": [
    "尚未扫描重复文件",
    "Duplicates not scanned yet",
  ],
  "cleanup.overview.dupesHint": [
    "按内容哈希确认完全相同的文件",
    "Content-hash verified identical files",
  ],
  "cleanup.overview.startupCount": [
    "{n} 项 · 需关注 {attention}",
    "{n} items · {attention} need attention",
  ],
  "cleanup.overview.startupNotScanned": [
    "尚未检查启动项",
    "Startup items not checked yet",
  ],
  "cleanup.overview.startupHint": [
    "只读查看登录项、LaunchAgents 与后台组件",
    "Read-only view of login items, agents and background components",
  ],
  "cleanup.overview.leftoversHint": [
    "查找已卸载应用留下的精确残留",
    "Find exact leftovers from uninstalled apps",
  ],
  "cleanup.overview.recentHistory": ["最近清理记录", "Recent cleanup history"],
  "cleanup.overview.allHistory": ["查看全部", "View all"],
  "cleanup.overview.noHistory": ["暂无清理记录", "No cleanup history yet"],
  "cleanup.overview.safetyTitle": ["安全说明", "Safety"],
  "cleanup.overview.safety1": [
    "智能清理、应用卸载、大文件与重复文件均先移入隔离区；移入隔离区不会立即释放空间，可在隔离区恢复。",
    "Smart cleanup, uninstall, large files and duplicates move items to quarantine first; space is not freed until emptied, and items can be restored.",
  ],
  "cleanup.overview.safety2": [
    "运行中的应用、受保护的路径、共享容器、数据库、虚拟机磁盘与云端占位不会默认清理。",
    "Running apps, protected paths, shared containers, databases, VM disks and cloud placeholders are never cleaned by default.",
  ],
  "cleanup.overview.safety3": [
    "未知归属内容默认不勾选；扫描只读取元数据，不上传任何内容。",
    "Unknown ownership is never auto-selected; scans read metadata only and upload nothing.",
  ],
  "cleanup.overview.protections": [
    "当前保护规则 {n} 条",
    "{n} protection rules",
  ],
  "cleanup.overview.quarantineManage": ["隔离区", "Quarantine"],
  "cleanup.overview.quarantineManageHint": [
    "共 {n} 项占用 · 查看、恢复或清空",
    "{n} items occupying space · review, restore or empty",
  ],
  "cleanup.overview.moduleNotScanned": ["未扫描", "Not scanned"],
  "cleanup.overview.moduleReady": ["已就绪", "Ready"],
  "cleanup.overview.open": ["打开", "Open"],
  "cleanup.overview.moduleRunning": ["扫描中…", "Scanning…"],
  "cleanup.overview.moduleStale": ["已过期", "Stale"],
  "cleanup.tab.group.clean": ["清理", "Cleanup"],
  "cleanup.tab.group.apps": ["应用", "Applications"],
  "cleanup.tab.group.disk": ["磁盘与文件", "Disk & files"],
  "cleanup.tab.group.manage": ["管理", "Manage"],
  "cleanup.tab.overview": ["概览", "Overview"],
  "cleanup.tab.smart": ["智能清理", "Smart cleanup"],
  "cleanup.tab.apps": ["软件卸载", "Applications"],
  "cleanup.tab.leftovers": ["应用残留", "Leftovers"],
  "cleanup.tab.startup": ["启动项", "Startup items"],
  "cleanup.tab.diskAnalysis": ["磁盘分析", "Disk analysis"],
  "cleanup.tab.large": ["大文件", "Large files"],
  "cleanup.tab.dupes": ["重复文件", "Duplicates"],
  "cleanup.tab.quarantine": ["隔离区", "Quarantine"],
  "cleanup.tab.subnav": ["清理子导航", "Cleanup sections"],
  "cleanup.smart.cat.temp": ["用户临时文件", "User temporary files"],
  "cleanup.smart.cat.app_cache": ["应用缓存", "App caches"],
  "cleanup.smart.cat.cache_generic": [
    "通用缓存（Homebrew）",
    "Generic caches (Homebrew)",
  ],
  "cleanup.smart.cat.logs": ["应用日志", "App logs"],
  "cleanup.smart.cat.crash_reports": [
    "崩溃与诊断报告",
    "Crash & diagnostic reports",
  ],
  "cleanup.smart.cat.browser_cache": ["浏览器缓存", "Browser caches"],
  "cleanup.smart.cat.installers": [
    "旧安装包（下载目录）",
    "Installers (Downloads)",
  ],
  "cleanup.smart.cat.leftovers": [
    "已卸载应用残留",
    "Uninstalled app leftovers",
  ],
  "cleanup.smart.ruleName.smart.app_cache.v1": [
    "应用缓存（未运行应用）",
    "App cache (app not running)",
  ],
  "cleanup.smart.ruleName.smart.cache_generic.v1": [
    "Homebrew 下载缓存",
    "Homebrew download cache",
  ],
  "cleanup.smart.ruleName.smart.app_logs.v1": [
    "应用历史日志（早于保留期）",
    "Old app logs (older than retention)",
  ],
  "cleanup.smart.ruleName.smart.crash_reports.v1": [
    "崩溃与诊断报告（早于保留期）",
    "Crash reports (older than retention)",
  ],
  "cleanup.smart.ruleName.smart.user_temp.files.v1": [
    "用户临时文件（早于保留期）",
    "User temp files (older than retention)",
  ],
  "cleanup.smart.ruleName.smart.user_temp.dirs.v1": [
    "过期临时目录",
    "Expired temp directories",
  ],
  "cleanup.smart.ruleName.smart.browser_cache.chrome.v1": [
    "Chrome 磁盘与代码缓存",
    "Chrome disk & code cache",
  ],
  "cleanup.smart.ruleName.smart.browser_cache.chromium.v1": [
    "Chromium 磁盘与代码缓存",
    "Chromium disk & code cache",
  ],
  "cleanup.smart.ruleName.smart.browser_cache.edge.v1": [
    "Edge 磁盘与代码缓存",
    "Edge disk & code cache",
  ],
  "cleanup.smart.ruleName.smart.browser_cache.brave.v1": [
    "Brave 磁盘与代码缓存",
    "Brave disk & code cache",
  ],
  "cleanup.smart.ruleName.smart.browser_cache.firefox.v1": [
    "Firefox 磁盘与代码缓存",
    "Firefox disk & code cache",
  ],
  "cleanup.smart.ruleName.smart.installers.v1": [
    "下载目录中的 DMG/PKG 安装包",
    "DMG/PKG installers in Downloads",
  ],
  "cleanup.smart.ruleName.smart.leftovers.v1": [
    "已卸载应用精确残留",
    "Exact leftovers of uninstalled apps",
  ],
  "cleanup.smart.why.appCache": [
    "应用未运行，缓存目录为精确 Bundle ID 路径，可自动重建",
    "App is not running; cache directory is an exact bundle-id path and regenerates automatically",
  ],
  "cleanup.smart.why.genericCache": [
    "Homebrew 缓存，清理后下次安装会重新下载",
    "Homebrew cache; re-downloaded on next install",
  ],
  "cleanup.smart.why.appLogs": [
    "应用历史日志，早于保留期且应用未运行；默认不勾选",
    "Old app logs past retention with app not running; never default-selected",
  ],
  "cleanup.smart.why.crashReports": [
    "崩溃与诊断报告，早于保留期；排查问题期间建议保留",
    "Crash/diagnostic reports older than retention; keep while debugging",
  ],
  "cleanup.smart.why.tempFiles": [
    "当前用户临时目录中早于保留期的普通文件；归属需确认",
    "Regular files in the user's temp directory older than retention; ownership requires confirmation",
  ],
  "cleanup.smart.why.tempDirs": [
    "长期未修改的临时目录；默认不选，逐项确认",
    "Long-untouched temp directories; not selected by default, confirm each",
  ],
  "cleanup.smart.why.browserCache": [
    "浏览器 Profile 中的纯磁盘/代码缓存，不包含 Cookie、登录、历史、书签与站点数据",
    "Pure disk/code caches inside a browser profile; excludes cookies, logins, history, bookmarks and site data",
  ],
  "cleanup.smart.why.installers": [
    "下载目录中的 DMG/PKG 安装包，属于用户资产，需逐项确认",
    "DMG/PKG installers in Downloads; user assets, confirm each",
  ],
  "cleanup.smart.why.leftovers": [
    "未找到对应已安装应用的精确 Bundle ID 残留；可能来自未挂载卷",
    "Exact bundle-id leftovers with no installed app; may belong to an unmounted volume",
  ],
  "cleanup.smart.impact.appCache": [
    "可自动重建；移入隔离区后可恢复",
    "Regenerates automatically; recoverable from quarantine",
  ],
  "cleanup.smart.impact.genericCache": [
    "需要时重新下载；移入隔离区后可恢复",
    "Re-downloaded when needed; recoverable from quarantine",
  ],
  "cleanup.smart.impact.appLogs": [
    "历史日志丢失，不影响应用运行；移入隔离区后可恢复",
    "Old logs removed; app keeps working; recoverable from quarantine",
  ],
  "cleanup.smart.impact.crashReports": [
    "诊断线索丢失；移入隔离区后可恢复",
    "Diagnostic evidence removed; recoverable from quarantine",
  ],
  "cleanup.smart.impact.tempFiles": [
    "若仍被其他进程引用可能影响该进程；移入隔离区后可恢复",
    "May affect a process still using the file; recoverable from quarantine",
  ],
  "cleanup.smart.impact.tempDirs": [
    "可能影响仍在使用该目录的程序；移入隔离区后可恢复",
    "May affect programs still using the directory; recoverable from quarantine",
  ],
  "cleanup.smart.impact.browserCache": [
    "浏览器会重新生成缓存；登录状态与用户资料不受影响",
    "Browser regenerates caches; logins and profile data are untouched",
  ],
  "cleanup.smart.impact.installers": [
    "需要重新下载安装包；移入隔离区后可恢复",
    "Re-download needed; recoverable from quarantine",
  ],
  "cleanup.smart.impact.leftovers": [
    "可能包含用户配置；移入隔离区后可恢复",
    "May contain user configuration; recoverable from quarantine",
  ],
  "cleanup.smart.title": ["智能清理", "Smart cleanup"],
  "cleanup.smart.subtitle": [
    "扫描常见缓存、日志、临时文件、浏览器缓存与安装包；默认只勾选低风险且归属明确的可重建缓存",
    "Scan caches, logs, temp files, browser caches and installers; only low-risk, clearly owned regenerable caches are preselected",
  ],
  "cleanup.smart.scan": ["开始扫描", "Start scan"],
  "cleanup.smart.rescan": ["重新扫描", "Rescan"],
  "cleanup.smart.loading": [
    "正在加载智能清理结果…",
    "Loading smart cleanup results…",
  ],
  "cleanup.smart.staleBanner": [
    "扫描结果已过期（其他模块已改动文件或保护规则变化），请重新扫描后再生成计划。",
    "Results are stale (another module changed files or protections). Rescan before creating a plan.",
  ],
  "cleanup.smart.phase.starting": ["正在准备扫描", "Preparing scan"],
  "cleanup.smart.phase.collecting_apps": [
    "正在整理已安装应用",
    "Collecting installed apps",
  ],
  "cleanup.smart.phase.scanning": [
    "正在扫描清理项",
    "Scanning cleanup candidates",
  ],
  "cleanup.smart.phase.done": ["扫描完成", "Done"],
  "cleanup.smart.totalRecommended": ["推荐清理", "Recommended"],
  "cleanup.smart.defaultCountHint": ["{n} 项默认勾选", "{n} preselected"],
  "cleanup.smart.totalSelectable": ["可手动确认", "Confirmable"],
  "cleanup.smart.selectableHint": [
    "需逐项确认或暂不可选",
    "Per-item confirmation or unavailable",
  ],
  "cleanup.smart.protectedStat": ["受保护", "Protected"],
  "cleanup.smart.protectedHint": [
    "用户保护/系统/敏感应用",
    "User-protected/system/sensitive",
  ],
  "cleanup.smart.inaccessibleStat": ["无法访问", "Inaccessible"],
  "cleanup.smart.inaccessibleHint": [
    "权限不足或符号链接",
    "Permission denied or symlinks",
  ],
  "cleanup.smart.filterCategory": ["分类", "Category"],
  "cleanup.smart.allCategories": ["全部分类", "All categories"],
  "cleanup.smart.filterRisk": ["风险", "Risk"],
  "cleanup.smart.allRisks": ["全部风险", "All risks"],
  "cleanup.smart.selectRecommended": ["全选推荐项", "Select recommended"],
  "cleanup.smart.clearSelection": ["清空选择", "Clear selection"],
  "cleanup.smart.emptyTitle": [
    "未发现可清理的智能清理项",
    "No smart cleanup candidates",
  ],
  "cleanup.smart.emptyDesc": [
    "当前范围内没有匹配候选；可以重新扫描或调整扫描范围。",
    "Nothing matched in the current scope. Rescan or adjust the scope.",
  ],
  "cleanup.smart.noMatch": [
    "当前筛选条件下没有项目",
    "No items match the current filters",
  ],
  "cleanup.smart.introDesc": [
    "扫描常见的缓存、日志、临时文件、浏览器缓存、下载目录安装包与已卸载应用残留。你确认前不会执行任何清理；清理项先移入隔离区，可在隔离区恢复。",
    "Scan caches, logs, temp files, browser caches, Downloads installers and app leftovers. Nothing is cleaned until you confirm; items go to quarantine first and can be restored.",
  ],
  "cleanup.smart.introHonest": [
    "不会递归清空整个 Library/Logs、$TMPDIR 或浏览器配置目录；活跃日志、Cookie、登录状态与用户资料不在范围内。",
    "Never empties all of Library/Logs, $TMPDIR or browser profiles; active logs, cookies, logins and user data are out of scope.",
  ],
  "cleanup.smart.scopeSettings": [
    "调整智能清理扫描范围 →",
    "Adjust smart cleanup scope →",
  ],
  "cleanup.smart.catSummary": ["{n} 项 · {size}", "{n} items · {size}"],
  "cleanup.smart.evidenceExact": ["精确归属", "Exact ownership"],
  "cleanup.smart.evidenceLikely": ["需确认", "Needs confirmation"],
  "cleanup.smart.groupRecommended": [
    "推荐清理（默认勾选）· {n} 项",
    "Recommended (preselected) · {n} items",
  ],
  "cleanup.smart.groupReview": [
    "需要确认（默认不勾选）· {n} 项",
    "Needs confirmation (not preselected) · {n} items",
  ],
  "cleanup.smart.groupBlocked": [
    "受保护 / 暂不可选 · {n} 项",
    "Protected / unavailable · {n} items",
  ],
  "cleanup.smart.inaccessible": ["无法访问", "Inaccessible"],
  "cleanup.smart.details": ["详情", "Details"],
  "cleanup.smart.hide": ["收起", "Hide"],
  "cleanup.smart.reveal": ["在访达中显示", "Reveal in Finder"],
  "cleanup.smart.revealFailed": [
    "无法在访达中显示该路径",
    "Could not reveal path in Finder",
  ],
  "cleanup.smart.detailRule": ["规则：{rule}", "Rule: {rule}"],
  "cleanup.smart.detailSizes": [
    "分配大小 {alloc} · 逻辑大小 {logical} · {files} 个文件",
    "Allocated {alloc} · logical {logical} · {files} files",
  ],
  "cleanup.smart.selectionSummary": [
    "已选 {n} 项 · 将移入隔离区 {size}（尚未释放）",
    "{n} selected · {size} to quarantine (not freed)",
  ],
  "cleanup.smart.createPlan": [
    "生成清理计划（{n} 项）",
    "Create cleanup plan ({n})",
  ],
  "cleanup.smart.trashTitle": ["废纸篓", "Trash"],
  "cleanup.smart.trashSummary": [
    "占用 {size} · {files} 项",
    "{size} · {files} items",
  ],
  "cleanup.smart.trashEmpty": [
    "废纸篓为空或不存在",
    "Trash is empty or missing",
  ],
  "cleanup.smart.trashNotFreedHint": [
    "清空后才会释放空间",
    "Space freed only after emptying",
  ],
  "cleanup.smart.trashEmptyButton": ["清空废纸篓…", "Empty Trash…"],
  "cleanup.smart.trashConfirmTitle": ["清空废纸篓", "Empty Trash"],
  "cleanup.smart.trashIrreversible": [
    "清空废纸篓会永久删除其中的内容，无法通过 MuxLayer 恢复。",
    "Emptying the Trash permanently deletes its contents; MuxLayer cannot recover them.",
  ],
  "cleanup.smart.trashConfirmBody": [
    "将永久删除废纸篓中的 {n} 项内容，占用约 {size}。",
    "This permanently deletes {n} items (~{size}) from the Trash.",
  ],
  "cleanup.smart.trashAcknowledge": [
    "我确认永久清空废纸篓，且理解内容无法恢复。",
    "I confirm permanently emptying the Trash and understand it cannot be recovered.",
  ],
  "cleanup.smart.trashNote": [
    "仅处理当前用户主目录下的废纸篓；符号链接与特殊文件会跳过。真实用户环境验收不会执行此操作。",
    "Only the current user's home Trash is processed; symlinks and special files are skipped. Real-user acceptance never runs this.",
  ],
  "cleanup.smart.trashConfirmButton": [
    "永久清空废纸篓",
    "Permanently empty Trash",
  ],
  "cleanup.smart.trashPurged": ["废纸篓已清空", "Trash emptied"],
  "cleanup.smart.trashPartial": [
    "废纸篓未完全清空：已释放 {freed}，跳过 {skipped}，失败 {failed}",
    "Trash not fully emptied: {freed} freed, {skipped} skipped, {failed} failed",
  ],
  "cleanup.apps.title": ["软件卸载", "Applications"],
  "cleanup.apps.subtitle": [
    "管理已安装应用、查看占用与关联文件；卸载与关联清理均先移入隔离区",
    "Manage installed apps, inspect size and associated files; uninstall and related cleanup move items to quarantine first",
  ],
  "cleanup.apps.refresh": ["刷新应用列表", "Refresh apps"],
  "cleanup.apps.scanning": [
    "正在发现应用并统计占用…",
    "Discovering apps and sizing bundles…",
  ],
  "cleanup.apps.staleBanner": [
    "应用列表已过期（其他模块已改动文件或保护规则变化），请刷新后再生成卸载计划。",
    "App list is stale (files or protections changed). Refresh before creating a plan.",
  ],
  "cleanup.apps.runningUnknown": [
    "无法确认运行中的应用状态：相关清理与卸载将保守阻止，不会默认勾选。",
    "Running-app state is unknown: cleanup and uninstall are conservatively blocked.",
  ],
  "cleanup.apps.scanWarnings": [
    "发现应用时有 {n} 条提示（例如跳过符号链接应用）。",
    "{n} notes while discovering apps (e.g. skipped symlinked bundles).",
  ],
  "cleanup.apps.searchPlaceholder": [
    "搜索名称、Bundle ID、路径或开发者",
    "Search name, bundle ID, path or developer",
  ],
  "cleanup.apps.filterLabel": ["筛选应用", "Filter apps"],
  "cleanup.apps.filter.user": ["用户安装（{n}）", "User apps ({n})"],
  "cleanup.apps.filter.all": ["全部应用（{n}）", "All apps ({n})"],
  "cleanup.apps.filter.running": ["运行中（{n}）", "Running ({n})"],
  "cleanup.apps.filter.special": [
    "特殊/受保护（{n}）",
    "Special/protected ({n})",
  ],
  "cleanup.apps.filter.system": ["系统应用（{n}）", "System apps ({n})"],
  "cleanup.apps.sortLabel": ["排序应用", "Sort apps"],
  "cleanup.apps.sort.name": ["按名称", "By name"],
  "cleanup.apps.sort.size": ["按大小", "By size"],
  "cleanup.apps.sort.recent": ["按最近使用", "By last used"],
  "cleanup.apps.emptyTitle": ["未发现应用", "No applications found"],
  "cleanup.apps.emptySearch": [
    "没有匹配当前搜索/筛选的应用",
    "No apps match the current search/filter",
  ],
  "cleanup.apps.emptyDesc": [
    "未在 /Applications、~/Applications 或额外目录发现 .app 包。",
    "No .app bundles found in /Applications, ~/Applications or extra folders.",
  ],
  "cleanup.apps.running": ["运行中", "Running"],
  "cleanup.apps.systemTag": ["系统", "System"],
  "cleanup.apps.selfTag": ["当前应用", "Current app"],
  "cleanup.apps.officialTag": ["需官方卸载", "Official uninstaller"],
  "cleanup.apps.sensitiveTag": ["敏感应用", "Sensitive"],
  "cleanup.apps.protectedTag": ["受保护", "Protected"],
  "cleanup.apps.multiCopyTag": ["同 Bundle ID ×{n}", "Same bundle ID ×{n}"],
  "cleanup.apps.footnote": [
    "图标缺失时显示首字母；“最近使用”来自 Spotlight 元数据，获取失败显示未知，不会伪造。",
    "Letter placeholder shown when icon is unavailable; last-used comes from Spotlight metadata and stays unknown when unavailable.",
  ],
  "cleanup.apps.inspectorTitle": ["应用详情", "App details"],
  "cleanup.apps.assocScanning": [
    "正在扫描关联文件…",
    "Scanning associated files…",
  ],
  "cleanup.apps.lastUsed": ["最近使用", "Last used"],
  "cleanup.apps.appSize": ["应用本体", "Bundle size"],
  "cleanup.apps.identity": [
    "来源：{source} · 开发者：{signer}",
    "Source: {source} · Developer: {signer}",
  ],
  "cleanup.apps.signature": [
    "签名：{state} · Team：{team}",
    "Signature: {state} · Team: {team}",
  ],
  "cleanup.apps.signed": ["已签名", "Signed"],
  "cleanup.apps.unsigned": ["未签名", "Not signed"],
  "cleanup.apps.masReceipt": [
    "包含 App Store 收据（_MASReceipt）",
    "Contains App Store receipt (_MASReceipt)",
  ],
  "cleanup.apps.officialTitle": [
    "可能需要官方卸载流程",
    "May require the official uninstaller",
  ],
  "cleanup.apps.sensitiveWarn": [
    "这是密码/凭据类敏感应用：应用数据永不默认勾选，按需逐项确认；钥匙串内容永远不会被触碰。",
    "Password/credential app: its data is never preselected; confirm each item. Keychain content is never touched.",
  ],
  "cleanup.apps.multiCopyWarn": [
    "存在 {n} 份同 Bundle ID 副本：关联数据可能共享，非缓存类关联项默认不勾选且不会批量勾选。",
    "{n} other copies share this bundle ID: associated data may be shared; non-cache items are not preselected or batch-selected.",
  ],
  "cleanup.apps.runningBlock": [
    "应用正在运行：请先完全退出应用，再重新检查。MuxLayer 不会自动强制退出应用。",
    "The app is running: quit it completely, then recheck. MuxLayer never force-quits apps.",
  ],
  "cleanup.apps.recheck": ["重新检查", "Recheck"],
  "cleanup.apps.uninstallMode": ["卸载模式", "Uninstall mode"],
  "cleanup.apps.mode.normal": ["普通卸载", "Normal"],
  "cleanup.apps.mode.deep": ["深度卸载", "Deep"],
  "cleanup.apps.mode.custom": ["自定义", "Custom"],
  "cleanup.apps.modeDesc.normal": [
    "只移除应用本体，保留缓存、偏好与个人数据。",
    "Removes only the app bundle; caches, preferences and personal data are kept.",
  ],
  "cleanup.apps.modeDesc.deep": [
    "默认勾选 应用本体 + 缓存 + 日志 + HTTPStorages（应用未运行时）；偏好、容器、Application Support 与共享容器默认不勾选。",
    "Preselects bundle + caches + logs + HTTPStorages when the app is not running; preferences, containers, Application Support and shared containers stay unselected.",
  ],
  "cleanup.apps.modeDesc.custom": [
    "完全由你逐项勾选；应用本体可取消，仅清理相关文件时不会显示为卸载。",
    "You tick every item; the bundle can be unchecked and the action becomes related-file cleanup, not uninstall.",
  ],
  "cleanup.apps.bundleTitle": ["应用本体", "Application bundle"],
  "cleanup.apps.bundleTag": ["精确路径", "Exact bundle path"],
  "cleanup.apps.bundleBlock.official_uninstaller": [
    "包含系统扩展/后台服务/特权组件：请使用应用官方卸载流程；可勾选下方缓存与日志单独清理。",
    "Contains system extensions, background services or privileged helpers: use the official uninstaller; you may still clean caches/logs below.",
  ],
  "cleanup.apps.bundleBlock.running": [
    "应用正在运行：请先退出应用后重新检查。",
    "App is running: quit it and recheck.",
  ],
  "cleanup.apps.bundleBlock.app_running_unknown": [
    "无法确认应用是否在运行，已保守阻止卸载。",
    "Cannot confirm running state; uninstall blocked conservatively.",
  ],
  "cleanup.apps.bundleBlock.incomplete_bundle": [
    "应用 Bundle 不完整（缺少有效 Info.plist）：无法安全深度卸载。",
    "Incomplete app bundle (missing valid Info.plist): deep uninstall is not safe.",
  ],
  "cleanup.apps.reveal": ["在访达中显示", "Reveal in Finder"],
  "cleanup.apps.openApp": ["打开应用", "Open app"],
  "cleanup.apps.associatedFiles": ["关联文件", "Associated files"],
  "cleanup.apps.rescanAssoc": ["重新扫描", "Rescan"],
  "cleanup.apps.claimsIncomplete": [
    "无法读取全部已安装应用的 App Group 声明：Group Container 将保守标记为共享并禁止删除。",
    "Could not read App Group claims of every installed app: group containers are conservatively marked shared and locked.",
  ],
  "cleanup.apps.noAssociations": [
    "未发现可确认归属的关联文件。",
    "No associated files with confirmable ownership found.",
  ],
  "cleanup.apps.shared": ["共享", "Shared"],
  "cleanup.apps.adminOnly": ["需管理员", "Admin only"],
  "cleanup.apps.userData": ["含用户数据", "User data"],
  "cleanup.apps.deepDefault": ["深度模式默认勾选", "Preselected in deep mode"],
  "cleanup.apps.inaccessible": ["无法访问", "Inaccessible"],
  "cleanup.apps.selectionSummary": [
    "已选 {n} 项 · {size}",
    "{n} selected · {size}",
  ],
  "cleanup.apps.notFreedYet": [
    "移入隔离区，尚未释放",
    "To quarantine, not freed yet",
  ],
  "cleanup.apps.uninstallButton": [
    "卸载所选（{n} 项）…",
    "Uninstall selected ({n})…",
  ],
  "cleanup.apps.cleanRelatedButton": [
    "清理相关文件（{n} 项）…",
    "Clean related files ({n})…",
  ],
  "cleanup.apps.uninstallHint": [
    "应用本体与所选项将移入隔离区；清空前不释放空间且可恢复。",
    "The bundle and selected items move to quarantine; not freed until emptied and recoverable.",
  ],
  "cleanup.apps.cleanRelatedHint": [
    "只清理所选的缓存/相关文件，不移除应用本体。",
    "Only selected caches/related files are cleaned; the app bundle stays.",
  ],
  "cleanup.apps.cat.bundle": ["应用本体", "App bundle"],
  "cleanup.apps.cat.cache": ["缓存", "Cache"],
  "cleanup.apps.cat.logs": ["日志", "Logs"],
  "cleanup.apps.cat.http_storages": ["HTTPStorages", "HTTPStorages"],
  "cleanup.apps.cat.webkit": ["WebKit 站点数据", "WebKit site data"],
  "cleanup.apps.cat.preferences": ["偏好设置", "Preferences"],
  "cleanup.apps.cat.saved_state": ["窗口恢复状态", "Saved window state"],
  "cleanup.apps.cat.app_support": [
    "Application Support",
    "Application Support",
  ],
  "cleanup.apps.cat.app_scripts": [
    "Application Scripts",
    "Application Scripts",
  ],
  "cleanup.apps.cat.container": ["沙盒容器", "Sandbox container"],
  "cleanup.apps.cat.group_container": ["Group Container", "Group container"],
  "cleanup.apps.cat.launch_agent": ["用户 LaunchAgent", "User LaunchAgent"],
  "cleanup.apps.cat.launch_agent_orphan": [
    "残留启动配置（用户级）",
    "Orphan user LaunchAgent",
  ],
  "cleanup.apps.cat.launch_daemon_orphan": [
    "残留启动配置（系统级）",
    "Orphan system LaunchDaemon",
  ],
  "cleanup.apps.cat.launch_daemon": [
    "系统 LaunchDaemon",
    "System LaunchDaemon",
  ],
  "cleanup.apps.cat.heuristic": [
    "名称相似（启发式）",
    "Name similarity (heuristic)",
  ],
  "cleanup.apps.evidence.exact_bundle_id": [
    "精确 Bundle ID",
    "Exact bundle ID",
  ],
  "cleanup.apps.evidence.container_metadata": [
    "容器元数据匹配",
    "Container metadata",
  ],
  "cleanup.apps.evidence.container_name_only": [
    "仅目录名匹配",
    "Directory name only",
  ],
  "cleanup.apps.evidence.app_group_entitlement": [
    "App Group 声明（独占）",
    "App Group entitlement (exclusive)",
  ],
  "cleanup.apps.evidence.launch_agent_program": [
    "启动程序位于应用内",
    "Launch program inside bundle",
  ],
  "cleanup.apps.evidence.strong_label": [
    "Label 前缀匹配（需确认）",
    "Label prefix match (confirm)",
  ],
  "cleanup.apps.evidence.heuristic": [
    "名称相似（弱证据）",
    "Name similarity (weak)",
  ],
  "cleanup.apps.evidence.shared": ["共享/受保护", "Shared/protected"],
  "cleanup.apps.evidence.orphan_launch_agent": [
    "宿主应用不存在（用户级）",
    "Host app missing (user)",
  ],
  "cleanup.apps.evidence.orphan_launch_daemon": [
    "宿主应用不存在（系统级）",
    "Host app missing (system)",
  ],
  "cleanup.apps.evidence.system_level": [
    "系统级（只读）",
    "System level (read-only)",
  ],
  "cleanup.apps.reason.exact_bundle_id": [
    "目录名与 Bundle ID 精确一致",
    "Directory name matches bundle ID exactly",
  ],
  "cleanup.apps.reason.unsupported_kind": [
    "暂不支持此关联类型",
    "Association type not supported",
  ],
  "cleanup.apps.reason.container_data": [
    "沙盒容器（可能包含账户与本地数据）",
    "Sandbox container (may hold accounts and local data)",
  ],
  "cleanup.apps.reason.group_container": [
    "应用声明的独占 App Group 容器（可能含共享数据）",
    "App-declared exclusive group container (may hold shared data)",
  ],
  "cleanup.apps.reason.shared_container": [
    "其他已安装应用也声明了该容器：禁止删除",
    "Other installed apps also claim it: locked",
  ],
  "cleanup.apps.reason.shared_uncertain": [
    "无法确认其他应用是否使用该容器：保守锁定",
    "Cannot confirm other apps do not use it: locked conservatively",
  ],
  "cleanup.apps.reason.launch_agent": [
    "用户级启动守护 plist（移出不会停止已加载服务）",
    "User LaunchAgent plist (moving it does not unload a running service)",
  ],
  "cleanup.apps.reason.app_not_found": [
    "未找到对应已安装应用",
    "No installed app found",
  ],
  "cleanup.apps.reason.orphan_launch_agent": [
    "启动配置指向不存在或未安装的宿主应用",
    "Launch config points to a missing app",
  ],
  "cleanup.apps.reason.orphan_launch_daemon": [
    "系统级启动配置指向不存在的程序/宿主",
    "System launch config points to a missing program/app",
  ],
  "cleanup.apps.reason.name_similarity_only": [
    "仅名称相似，未找到归属证据（建议保留）",
    "Name similarity only, no ownership evidence (keep recommended)",
  ],
  "cleanup.apps.reason.permission_denied": [
    "没有权限读取该位置",
    "Permission denied reading this location",
  ],
  "cleanup.apps.reason.unreadable": ["无法读取该位置", "Unreadable"],
  "cleanup.apps.reason.symlink_skipped": [
    "符号链接不跟随",
    "Symlink not followed",
  ],
  "cleanup.apps.reason.excluded": ["路径已被排除", "Path excluded"],
  "cleanup.apps.reason.app_running": [
    "应用正在运行，无法安全清理其缓存",
    "App is running; its cache cannot be cleaned safely",
  ],
  "cleanup.apps.blocked.system": [
    "系统应用受保护，不可卸载",
    "System apps are protected",
  ],
  "cleanup.apps.blocked.self": [
    "MuxLayer 自身受保护，不可卸载",
    "MuxLayer itself is protected",
  ],
  "cleanup.apps.blocked.protected": [
    "受用户保护规则保护",
    "Protected by user rule",
  ],
  "cleanup.apps.blocked.running": ["运行中，无法处理", "Running"],
  "cleanup.apps.blocked.official_uninstaller": [
    "可能需要官方卸载流程",
    "May require the official uninstaller",
  ],
  "cleanup.apps.blocked.incomplete_bundle": [
    "Bundle 不完整或缺少 Bundle ID",
    "Incomplete bundle or missing bundle ID",
  ],
  "cleanup.apps.blocked.permission": [
    "没有权限修改所在目录",
    "No permission to modify location",
  ],
  "cleanup.apps.blocked.app_running_unknown": [
    "无法确认应用运行状态",
    "Running state unknown",
  ],
  "cleanup.apps.official.system_extension": [
    "包含系统扩展",
    "Contains system extensions",
  ],
  "cleanup.apps.official.network_extension": [
    "包含网络扩展",
    "Contains network extensions",
  ],
  "cleanup.apps.official.privileged_helper": [
    "包含特权 Helper 组件",
    "Contains privileged helper",
  ],
  "cleanup.apps.official.launch_daemon": [
    "包含后台 LaunchDaemon 服务",
    "Contains a background LaunchDaemon",
  ],
  "cleanup.apps.official.kernel_extension": [
    "包含内核扩展（kext）",
    "Contains kernel extensions",
  ],
  "cleanup.apps.official.login_items": [
    "包含登录项辅助组件",
    "Contains login item helpers",
  ],
  "cleanup.apps.source.system": ["系统应用", "System app"],
  "cleanup.apps.source.app_store": ["App Store", "App Store"],
  "cleanup.apps.source.homebrew": ["Homebrew Cask", "Homebrew Cask"],
  "cleanup.apps.source.pkg": ["PKG 安装包", "PKG installer"],
  "cleanup.apps.source.unknown": ["未知/手动安装", "Unknown/manual"],
  "cleanup.leftovers.title": ["应用残留", "App leftovers"],
  "cleanup.leftovers.subtitle": [
    "查找已卸载应用留下的精确 Bundle ID 目录、容器、偏好与失效启动配置",
    "Find exact bundle-id folders, containers, preferences and broken launch configs left by uninstalled apps",
  ],
  "cleanup.leftovers.rescan": ["重新扫描", "Rescan"],
  "cleanup.leftovers.caveat": [
    "当前未发现对应应用不等于可以安全删除：可能来自未挂载外接卷、被移动的应用或刻意保留的配置。全部残留默认不勾选，需逐项确认后移入隔离区。",
    "No installed app does not prove it is safe to delete: it may belong to an unmounted drive, a moved app or configuration you kept. Nothing is preselected; confirm each item and items move to quarantine.",
  ],
  "cleanup.leftovers.scanning": ["正在扫描残留…", "Scanning leftovers…"],
  "cleanup.leftovers.staleBanner": [
    "应用列表已过期或残留结果已过期，请重新扫描。",
    "App list or leftovers are stale; rescan.",
  ],
  "cleanup.leftovers.searchPlaceholder": [
    "搜索残留名称或路径",
    "Search leftover name or path",
  ],
  "cleanup.leftovers.showSystem": [
    "显示系统级只读项（{n}）",
    "Show system-level read-only items ({n})",
  ],
  "cleanup.leftovers.systemLevel": [
    "系统级 · 只读",
    "System-level · read-only",
  ],
  "cleanup.leftovers.files": ["{n} 个文件", "{n} files"],
  "cleanup.leftovers.selectAll": ["全选可清理项", "Select all eligible"],
  "cleanup.leftovers.clearAll": ["清空选择", "Clear selection"],
  "cleanup.leftovers.emptyTitle": ["未发现应用残留", "No app leftovers found"],
  "cleanup.leftovers.emptyDesc": [
    "~/Library 下未发现 Bundle ID 形态的无主目录或失效启动配置。",
    "No orphaned bundle-id folders or broken launch configs in ~/Library.",
  ],
  "cleanup.leftovers.noMatch": [
    "当前筛选条件下没有残留项",
    "No leftovers match the current filters",
  ],
  "cleanup.leftovers.truncated": [
    "残留项数量超过上限，结果已截断。",
    "Leftover list truncated at the limit.",
  ],
  "cleanup.leftovers.selectionSummary": [
    "已选 {n} 项 · {size}",
    "{n} selected · {size}",
  ],
  "cleanup.leftovers.notFreedHint": [
    "移入隔离区，不立即释放空间",
    "Moves to quarantine; space not freed yet",
  ],
  "cleanup.leftovers.createPlan": [
    "清理所选残留（{n} 项）…",
    "Clean selected leftovers ({n})…",
  ],
  "cleanup.disk.loading": ["正在读取磁盘状态…", "Loading disk state…"],
  "cleanup.disk.scanning": [
    "正在扫描… 已处理 {n} 项 · {dirs} 个目录",
    "Scanning… {n} entries · {dirs} directories",
  ],
  "cleanup.disk.pickTitle": ["选择分析范围", "Choose analysis scope"],
  "cleanup.disk.pickFailed": [
    "无法打开目录选择器",
    "Could not open the folder picker",
  ],
  "cleanup.disk.volumesTitle": ["卷", "Volumes"],
  "cleanup.disk.currentVolume": ["用户目录所在卷", "Volume containing home"],
  "cleanup.disk.local": ["本地", "Local"],
  "cleanup.disk.network": ["网络", "Network"],
  "cleanup.disk.volumeFootnote": [
    "外置卷只读分析；网络卷不默认扫描。退出外接盘后其数据不可访问。",
    "External volumes are read-only analysis; network volumes are not scanned. Unmounted drives are inaccessible.",
  ],
  "cleanup.disk.readonlyNotice": [
    "磁盘分析不会直接清理任何文件；需要清理时请前往对应模块并在确认后移入隔离区。",
    "Disk analysis never cleans files; use the dedicated modules and confirm before moving items to quarantine.",
  ],
  "cleanup.disk.mount": ["挂载点 {path}", "Mount point {path}"],
  "cleanup.disk.state.completed": ["扫描完成", "Completed"],
  "cleanup.disk.state.cancelled": ["已取消（部分结果）", "Cancelled (partial)"],
  "cleanup.disk.state.stale": ["结果可能已过期", "May be stale"],
  "cleanup.disk.scannedAt": ["扫描于 {time}", "Scanned {time}"],
  "cleanup.disk.duration": ["耗时 {s}s", "{s}s"],
  "cleanup.disk.inaccessibleNotice": [
    "有 {n} 处目录无法访问，未计入大小。",
    "{n} directories were inaccessible and not counted in sizes.",
  ],
  "cleanup.disk.readOnlyVolume": [
    "当前卷为只读挂载：仅分析，不提供清理入口。",
    "Volume is mounted read-only: analysis only.",
  ],
  "cleanup.disk.cloneUncertain": [
    "APFS 克隆文件与本地快照共享物理块：目录合计按分配块去重（硬链接），实际可用空间以卷统计为准。",
    "APFS clones and local snapshots share blocks: folder totals dedupe hardlinks; actual free space is reported at volume level.",
  ],
  "cleanup.disk.statAllocated": ["分配大小", "Allocated"],
  "cleanup.disk.statLogical": ["逻辑大小", "Logical"],
  "cleanup.disk.statFiles": ["文件数", "Files"],
  "cleanup.disk.statDirs": ["目录数", "Directories"],
  "cleanup.disk.statInaccessible": ["不可访问目录", "Inaccessible"],
  "cleanup.disk.rootCrumb": ["根目录", "Root"],
  "cleanup.disk.nodeSummary": [
    "分配 {size} · {files} 个文件 · {dirs} 个子目录",
    "{size} allocated · {files} files · {dirs} subdirs",
  ],
  "cleanup.disk.hardlinkHint": [
    "其中硬链接 {size}",
    "{size} in hardlinked files",
  ],
  "cleanup.disk.viewMode": ["显示方式", "View"],
  "cleanup.disk.viewTreemap": ["矩形图", "Treemap"],
  "cleanup.disk.viewList": ["仅列表", "List only"],
  "cleanup.disk.sortLabel": ["排序", "Sort"],
  "cleanup.disk.sortSize": ["按分配大小", "By allocated size"],
  "cleanup.disk.sortLogical": ["按逻辑大小", "By logical size"],
  "cleanup.disk.sortName": ["按名称", "By name"],
  "cleanup.disk.revealCurrent": ["访达中显示当前目录", "Reveal current folder"],
  "cleanup.disk.goUp": ["返回上级", "Up one level"],
  "cleanup.disk.selected": ["已选中", "Selected"],
  "cleanup.disk.enterFolder": ["进入", "Open"],
  "cleanup.disk.revealSelected": ["访达中显示", "Reveal in Finder"],
  "cleanup.disk.loadingNode": ["正在加载目录…", "Loading folder…"],
  "cleanup.disk.emptyDirTitle": ["此目录没有子目录", "No subdirectories"],
  "cleanup.disk.emptyDirFiles": [
    "该目录直接包含 {n} 个文件；展开矩形图显示为“其他”。",
    "This folder directly contains {n} files; shown as “Other” in the treemap.",
  ],
  "cleanup.disk.emptyDirDesc": ["该目录为空。", "This folder is empty."],
  "cleanup.disk.colName": ["名称", "Name"],
  "cleanup.disk.colAllocated": ["分配大小", "Allocated"],
  "cleanup.disk.colLogical": ["逻辑大小", "Logical"],
  "cleanup.disk.colShare": ["占比", "Share"],
  "cleanup.disk.colFiles": ["文件", "Files"],
  "cleanup.disk.colActions": ["操作", "Actions"],
  "cleanup.disk.package": ["应用包", "Package"],
  "cleanup.disk.packageHint": [
    "应用包作为整体统计，不展开内部文件",
    "Packages are sized as a unit and not expanded",
  ],
  "cleanup.disk.mountPoint": ["挂载点", "Mount point"],
  "cleanup.disk.mountHint": [
    "挂载点不自动进入，请单独扫描该位置",
    "Mount points are not entered automatically; scan them separately",
  ],
  "cleanup.disk.partial": ["{n} 处不可访问", "{n} inaccessible"],
  "cleanup.disk.enter": ["进入", "Open"],
  "cleanup.disk.reveal": ["访达", "Reveal"],
  "cleanup.disk.shownOf": [
    "已显示 {shown} / 共 {total}",
    "Showing {shown} of {total}",
  ],
  "cleanup.disk.loadMore": ["加载更多", "Load more"],
  "cleanup.disk.available": ["可用 {size}", "{size} free"],
  "cleanup.disk.cat.apps": ["应用", "Apps"],
  "cleanup.disk.cat.dev_projects": ["开发项目", "Dev projects"],
  "cleanup.disk.cat.documents": ["文档", "Documents"],
  "cleanup.disk.cat.video": ["视频", "Video"],
  "cleanup.disk.cat.images": ["图片", "Images"],
  "cleanup.disk.cat.audio": ["音频", "Audio"],
  "cleanup.disk.cat.archives": ["压缩文件", "Archives"],
  "cleanup.disk.cat.installers": ["安装包", "Installers"],
  "cleanup.disk.cat.caches": ["缓存", "Caches"],
  "cleanup.disk.cat.logs": ["日志", "Logs"],
  "cleanup.disk.cat.other": ["其他", "Other"],
  "cleanup.disk.cat.unknown": ["无法确认", "Unknown"],
  "cleanup.disk.treemap.empty": [
    "当前目录没有可显示的矩形（大小为 0 或无子项）",
    "No rectangles to show (zero size or no children)",
  ],
  "cleanup.disk.treemap.other": [
    "其他（当前目录直接包含的文件）",
    "Other (files directly in this folder)",
  ],
  "cleanup.disk.treemap.otherMore": [
    "其他（含未加载的子项与直接文件）",
    "Other (unloaded children and direct files)",
  ],
  "cleanup.disk.treemap.hintOpen": [
    "双击或按 Enter 进入",
    "Double-click or press Enter to open",
  ],
  "cleanup.disk.treemap.keyboardHint": [
    "方向键选择 · Enter 进入 · Backspace 返回",
    "Arrows select · Enter opens · Backspace goes up",
  ],
  "cleanup.disk.treemap.label": [
    "目录矩形图：{name}",
    "Directory treemap: {name}",
  ],
  "cleanup.disk.treemap.summary": [
    "{name} 的矩形图：分配 {size}，共 {n} 个子项",
    "Treemap for {name}: {size} allocated, {n} children",
  ],
  "cleanup.quarantine.title": ["隔离区", "Quarantine"],
  "cleanup.quarantine.subtitle": [
    "移入隔离区的文件保持原样保存，可在清空前恢复到原路径；清空后永久删除且不可恢复",
    "Quarantined items are kept intact and can be restored until emptied; emptying permanently deletes them",
  ],
  "cleanup.quarantine.notFreedNotice": [
    "隔离区中的内容仍占用磁盘空间。只有明确确认清空后才会真正释放空间，且不可恢复。",
    "Quarantined content still occupies disk space. Space is freed only after you explicitly confirm emptying, which is irreversible.",
  ],
  "cleanup.quarantine.occupied": [
    "占用中（尚未释放）",
    "Occupying (not freed)",
  ],
  "cleanup.quarantine.countHint": ["{n} 项占用", "{n} items"],
  "cleanup.quarantine.allEntries": ["全部记录", "All records"],
  "cleanup.quarantine.allEntriesHint": [
    "包含已恢复、已清空与失败记录",
    "Includes restored, purged and failed entries",
  ],
  "cleanup.quarantine.policy": ["自动清空策略", "Auto-purge policy"],
  "cleanup.quarantine.policyNever": ["永不自动清空", "Never auto-purge"],
  "cleanup.quarantine.policyDays": ["{n} 天后提示", "Prompt after {n} days"],
  "cleanup.quarantine.policyHint": [
    "MuxLayer 不会静默删除隔离区内容；清空必须由你明确确认。",
    "MuxLayer never silently deletes quarantined content; emptying requires your explicit confirmation.",
  ],
  "cleanup.quarantine.loading": ["正在读取隔离区…", "Loading quarantine…"],
  "cleanup.quarantine.filterLabel": [
    "筛选隔离记录",
    "Filter quarantine entries",
  ],
  "cleanup.quarantine.filter.all": ["全部", "All"],
  "cleanup.quarantine.filter.active": ["占用中", "Occupying"],
  "cleanup.quarantine.filter.restored": ["已恢复", "Restored"],
  "cleanup.quarantine.filter.purged": ["已清空", "Purged"],
  "cleanup.quarantine.filter.attention": ["需人工处理", "Needs attention"],
  "cleanup.quarantine.selectAll": ["全选可清空项", "Select all purgeable"],
  "cleanup.quarantine.quarantinePath": [
    "隔离文件位置：{path}",
    "Quarantined file location: {path}",
  ],
  "cleanup.quarantine.revealQuarantine": [
    "在访达中显示隔离文件",
    "Reveal quarantined file in Finder",
  ],
  "cleanup.quarantine.loadMore": [
    "加载更多（剩余 {n} 条）",
    "Load more ({n} remaining)",
  ],
  "cleanup.quarantine.clearSelect": ["清空选择", "Clear selection"],
  "cleanup.quarantine.recoveryHint": [
    "恢复要求原路径空闲；冲突或身份变化时不会覆盖任何文件",
    "Restore requires a free original path; conflicts or identity changes never overwrite anything",
  ],
  "cleanup.quarantine.emptyTitle": ["隔离区为空", "Quarantine is empty"],
  "cleanup.quarantine.emptyDesc": [
    "通过智能清理、应用卸载、大文件或重复文件移入隔离区的内容会显示在这里。",
    "Items moved to quarantine by smart cleanup, uninstall, large files or duplicates appear here.",
  ],
  "cleanup.quarantine.noMatch": [
    "没有匹配的隔离记录",
    "No matching quarantine entries",
  ],
  "cleanup.quarantine.noMatchDesc": [
    "切换筛选条件查看其他状态。",
    "Switch the filter to see other states.",
  ],
  "cleanup.quarantine.dirTag": ["目录", "Directory"],
  "cleanup.quarantine.missing": ["隔离副本缺失", "Quarantine copy missing"],
  "cleanup.quarantine.originalPath": ["原路径：{path}", "Original: {path}"],
  "cleanup.quarantine.files": ["{n} 个文件", "{n} files"],
  "cleanup.quarantine.restoredAt": ["恢复于 {time}", "Restored {time}"],
  "cleanup.quarantine.purgedAt": ["清空于 {time}", "Purged {time}"],
  "cleanup.quarantine.restoreHint": [
    "原路径空闲且隔离副本一致时可恢复",
    "Restorable while the original path is free and the copy matches",
  ],
  "cleanup.quarantine.recoveryHintRow": [
    "身份不一致或文件缺失：已标记为需人工检查，不会自动删除或恢复。",
    "Identity mismatch or missing file: marked for manual inspection; never auto-deleted or auto-restored.",
  ],
  "cleanup.quarantine.occupiedShort": ["尚未释放", "Not freed"],
  "cleanup.quarantine.freedShort": ["已释放", "Freed"],
  "cleanup.quarantine.restore": ["恢复", "Restore"],
  "cleanup.quarantine.restoredToast": ["已恢复：{title}", "Restored: {title}"],
  "cleanup.quarantine.restoreFailed": ["恢复失败", "Restore failed"],
  "cleanup.quarantine.restoredTag": ["已恢复", "Restored"],
  "cleanup.quarantine.purgedTag": ["已清空", "Purged"],
  "cleanup.quarantine.selectionSummary": [
    "已选 {n} 项 · {size}",
    "{n} selected · {size}",
  ],
  "cleanup.quarantine.purgeButton": [
    "清空所选（{n} 项，永久删除）…",
    "Empty selected ({n}, permanent)…",
  ],
  "cleanup.quarantine.state.purging": ["清空中", "Purging"],
  "cleanup.quarantine.state.moving": ["移动中", "Moving"],
  "cleanup.quarantine.state.quarantined": ["已隔离", "Quarantined"],
  "cleanup.quarantine.state.restored": ["已恢复", "Restored"],
  "cleanup.quarantine.state.purged": ["已清空", "Purged"],
  "cleanup.quarantine.state.failed": [
    "失败（原文件未动）",
    "Failed (original untouched)",
  ],
  "cleanup.quarantine.state.recovery_required": [
    "需人工检查",
    "Needs manual check",
  ],
  "cleanup.large.title": ["大文件", "Large files"],
  "cleanup.large.subtitle": [
    "按大小阈值查找占用空间的大文件。大文件不等于垃圾文件，默认不勾选；清理需你逐一确认",
    "Find large files by size threshold. Large does not mean junk; nothing is preselected and cleanup needs your confirmation",
  ],
  "cleanup.large.threshold": ["最小大小", "Minimum size"],
  "cleanup.large.thresholdCustom": [
    "自定义阈值（MB）",
    "Custom threshold (MB)",
  ],
  "cleanup.large.invalidThreshold": [
    "阈值必须在 1–102400 MB 之间",
    "Threshold must be between 1 and 102400 MB",
  ],
  "cleanup.large.scan": ["开始扫描", "Start scan"],
  "cleanup.large.rescan": ["重新扫描", "Rescan"],
  "cleanup.large.scanning": [
    "正在扫描大文件… 已检查 {scanned} 个文件，匹配 {matched} 个",
    "Scanning large files… {scanned} files checked, {matched} matched",
  ],
  "cleanup.large.loading": ["正在加载结果…", "Loading results…"],
  "cleanup.large.staleBanner": [
    "扫描结果已过期（其他模块已改动文件或保护规则变化），请重新扫描。",
    "Results are stale (files or protections changed). Rescan.",
  ],
  "cleanup.large.cancelledBanner": [
    "扫描已取消，当前为部分结果。",
    "Scan cancelled; showing partial results.",
  ],
  "cleanup.large.statFound": ["发现大文件", "Large files found"],
  "cleanup.large.statFoundHint": ["已检查 {n} 个文件", "{n} files checked"],
  "cleanup.large.statFiltered": ["当前筛选", "Current filter"],
  "cleanup.large.statFilteredHint": ["合计 {size}", "Total {size}"],
  "cleanup.large.statSelectable": ["可清除空间", "Selectable size"],
  "cleanup.large.statSelectableHint": [
    "排除受保护项后的分配大小",
    "Allocated size excluding protected items",
  ],
  "cleanup.large.statThreshold": ["阈值", "Threshold"],
  "cleanup.large.statDuration": ["耗时 {s}s", "{s}s"],
  "cleanup.large.searchPlaceholder": [
    "搜索文件名或路径",
    "Search name or path",
  ],
  "cleanup.large.typeFilter": ["类型筛选", "Type filter"],
  "cleanup.large.allTypes": ["全部类型", "All types"],
  "cleanup.large.timeFilter": ["修改时间", "Modified"],
  "cleanup.large.timeAll": ["不限时间", "Any time"],
  "cleanup.large.time7d": ["最近 7 天", "Last 7 days"],
  "cleanup.large.time30d": ["最近 30 天", "Last 30 days"],
  "cleanup.large.time90d": ["最近 90 天", "Last 90 days"],
  "cleanup.large.time365d": ["最近一年", "Last year"],
  "cleanup.large.sortLabel": ["排序", "Sort"],
  "cleanup.large.sortSizeDesc": ["大小降序", "Largest first"],
  "cleanup.large.sortSizeAsc": ["大小升序", "Smallest first"],
  "cleanup.large.sortMtimeDesc": ["最近修改", "Newest modified"],
  "cleanup.large.sortMtimeAsc": ["最早修改", "Oldest modified"],
  "cleanup.large.sortName": ["按名称", "By name"],
  "cleanup.large.selectPage": ["选择本页可选项", "Select selectable on page"],
  "cleanup.large.clearSelection": ["清空选择", "Clear selection"],
  "cleanup.large.emptyTitle": [
    "没有发现符合条件的大文件",
    "No matching large files",
  ],
  "cleanup.large.emptyDesc": [
    "当前目录与阈值下没有匹配文件。可以降低阈值或添加其他目录。",
    "No files matched the current folders and threshold. Lower the threshold or add folders.",
  ],
  "cleanup.large.introDesc": [
    "添加一个或多个目录并设置最小大小后开始扫描。扫描只读取元数据，不读取文件内容，也不会触发云端下载。",
    "Add folders and choose a minimum size. Scans read metadata only, never file contents, and never trigger cloud downloads.",
  ],
  "cleanup.large.noMatch": [
    "没有符合当前筛选的文件",
    "No files match the current filters",
  ],
  "cleanup.large.protectedTag": [
    "受保护 · 不可选",
    "Protected · not selectable",
  ],
  "cleanup.large.logicalShort": ["逻辑 {size}", "Logical {size}"],
  "cleanup.large.detailMeta": [
    "分配 {alloc} · 逻辑 {logical} · 修改 {time} · 硬链接数 {links}",
    "Allocated {alloc} · logical {logical} · modified {time} · links {links}",
  ],
  "cleanup.large.rowSafetyHint": [
    "大文件不等于垃圾文件：移入隔离区不立即释放空间，可在隔离区恢复。",
    "Large is not junk: quarantine does not free space immediately and stays recoverable.",
  ],
  "cleanup.large.open": ["打开", "Open"],
  "cleanup.large.openFailed": ["无法打开该文件", "Could not open the file"],
  "cleanup.large.quicklookFailed": [
    "无法快速预览该文件",
    "Could not preview the file",
  ],
  "cleanup.large.quicklook": ["快速预览", "Quick Look"],
  "cleanup.large.copyPath": ["复制路径", "Copy path"],
  "cleanup.large.exclude": ["添加排除", "Exclude"],
  "cleanup.large.excluded": [
    "已添加到保护/排除规则",
    "Added to protection/exclusion rules",
  ],
  "cleanup.large.pageInfo": [
    "第 {page} / {pages} 页 · 共 {total} 项",
    "Page {page} of {pages} · {total} items",
  ],
  "cleanup.large.prevPage": ["上一页", "Previous"],
  "cleanup.large.nextPage": ["下一页", "Next"],
  "cleanup.large.selectionSummary": [
    "已选 {n} 项 · {size}",
    "{n} selected · {size}",
  ],
  "cleanup.large.notFreedHint": [
    "移入隔离区，不立即释放",
    "Moves to quarantine; not freed immediately",
  ],
  "cleanup.large.createPlan": [
    "移入隔离区（{n} 项）…",
    "Move to quarantine ({n})…",
  ],
  "cleanup.large.type.video": ["视频", "Video"],
  "cleanup.large.type.images": ["图片", "Images"],
  "cleanup.large.type.audio": ["音频", "Audio"],
  "cleanup.large.type.archives": ["压缩包", "Archives"],
  "cleanup.large.type.installers": ["安装包", "Installers"],
  "cleanup.large.type.documents": ["文档", "Documents"],
  "cleanup.large.type.disk_images": ["磁盘/虚拟机镜像", "Disk/VM images"],
  "cleanup.large.type.databases": ["数据库", "Databases"],
  "cleanup.large.type.dev": ["开发文件", "Dev files"],
  "cleanup.large.type.other": ["其他", "Other"],
  "cleanup.large.tag.user_document": ["用户文档目录", "User documents"],
  "cleanup.large.tag.dev_repo": ["开发仓库内", "Inside dev repo"],
  "cleanup.large.tag.installer": ["安装包", "Installer"],
  "cleanup.dupes.title": ["重复文件", "Duplicate files"],
  "cleanup.dupes.subtitle": [
    "按大小、抽样指纹与完整 SHA-256 分级确认内容完全相同的文件；每组至少保留一份经重新校验的副本",
    "Confirm byte-identical files via size, sampled fingerprint and full SHA-256; every group keeps one re-verified copy",
  ],
  "cleanup.dupes.minSize": ["最小文件大小", "Minimum file size"],
  "cleanup.dupes.invalidThreshold": [
    "最小大小必须在 0–102400 MB 之间",
    "Minimum size must be between 0 and 102400 MB",
  ],
  "cleanup.dupes.scan": ["开始扫描", "Start scan"],
  "cleanup.dupes.rescan": ["重新扫描", "Rescan"],
  "cleanup.dupes.phase.enumerating": [
    "正在枚举文件并按大小分组",
    "Enumerating files and grouping by size",
  ],
  "cleanup.dupes.phase.fingerprinting": [
    "正在抽样比对首/中/尾指纹",
    "Comparing head/mid/tail fingerprints",
  ],
  "cleanup.dupes.phase.hashing": [
    "正在计算完整 SHA-256",
    "Computing full SHA-256",
  ],
  "cleanup.dupes.phase.done": ["校验完成", "Done"],
  "cleanup.dupes.phaseHint": [
    "先按大小分组，再抽样指纹筛选，最后对候选计算完整 SHA-256；过程中会复核文件身份，变化的文件不计入分组。",
    "Size grouping, then sampled fingerprint filtering, then full SHA-256 with identity re-checks; changed files are excluded.",
  ],
  "cleanup.dupes.loading": ["正在加载结果…", "Loading results…"],
  "cleanup.dupes.staleBanner": [
    "扫描结果已过期（其他模块已改动文件或保护规则变化），请重新扫描。",
    "Results are stale (files or protections changed). Rescan.",
  ],
  "cleanup.dupes.cancelledBanner": [
    "扫描已取消，仅保留已完整校验的分组。",
    "Scan cancelled; only fully verified groups are kept.",
  ],
  "cleanup.dupes.statGroups": ["重复组", "Duplicate groups"],
  "cleanup.dupes.statFiles": ["{n} 个文件", "{n} files"],
  "cleanup.dupes.statReclaimable": [
    "预计可释放（估算）",
    "Estimated reclaimable",
  ],
  "cleanup.dupes.statEstimateHint": [
    "APFS 克隆/快照可能使实际更少",
    "APFS clones/snapshots may reduce actual space",
  ],
  "cleanup.dupes.statScanned": ["候选文件", "Candidates"],
  "cleanup.dupes.statUnconfirmed": [
    "无法确认/已变化 {n}",
    "Unconfirmed/changed {n}",
  ],
  "cleanup.dupes.statHardlinks": ["硬链接组", "Hardlink groups"],
  "cleanup.dupes.statHardlinksHint": [
    "不计为重复副本",
    "Not counted as duplicate copies",
  ],
  "cleanup.dupes.errorsHint": [
    "读取时遇到权限不足 {denied} 处、其他错误 {other} 处；这些文件未计入分组。",
    "Encountered {denied} permission errors and {other} other errors; those files are excluded.",
  ],
  "cleanup.dupes.searchPlaceholder": [
    "搜索路径或哈希前缀",
    "Search path or hash prefix",
  ],
  "cleanup.dupes.emptyTitle": [
    "未发现内容完全相同的重复文件",
    "No byte-identical duplicates found",
  ],
  "cleanup.dupes.emptyDesc": [
    "当前范围与最小大小下没有完全相同的重复文件；零字节文件与硬链接不会进入重复组。",
    "No identical files in the current scope and size; zero-byte files and hardlinks never form groups.",
  ],
  "cleanup.dupes.introDesc": [
    "重复检测只读取文件内容进行比对，不会修改文件；只有你明确勾选的副本才会在确认后移入隔离区。\n\n注意：不会扫描 ~/Library、系统目录、应用包、Git/依赖/build 目录与数据库；不会把同名、同大小或相似文件当成重复。",
    "Detection only reads content for comparison; nothing is modified. Only copies you explicitly select move to quarantine after confirmation.\n\nNote: ~/Library, system dirs, app packages, Git/dependency/build dirs and databases are never scanned; same name, size or similarity alone is not a duplicate.",
  ],
  "cleanup.dupes.noMatch": ["没有匹配的重复组", "No matching groups"],
  "cleanup.dupes.noMatchDesc": [
    "调整搜索关键词后再试。",
    "Try a different search term.",
  ],
  "cleanup.dupes.groupTitle": [
    "{n} 份 · 每个 {size}",
    "{n} copies · {size} each",
  ],
  "cleanup.dupes.groupMeta": [
    "逻辑合计 {total} · 分配合计 {alloc}",
    "Total logical {total} · allocated {alloc}",
  ],
  "cleanup.dupes.estimate": [
    "预计可释放（估算）{size}",
    "Est. reclaimable {size}",
  ],
  "cleanup.dupes.groupExplain": [
    "单选“保留”决定每组至少保留的副本（推荐保留最早修改的一份）。勾选其他副本才会进入清理计划；保留副本在执行前还会重新校验内容与身份，若已变化整组停止。APFS 克隆/快照可能使实际释放更少。",
    "The “Keep” radio decides which copy stays (oldest modified recommended). Only ticked copies enter the plan. The keep copy is re-verified before execution; if it changed, the whole group stops. APFS clones/snapshots may free less.",
  ],
  "cleanup.dupes.setKeep": ["设为保留副本：{name}", "Keep this copy: {name}"],
  "cleanup.dupes.selectRemove": [
    "选择清理副本：{name}",
    "Select for cleanup: {name}",
  ],
  "cleanup.dupes.keepTag": ["保留", "Keep"],
  "cleanup.dupes.removeTag": ["将清理", "To clean"],
  "cleanup.dupes.allocShort": ["占用 {size}", "Allocated {size}"],
  "cleanup.dupes.showMoreCopies": [
    "显示更多（已显示 {shown} / {total} 份）",
    "Show more ({shown} / {total})",
  ],
  "cleanup.dupes.groupSelected": [
    "本组已选 {selected} / 可清 {removable}",
    "{selected} of {removable} removable selected",
  ],
  "cleanup.dupes.selectGroup": [
    "选择本组可清理副本",
    "Select removable in group",
  ],
  "cleanup.dupes.clearGroup": ["取消本组选择", "Clear group"],
  "cleanup.dupes.hardlinksTitle": ["硬链接组（{n}）", "Hardlink groups ({n})"],
  "cleanup.dupes.hardlinkPaths": ["{n} 个硬链接路径", "{n} hardlinked paths"],
  "cleanup.dupes.selectionSummary": [
    "{groups} 组 · {copies} 份 · 预计隔离 {size}",
    "{groups} groups · {copies} copies · {size} to quarantine",
  ],
  "cleanup.dupes.keepAutoKept": [
    "（保留副本不会被清理）",
    "(keep copies are never removed)",
  ],
  "cleanup.dupes.keepProtectionHint": [
    "每组至少保留一份并执行前复核",
    "Each group keeps one copy, re-verified before execution",
  ],
  "cleanup.dupes.createPlan": [
    "移入隔离区（{n} 组）…",
    "Move to quarantine ({n} groups)…",
  ],
  "cleanup.startup.title": ["启动项", "Startup items"],
  "cleanup.startup.subtitle": [
    "只读查看登录项、用户与系统 LaunchAgents、LaunchDaemons、特权 Helper 与应用辅助组件",
    "Read-only view of login items, user/system LaunchAgents, LaunchDaemons, privileged helpers and app components",
  ],
  "cleanup.startup.readonlyNotice": [
    "本页只读：MuxLayer 不会修改、禁用或删除任何启动项，也不会读写系统登录项数据库或请求管理员权限（自动检查不触发授权弹窗）。",
    "Read-only: MuxLayer never modifies, disables or deletes startup items, never reads/writes the system login-item database and never requests administrator rights (background checks trigger no authorization prompts).",
  ],
  "cleanup.startup.loginItemsGuidance": [
    "系统登录项由 macOS 管理：MuxLayer 不调用会请求管理员授权的系统工具，因此不列出登录项明细。请使用“打开登录项与扩展设置”在系统设置中开关。",
    "Login items are managed by macOS: MuxLayer does not invoke tools that would request administrator authorization, so login items are not listed. Use “Open Login Items Settings” to manage them in System Settings.",
  ],
  "cleanup.startup.openSettingsButton": [
    "打开登录项与扩展设置",
    "Open Login Items Settings",
  ],
  "cleanup.startup.openSettings": ["系统设置", "System Settings"],
  "cleanup.startup.rescan": ["重新检查", "Recheck"],
  "cleanup.startup.scanning": [
    "正在只读检查启动项…",
    "Inspecting startup items (read-only)…",
  ],
  "cleanup.startup.emptyTitle": ["未发现启动项", "No startup items found"],
  "cleanup.startup.emptyDesc": [
    "未在 ~/Library/LaunchAgents、/Library 或已安装应用包中发现启动配置。",
    "No launch configs found in ~/Library/LaunchAgents, /Library or installed app bundles.",
  ],
  "cleanup.startup.noMatch": [
    "当前筛选条件下没有启动项",
    "No startup items match the filters",
  ],
  "cleanup.startup.searchPlaceholder": [
    "搜索名称、Label、路径或宿主应用",
    "Search name, label, path or host app",
  ],
  "cleanup.startup.filterLabel": ["筛选启动项", "Filter startup items"],
  "cleanup.startup.filter.all": ["全部（非系统）", "All (non-system)"],
  "cleanup.startup.filter.attention": ["需关注", "Needs attention"],
  "cleanup.startup.filter.userAgents": [
    "用户 LaunchAgents",
    "User LaunchAgents",
  ],
  "cleanup.startup.filter.globalAgents": ["所有用户 Agents", "Global Agents"],
  "cleanup.startup.filter.daemons": [
    "LaunchDaemons / Helper",
    "LaunchDaemons / Helpers",
  ],
  "cleanup.startup.filter.appComponents": ["应用辅助组件", "App components"],
  "cleanup.startup.filter.system": [
    "Apple 系统组件",
    "Apple system components",
  ],
  "cleanup.startup.showSystem": [
    "显示 Apple 系统组件（{n}）",
    "Show Apple system components ({n})",
  ],
  "cleanup.startup.statTotal": ["发现项", "Found"],
  "cleanup.startup.statRunning": ["运行中", "Running"],
  "cleanup.startup.statLoaded": ["已加载未运行", "Loaded, not running"],
  "cleanup.startup.statNotLoaded": ["未加载", "Not loaded"],
  "cleanup.startup.statAttention": ["需关注", "Needs attention"],
  "cleanup.startup.statSystem": ["系统组件", "System components"],
  "cleanup.startup.noRunningHint": [
    "“配置文件存在”不等于正在运行：状态来自 launchctl 只读查询；无法确认时显示未知。",
    "A plist existing does not mean running: state comes from read-only launchctl queries; unknown when unavailable.",
  ],
  "cleanup.startup.appleSystem": ["Apple 系统", "Apple system"],
  "cleanup.startup.statusUnknown": ["状态未知", "State unknown"],
  "cleanup.startup.runAtLoad": ["登录时启动", "Run at load"],
  "cleanup.startup.keepAlive": ["保持运行", "KeepAlive"],
  "cleanup.startup.program": ["程序：{path}", "Program: {path}"],
  "cleanup.startup.associatedApp": ["宿主应用：{app}", "Host app: {app}"],
  "cleanup.startup.signer": ["签名：{signer}", "Signed: {signer}"],
  "cleanup.startup.btmStatus": [
    "系统登记：{status}",
    "System registration: {status}",
  ],
  "cleanup.startup.attention": ["需要关注", "Needs attention"],
  "cleanup.startup.capability": ["可管理性：{value}", "Manageability: {value}"],
  "cleanup.startup.hostInstalled": ["宿主应用已安装", "Host app installed"],
  "cleanup.startup.hostMissing": [
    "宿主应用不存在（疑似残留）",
    "Host app missing (likely leftover)",
  ],
  "cleanup.startup.app": ["定位应用", "Reveal app"],
  "cleanup.startup.revealApp": [
    "在访达中显示宿主应用",
    "Reveal host app in Finder",
  ],
  "cleanup.startup.revealConfig": [
    "在访达中显示配置文件",
    "Reveal config file in Finder",
  ],
  "cleanup.startup.capMatrixTitle": [
    "管理能力评估",
    "Management capability matrix",
  ],
  "cleanup.startup.capMatrixDesc": [
    "基于 macOS 官方能力（launchd / SMAppService / BTM / System Settings）的只读评估；不涉及提权或权限绕过。",
    "Read-only assessment based on official macOS capabilities (launchd / SMAppService / BTM / System Settings); no privilege escalation or bypass.",
  ],
  "cleanup.startup.capColCapability": ["能力", "Capability"],
  "cleanup.startup.capColApplies": ["适用对象", "Applies to"],
  "cleanup.startup.capColStatus": ["状态", "Status"],
  "cleanup.startup.footnote": [
    "扫描时间 {time} · macOS {version}。未运行完整第三方登录项数据库读取；不会在本机启动时自动刷新。",
    "Scanned {time} · macOS {version}. Login-item database is not read; never refreshes automatically on launch.",
  ],
  "cleanup.startup.kind.user_launch_agent": [
    "用户 LaunchAgent",
    "User LaunchAgent",
  ],
  "cleanup.startup.kind.global_launch_agent": [
    "所有用户 LaunchAgent",
    "Global LaunchAgent",
  ],
  "cleanup.startup.kind.system_launch_agent": [
    "系统 LaunchAgent",
    "System LaunchAgent",
  ],
  "cleanup.startup.kind.system_launch_daemon": ["LaunchDaemon", "LaunchDaemon"],
  "cleanup.startup.kind.app_launch_agent": [
    "应用内 LaunchAgent",
    "App LaunchAgent",
  ],
  "cleanup.startup.kind.app_launch_daemon": [
    "应用内 LaunchDaemon",
    "App LaunchDaemon",
  ],
  "cleanup.startup.kind.app_component": ["应用辅助组件", "App component"],
  "cleanup.startup.kind.login_item": ["登录项", "Login item"],
  "cleanup.startup.kind.privileged_helper": [
    "特权 Helper",
    "Privileged helper",
  ],
  "cleanup.startup.state.running": ["运行中", "Running"],
  "cleanup.startup.state.loaded_not_running": [
    "已加载未运行",
    "Loaded, not running",
  ],
  "cleanup.startup.state.not_loaded": ["未加载", "Not loaded"],
  "cleanup.startup.state.orphan": ["残留（宿主缺失）", "Orphan (host missing)"],
  "cleanup.startup.state.target_missing": ["程序缺失", "Program missing"],
  "cleanup.startup.state.invalid": ["配置无效", "Invalid config"],
  "cleanup.startup.state.enabled": ["已启用", "Enabled"],
  "cleanup.startup.state.disabled": ["已禁用", "Disabled"],
  "cleanup.startup.state.unknown": ["未知", "Unknown"],
  "cleanup.startup.attention.host_app_missing": [
    "宿主应用不存在",
    "Host app missing",
  ],
  "cleanup.startup.attention.program_missing": [
    "程序路径不存在",
    "Program path missing",
  ],
  "cleanup.startup.attention.plist_invalid": [
    "plist 无法解析",
    "Unparseable plist",
  ],
  "cleanup.startup.attention.program_not_absolute": [
    "程序路径不是绝对路径",
    "Program path not absolute",
  ],
  "cleanup.startup.attention.no_program": ["缺少程序路径", "Missing program"],
  "cleanup.startup.attention.login_item_missing": [
    "登录项目标缺失",
    "Login item target missing",
  ],
  "cleanup.startup.attention.login_item_unknown": [
    "登录项信息不完整",
    "Login item incomplete",
  ],
  "cleanup.startup.capStatus.supported": ["支持", "Supported"],
  "cleanup.startup.capStatus.read_only": ["只读", "Read-only"],
  "cleanup.startup.capStatus.requires_system_settings": [
    "需在系统设置中操作",
    "Requires System Settings",
  ],
  "cleanup.startup.capStatus.requires_additional_privilege": [
    "需要额外管理员权限",
    "Requires additional privilege",
  ],
  "cleanup.startup.capStatus.unsupported": ["不提供", "Unsupported"],
  "cleanup.startup.capStatus.unknown": ["未知", "Unknown"],
  "cleanup.startup.capTag.read_only": ["只读", "Read-only"],
  "cleanup.startup.capTag.requires_additional_privilege": [
    "需管理员权限",
    "Requires admin privilege",
  ],
  "cleanup.startup.capTag.requires_system_settings": [
    "需系统设置",
    "Requires System Settings",
  ],
  "cleanup.startup.capTag.supported": ["支持", "Supported"],
  "cleanup.startup.capTag.unknown": ["未知", "Unknown"],
  "cleanup.startup.cap.view": [
    "查看启动项与状态（只读）",
    "View startup items and state (read-only)",
  ],
  "cleanup.startup.cap.reveal": [
    "在访达中定位配置文件或其宿主应用",
    "Reveal config file or host app in Finder",
  ],
  "cleanup.startup.cap.loginItemSettings": [
    "打开系统设置的“登录项与扩展”页面",
    "Open Login Items & Extensions in System Settings",
  ],
  "cleanup.startup.cap.toggleLoginItem": [
    "启用/禁用登录项与后台任务",
    "Enable/disable login items and background tasks",
  ],
  "cleanup.startup.cap.toggleUserAgent": [
    "启用/禁用用户 LaunchAgent",
    "Enable/disable user LaunchAgent",
  ],
  "cleanup.startup.cap.removeAgentPlist": [
    "直接删除用户 LaunchAgent plist",
    "Delete user LaunchAgent plist directly",
  ],
  "cleanup.startup.cap.globalDaemon": [
    "管理所有用户 Agent / 系统 LaunchDaemon",
    "Manage global agents / system LaunchDaemons",
  ],
  "cleanup.startup.cap.privilegedHelper": [
    "管理特权 Helper 与应用内组件",
    "Manage privileged helpers and app components",
  ],
  "cleanup.startup.cap.systemExtension": [
    "管理系统/网络扩展",
    "Manage system/network extensions",
  ],
  "cleanup.settings.r3_title": [
    "智能清理 / 应用 / 磁盘与文件选项",
    "Smart cleanup / apps / disk options",
  ],
  "cleanup.settings.r3_hint": [
    "这些设置影响智能清理扫描范围、大文件阈值与重复文件最小大小；默认值均为保守选择。",
    "These affect smart-cleanup scope, large-file threshold and duplicate minimum size; defaults are conservative.",
  ],
  "cleanup.settings.large_threshold": [
    "大文件最小阈值（MB）",
    "Large-file threshold (MB)",
  ],
  "cleanup.settings.large_threshold_hint": [
    "仅用于大文件扫描默认值；仍可在页面临时调整。",
    "Default for large-file scans; still adjustable per scan on the page.",
  ],
  "cleanup.settings.duplicate_min": [
    "重复文件最小大小（MB）",
    "Duplicate minimum size (MB)",
  ],
  "cleanup.settings.duplicate_min_hint": [
    "小于该大小的文件不参与重复检测；0 仍排除零字节文件。",
    "Files smaller than this are skipped; 0 still excludes zero-byte files.",
  ],
  "cleanup.settings.quarantine_policy_hint": [
    "隔离区内容永不自动删除；清空必须由你在隔离区页面明确确认。",
    "Quarantined content is never deleted automatically; emptying requires explicit confirmation on the Quarantine page.",
  ],
  "cleanup.settings.smart_scope": ["智能清理扫描范围", "Smart cleanup scope"],
  "cleanup.settings.app_extra_dirs": ["额外应用目录", "Extra app folders"],
  "cleanup.settings.app_extra_dirs_hint": [
    "除 /Applications、~/Applications 与系统应用外，额外发现 .app 的目录（最多 50 个）。",
    "Additional folders to discover .app bundles in, besides /Applications, ~/Applications and system apps (max 50).",
  ],
  "cleanup.settings.protect_kind.app": ["应用 Bundle ID", "App bundle ID"],
  "cleanup.settings.kind.app": ["应用", "App"],
  "cleanup.error.ADMIN_REQUIRED": [
    "该项需要管理员权限，MuxLayer 不会提权处理",
    "This item needs administrator privileges; MuxLayer never elevates",
  ],
  "cleanup.error.OFFICIAL_UNINSTALLER_REQUIRED": [
    "该应用需要使用官方卸载流程",
    "This app requires its official uninstaller",
  ],
  "cleanup.error.APP_RUNNING": [
    "应用正在运行，请先完全退出",
    "The app is running; quit it first",
  ],
  "cleanup.error.APP_STATUS_UNKNOWN": [
    "无法确认应用运行状态，已保守阻止",
    "Running state unknown; blocked conservatively",
  ],
  "cleanup.error.INVALID_STATE": [
    "当前状态不可执行该操作",
    "Current state does not allow this action",
  ],
  "cleanup.error.RESTORE_CONFLICT": [
    "原位置已存在文件，未覆盖；隔离副本已保留",
    "Original path occupied; nothing overwritten; quarantine copy kept",
  ],
  "cleanup.error.RESTORE_PARENT_UNAVAILABLE": [
    "原位置的父目录不可用",
    "Original parent directory unavailable",
  ],
  "cleanup.error.RESTORE_UNSAFE_PATH": [
    "原路径不安全，已拒绝恢复",
    "Unsafe original path; restore refused",
  ],
  "cleanup.error.CROSS_VOLUME_UNSUPPORTED": [
    "目标与隔离区不在同一卷，拒绝跨卷操作",
    "Target and quarantine are on different volumes; operation refused",
  ],
  "cleanup.error.RESTORE_FAILED": ["恢复失败", "Restore failed"],
  "cleanup.error.ENTRY_CHANGED": [
    "隔离文件身份不一致，已标记人工检查",
    "Quarantine file identity mismatch; marked for manual inspection",
  ],
  "cleanup.error.UNSUPPORTED_VOLUME": [
    "不支持该卷类型",
    "Unsupported volume type",
  ],
  "cleanup.error.REFRESH_FAILED": ["刷新失败", "Refresh failed"],
  "cleanup.error.REFRESH_CANCELLED": [
    "刷新已取消，已保留原有结果",
    "Refresh cancelled; previous results kept",
  ],
  "cleanup.error.REFRESH_IN_PROGRESS": [
    "刷新正在进行中，请稍候",
    "A refresh is already running; please wait",
  ],
  "cleanup.error.REFRESH_RETRY": [
    "快照已被更新，请重试",
    "The snapshot changed; please retry",
  ],
  "cleanup.error.INVALID_TOKEN": ["确认令牌无效", "Invalid confirmation token"],
  "cleanup.error.PLAN_ALREADY_STARTED": [
    "该计划已开始执行或已失效",
    "Plan already started or expired",
  ],
  "cleanup.error.PLAN_REVALIDATION_FAILED": [
    "执行前校验失败，请重新扫描",
    "Revalidation failed; rescan",
  ],
  "cleanup.error.QUARANTINE_UNAVAILABLE": [
    "隔离区不可用",
    "Quarantine unavailable",
  ],

  "cleanup.disk.scanButton": ["开始扫描", "Start scan"],
  "cleanup.disk.pickDescWhole": [
    "在上方选择扫描范围后点击开始扫描；默认扫描整个 Mac。",
    "Choose a scan scope above and start scanning; Entire Mac is the default.",
  ],
  "cleanup.disk.refreshCurrent": ["刷新当前目录", "Refresh current folder"],
  "cleanup.disk.refreshCancel": ["取消刷新", "Cancel refresh"],
  "cleanup.disk.incrementalRefresh": ["增量刷新快照", "Refresh snapshot"],
  "cleanup.disk.incrementalCancel": ["取消增量刷新", "Cancel snapshot refresh"],
  "cleanup.disk.incrementalDone": [
    "快照已增量刷新：新增 {added}、更新 {updated}、移除 {removed}（版本 {version}，{ms} ms）",
    "Snapshot refreshed: {added} added, {updated} updated, {removed} removed (v{version}, {ms} ms)",
  ],
  "cleanup.disk.incrementalBaselineNote": [
    "基准扫描总量保持不变；已记录文件与版本已更新，派生页面需重新扫描以使用新快照。",
    "Baseline scan totals are unchanged; only recorded files and version were refreshed. Derived pages rescan to use the new snapshot.",
  ],
  "cleanup.disk.rescanCurrent": ["重新扫描当前目录", "Rescan current folder"],

  // ---------------- R7 unified ScanScope / coverage / cache ----------------
  "cleanup.scope.loading": ["加载扫描范围…", "Loading scan scope…"],
  "cleanup.scope.label": ["扫描范围", "Scan scope"],
  "cleanup.scope.entireMac": ["整个 Mac", "Entire Mac"],
  "cleanup.scope.home": ["个人目录", "Home folder"],
  "cleanup.scope.volumes": ["指定磁盘", "Selected volumes"],
  "cleanup.scope.directories": ["指定目录", "Custom folders"],
  "cleanup.scope.manageExclusions": ["管理排除项", "Manage exclusions"],
  "cleanup.scope.summary": [
    "扫描 {roots} 个位置 · 排除 {excluded} 项",
    "Scans {roots} location(s) · {excluded} exclusion(s)",
  ],
  "cleanup.scope.selectedRoots": ["扫描位置：{paths}", "Scanning: {paths}"],
  "cleanup.scope.entireMacDesc": [
    "自动发现本机内部磁盘中当前可访问的内容；不扫描外接磁盘、网络卷、系统快照或无法安全访问的区域。",
    "Automatically scans accessible content on this Mac's internal disk; external disks, network volumes, snapshots and unsafe areas are skipped.",
  ],
  "cleanup.scope.homeDesc": [
    "扫描当前用户的个人目录",
    "Scans your personal home folder",
  ],
  "cleanup.scope.fallbackNotice": [
    "已保存的扫描范围不可用，已恢复为整个 Mac",
    "The saved scan scope is no longer available; using Entire Mac",
  ],
  "cleanup.scope.addFolder": ["添加目录", "Add folder"],
  "cleanup.scope.advancedPath": ["输入路径", "Enter path"],
  "cleanup.scope.advancedPathPlaceholder": [
    "绝对路径（可选）",
    "Absolute path (optional)",
  ],
  "cleanup.scope.advancedPathInvalid": [
    "请输入以 / 开头的绝对路径",
    "Enter an absolute path starting with /",
  ],
  "cleanup.scope.removeDir": ["移除目录 {path}", "Remove folder {path}"],
  "cleanup.scope.noDirs": ["尚未选择目录", "No folders selected"],
  "cleanup.scope.noVolumes": ["尚未选择磁盘", "No volumes selected"],
  "cleanup.scope.volumesTitle": ["可扫描磁盘", "Available volumes"],
  "cleanup.scope.vol.internal": ["内置", "Internal"],
  "cleanup.scope.vol.external": ["外接", "External"],
  "cleanup.scope.vol.network": ["网络", "Network"],
  "cleanup.scope.vol.unavailable": ["不可用", "Unavailable"],
  "cleanup.scope.vol.readOnly": ["只读", "Read-only"],
  "cleanup.scope.vol.free": ["可用 {size}", "{size} free"],
  "cleanup.scope.vol.total": ["共 {size}", "{size} total"],
  "cleanup.scope.skip.network_volume": [
    "网络卷默认跳过",
    "Network volumes skipped",
  ],
  "cleanup.scope.skip.virtual_filesystem": [
    "虚拟文件系统",
    "Virtual filesystem",
  ],
  "cleanup.scope.skip.time_machine": ["Time Machine 快照", "Time Machine"],
  "cleanup.scope.skip.system_support": ["系统支持卷", "System support volume"],
  "cleanup.scope.skip.read_only": ["只读卷", "Read-only volume"],
  "cleanup.scope.skip.not_selectable": ["当前不可选择", "Not selectable"],
  "cleanup.scope.skip.permission_denied": ["权限不足", "Permission denied"],
  "cleanup.scope.exclusionsTitle": ["扫描排除项", "Scan exclusions"],
  "cleanup.scope.exclusionsDesc": [
    "被排除的目录或文件不会出现在扫描结果中，也不会被清理；磁盘分析、大文件和重复文件共享该配置。",
    "Excluded folders or files never appear in scan results or cleanup plans; shared across disk analysis, large files and duplicates.",
  ],
  "cleanup.scope.addExclusion": ["添加排除项", "Add exclusion"],
  "cleanup.scope.noExclusions": ["暂无自定义排除项", "No custom exclusions"],
  "cleanup.scope.removeExclusion": [
    "移除排除项 {path}",
    "Remove exclusion {path}",
  ],
  "cleanup.scope.exclusionsImpact": [
    "当前生效 {n} 项排除",
    "{n} exclusions active",
  ],
  "cleanup.scope.exclusionAdded": ["已添加排除项", "Exclusion added"],
  "cleanup.scope.exclusionFailed": [
    "添加排除项失败",
    "Failed to add exclusion",
  ],
  "cleanup.scope.warn.volume_not_found": [
    "{path}：未找到匹配的磁盘",
    "{path}: no matching volume",
  ],
  "cleanup.scope.warn.not_found": [
    "{path}：路径不存在",
    "{path}: path does not exist",
  ],
  "cleanup.scope.warn.symlink_root": [
    "{path}：符号链接目录不能作为扫描根",
    "{path}: symlink folder cannot be a scan root",
  ],
  "cleanup.scope.warn.not_directory": [
    "{path}：不是目录",
    "{path}: not a folder",
  ],
  "cleanup.scope.warn.network_volume": [
    "{path}：网络卷默认跳过",
    "{path}: network volume skipped",
  ],
  "cleanup.scope.warn.virtual_filesystem": [
    "{path}：虚拟文件系统不扫描",
    "{path}: virtual filesystem skipped",
  ],
  "cleanup.scope.warn.time_machine": [
    "{path}：Time Machine 快照不扫描",
    "{path}: Time Machine snapshot skipped",
  ],
  "cleanup.scope.warn.permission_denied": [
    "{path}：权限不足，无法访问",
    "{path}: permission denied",
  ],
  "cleanup.scope.warn.covered_by_parent": [
    "{path}：已被父目录范围覆盖，已去重",
    "{path}: already covered by a parent folder (deduplicated)",
  ],
  "cleanup.scope.warn.invalid_exclusion": [
    "{path}：排除路径无效",
    "{path}: invalid exclusion path",
  ],
  "cleanup.scope.warn.exclusions_truncated": [
    "排除项超过 100 项，超出部分未生效",
    "More than 100 exclusions; extra entries ignored",
  ],
  "cleanup.coverage.title": ["扫描覆盖报告", "Scan coverage"],
  "cleanup.coverage.complete": ["完整扫描", "Complete scan"],
  "cleanup.coverage.partial": ["部分结果", "Partial results"],
  "cleanup.coverage.dirs": ["已检查目录", "Directories checked"],
  "cleanup.coverage.files": ["已检查文件", "Files checked"],
  "cleanup.coverage.allocated": ["已统计占用", "Accounted size"],
  "cleanup.coverage.logical": ["逻辑大小", "Logical size"],
  "cleanup.coverage.skipped": ["已跳过项目", "Skipped items"],
  "cleanup.coverage.permission": ["无权限目录", "Permission denied"],
  "cleanup.coverage.systemSkipped": ["系统保护项", "System protected"],
  "cleanup.coverage.excluded": ["用户排除项", "User excluded"],
  "cleanup.coverage.cloud": ["云端占位文件", "Cloud placeholders"],
  "cleanup.coverage.specialPaths": ["特殊路径跳过", "Special paths skipped"],
  "cleanup.coverage.unknown": ["未归属空间", "Unattributed space"],
  "cleanup.coverage.roots": ["扫描位置", "Scanned roots"],
  "cleanup.coverage.volumes": [
    "已扫描卷 / 已发现卷",
    "Volumes scanned / discovered",
  ],
  "cleanup.coverage.exclusions": ["排除项", "Exclusions"],
  "cleanup.coverage.partialLabel": [
    "部分原因：{reason}",
    "Partial reason: {reason}",
  ],
  "cleanup.coverage.permissionTitle": [
    "权限受限说明",
    "Permission diagnostics",
  ],
  "cleanup.coverage.permissionDesc": [
    "以下位置当前无法读取，扫描已继续处理其他可访问内容。完全磁盘访问权限不会绕过所有 macOS 保护，也不代表可以读取全部文件。",
    "Some locations could not be read; the scan continued over accessible content. Full Disk Access does not bypass all macOS protections and is not a guarantee of reading every file.",
  ],
  "cleanup.coverage.permissionCat.privacy_protected": [
    "系统隐私保护",
    "macOS privacy-protected",
  ],
  "cleanup.coverage.permissionCat.system_protected": [
    "系统保护区域",
    "System-protected",
  ],
  "cleanup.coverage.permissionCat.permission_denied": [
    "普通权限不足",
    "Permission denied",
  ],
  "cleanup.coverage.permissionCat.not_found": [
    "扫描期间消失",
    "Disappeared during scan",
  ],
  "cleanup.coverage.permissionCat.io_error": ["I/O 错误", "I/O error"],
  "cleanup.coverage.openFda": [
    "打开完全磁盘访问权限设置",
    "Open Full Disk Access settings",
  ],
  "cleanup.coverage.recheckHint": [
    "授权后可重新扫描或刷新当前目录",
    "Rescan or refresh after granting access",
  ],
  "cleanup.coverage.snapshotReused": ["复用扫描快照", "Reused scan snapshot"],
  "cleanup.coverage.fullRescan": ["已执行完整扫描", "Full rescan"],
  "cleanup.coverage.snapshotFloor": [
    "快照记录 {size} 以上文件",
    "Snapshot records files ≥ {size}",
  ],
  "cleanup.coverage.recordedFiles": ["快照记录文件", "Recorded files"],
  "cleanup.coverage.treeTruncated": [
    "目录导航树达到节点上限：忽略 {n} 个节点仅计数，扫描统计与快照完整。",
    "Directory navigation tree hit its node cap: {n} nodes were counted without navigation entries; scan totals and snapshot are complete.",
  ],
  "cleanup.coverage.snapshotTruncated": [
    "快照文件记录达到存储上限，快照不完整且不会被复用；扫描统计仍为完整遍历结果。",
    "Snapshot file records hit the storage cap; the snapshot is incomplete and will not be reused. Scan totals still cover the full traversal.",
  ],
  "cleanup.coverage.baselineTotals": [
    "增量刷新后，总量统计保留基准扫描口径；已记录文件数按增量更新。",
    "After an incremental refresh, aggregate totals stay on the baseline scan basis; recorded-file counts are updated incrementally.",
  ],
  "cleanup.coverage.reason.snapshot_record_limit_truncated": [
    "快照文件记录达到存储上限，快照不完整",
    "Snapshot file-record limit reached; snapshot incomplete",
  ],
  "cleanup.coverage.reason.scan_cancelled": ["扫描已取消", "Scan cancelled"],
  "cleanup.coverage.reason.permission_partial": [
    "部分目录权限不足",
    "Some folders were unreadable",
  ],
  "cleanup.coverage.reason.node_limit_truncated": [
    "节点数量达到上限",
    "Node limit reached",
  ],
  "cleanup.coverage.reason.io_errors_partial": [
    "部分项目读取失败",
    "Some items could not be read",
  ],
  "cleanup.coverage.reason.special_path_skipped": [
    "包含无法可靠表示的特殊路径",
    "Special paths were skipped",
  ],
  "cleanup.coverage.reason.candidate_limit_truncated": [
    "候选数量达到上限",
    "Candidate limit reached",
  ],
  "cleanup.coverage.reason.candidate_or_group_limit_truncated": [
    "候选或分组数量达到上限",
    "Candidate or group limit reached",
  ],
  "cleanup.coverage.reason.invalid_roots": ["扫描范围无效", "Invalid roots"],
  "cleanup.coverage.reason.scan_failed": ["扫描失败", "Scan failed"],
  "cleanup.large.thresholdFollow": [
    "跟随设置（{mb} MB）",
    "Use setting ({mb} MB)",
  ],
  "cleanup.large.thresholdCustomOption": ["自定义…", "Custom…"],
  "cleanup.dupes.thresholdFollow": [
    "跟随设置（{mb} MB）",
    "Use setting ({mb} MB)",
  ],
  "cleanup.dupes.thresholdCustomOption": ["自定义…", "Custom…"],
  "cleanup.dupes.phase.comparing": [
    "逐字节一致性确认",
    "Byte-for-byte verification",
  ],
  "cleanup.error.NO_VALID_ROOTS": [
    "所选目录不存在或不可访问",
    "Selected folders are missing or unreadable",
  ],
  "cleanup.error.VOLUME_UNAVAILABLE": [
    "所选磁盘不可用",
    "Selected volume is unavailable",
  ],
  "cleanup.error.SCOPE_ROOT_UNREADABLE": [
    "扫描范围不可访问",
    "Scan root is unreadable",
  ],
  "cleanup.error.INVALID_SCOPE": ["扫描范围无效", "Invalid scan scope"],
  "cleanup.error.SPECIAL_PATH_UNSUPPORTED": [
    "路径包含无法可靠表示的字符",
    "Path cannot be represented reliably",
  ],
  "cleanup.error.PROTECTION_UNAVAILABLE": [
    "保护规则不可用，已中止",
    "Protection rules unavailable; aborted",
  ],
  "cleanup.error.QUARANTINE_STATE_WRITE_FAILED": [
    "隔离状态写入失败",
    "Quarantine state write failed",
  ],
  "cleanup.error.PURGE_STATE_WRITE_FAILED": [
    "清空状态写入失败",
    "Purge state write failed",
  ],
  "cleanup.error.RESTORE_STATE_WRITE_FAILED": [
    "恢复状态写入失败",
    "Restore state write failed",
  ],
  "cleanup.error.HISTORY_DB_FAILED": [
    "历史记录写入失败",
    "History write failed",
  ],
  "cleanup.error.RESTORE_VERIFY_FAILED": [
    "恢复结果校验失败",
    "Restore verification failed",
  ],
};
