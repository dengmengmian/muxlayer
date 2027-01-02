# 08 diskonaut：扫描期实时浏览与流式更新机制研究

- 研究对象：`imsnif/diskonaut`，固定提交 `65cd829069e275dc8a3e4493d0da7f8f08055d82`
- 本地只读源码：`/private/tmp/muxlayer-r9-a3-src/diskonaut`（下文的 `src/...` 均相对此目录）
- 许可证：MIT（`LICENSE:1-3`；`Cargo.toml:9`），包版本 `0.11.0`（`Cargo.toml:4`）
- 研究方法：仅阅读源码、测试、README/CHANGELOG/LICENSE；**未构建、未运行、未执行仓库内脚本**。所有结论均为静态源码事实；未做运行时验证。
- MuxLayer 对照源码：`/Users/mengmian/Develop/app/go/src/github.com/dengmengmian/AgentGate`

## 结论

diskonaut 的“扫描中即可浏览”不是靠增量 diff 更新 UI 组件，而是三层很朴素的组合：

1. **扫描线程逐条目推送进有界通道**（`sync_channel(100)`），主线程按顺序把条目直接插入内存目录树；树的每个祖先节点在插入时即时累加 `size` / `num_descendants`。因此**任何时刻树里都已经有“到目前为止扫到的结果”**。
2. **一个 100ms 定时线程负责请求重绘**；每次重绘把当前目录子项整表克隆、按大小排序、重新 squarify 成瓦片。也就是说：**树是增量合并的，视图是全量重建的**。
3. **扫描未结束时 UI 处于 `UiMode::Loading`**：标题显示 `Scanning: …`，允许移动/缩放/进入子目录/返回，隐藏删除入口，Backspace 只弹警告框；扫描线程结束后发一条 `StartUi` 才切到 `Normal`。

对 MuxLayer 的直接价值不在“照抄 100ms 全量重算/逐条目通道”，而在三点：**批次化提交 + 有界队列 + provisional 只读结果**，以及**用稳定节点 id/path 而不是列表下标维持选取**。

## 对比表

| Project | Version/Commit | License | Source(file:line) | Symbol | Mechanism | Limitation | MuxLayer Current | Decision(采用/调整/拒绝) | Validation |
|---|---|---|---|---|---|---|---|---|---|
| diskonaut | 65cd829069e275dc8a3e4493d0da7f8f08055d82 (v0.11.0) | MIT | `src/main.rs:182-226`; `src/messages/instruction.rs:20,51-53`; `src/app.rs:114-117`; `src/state/files/file_tree.rs:72-80`; `src/state/files/file_or_folder.rs:58-146` | `hd_scanner` / `Instruction::AddEntryToBaseFolder` / `App::add_entry_to_base_folder` / `FileTree::add_entry` / `Folder::add_file` | jwalk `WalkDir`（`RayonDefaultPool`）边遍历边对每个条目 `send(AddEntryToBaseFolder)`；主线程收到即写入目录树并沿路径累加祖先大小与计数，扫描未完成时树中已有部分结果 | 每条目一条消息、一次相对路径拼接与逐层 HashMap 查找；无批量合并；扫描完成前没有“完整”边界，百分比分母是当时已扫到的部分总量 | `src-tauri/src/cleanup/unified.rs:1986` 先整体 `sync_index_for_scope`，`2052-2063` 同步全部结束后才写入 `index_generation`；扫描期前端只能看到 `phase=indexing` 与 elapsed（`src/store/cleanupScan.ts:166-180`），没有条目/目录级 provisional 数据 | 采用（流式），调整（按批次而非逐条目，落库/派生而非整棵内存树） | 静态源码核对；需运行时验证“首批可见延迟”和“通道满时不阻塞采集线程” |
| diskonaut | 65cd829069e275dc8a3e4493d0da7f8f08055d82 | MIT | `src/main.rs:228-246`; `src/messages/instruction.rs:57-62`; `src/app.rs:77-81`; `src/ui/title/title_line.rs:118-126`; `src/ui/display.rs:86-118` | `loading_loop` / `Instruction::ToggleScanningVisualIndicator` / `Instruction::RenderAndUpdateBoard` / `App::render_and_update_board` | 独立线程在 `running && !loaded` 时每 100ms 发一次指示器递增+重绘指令；每次重绘 `board.change_files(current)` 再 `render()`；标题显示 `Scanning: {size} ({files})`，加载完成后 `StartUi` 切 `Normal` | 固定 10Hz 请求重绘，不与数据变化量挂钩；没有真实进度百分比/总量预估；测试构建关闭 loading 动画与并行（`src/main.rs:36-47`），测试因此只覆盖 Normal 态，无 Loading 态自动化用例 | `src/store/cleanupScan.ts:166-210` 每轮 `await sleep(300)` 后主动 `status()` 轮询；`205` 取状态；`184-190` `indexGeneration` 变化时拉 overview；`191-201` 模块 done/skipped 时拉该模块视图。unified scan 没有进度事件，`CleanupScanProgress` 仅由旧/dev scan 发出（`src-tauri/src/cleanup/manager.rs:1296-1325`，100ms 节流） | 采用（定时合并推送），调整（事件驱动 + 100~250ms 合流，替代每 300ms 纯轮询） | 静态源码核对；建议加“首个 provisional 结果出现时间”与“事件频率上限”的运行时指标 |
| diskonaut | 65cd829069e275dc8a3e4493d0da7f8f08055d82 | MIT | `src/main.rs:113-118,123-180,215-219`; `src/messages/instruction.rs:30-102`; `src/messages/event.rs:14-38`; `src/app.rs:144-150` | `instruction_sender` (`sync_channel(100)`) / `event_sender` (`sync_channel(1)`) / `handle_instructions` / `handle_events` | 扫描、stdin、loading_loop、event_executer 四个线程共用容量 100 的同步通道，满则 `send` 阻塞；App 主线程单消费者串行改树+渲染。反向事件通道容量 1（PathError/FileDeleted/AppExit），event_executer 用 `park_timeout(250ms)` 做闪烁效果；退出靠断开 receiver 使扫描侧 send 失败而退出 | 扫描洪峰时按键也排在同一队列后面，输入可能延迟；没有 latest-wins/丢弃合并策略；没有显式取消标志，退出依赖 drop；每条指令粒度是单个文件系统条目 | 后端 unified scan 在 `spawn_blocking` 中运行（`src-tauri/src/cleanup/unified.rs:2872`），取消靠 `AtomicBool` + 全局取消表（`2880-2900`），状态通过 `Mutex<Option<UnifiedStatus>>` 共享，由前端 300ms 轮询；没有后端→前端有界通道与进度合并，只有零星 `CleanupIndexUpdated` emit（`3175`,`3343`） | 采用（有界队列 + latest-wins/合并），拒绝“按键与扫描共队列”和“逐条目阻塞发送” | 静态源码核对；需验证慢消费者下内存上界、输入延迟和取消后残留批次被丢弃 |
| diskonaut | 65cd829069e275dc8a3e4493d0da7f8f08055d82 | MIT | `src/state/files/file_or_folder.rs:29-35,58-79,81-146`; `src/state/files/file_tree.rs:8-15,34-46,61-67` | `Folder` / `Folder::add_folder` / `Folder::add_file` / `FileTree::get_current_folder` / `current_folder_names` | 树按路径逐层下钻；文件沿途给每个祖先 `size += size`、`num_descendants += 1`（目录插入同样计数）；当前浏览位置用 `Vec<OsString>` 相对路径记录，每次按名字重新下钻，因此新条目自然合并进当前目录视图 | 全量常驻内存；HashMap key 与 `File/Folder.name` 各存一份 OsString（`109`,`144` 的 `name.clone()`）；`num_descendants` 含目录条目，标题 `files` 实为条目数；读取失败只计数（`src/main.rs:209-213`、`src/app.rs:268-270`），没有失败路径/原因；只处理新增，不支持扫描期改名/删除 | 持久化 SQLite index + `derive_inventory_views`（`src-tauri/src/cleanup/unified.rs:1747`），扫描中写库与对外发布分离；发布用 `publication_guard`（`2157`）；前端虽有 `indexChildren` API（`src/lib/cleanupUnifiedApi.ts:217-225`）但页面未使用，扫描中无 provisional 浏览 | 采用“增量聚合 + 按路径合并”，调整（真相源留在 SQLite，错误结构化而非只计数） | 静态源码核对；建议验证扫描中 generation 始终只指向已提交批次，失败目录作为结构化项可见 |
| diskonaut | 65cd829069e275dc8a3e4493d0da7f8f08055d82 | MIT | `src/state/tiles/board.rs:7-15,34-49`; `src/state/tiles/files_in_folder.rs:30-74`; `src/state/tiles/treemap.rs:25-33,174-256`; `src/ui/display.rs:84` | `Board::change_files` / `Board::fill` / `files_in_folder` / `TreeMap::populate_tiles` | 每个刷新周期把当前目录 `contents` 克隆成 `Vec<FileMetadata>`，按百分比降序排序（`files_in_folder.rs:51-59`），再整表 squarify 重建 `tiles`；终端尺寸变化时 `change_area` 再次 `fill` | 没有局部更新或稳定 key；每 tick 克隆所有子项名字并为当前目录 O(k log k) 重排重算；扫描期分母随新条目增长，所有百分比和排序会跳变 | 前端按模块整体拉取分页结果：`refreshModuleView`（`cleanupScan.ts:67-93`）在模块完成点触发，`refreshModuleViews`（`95-109`）在结束时全量刷新；没有扫描中局部合并，也没有 React 层的节流批合并（仅 300ms 轮询自然限速） | 采用“稳定 key（path/id）+ 局部合并 + 节流通知）；拒绝每 tick 全量重建与扫描中按当前大小重排选中项 | 静态源码核对；建议用带 key 列表验证更新/选中稳定性 |
| diskonaut | 65cd829069e275dc8a3e4493d0da7f8f08055d82 | MIT | `src/input/controls.rs:45-82`; `src/app.rs:158-203`; `src/state/tiles/board.rs:10,50-70,84-171,191-200`; `src/state/files/file_tree.rs:61-67` | `handle_keypress_loading_mode` / `Board::selected_index` / `Board::currently_selected` / `Board::record_current_index_and_zoom_level` / `App::go_up` | Loading 模式开放方向移动、缩放、Enter 进入、Esc 返回；选中是 `Vec<Tile>` 下标（`Option<usize>`）；进入目录前压栈 `(index, zoom_level)`，返回时按旧下标/缩放恢复；`currently_selected` 用 `tiles.get(index)` | 每次重建排序后下标可能指向别的节点或越界（越界返回 `None`，不 panic）；高亮漂移/丢失；缩放 offset 是“前 N 大”，排序变化导致缩放语义变化；扫描中选“最大文件夹”基于部分大小 | MuxLayer 前端尚未实现 provisional 目录树；如使用 `indexChildren`（`cleanupUnifiedApi.ts:217-225`）可按 dir_id/path 保持稳定身份。当前 scans 的选中/展开状态没有针对流式节点变化的约定 | 采用“path/id 作为选中与展开身份”；拒绝列表下标选中与旧下标恢复 | 静态源码核对；建议测试批次到达导致排序变化时选中项仍绑定同一 path，节点消失时显式清空 |
| diskonaut | 65cd829069e275dc8a3e4493d0da7f8f08055d82 | MIT | `src/input/controls.rs:45-82,84-121`; `src/ui/display.rs:86-118`; `src/app.rs:109-113,152-157,174-190`; `src/ui/bottom_line.rs:62-75` | `UiMode::Loading` / `UiMode::Normal` / `handle_keypress_loading_mode` / `App::start_ui` / `BottomLine::hide_delete` | 扫描中不提供删除按键：Backspace 绑定到 `show_warning_modal`（`controls.rs:74-76`），底栏 `hide_delete` 隐藏删除提示；`StartUi` 后进入 Normal 才允许 `prompt_file_deletion`（`controls.rs:89-91`）；导航、缩放、进入/返回、退出确认均不受阻 | 保护仅覆盖“不能删除”；没有 provisional/临时数据语义标记（除 `Scanning` 标题），进入未完成目录是允许的；测试未覆盖 Loading 交互 | 后端用 `op_running` 和 `CLEANUP_SCAN_IN_PROGRESS` 做互斥（`src-tauri/src/cleanup/unified.rs:2769-2780` 起，`2672-2685` 等）；前端 `cleanupScan.ts` 只有 running/completed/partial/cancelled/failed 五态，没有“扫描中只读预览”状态与 provisional 标识 | 采用“中间态只读 + 显式 provisional 标记”，拒绝仅靠隐藏入口；最终快照才允许破坏性操作 | 静态源码核对；建议前端对 provisional 行动作禁用并显示临时结果标识，后端继续以最终快照作为清理前提 |
| diskonaut | 65cd829069e275dc8a3e4493d0da7f8f08055d82 | MIT | `src/app.rs:25-38,54-59`; `src/state/files/file_or_folder.rs:23-35`; `src/state/files/file_tree.rs:8-15`; `src/main.rs:113-118` | `App` / `FileTree` / `Folder` / `File` / `ManuallyDrop<FileTree>` | 整个扫描结果常驻内存：每个条目是 `File`/`Folder` 枚举，目录是 `HashMap<OsString, FileOrFolder>`，保存 name/size/u128/num_descendants 与全部层级；通道最多缓存 100 个 `(Metadata, PathBuf)`；`ManuallyDrop` 用来回避退出时整树递归 drop 太慢（`app.rs:59` 注释） | 内存与条目数线性相关，名字在 key 和值中重复存储，HashMap 每目录有桶开销；没有压缩/淘汰/落盘，超大目录树成本高；递归结构 drop 慢 | 真相源是持久化 SQLite 索引（WAL 读 + `derive_inventory_views`），前端只加载分页模块视图；但扫描期没有把“已提交批次”作为可浏览的 provisional 快照暴露，且 index 浏览 API 未接入页面 | 采用“持久化索引 + 分页可见集”的内存边界；拒绝把完整目录树搬到前端或第二个内存真相源 | 静态源码核对；需以真实大目录测量后端/前端内存与事件负载上界 |
| diskonaut | 65cd829069e275dc8a3e4493d0da7f8f08055d82 | MIT | `src/main.rs:200-214`; `src/messages/instruction.rs:27,98-100`; `src/app.rs:268-270`; `src/ui/title/title_line.rs:138-146`; `src/ui/display.rs:95` | `Instruction::IncrementFailedToRead` / `FileTree::failed_to_read` / `TitleLine::read_errors` | 读取元数据失败或遍历错误只发送计数指令，累加 `failed_to_read`；标题显示 `(failed to read N files)` 或 `(N errors)`，扫描继续 | 错误被折叠为计数器：丢失失败路径、错误类型、是否影响目录完整性；下游无法按目录判断覆盖是否完整 | MuxLayer 有 `coverage`/`coverageState` 与 `index_errors`/`unreadable_dirs` 指标（`src-tauri/src/cleanup/unified.rs:62-134` 的 `ScanMetrics`、`2052-2063` 写入 coverage），但 provisional 流未设计错误项传播 | 采用结构化错误/覆盖信息；拒绝仅有计数器 | 静态源码核对；建议以“不可读目录列表 + 覆盖状态”验证 partial 语义 |
| diskonaut | 65cd829069e275dc8a3e4493d0da7f8f08055d82 | MIT | `src/messages/event.rs:20-33`; `src/main.rs:162-172`; `src/ui/modals/warning_box.rs`; `src/input/controls.rs:172-178` | `handle_events` / `Event::{PathError,FileDeleted}` / `WarningMessage` | 闪烁类反馈异步走容量 1 事件通道，由 `event_executer` 发指令并 `park_timeout(250ms)` 再复位；Loading 态 Backspace 触发 WarningMessage，任意键恢复；退出在 Loading 态仍走 `q`→确认框（显示 `app_loaded=false` 的 Loading 画面） | 用 sleep/park_timeout 驱动 UI 状态时序；警告框未说明“扫描完成后才能删除”的具体原因（仅 `WarningBox` 固定文案）；依赖 `park_timeout` 的 100ms 退出等待 hack（`main.rs:164`） | MuxLayer 取消/失败/部分完成都有明确状态语义（`cleanupScan.ts:212-245`，R9-039）；但 provisional 阶段缺独立态，取消后如何处理临时结果尚无约定 | 采用明确状态机；拒绝用 sleep 驱动状态转换 | 静态源码核对；建议为 provisional/cancelled 后临时结果去向定义显式状态与测试 |

## 关键问题回答

### 1. 首个结果如何在扫描完成前出现

- 启动顺序（`src/main.rs:111-255`）：先起 `event_executer`、`stdin_handler`，再起 `hd_scanner` 和 `loading_loop`，最后主线程进 `App::start(instruction_receiver)` 消费指令。
- `hd_scanner`（`src/main.rs:182-226`）用 `jwalk::WalkDir` 每拿到一个可读条目就发一条 `AddEntryToBaseFolder((Metadata, PathBuf))`。主线程处理该指令时调用 `FileTree::add_entry` 立即插入（`src/app.rs:114-117`、`src/state/files/file_tree.rs:72-80`），因此**第一条指令被消费后树中就有数据**。
- 真正把数据画出来的是 `loading_loop`（`src/main.rs:228-246`）：它不等待扫描完成，在 `!loaded` 时立即发 `ToggleScanningVisualIndicator` + `RenderAndUpdateBoard`，然后 `park_timeout(100ms)`。所以非测试构建下 **约每 100ms 就会把“目前扫到的树”渲染一次**；第一次渲染很可能早于或几乎同时于第一批条目，显示 `Scanning: 0 B (0 files)` 或少量条目，之后逐 tick 增长。
- 扫描全部结束后发送 `Instruction::StartUi`（`src/main.rs:221`），主线程 `App::start_ui` 把 `ui_mode` 从 `Loading` 切到 `Normal` 并 `render_and_update_board()`（`src/app.rs:109-113`）；`loaded` 置位后 `loading_loop` 退出（`src/main.rs:222,236`）。
- 注意顺序细节：`StartUi` 走同一条 FIFO 指令通道，保证它排在所有 `AddEntry` 之后，因此 `Normal` 态看到的是完整结果；但 `loaded` 原子标志在 send 之后才置位（`src/main.rs:221-222`），且 loading 线程的下一次 tick 不保证已停止（sleep 中），最多多发一轮无害重绘。
- 标题用 `Scanning`/`Normal` 两种文案区分阶段（`src/ui/title/title_line.rs:118-137`），底栏在 Loading 时显示 `last_read_path`（`src/ui/display.rs:109-112`，`src/app.rs:116`）。这是用户能感知“还在扫”的主要信号，没有百分比。

### 2. 通道、批量与背压模型

- 指令通道：`std::sync::mpsc::sync_channel(100)`（`src/main.rs:115-118`），生产者有 4 个（stdin、hd_scanner、loading_loop、event_executer），单一消费者是 App 主线程（`src/messages/instruction.rs:30-102`）。
- **天然背压**：通道满时所有生产者 `send` 阻塞。扫描线程变慢，不会无限堆积 `AddEntry` 指令；同一时刻最多约 100 条待处理条目（每条带 `Metadata` + `PathBuf`）。但副作用是**按键也走同一队列**：当扫描生产速度大于主线程处理速度时，stdin 线程的 `Keypress` 发送可能排在最多 100 条条目之后，交互出现延迟。
- **没有批量**：每个文件系统条目一条 `Instruction`，不是“每 N 条/每 T ms 一批”；真正的“批量”只体现在渲染侧——100ms tick 把期间积累的所有条目一次画出。
- 反向通道：`sync_channel(1)` 用于 `Event`（`src/main.rs:113-114`），App 退出时阻塞 `send(Event::AppExit)` 以确保送达（`src/app.rs:144-150`）；`PathError`/`FileDeleted` 由独立 `event_executer` 转成两条指令 + `park_timeout(250ms)` 实现红/黄闪烁（`src/messages/event.rs:20-33`）。容量 1 意味着连续事件会阻塞 App 线程直到 executer 取走。
- **取消/停止**：无独立取消令牌。App 退出时 `handle_instructions` break 返回、receiver 被 drop，扫描线程下一次 `send` 返回 `Err` 后跳出扫描循环（`src/main.rs:215-219`）。这是“错误即停止”的隐式退出，不是显式取消协议。

### 3. 更新如何合并进 UI 树

- **数据层是增量合并**：`Folder::add_entry` 判断目录/文件后分别走 `add_folder`/`add_file`（`src/state/files/file_or_folder.rs:58-79`）。二者从相对路径的每个分量逐层 `entries.entry(name).or_insert(...)` 下钻，并沿途给每个祖先 `size` 累加（文件）和 `num_descendants += 1`（目录和文件都加）。同一目录被多次扫描条目反复命中时复用已有 `Folder`（`or_insert`），因此多条 `AddEntry` 自然合并为同一棵树。
- 当前浏览的文件夹不是缓存指针，而是由 `FileTree::current_folder_names: Vec<OsString>` 每次按名字从根重新查找（`src/state/files/file_tree.rs:8-15,34-46`）。所以扫描过程中即使当前已 `Enter` 进入某个子目录，只要该目录已经存在（扫到过目录条目），后续到达的子项会继续填充到它下面，下一次重绘就能看到。
- **视图层是全量替换**：`App::render_and_update_board`（`src/app.rs:77-81`）→ `Board::change_files`（`src/state/tiles/board.rs:34-37`）→ `Board::fill`（`44-49`）→ `files_in_folder(folder, zoom_level)`（`src/state/tiles/files_in_folder.rs:30-74`）克隆所有子项、按当前百分比排序、跳过 zoom offset、重算百分比，再 `TreeMap::populate_tiles` 整体 squarify 生成新 `Vec<Tile>`。**没有 diff、没有稳定 key、没有按节点复用瓦片**。
- 百分比始终以“当前这个 Folder 已有 size”为分母（`files_in_folder.rs:20-28,41`）；扫描未完成时同一目录的百分比和排序会随新条目到来而变化。
- 瓦片外框与文本在 `Display::render` 里逐帧全量重画（`src/ui/display.rs:41-118`），`board.change_area` 在尺寸变化时再次 `fill`（`84`）。

### 4. 节点变化时的导航行为

- Loading 模式的键位与 Normal 模式基本一致：方向移动、`+/-/0` 缩放、Enter 进入、Esc 返回、`q`/Ctrl-C 退出确认（`src/input/controls.rs:45-82`）。删除被替换为警告框（Backspace → `show_warning_modal`，`controls.rs:74-76`）。
- **选中按位置保存**：`Board::selected_index: Option<usize>`（`src/state/tiles/board.rs:10`），`currently_selected` 用 `self.tiles.get(index)`（`62-67`）；移动逻辑也在 `tiles` 上按几何关系找下一项（`84-171`）。每次 `change_files` 重建 `tiles` 后**不会按名字迁移选中**。
- 结果：
  - 新条目加入或已有条目 size 增长 → 排序变化 → 同一个 `selected_index` 可能指向完全不同的瓦片；若下标越界，`tiles.get()` 返回 `None`，高亮消失（不崩溃）。
  - 缩放是“隐藏前 N 大”的偏移量 `zoom_level`（`files_in_folder.rs:60-72`、`board.rs:172-190`）。排序变化会改变被折叠的集合，扫描中缩放看到的集合不稳定。
  - `Board::move_to_largest_folder`（`board.rs:71-83`）取排序后第一个 Folder；扫描未完成时“最大”只是当前部分大小下的最大。
  - 进入子目录前会把 `(selected_index, zoom_level)` 压栈（`app.rs:174-184`、`board.rs:197-200`），Esc 返回时按旧下标恢复（`app.rs:191-203`）。若返回前该目录内容已变化，恢复的下标同样可能错位。
  - 由于扫描期只增不删，节点不会消失；消失/替换只会发生在删除（仅 Normal 模式）或未来的重新扫描场景。diskonaut 对“节点被移除时选中项怎么办”没有通用机制：删除成功后只是 `board.reset_selected_index()`（`app.rs:286-290`）。
- 结论：diskonaut 允许在数据不完整时导航，但**没有为变化中的节点提供身份稳定语义**，交互上表现为高亮漂移/丢失、排序跳变、缩放集合变化。

### 5. 内存成本

- **O(条目数) 常驻内存**：每个文件/目录一个枚举节点；每个目录一个 `HashMap<OsString, FileOrFolder>`；每个节点的 `name: OsString` 同时作为 HashMap key 和值内字段各存一份（`file_or_folder.rs:109,144` 的 `name.clone()` 后再把 `name` 移入值），即**条目标识重复存储**。
- 每个节点还有 `u128 size`、`u64 num_descendants`（目录）或 `u128 size`（文件），HashMap 每个目录有桶数组开销。条目多、小文件多时内存放大明显。
- 扫描期间通道最多缓存 100 个 `(Metadata, PathBuf)`；loading 线程和 event 线程开销可忽略。`Board` 只保留当前目录的 `FileMetadata` 与 `Tile` 列表（每 tick 重新分配），因此额外的峰值与当前目录子项数相关。
- 没有压缩、没有冷数据落盘、没有淘汰；`App` 把 `FileTree` 包在 `ManuallyDrop` 并注明“否则退出要很久”（`src/app.rs:33,54-59`），侧面说明整树递归析构成本高。
- 相对地，MuxLayer 已把扫描结果放进持久化 SQLite（WAL 读），前端按页读取；**不应再引入第二份全量内存树**。流式预览只需传输可见页/受限深度的聚合批次。

### 6. 不完整状态下的交互边界

- 允许：移动选中、缩放、Enter 进入已见目录、Esc 返回、`q` 退出确认（`src/input/controls.rs:45-82`）。
- 禁止/降级：删除入口从底栏隐藏（`src/ui/display.rs:112` `hide_delete()`；`bottom_line.rs:62-75`）；Backspace 在 Loading 态只弹 `WarningMessage`（`controls.rs:74-76`）。
- 缺失：没有“当前结果是临时的/可能变化”的显式标记（除标题 `Scanning:` 与动画）；没有“扫描完成前禁止进入未完成目录”的保护；没有对百分比/大小的“不完整”标识；没有进度条/总量估计。
- 测试覆盖：`src/tests/cases/ui.rs` 通过 `start()` 跑真实临时目录，但测试构建关闭 `SHOULD_SHOW_LOADING_ANIMATION`（`src/main.rs:36-39`）且串行扫描（`45-47`），所有 UI 快照用例在扫描很快完成后进入 Normal 态；**没有 Loading 态交互/中间态的自动化用例**。这是从其测试里无法直接获得的证据，需我们自己写行为测试。

## 对 MuxLayer 流式预览（inventory batches -> bounded channel -> provisional results -> React throttled updates）的建议

### MuxLayer 当前实现要点（对照事实）

- 前端 `src/store/cleanupScan.ts:121-246`：`startFullScan` 调用一次 `cleanupUnifiedApi.start`，然后 `while (state === "running")` 每轮 `sleep(300)` 后 `status()` 拉取（`203-205`）；把 status 映射成 state/phase/modules（`174-180`）；`indexGeneration` 变化时加载 overview（`184-190`）；模块 `done/skipped` 时首次加载该模块视图（`191-201`）；结束时全量刷新各视图（`225`）。取消通过 `cancelRequested` + `cleanupUnifiedApi.cancel`（`167-169`、`248-252`）。
- 后端 `src-tauri/src/cleanup/unified.rs:1950-2641`：`run_coordinator` 依次 phase `indexing`（`1981`）→ `sync_index_for_scope`（`1986`）→ 写 `index_generation`/accounting/coverage（`2052-2063`）→ phase `deriving`（`2119`）→ `derive_inventory_views` + 发布 guard + 安装 disk snapshot（`2157-2193`）→ phase `modules`（`2448`）→ 轮询子模块（`2553-2581`）→ `finalize`（`1495-1508`）。整个协调器没有对扫描期条目/目录级中间结果做 emit，只有后台增量刷新/显式刷新才发 `CleanupIndexUpdated`（`3175`、`3343`）；旧/dev scan 的 `CleanupScanProgress` 是另一条路径（`manager.rs:1296-1325`）。
- 前端事件监听仅负责 dev scan 的 progress 与后台索引刷新 debounce（`src/pages/cleanup/CleanupLayout.tsx:236-263`）；`CleanupScanProgress` / `CleanupIndexUpdated` 定义在 `src-tauri/src/cleanup/events.rs:10-21,67-72`。

**Gap 总结**：unified scan 在 `indexing` 阶段对前端是黑盒（只有 elapsed），首个可见结果是“整个 index 同步完成后的 generation + overview”，之后才是 disk 派生和逐模块完成；没有批次水位、没有 provisional 行、没有事件推送代替轮询、没有稳定节点 id 的预览树、没有 provisional 状态语义。

### 采用 / 调整 / 拒绝

| 决策 | 内容 | 依据 |
|---|---|---|
| 采用 | **批次化 inventory 流**：扫描/索引写入按批次（例如每 N 条或每 T ms，且限制批次字节数）提交，每批带单调 `batchSeq`/`generation`、根/目录范围、聚合计数与受限数量的变更目录 id；前端只消费“批次游标 + 变更目录摘要”，按需分页拉取可见子项（复用 `cleanup_index_children`，`cleanupUnifiedApi.ts:217-225`）。 | diskonaut 的逐条目 `AddEntry` 粒度太细（`main.rs:204`）；但它“树增量聚合、视图按需重算”的思路可保留。MuxLayer 已有 SQLite 与分页查询，适合把批次当“刷新提示”而非完整数据载体。 |
| 采用 | **有界后端→前端通道 + latest-wins**：进度/聚合快照用容量 1~8 的有界队列（Tauri `Channel` 或单事件合流），满时合并到 pending 只保留最新快照，**不阻塞扫描采集线程**；批次提交事件与进度事件分开，批次提交按水位允许“跳过中间快照但不得乱序”，前端发现水位跳跃后直接拉最新分页；取消时 drop pending 并显式发 `cancelled`，同时标记已提交的 provisional generation 何去何从。 | diskonaut `sync_channel(100)` 会让按键与扫描互相阻塞（`main.rs:115-118`）；MuxLayer 不能让 UI 事件队列被扫描拖死。 |
| 采用 | **provisional 结果显式标记且只读**：在 `UnifiedStatus`/派生快照上增加 `provisional`/`batchSeq`/`committed` 语义；扫描中前端展示 `临时结果，仍在扫描`，禁用删除/清理/生成清理计划；只有最终快照（complete 或明确 partial 终态）可作为操作输入。参考 diskonaut Loading 态隐藏删除（`display.rs:112`、`controls.rs:74-76`），但改为显式语义而不是仅隐藏按钮。 | MuxLayer 已有 R9-039 的 partial 语义与后端 `op_running`/`CLEANUP_SCAN_IN_PROGRESS` 互斥（`unified.rs:2769-2780`）；provisional 是第三种、与“partial final”不同的状态，不能复用 `partial` 混淆。 |
| 采用 | **React 端按 path/id 规范化存储 + 节流通知**：store 内用 `Map<pathOrDirId, Node>` 增量合并批次；选中、展开、滚动锚点用 path/id；收到批次后按每帧/每 100–250ms 合并一次通知（或 `useSyncExternalStore` + selector），只重渲染可见行；批次中节点更新不改变选中，节点消失时显式清空选中。 | diskonaut 选定用 `selected_index` 导致扫描中漂移（`board.rs:10,62-67`）；MuxLayer 应避免同一坑。 |
| 调整 | **不要整树全量重算/重传**：diskonaut 每 100ms 全量重建当前目录瓦片（`files_in_folder.rs:30-74`、`board.rs:34-49`），是因为数据全在内存且目录小；MuxLayer 的目录可能巨大，应按变更目录增量更新聚合值，只对当前可见页做排序/展示。 | 以 SQLite 为唯一真相源；前端只持有可见页 + 摘要，避免内存翻倍与主线程抖动。 |
| 调整 | **错误与覆盖状态随批次传播**：扫描期每条读失败/不可读目录进入结构化错误列表与覆盖状态，随批次更新；不要像 diskonaut 那样只累加 `failed_to_read` 计数（`main.rs:209-213`）。 | MuxLayer 已记录 `coverage` 与 `unreadable_dirs`（`unified.rs:62-134,2052-2063`），流式化时应保留该语义。 |
| 拒绝 | **逐条目阻塞发送 + 单队列混合按键**：不复刻 `sync_channel(100)` 中按键与 `AddEntry` 共用导致输入延迟；不逐条目 emit Tauri 事件（webview IPC 队列无界风险）。 | `main.rs:113-118,173-175`；Tauri `emit` 无背压，只能靠后端自行合并。 |
| 拒绝 | **前端按列表下标保存选中/缩放、以及把通道里的 provisional 数据当成最终快照直接生成清理计划**：diskonaut 无清理计划概念；MuxLayer 必须保证破坏性操作只针对最终已验证 generation。 | `board.rs:10,84-171`；MuxLayer publication guard / finalize 语义。 |

### 建议的落地管线（与现有代码的对应点）

1. **扫描侧（muxlayer-index / unified coordinator）**：在现有 `sync_index_for_scope` 写入批次处增加提交钩子，产出 `InventoryBatch { batchSeq, provisionalGeneration, root, entriesAdded, bytesDelta, changedDirs /* bounded */, errorsDelta }`；每批随索引事务提交后推给有界通道。保持现有 `publication_guard` 只用于“已发布/完整”快照；provisional generation 带独立标记，绝不能通过 `install_derived_disk_snapshot` 或 `store_shared_snapshot` 的最终 publication 路径冒充最终结果（`unified.rs:2157-2193`）。
2. **协调器**：`run_coordinator` 的 `indexing` 阶段在批次提交时更新 `UnifiedStatus`（增加 `provisionalBatchSeq`、`provisionalEntries`、`provisionalBytes`、`lastProgressAtMs`），并通过单个合流事件推给 Tauri（建议 100–250ms 或每批一次且 latest-wins）。首批提交后立即可让前端拉取/接收第一批可见目录摘要；扫描结束时发出明确的 `committed`/`final` 界面，再进入 disk 派生/模块阶段（可沿用当前 `index_generation` 发布与 `refreshModuleView` 逻辑）。
3. **前端 `cleanupScan.ts`**：保留轮询作为降级（例如 1s）与事件推送主路径（监听单一批次事件，替换当前仅 `CleanupIndexUpdated` 的后台刷新监听 `CleanupLayout.tsx:241-259`）；store 合并批次到 `Map<id, Node>`，设置 `provisional=true`；以 rAF/定时器把多次批次合并成一次 React 通知（≤10Hz）；选中/展开/滚动锚点以 path/id 维护；provisional 期间删除/清理 CTA 禁用并显示“扫描中，结果为临时”。`cleanupScan.ts` 现有五态之外可增加 `provisional` 数据面标记（不必改 state 枚举语义，但必须区分“运行中的临时视图”与“最终 partial”）。
4. **取消/失败**：沿用现有 `AtomicBool` 取消表（`unified.rs:2880-2900`）与前端 `cancelRequested`（`cleanupScan.ts:167-169,248-252`）；取消后停止批次推送、清空 pending latest-wins 槽、保留已提交的可见 provisional 数据但标注“已取消/可能不完整”或按产品约定丢弃；不得把取消解释为完成。
5. **验证建议**（静态源码之外必须补的运行时证据）：
   - 大数据集扫描时，从启动到首个 provisional 行可见的延迟；事件/批次频率与单批最大字节/条数。
   - 消费者慢/阻塞时后端通道内存上界与采集速度不受影响；处理中取消后不再有批次到达 UI。
   - 批次乱序/重复/跳跃水位时前端最终状态等于 SQLite 中已提交 generation。
   - 批次到达导致目录排序变化时，选中项仍指向同一 path；节点临时出现/消失不崩溃且选中语义明确。
   - provisional 期间清理计划/删除入口不可用；扫描完成且非 partial 后才开放。

## 验证记录与限制

- 已确认：以上 diskonaut 与 MuxLayer 的行号、函数/结构名、行为均来自源码直读；未发现 diskonaut 有除 `hd_scanner`/`loading_loop` 之外的扫描期间数据通道。
- 未验证（无运行时证据）：diskonaut 实际首帧时间、通道阻塞对按键延迟的具体数值、内存占用；MuxLayer 流式预览尚未实现，以上为基于现有代码的改造建议。
- diskonaut 测试：`src/tests/cases/ui.rs` 仅覆盖 Normal 态快照与删除等交互；测试构建下 `SHOULD_SHOW_LOADING_ANIMATION=false`、`SHOULD_SCAN_HD_FILES_IN_MULTIPLE_THREADS=false`（`src/main.rs:36-47`），因此 Loading 态导航/中间态行为缺乏自动化证据。
- 未修改、构建或执行 `/private/tmp/muxlayer-r9-a3-src/diskonaut` 中任何内容。
