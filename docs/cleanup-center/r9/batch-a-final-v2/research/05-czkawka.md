# 05 · Czkawka 重复文件引擎源码研究报告（Batch A Final v2）

## 元信息与验证边界

| 项 | 内容 |
| --- | --- |
| 项目 | Czkawka / `czkawka_core`（跨平台重复文件与冗余清理） |
| 仓库 | https://github.com/qarmin/czkawka |
| 固定提交 | `a228f11891cd8c1332baf1185cc8aca108f2a2e9`（2026-12-31，版本 `czkawka_core 12.0.2`） |
| 许可证 | MIT（`czkawka_core/Cargo.toml:8`；仓库根 `LICENSE_MIT_EVERYTHING_OUTSIDE_ANY_CARGO_APP_LIBRARY`、`czkawka_core/LICENSE_MIT`）；图标为 CC-BY-4.0，测试资源为 `czkawka_core/LICENSE_CC_BY_4_TEST_FILES` |
| 本地只读副本 | `/private/tmp/muxlayer-r9-a3-src/czkawka/` |
| 读取范围 | `czkawka_core/src/`（重点 `tools/duplicate`、`common/cache`、`common/dir_traversal`、`common/deletion`、`common/threads`、`model`、`tool_data`）、CLI/GUI 默认参数、`docs/TODO.md`、相关测试 |
| MuxLayer 对照基线 | 分支 `cleanup-engine-r9`，commit `6a27ffe` 的工作区。**注意**：`crates/muxlayer-cleanup/src/dupes.rs` 在读取期间存在未提交改动（新增 `ContentFingerprint`/`DupFingerprintCache` 与带缓存扫描入口，文件约 1913 行）；本报告按读取时工作区源码行号引用并明确标注该状态 |
| 验证方式 | 只读源码静态核对与行号复核；**未编译、未执行 Czkawka 或其测试，也未运行 MuxLayer 测试**。引用测试只说明仓库存在覆盖，不代表本轮运行通过 |

> 路径约定：Czkawka 路径均相对其仓库根；短名 `mod.rs`/`core.rs`/`traits.rs` 指 `czkawka_core/src/tools/duplicate/` 下对应文件，`cache.rs` 指 `czkawka_core/src/common/cache.rs`，`cleaning.rs` 指 `czkawka_core/src/common/cache/cleaning.rs`，任何 `common/...` 路径均前缀 `czkawka_core/src/`，`model.rs`/`tool_data.rs`/`deletion.rs`/`threads.rs`/`dir_traversal.rs`/`progress_stop_handler.rs` 指 `czkawka_core/src/common/`，`commands.rs`/`main.rs` 指 `czkawka_cli/src/`，`saving_loading.rs` 指 `czkawka_gui/src/`；MuxLayer 短路径 `dupes.rs`/`candidates.rs`/`accounting.rs`/`large.rs`/`inventory/...` 指 `crates/muxlayer-cleanup/src/`，`fileplans.rs`/`smart_api.rs` 指 `src-tauri/src/cleanup/`，`tests/r7_...`/`tests/r9_...` 指 `crates/muxlayer-cleanup/tests/`。

## 结论摘要

1. Czkawka 的主路径是 **size → prehash（头尾各 4 KiB）→ full hash**；默认 `CheckingMethod::Hash`、默认 `HashType::Blake3`（`czkawka_core/src/common/model.rs:40-51, 73-91`；`czkawka_cli/src/commands.rs:224-250`）。它**没有最终的逐字节比较**，且可选 `CRC32`/`XXH3` 非密码学哈希；碰撞或缓存污染会直接影响“重复组”结论。
2. 持久化哈希缓存（prehash/full 各自独立文件）**默认开启**（`tool_data.rs:72-73`），缓存校验仅用 **path + size + 秒级 mtime**（`cache.rs:162-265`；`dir_traversal.rs:721-756`），版本仅编码在文件名中（`cache.rs:34-36`；`core.rs:862-868`），缓存目录用户可写且可通过环境变量重定向、反序列化上限 8 GiB（`cache.rs:43, 288-298`；`config_cache_path.rs:131-146, 196-260`）。这些机制**不适合直接照搬到 MuxLayer 的删除决策链路**。
3. 可安全借鉴的是**流水线形状与工程手段**：精确大小预筛、有界头尾采样、固定线程缓冲的流式全哈希、独立目录遍历线程池、rayon 任务上限、取消标志、临时文件+rename 的原子 cache 写入、命中“保留一份”与 dry-run/trash 选项、硬链接只让代表进入内容比较。
4. **硬链接处理存在已记录缺陷**：`filter_hard_links` 在 Unix 只用 `ino`、Windows 只用 `file_id`，不带卷/设备（`czkawka_core/src/tools/duplicate/mod.rs:142-172`；`docs/TODO.md:25`），跨卷/挂载点同号会被误删出结果；且默认 GUI/CLI 隐藏硬链接。MuxLayer 当前实现已改为 `(dev, ino_hi, ino)` 代表 + 路径别名 + 保守可回收，方向正确，但 Windows 尚未接入 `nlink`。
5. **MuxLayer 当前工作区已有未提交改进**：`dupes.rs:168-333` 新增 `ContentFingerprint`/`DupFingerprintCache`，校验 `(dev, ino_hi, ino) + logical_size + mtime_ns + ctime_ms + algorithm_version`，样本变化会使旧全哈希失效，带 `prune` 上限；`scan_*_with_cache` 入口存在但**尚未持久化、尚无生产调用点**，且缓存命中组会跳过 Stage 4 逐字节比较（`dupes.rs:1020-1040`），需依赖计划/执行阶段重新 hash 复核（`src-tauri/src/cleanup/fileplans.rs:447-455, 1040-1135`）。
6. **总决策**：拒绝 Czkawka 的“缓存直接信任 + 弱哈希/无字节确认 + 仅秒级 mtime + 无身份复核 + 不稳定 tie 删除”；采用其分阶段流水线、有界并行、采样缓存与取消设计，但必须套在 MuxLayer 的“对象身份 + ctime + 算法版本 + 执行前复核 + 至少保留一份”安全模型内。

## 对比总表（逐项发现）

| Project | Version/Commit | License | Source(file:line) | Symbol | Mechanism | Limitation | MuxLayer Current | Decision(采用/调整/拒绝) | Validation |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Czkawka | a228f11 | MIT | `czkawka_core/src/tools/duplicate/traits.rs:129-180`; `czkawka_core/src/tools/duplicate/core.rs:55-148, 150-256, 258-364, 835-859`; `czkawka_core/src/common/model.rs:40-51` | `DuplicateFinder::search`, `check_files_name`, `check_files_size_name`, `check_files_size`, `check_files_hash`, `CheckingMethod` | 按 `CheckingMethod` 分支：NAME / SIZE_NAME / SIZE 不读内容；HASH 执行 exact size → prehash → full hash；结果存入对应 BTreeMap（名称/大小/哈希组） | 仅元数据模式会把内容不同的文件归为“重复”且 CLI 允许直接配删除策略；HASH 无最终字节确认；组结构每次扫描重建 | `crates/muxlayer-cleanup/src/dupes.rs:842-1170` 仅内容一致路径（size → quick fingerprint → full SHA-256 → Stage 4 字节比较；工作区缓存命中组跳过字节比较，见后文）；无 name/size 模式 | 拒绝 name/size 作删除依据；采用分阶段内容流水线 | 源码静态核对；`czkawka_core/src/tools/duplicate/tests.rs:18-199` 覆盖四种方法（未运行） |
| Czkawka | a228f11 | MIT | `czkawka_core/src/common/dir_traversal.rs:231-430, 436-490, 721-756`; `czkawka_core/src/common/model.rs:54-68`; `czkawka_cli/src/commands.rs:197-215`; `czkawka_gui/src/saving_loading.rs:72` | `DirTraversal::run`, `process_file_in_file_mode`, `FileEntry`, `get_modified_time` | 遍历目录：min/max size 在入表前用 `metadata.len()` 过滤；只存 path/size/modified_date；`modified_date = duration_since(UNIX_EPOCH).as_secs()`；非 UTF-8 路径跳过并 warning；可选排除其他文件系统；按 size 等 key 分组 | 元数据保存秒级 mtime；不存 dev/ino/ctime；symlink 不跟随；扫描与后续哈希分离，文件可在期间变化且打开时无身份复核 | `dupes.rs:1289-1474` 手写栈 `symlink_metadata`，跳过 symlink/云占位/受保护/排除/数据库与 VM/隐藏构建与包目录，跨设备跳过；`identity_from_meta`（`447-461`）保存 dev/ino/ino_hi/size/mtime_ns/nlink/blocks；`Candidate.ctime_ms`（`399, 1474`）已加入 | 采用 exact size 预筛；调整保留 MuxLayer 的身份/ctime/排除；拒绝秒级 mtime 身份模型 | 源码静态核对 |
| Czkawka | a228f11 | MIT | `czkawka_core/src/tools/duplicate/mod.rs:40, 233-334`; `czkawka_core/src/tools/duplicate/core.rs:450-590`; `czkawka_cli/src/commands.rs:176-195`; `czkawka_gui/src/saving_loading.rs:41-46` | `hash_calculation_limit`, `read_filling`, `prehashing`, `PREHASHING_BUFFER_SIZE` | 预哈希：取头 4 KiB + 尾 4 KiB 送入同一 hasher；`size <= 2*limit`（≤8 KiB）时整文件单次读取避免重叠；用配置的 HashType；线程本地 2 MiB buffer；可选 prehash cache（CLI 默认关闭，GUI `DEFAULT_USE_PRECACHE=false`；最小缓存大小 CLI 257144、GUI 0）；仅每文件前查 stop | 不采样文件中部；`File::open` 按路径打开，无 O_NOFOLLOW/身份校验；弱哈希可选；缓存依赖路径/秒 mtime；`read_filling` 只处理 `Interrupted`（`full hash` 未处理） | `dupes.rs:561-622` quick fingerprint 取头 4 KiB、尾 4 KiB（>8 KiB）、中 4 KiB（>16 KiB），并把 size 混入摘要；`open_verified`(516) 用 `O_NOFOLLOW` + 非阻塞打开并核对身份，读取前后 `verify_fd_identity`；每段读取前查 cancel | 采用分阶段预筛；保留 MuxLayer 的采样布局、身份闭环与取消；拒绝按路径无校验打开 | 源码静态核对；`mod.rs:458-616` 的 prehash/尾读/重叠测试存在（未运行） |
| Czkawka | a228f11 | MIT | `czkawka_core/src/tools/duplicate/mod.rs:41-45, 336-405`; `czkawka_core/src/tools/duplicate/core.rs:667-780`; `czkawka_core/src/common/model.rs:73-91`; `docs/TODO.md:37` | `hash_calculation`, `HashType::hasher`, `full_hashing` | 2 MiB 线程本地缓冲顺序读全文件；BLAKE3（默认）/ CRC32 / XXH3；字符串 hash 分组；每块后查 stop；I/O 错误整文件中止；代码无最终字节比较 | CRC32（32 位）与 XXH3 非密码学，碰撞/伪造会直接形成错误重复组；即使 BLAKE3 也无字节确认；无身份复核；缓存命中时连文件都不读；`ErrorKind::Interrupted` 被当文件错误（`docs/TODO.md:37`） | `dupes.rs:643-684` full SHA-256（64 KiB 缓冲、`Interrupted` 重试、身份前后复核）；`780-822` Stage 4 用 2×1 MiB 缓冲逐字节比较；测试 `tests/r7_scope_snapshot_test.rs:402-446` 证明不只看 SHA；工作区缓存命中组跳过字节比较（`1020-1040`），依赖 `fileplans.rs:447-455, 1040-1135` 复核 | 拒绝 CRC32/XXH3 作为删除权威、拒绝无字节确认；采用 SHA-256/BLAKE3 + 字节比较；缓存只作预筛且执行必复核 | 源码静态核对；`mod.rs:595-616` invalid file 测试存在（未运行） |
| Czkawka | a228f11 | MIT | `czkawka_core/src/common/cache.rs:34-36, 43, 59-143, 267-373`; `czkawka_core/src/tools/duplicate/core.rs:395-448, 592-665, 862-868`; `czkawka_core/src/common/config_cache_path.rs:131-146, 196-260` | `CACHE_DUPLICATE_VERSION`, `CACHE_DUPLICATE_PREHASH_VERSION`, `save_cache_to_file_generalized`, `load_cache_from_file_generalized`, `get_duplicate_cache_file`, `open_cache_folder` | 缓存按哈希类型 + prehash 标志 + 版本号拆文件：`cache_duplicates_{HashType:?}[_prehash]_{ver}.bin`；内容为 bincode `Vec<DuplicateEntry>`（可选 JSON 双写）；按最小文件大小过滤；写 `.tmp` 后 rename；读取上限 `MEMORY_LIMIT=8 GiB`；默认 `use_cache=true`、`delete_outdated_cache=true`；cache dir 默认 `ProjectDirs`，可被 `CZKAWKA_CACHE_PATH`/`CZKAWKA_CONFIG_PATH` 覆盖 | 版本只在文件名、entry 不存算法/版本；全量重写（`docs/TODO.md:45`）；cache 位于用户可写目录，无签名/MAC/显式 0600；JSON fallback 明文可改；8 GiB 反序列化上限仍可造成大内存/DoS；写完无 fsync | 工作区新增 `ContentFingerprint`/`DupFingerprintCache`（`dupes.rs:168-333`），entry 含 dev/ino_hi/ino/logical_size/mtime_ns/ctime_ms/algorithm_version/sample_hash/full_hash；`valid_entry`(207-221) 全等校验；`prune`(323-333) 有界；仅内存 API（`scan_duplicates_with_cache` 1512、`resolved_roots_with_cache` 1632、`from_snapshot_with_cache` 1741），无持久化读写、无调用点 | 拒绝照搬路径+秒 mtime 缓存与宽松格式/目录；若落盘 MuxLayer 缓存，采用对象身份+ctime+算法版本、私有权限、严格 schema/大小上限、失败丢弃、默认 opt-in | 源码静态核对 + MuxLayer 工作区检索；`cache.rs:662-882` 缓存测试存在（未运行） |
| Czkawka | a228f11 | MIT | `czkawka_core/src/common/cache.rs:162-265, 288-351`; `czkawka_core/src/common/dir_traversal.rs:721-756`; `czkawka_core/src/common/cache/cleaning.rs:75-119, 369-445`; `docs/TODO.md:50` | `load_cache_from_file_generalized_by_size` 内 `check_file`、`load_cache_from_file_generalized_by_path` 内 `check_file`、`should_clean_cache`, `get_modified_time` | 当前候选按 path 命中缓存时只比较 `size` 与 `modified_date`（秒）；不在当前候选集合的缓存项返回 true 保留；清理旧条目需 `delete_outdated_cache && should_clean_cache`（默认 7 天间隔，`cache.rs:46-50`，env 可调）且仅检查 `path.exists()`；cleaning 复检也只看 size + 秒 mtime（`cleaning.rs:403-415`） | 同秒同大小改写、恢复 mtime、替换 inode、ctime 变化均无法发现；路径不存在条目最长保留一个清理周期；两次运行间文件变化无锁；TODO 明确承认只校验 path/size/mtime | `dupes.rs:207-221` 要求 `algorithm_version`、`dev/ino_hi/ino`、`logical_size`、`mtime_ns`、`ctime_ms` 全等；`record_sample`（224-265）样本变化清空旧 full_hash 并递增 revision；`record_full`（267-319）记录新样本/新 hash；快照候选带 `ctime_ms`（`1843`）；计划/执行 `verify_duplicate_copy`/`verify_duplicate_keep`（708-756；`fileplans.rs:447-455, 1040-1135`）重算 | 拒绝 path+size+秒 mtime 校验；采用对象身份+ctime+算法版本；调整持久化后补过期/容量清理策略并确认真实 ctime 来源 | 源码静态核对 |
| Czkawka | a228f11 | MIT | `czkawka_core/src/common/cache.rs:288-351`; `czkawka_core/src/common/config_cache_path.rs:131-146, 196-260`; `docs/DECISIONS.md:10` | `load_cache_from_file_generalized`, `open_cache_folder`, `publish_cache_file` | 缓存反序列化后直接作为分组/结果候选；支持 bincode 与 JSON；只校验路径映射的 size+秒 mtime（未出现在当前候选中的条目直接保留）；cache 文件由用户目录路径决定并可被环境变量覆盖；无签名/校验和/所有权检查；解析失败返回 None（该文件放弃），但不会校验内容真实性；临时文件名为原文件加 `.tmp` 后 rename | 恶意或损坏缓存可伪造某 path 的 hash，令预览误报/漏报，或被用户据以删除；大 cache 在 8 GiB 上限内可造成内存压力；JSON fallback 与双写增加篡改面；可能被同用户其他低权限进程预置 | 当前 `DupFingerprintCache` 仅内存、不读取外部文件；`scan_duplicates` 默认不传 cache（`dupes.rs:1502-1510`）；计划与执行阶段重新校验 keep/copy 的完整身份与 SHA-256（`fileplans.rs:419-490, 1040-1135`），但不校验“来自缓存的扫描阶段 hash”之外的其他上下文 | 拒绝把外部缓存当可信删除输入；采用缓存仅作预筛 + 最终字节比较/执行复核；落盘必须私有目录、严格 schema/权限/大小上限与完整性校验 | 源码静态核对 |
| Czkawka | a228f11 | MIT | `czkawka_core/src/tools/duplicate/core.rs:281-324, 494-529, 714-750`; `czkawka_core/src/common/dir_traversal.rs:322-368`; `czkawka_core/src/common/threads.rs:17-68` | rayon `par_iter`, `with_max_len`, `set_number_of_threads`, `traversal_pool` | 全局 rayon 线程池做 size 过滤/预哈希/全哈希，`with_max_len(3)` 限制任务粒度过大导致负载不均；目录遍历使用独立 `TRAVERSAL_POOL`；线程数默认 `available_parallelism()`，可设 0（全部）或 N；线程本地 2 MiB buffer 复用；进度线程约 200 ms 推送 | 默认吃满全部核，无 CPU/IO 节流或优先级；取消只在任务/文件/块边界；结果 map 无容量上限；任务以组为单位，超大组会集中在少数线程；`with_max_len` 是粗粒度调优 | `dupes.rs:842-1170` 当前完全串行（`crates/muxlayer-cleanup/Cargo.toml` 无 rayon）；`inventory.rs` 目录遍历用有界 worker（如 `accounting.rs:100-110` 限 4）；无并行 hash | 采用有界并行 hash（显式 worker 数、每 worker 缓冲、任务队列上限、取消检查）；拒绝默认全核与无界任务；调整仅在候选多/大组时启用 | 源码静态核对 |
| Czkawka | a228f11 | MIT | `czkawka_core/src/tools/duplicate/mod.rs:40-45`; `czkawka_core/src/tools/duplicate/core.rs:667-780, 753-763, 854-857`; `czkawka_core/src/common/cache.rs:43` | `THREAD_BUFFER`, `full_hashing`, `save_cache_to_file_generalized` | 线程本地 2 MiB 缓冲；prehash 缓冲 8 KiB 上限；结果保存 path+hash 的 BTreeMap；扫描结束把 `files_with_identical_size` 移到独立线程 drop；cache 支持最小文件大小过滤（默认 257144）与整文件重写；反序列化限制 8 GiB | 无候选总数/组数上限；每个候选与命中都保留 path 字符串；2 MiB/线程 x 线程数内存随核数增长；8 GiB 反序列化上限过高；cache 序列化峰值=全量 map；完整重写 | `dupes.rs:60-83` 默认 `max_candidates=500_000`、`max_groups=2000`；缓冲 4 KiB 采样、64 KiB hash、2×1 MiB compare（`561-622, 643-684, 780-822`）；`DupFingerprintCache::prune`（323-333）；`DupFingerprintStats` 记录实际字节/命中；快照复用减少枚举 | 采用明确 caps 与小缓冲；调整并行时按 worker 预算内存；拒绝 2 MiB/线程与 8 GiB 反序列化默认 | 源码静态核对 |
| Czkawka | a228f11 | MIT | `czkawka_core/src/tools/duplicate/core.rs:300-329, 472-473, 504, 585-586, 689-690, 724-725, 753-763`; `czkawka_core/src/tools/duplicate/mod.rs:371`; `czkawka_core/src/common/progress_stop_handler.rs:116`; `czkawka_core/src/common/dir_traversal.rs:315, 336`; `docs/TODO.md:39` | `check_if_stop_received`, `stop_flag`, `WorkContinueStatus` | `Arc<AtomicBool>` 协作取消：目录遍历每目录/条目检查；size/prehash/full hash 每文件前检查；full hash 每 2 MiB 块检查，停止时返回 None；即使停止仍写 cache 并展示已算结果（`core.rs:753-763`）；CLI 连续 Ctrl+C/退出码有已知问题 | 最大取消延迟约为一次 2 MiB 读取或一次目录枚举；prehash 块内不查 stop；取消仍落盘部分缓存；停止与失败都用同一 `WorkContinueStatus::Stop` 难区分；CLI 二次 Ctrl+C 被忽略且退出码非 130（TODO） | cancel 闭包在枚举每项、目录、每文件、每读块（`dupes.rs:561-622, 643-684, 780-822, 842-1170`）检查；结果 `state="cancelled"` 且 coverage partial；当前缓存 API 无磁盘回写 | 采用频繁协作取消 + 显式 cancelled/partial 状态；调整取消时不写部分缓存或显式标 partial；拒绝停止后落盘混合结果 | 源码静态核对 |
| Czkawka | a228f11 | MIT | `czkawka_core/src/tools/duplicate/mod.rs:142-172`; `czkawka_core/src/tools/duplicate/core.rs:281-324`; `docs/TODO.md:25`; `czkawka_cli/src/commands.rs:1256-1265`; `czkawka_gui/src/saving_loading.rs:43`; `czkawka_core/src/common/tool_data.rs:78` | `filter_hard_links` | 仅 `hide_hard_links` 时在 size 分组阶段过滤：Unix 用 `fs::metadata().ino()`，Windows 用 `file_id`（无卷序列号）；每组只保留第一次出现的路径，其余丢弃；GUI/CLI 默认隐藏（core 默认不隐藏） | `docs/TODO.md:25` 明确：跨盘/挂载点同 inode/FileId 会被误判为硬链接并从结果丢弃；不输出别名；`fs::metadata` 跟随符号链接；关闭隐藏时把多个硬链接当独立“重复副本”，空间估算虚高 | `dupes.rs:1440-1474` 对 `nlink > 1` 以 `(dev, ino_hi, ino)` 记录全部路径并让代表路径入候选；`1094-1150` 组内 copy 附 `hardlink_paths`；`1173-1190` 输出 `hardlink_groups`；`1137-1148` reclaimable 排除 `nlink>1` 副本；快照路径同样处理（`1800-1830`）；Windows 枚举 `nlink_known=false`（`inventory/windows.rs:294-300`）尚未接入 | 采用代表+别名+单次计费；拒绝 inode-only 键与丢弃别名；调整接入 Windows `FileStandardInfo.nlink` 并保持卷身份 | 源码静态核对；MuxLayer `tests/r7_scope_snapshot_test.rs` 与 `Czkawka mod.rs:413-456` 测试存在（未运行） |
| Czkawka | a228f11 | MIT | `czkawka_core/src/common/tool_data.rs:44-57`; `czkawka_core/src/common/deletion.rs:86-174, 192-193, 241-248, 288`; `czkawka_core/src/tools/duplicate/traits.rs:26-125`; `docs/TODO.md:32`; `czkawka_cli/src/commands.rs:1156-1179` | `DeleteMethod`, `delete_advanced_elements_and_add_to_messages`, `delete_elements`, `delete_files` | 保留/删除策略含 `Delete`、`AllExceptNewest/Oldest`、`OneOldest/Newest`、`AllExceptBiggest/Smallest`、`OneBiggest/Smallest`、`HardLink`、`None`；按 size 或 modified_date 用 `sort_unstable_by_key` 排序后截断/移除；reference folders 先移除 reference 再套策略；`HardLink` 以首个为源重建硬链接；支持 dry-run/trash；默认 `None`；删除按路径直接执行 | 同 mtime/同 size 的 tie 顺序随机（`docs/TODO.md:32`）；reference 分组在 2 个元素时对 `AllExcept*` 直接删除另一个，语义不一致；删除前无 re-hash/身份复核；缓存污染会直接影响待删集合；不保证保留副本 | `dupes.rs:1094-1160` 推荐 keep 为最早 mtime 再按 path 确定性选择，`keep_index=0`；`fileplans.rs:419-460, 563-600` 拒绝选择 keep、计划创建验证 keep 与 copy；`fileplans.rs:1040-1135` 执行前/每项再次校验身份与 hash；动作是隔离到 quarantine 而非永久删 | 采用确定性保留 + 验证 keep/copy + 隔离可恢复；拒绝不稳定 tie 与删前不复核；调整用户自定义保留策略时冻结进计划 | 源码静态核对 |
| Czkawka | a228f11 | MIT | `czkawka_core/src/tools/duplicate/core.rs:543-581, 782-833`; `czkawka_core/src/tools/duplicate/traits.rs:36-105`; `czkawka_core/src/common/deletion.rs:128-149` | `hash_reference_folders`, `prehashing`（cached+fresh 合并）, `delete_files`（reference 分支） | 每次扫描重建 `files_with_identical_hashes`；prehash 阶段把缓存项与新算项按 `(size, hash)` 合并后再送 full hash；reference 模式下把同组拆成 `(reference, normal files)`，reference 默认保留；非 `HardLink` 方法会删除所有 normal files | 组无增量更新/持久化编号；reference 语义是“指定目录永远保留、其余都删”，对普通用户不直观，且可能一次删掉大量同组文件；reference 目录内多副本只保留首个 | `dupes.rs:1094-1170` 以 size+SHA-256 生成稳定组 id，每次扫描重建；无 reference folder 语义；`candidates.rs:611-660` 跨模块合并按 path、并冻结 keep_path/duplicate_group | 采用确定性 group key；拒绝自动 reference-folder 全删语义（若 Batch B 需要，必须用户显式标记并纳入计划）；调整组级缓存/增量待基准验证 | 源码静态核对 |
| Czkawka | a228f11 | MIT | `czkawka_core/src/common/cache.rs:34-36`; `czkawka_core/src/tools/duplicate/core.rs:862-868`; `czkawka_core/src/common/model.rs:73-91` | `CACHE_DUPLICATE_VERSION`, `CACHE_DUPLICATE_PREHASH_VERSION`, `get_duplicate_cache_file` | 算法/缓存版本号只进入缓存文件名，按 `HashType` 与 prehash 标志区分；没有 entry 内算法或版本字段；升级哈希实现需手动 bump 常量；多个缓存常量当前同为 130；旧文件留给清理流程回收 | 仅靠文件名约束；若忘记 bump 或手工重命名旧文件，旧 hash 会在新算法下被复用；旧版本缓存不会立即删除；无 schema/内容校验；所有工具共用版本号空间 | `dupes.rs:156-159` `CONTENT_FINGERPRINT_VERSION=1`，`ContentFingerprint.algorithm_version` 随每条 entry 存储；`valid_entry`(207-213) 与 `record_sample/record_full` 均校验版本；采样布局或哈希变化必须 bump；目前无磁盘持久化 | 采用 entry 内算法版本 + 显式 bump；拒绝只靠文件名/重命名；调整落盘时同时校验 schema、算法标签与内容完整性 | 源码静态核对 |

## 安全可复用 vs 高风险机制

| 机制 | Czkawka 做法 | 可复用性 | 对 MuxLayer 的处理 |
| --- | --- | --- | --- |
| 精确大小预筛 | `DirTraversal` 先按 `metadata.len()` 分组，过滤 min/max | 安全，纯元数据 | 复用；保留 MuxLayer 的设备/排除/保护过滤 |
| 头尾 4 KiB 采样 | `hash_calculation_limit`，≤8 KiB 整读 | 安全作为预筛，不单独决定删除 | 复用其“小文件整读避免重叠”思路；MuxLayer 保留头/中/尾采样与身份复核 |
| 流式全哈希 | 2 MiB 线程缓冲，BLAKE3/CRC32/XXH3 | 架构可复用；弱算法与无字节确认不可复用 | 采用有界并行 + SHA-256/BLAKE3；Stage 4 字节比较必须保留（或执行前必复核） |
| 并行与线程池 | rayon 全局池 + 独立遍历池 + `with_max_len(3)` | 可复用，但需上限与背压 | 采用显式 worker 数、固定缓冲、任务队列上限；拒绝默认全核 |
| 取消 | `AtomicBool` 在多阶段/块边界检查 | 可复用 | 采用；修正“取消仍写 cache”为默认不持久化部分结果 |
| 缓存落盘 | `.tmp` + rename、最小文件大小、按算法/版本分文件 | `tmp+rename` 可复用；校验与信任模型不可复用 | 若新增缓存：对象身份+ctime+尺寸+mtime_ns+算法版本、私有目录 0600、大小/条数上限、失败丢弃、默认 opt-in |
| 缓存校验 | path + size + 秒 mtime | 高风险 | 不采用；MuxLayer 工作区已改为 `(dev, ino_hi, ino)+size+mtime_ns+ctime_ms+algorithm_version` |
| 缓存可信度 | 用户目录、bincode/JSON、无签名、8 GiB 限制 | 高风险 | 不采用；缓存仅作预筛提示，最终字节比较/执行前重新 hash |
| 硬链接 | size 阶段按 ino/FileId 过滤，组内只留一条 | 代表+别名思路可复用；键定义有 bug | 复用代表+别名+单次计费；键必须 `(volume/dev, ino)`；接入 Windows nlink |
| 保留策略 | unstable 排序 + 多模式删除；reference 全删 | 高风险（tie 随机、删前不复核） | 保留 MuxLayer 确定性 keep + 计划/执行复核 + 隔离；只把策略作为 UI 选择并冻结进 plan |
| 删除前校验 | 无身份/内容复核 | 高风险 | 不采用；MuxLayer 已在计划/执行复核（`fileplans.rs:419-490, 1040-1135`） |
| 取消后落盘 | 停止仍保存已算 cache | 中风险 | 调整：取消时丢弃或显式标 partial，不进入可信缓存 |

## 与 MuxLayer `dupes.rs` 逐项对比

> MuxLayer 基线说明：以下 `dupes.rs` 行号对应 2027-01-02 读取时工作区（含未提交指纹缓存改动）。工作区 `dupes.rs` 已有 `ContentFingerprint`/`DupFingerprintCache`，但无持久化文件读写；`scan_duplicates` 等默认不启用 cache。

| 维度 | Czkawka | MuxLayer 当前（`crates/muxlayer-cleanup/src/dupes.rs`） | 判断 |
| --- | --- | --- | --- |
| 阶段 | size → prehash(4 KiB 头尾) → full hash；无字节比较 | size → quick fingerprint(头/中/尾 4 KiB + size) → full SHA-256 → Stage 4 逐字节比较（当前缓存命中组跳过 compare，`1020-1040`） | MuxLayer 严格得多；保留 Stage 4 或确保执行复核 |
| 哈希算法 | BLAKE3 默认，可选 CRC32/XXH3（`model.rs:73-91`） | 固定 SHA-256（`dupes.rs:643-684`） | 拒绝弱算法；BLAKE3 可评估提速但需字节确认 |
| 打开/身份 | `File::open(path)`，无身份校验 | `open_verified`（`516-542`）：`O_NOFOLLOW`、`NONBLOCK`、打开前后 identity 核对；`verify_fd_identity`（`544-559`） | MuxLayer 更安全 |
| 缓存键/校验 | path + size + 秒 mtime（`cache.rs:171-186, 229-241`） | `(dev,ino_hi,ino)` + size + mtime_ns + ctime_ms + algorithm_version（`dupes.rs:207-221`） | MuxLayer 更安全；但未持久化，需补安全落盘 |
| 算法版本 | 仅文件名常量 `130`（`cache.rs:34-36`；`core.rs:862-868`） | entry 内 `algorithm_version` + 常量 `CONTENT_FINGERPRINT_VERSION=1`（`dupes.rs:156-159, 207-213`） | MuxLayer 更安全；落盘需兼容旧 schema |
| 缓存持久化/信任 | 默认开启；用户缓存目录；bincode/JSON；8 GiB 上限；无签名 | 仅内存 `DupFingerprintCache`，无调用点/无持久化；`prune` 有界 | MuxLayer 尚无攻击面；若落盘必须按不可信输入处理 |
| 并行 | rayon 多线程（预哈希/全哈希/遍历各自池） | 串行；目录枚举另有有界 worker | Czkawka 吞吐更好；可借鉴但需限流与内存预算 |
| 内存 | 2 MiB/线程；8 GiB 反序列化；无候选上限 | 候选 500k、组 2000；4 KiB/64 KiB/2×1 MiB 缓冲；串行；快照复用 | MuxLayer 上限更明确；并行时需重算内存预算 |
| 取消 | 协作 flag；最多等一个 2 MiB 块/目录；停止后写 cache | cancel 闭包在每项/每块检查；state=cancelled；不持久化 | 采用频繁取消；拒绝停止后写缓存 |
| 硬链接 | inode-only / file_id-only，跨卷冲突，丢弃别名（`docs/TODO.md:25`） | `(dev,ino_hi,ino)` 代表+别名+`hardlink_paths`+单次计费（`1440-1474, 1094-1190`）；Windows nlink 未接入 | MuxLayer 更安全；补 Windows nlink |
| 保留/删除 | unstable tie；多删除模式；执行按路径直接删；无复核 | 推荐 keep 最早 mtime+path；计划/执行验证 keep/copy（`fileplans.rs:419-490, 1040-1135`）；隔离可恢复 | MuxLayer 更安全 |
| 组更新 | 每次重建；reference 模式自动删非 reference | 每次重建，稳定 group id；无 reference 语义；候选跨模块合并（`candidates.rs:611-660`） | 采用稳定 group key；拒绝 reference 自动全删 |
| 快照复用 | 无共享 inventory 快照，独立遍历 | `scan_duplicates_from_snapshot`/`_with_cache`（`1721-1741`）复用共享快照并仍读内容 | 方向正确；注意快照 `ctime_ms` 与缓存一致性 |

## 针对指定问题的回答

### 文件大小分组 / prehash / full hash

- `CheckingMethod::Hash` 先执行 `check_files_size`（`core.rs:258-364`）：先按 size 建组，丢弃单元素组；若 `hide_hard_links` 为真，在每组内调用 `filter_hard_links`。之后 `check_files_hash`（`core.rs:835-859`）依次进入 `prehashing` 与 `full_hashing`。
- 预哈希（`mod.rs:233-334`）对每个候选读首尾各 4 KiB；`size <= 8 KiB` 整文件一次读；`PREHASHING_BUFFER_SIZE=4096`（`mod.rs:40`）。结果按 `(size, prehash)` 分组，只有组内 ≥2 才进入 full hash；缓存项与新算项会合并后再判断（`core.rs:543-581`）。
- 全哈希（`mod.rs:336-376`）顺序读全文件，默认 BLAKE3；按 `(size, full hash)` 分组；无字节级比较。对小于 8 KiB 的文件，prehash 已整读一次，full hash 又重读一次（`docs/TODO.md` Performance 第 1 条亦指出可复用，但未实现）。
- MuxLayer 对照：`dupes.rs:561-622` 采样、`643-684` 全 SHA-256、`780-822` 字节比较；更严格，但串行。

### 哈希缓存与持久化 / 算法版本

- 缓存位置：`open_cache_folder` 使用 `ProjectDirs` 的 cache dir 或环境变量 `CZKAWKA_CACHE_PATH` / `CZKAWKA_CONFIG_PATH` 指定目录（`config_cache_path.rs:131-146, 202-210`）；文件名由 `get_duplicate_cache_file` 生成，包含 `HashType` Debug 名称、是否 prehash 及 `CACHE_DUPLICATE_VERSION` / `CACHE_DUPLICATE_PREHASH_VERSION`（`core.rs:862-868`；`cache.rs:35-36`）。
- 写入：`save_cache_to_file_generalized` 过滤 `minimum_file_size`，用 bincode（`with_limit(8 GiB)`）序列化 `Vec<DuplicateEntry>` 到 `*.tmp`，随后 `publish_cache_file` rename（`cache.rs:59-143`）；可选 JSON 双写。读取：优先二进制，失败/不存在时尝试 JSON（`cache.rs:267-325`），解析失败仅记录 warning 并返回 `None`。
- 版本失效：仅通过文件名区分。每次扫描保存时把当前候选与 `loaded_hash_map` 合并后整表重写（`core.rs:609-665`）；旧版本文件不会被自动删除，依赖 `common/cache/cleaning.rs` 的周期清理（`should_clean` 按 7 天间隔，`cleaning.rs:75-119`）。
- MuxLayer 对照：工作区 `ContentFingerprint`（`dupes.rs:168-185`）把 `algorithm_version`、样本/全 hash、对象身份、ctime 存在每条记录中；`valid_entry`（`207-221`）全量比对；`prune` 限制条目数；尚无文件 I/O，因此没有“旧版本文件误用”或“信任外部缓存”的现网风险，但也没有实测性能收益。

### 文件修改检查与缓存失效

- Czkawka 的 `get_modified_time` 只取 `duration_since(UNIX_EPOCH)` 的 `as_secs()`（`dir_traversal.rs:721-756`）。`load_cache_from_file_generalized_by_size` 的 `check_file` 仅在缓存路径出现在当前候选 map 时比较 `size` 和该秒值（`cache.rs:229-241`）；不在当前候选中的条目保留。
- `effective_delete_outdated = delete_outdated_cache && should_clean`（`cache.rs:331`）；`should_clean_cache` 默认 7 天一次（`cache.rs:46-50`；`cleaning.rs:75-119`），且只过滤 `path.exists()` 为假的条目。也就是说：同秒改写、恢复 mtime、同 path 换 inode 都能通过旧校验。
- 清理工具本身也只比较 size 与秒 mtime（`cleaning.rs:403-415`）。
- MuxLayer 工作区的 `valid_entry` 同时要求 `dev/ino_hi/ino`、`logical_size`、`mtime_ns`、`ctime_ms`、`algorithm_version` 匹配（`dupes.rs:207-221`）；样本变化时清空旧 full hash（`224-265`）；`record_full` 发现样本不一致会同步刷新样本（`267-319`）。执行/计划阶段另做完整身份与 SHA-256 复核（`fileplans.rs:419-490, 1040-1135`）。

### 多线程读取与内存控制

- 线程：`common/threads.rs:17-68` 默认 `available_parallelism()`；`set_number_of_threads` 只能设置一次全局 rayon pool（已懒创建则只警告）；目录遍历有单独 `TRAVERSAL_POOL`。分阶段使用 `into_par_iter().with_max_len(3)`（`core.rs:494-529, 714-750`）以及 size 过滤 `with_max_len(3或100)`（`core.rs:281-324`）。
- 每线程 `THREAD_BUFFER` 2 MiB（`mod.rs:41-45`），对 32 核机器即约 64 MiB 仅在哈希任务实际使用后分配；prehash 最大 8 KiB/文件；结果 BTreeMap 随候选数线性增长。没有候选总数限制。缓存反序列化上限 8 GiB（`cache.rs:43`），会一次性读入 `Vec<DuplicateEntry>`。
- MuxLayer：候选/组上限、较小缓冲、串行；并行化时应显式计算 `worker_count × buffer` 并在取消/完成时释放。

### 停止 / 取消

- 取消是协作式：`stop_flag: &Arc<AtomicBool>`，各阶段开头/每文件/每块读取后检查（`core.rs:300-329, 472-473, 504, 585-586, 689-690, 724-725`；`mod.rs:371`；`dir_traversal.rs:315, 336`）。
- `hash_calculation` 在读到块后若 stop 返回 `Ok(None)`，`full_hashing` 的 `hash_string?` 会结束当前任务并提前结束并行收集（`.while_some()`）；**停止后仍保存 cache 并展示已算结果**（`core.rs:753-763`）。停止后的结果可能只是部分组，`WorkContinueStatus` 不区分 cancelled/failed。
- 已知 CLI 问题：第二次 Ctrl+C 被忽略、信号处理器在 worker 线程启动后才注册、停止后退码为 0 或 11 而非 130（`docs/TODO.md:39`）。

### 硬链接处理

- `filter_hard_links`（`mod.rs:142-172`）：Unix 仅 `fs::metadata(path).ino()`；Windows 使用 `file_id::get_high_res_file_id` 的 `file_id`，**不包含 volume serial**。在 size 分组后过滤，每组仅保留首个路径；被过滤项完全不出现在结果中。
- 默认行为：core `hide_hard_links=false`（`tool_data.rs:78`），CLI `--allow-hard-links` 默认 false，因此 CLI 默认 `set_hide_hard_links(true)`（`czkawka_cli/src/main.rs:192` 等）；GUI `DEFAULT_HIDE_HARD_LINKS=true`（`saving_loading.rs:43`）。
- 已知 bug：`docs/TODO.md:25` 明确指出同 inode/FileId 跨卷/挂载点会被误当硬链接并丢出结果；修复键应为 `(dev, ino)` / `(volume, file_id)`。
- MuxLayer：`(dev, ino_hi, ino)` 代表路径进入候选（`dupes.rs:1440-1474`），其余路径进入 `hardlink_paths` 和 `hardlink_groups`；可回收估算排除 `nlink>1` 的副本（`1137-1148`）；不把同对象的其他路径计为独立副本。这个模型比 Czkawka 完整，但 Windows `nlink_known` 尚未接入。

### 重复保留与删除策略

- 10 种 `DeleteMethod` 定义在 `tool_data.rs:44-57`；`delete_advanced_elements_and_add_to_messages`（`deletion.rs:86-174`）按 size 或 modified_date 排序（`sort_unstable_by_key`），再按模式保留/删除；`HardLink` 用组内首个文件作为源重建硬链接（`deletion.rs:109-127, 288`）；`dry_run`、`move_to_trash` 存在（`deletion.rs:192-193`）。CLI 默认 `delete_method=NONE`（`commands.rs:1156-1165`），需要显式 `-D`。
- 风险：tie 顺序随机（`docs/TODO.md:32`）；reference 语义特殊；删除在搜索结束后立即执行，无逐项身份/内容复核；缓存污染会影响结果。
- MuxLayer：推荐 keep 规则确定（最早 mtime，再 path），计划创建与执行均校验保留副本和待清理副本；清理动作先入隔离区而非直接删除，符合“不可逆操作前复核”的方向。

### 未信任缓存风险

- Czkawka 的 cache 文件位于用户可写目录/环境变量指定目录，无签名、无 MAC、无所有权或权限检查，bincode 与 JSON 任一存在即可被解析；缓存条目直接提供 `path/hash/size/modified_date`。若攻击者或损坏进程能写入该缓存，且被缓存条目对应当前候选的 `path+size+秒 mtime`，则其 `hash` 会被直接用于形成重复组；后续用户按结果清理时，如果不在执行阶段复核，就可能动到错误文件。
- 反序列化设置 `with_limit(8 GiB)`（`cache.rs:43, 288`）只能阻止无限长度，不能阻止数 GiB 的合法结构导致高内存压力；`.tmp` 文件名可预测且目录用户可写，存在同用户预置/替换面。JSON fallback 会让篡改更简单。
- MuxLayer 当前没有磁盘指纹缓存，是最稳妥的状态。若后续将 `DupFingerprintCache` 落盘，需：对象键（volume+FileId）、ctime/mtime/size/算法版本全匹配；严格大小/条数上限；私有目录与 0600 权限；反序列化失败/版本不符即丢弃；缓存只作预筛，最终必须依靠全哈希/字节比较或执行前复核；不得把“缓存命中”直接变成“可删除”。

## 验证与未验证

- **已确认（源码级）**：固定提交 `a228f11` 下上述文件、函数、常量与行号逐项核对；MuxLayer 对照限于 `crates/muxlayer-cleanup/src/dupes.rs`、`candidates.rs`、`accounting.rs`、`large.rs`、`inventory/windows.rs` 与 `src-tauri/src/cleanup/fileplans.rs`、`smart_api.rs`。
- **仓库测试线索（未执行）**：`czkawka_core/src/tools/duplicate/tests.rs:18-199`、`mod.rs:410-616`（硬链接过滤、hash 计算、prehash 尾读/重叠）、`common/cache.rs:587-882`、`common/cache/cleaning.rs:494-829`、`tests/TestAction` 对应逻辑未运行。
- **未验证**：未在 macOS/Linux/Windows 上执行 Czkawka 或 MuxLayer 构建/测试；未测量 rayon 并行吞吐、内存峰值与取消延迟；MuxLayer 工作区 `dupes.rs` 存在未提交并发修改，表中工作区行号可能在后续编辑后偏移，落地前需重新核对。
