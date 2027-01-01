# R9 Batch A.1.1 Final — 问题台账与独立复审记录

日期：2027-01-01　分支：`cleanup-engine-r9`　基线：`e507c76`

## 1. 继承问题最终状态

| ID | 原问题 | 本轮处理 | 最终状态 |
|---|---|---|---|
| R9-037 | 旧业务扫描任务仍独立执行 | 统一协调器驱动五模块；单模块命令先调用 `prepare_shared_inventory` 再启动模块；Disk/Large/Dupes 由派生视图/共享快照驱动 | CLOSED（生产入口；旧函数保留作测试/历史参考） |
| R9-004 | 多遍基础目录扫描 | 一次索引枚举；派生 Disk/Large/Dupes、Developer、Smart、Ecosystem 共享 `IndexInventorySource`；受控测试目录枚举=0；真实扫描 inventory 唯一枚举（倍率 1.0001～1.0039） | CLOSED（基础扫描部分） |
| R9-006 | Developer 重复发现和 sizing | Marker CTE 发现项目（剪枝依赖/构建树）；项目 sizing 改为一次 SQL 线性遍历；不再 WalkDir | CLOSED |
| R9-007 | 统一协调器仍驱动独立扫描 | 五模块均消费共享 Inventory；旧 `scan_smart_cancellable` 仅包装 FS 源供兼容/单元测试 | CLOSED |
| R9-013 | 跨模块文件计量不统一 | 128-bit 对象身份 + 卷身份；Disk/Large/Dupes/Snap 统一使用；跨 scope 硬链接全局只计一次；Smart/Developer 使用同索引事实 | PARTIAL（文件身份/去重统一；跨模块候选物理合并仍留 A.1.2） |
| R9-029 | Smart 独立重复遍历 | 全部 13 条规则改为 InventorySource（含 app logs/files、temp、browser、installers、leftovers、trash info）；锁保护与默认选择不变 | CLOSED |
| R9-059 | 后台索引更新后复用旧业务结果 | watcher 更新后 bump generation、清共享快照、mark_dev_stale；explicit refresh/reset 同样失效；E2E 验证 | CLOSED |
| R9-060 | 缓存与索引版本绑定不完整 | 共享快照保存 `InventoryVersion` 并在复用前校验；DiskCache 保存并校验版本；Dev/Smart 绑定 scope 指纹 | CLOSED |
| R9-061 | 前端事件消费 | 既有 `cleanupIndexUpdated` 订阅保留；全量前端测试 82/1143 通过 | VERIFIED |
| R9-062 | 访问统计无法证明一次扫描 | `access` 统计覆盖生产路径；100k/HOME/开发目录/整盘实测；受控测试证明派生阶段 0 枚举 | PASS |
| R9-065 | 开发扫描性能退化 | 修复 IndexInventorySource 递归 CTE 查询计划（`CROSS JOIN` 强制覆盖索引）；真实开发目录 index 9.3s、dev 模块 9.9s；子进程仍 571 | PARTIAL（时延显著下降；外部子进程目标 <200 未达） |
| R9-067 | 业务缓存范围一致性 | dev/smart/disk/large/dupes 全部绑定 resolved scope；single-flight 同范围复用 | CLOSED |
| R9-068 | 派生读取缺少跨查询一致性事务 | `derive_views` 在单个 deferred read transaction 中读取；`IndexInventorySource` 持有固定读事务；测试验证写入发布后旧读不变 | CLOSED |
| R9-069 | Windows 128-bit 身份截断 | `identity_hi/identity_lo` 全链路读取；SnapDir/SnapFile/FileIdentity/ScanIdentity/LargeFile 保留高位；索引 symlink 对象保存完整身份 | CLOSED（公共层；Windows 真机 BLOCKED） |
| R9-070 | 文件身份有符号转换归零 | 去掉 `.max(0) as u64`，按位 `as u64` 往返；覆盖 `0x8000...`/`0xFFFF...` 测试 | CLOSED |
| R9-071 | 派生结果可能使用错误 generation 发布 | 捕获实际输入版本并在发布前校验；`prepare` 使用 CAS（prospective generation）；校验失败不发布 | CLOSED |
| R9-072 | 跨 Scope 硬链接重复计量 | 全局 key `(volume_id, hi, lo)`；多路径保留、物理字节/计数一次；多 scope 测试 | CLOSED |
| R9-073 | 单模块命令绕过统一扫描 | `cleanup_scan_start` / smart / disk / large / dupes 命令全部先准备共享 Inventory；E2E 单模块入口测试 | CLOSED |
| R9-074 | 实际 Index generations 未用于结果校验 | `InventoryVersion` 记录每个 scope 的 generation/storage_key/volume/root/coverage；`verify_inventory_version` 在发布与缓存复用处校验 | CLOSED |

## 2. 本轮新增缺陷（R9-075 起）

| ID | 严重度 | 问题 | 根因与修复 | 状态 |
|---|---|---|---|---|
| R9-075 | 高 | 索引派生 TreeSnapshot 执行删除时必报 DIR_CHANGED（目录/symlink 的 size/blocks 与实时不符） | tree_unix `identity_matches_entry` 对非普通文件只比 kind/dev/ino/mtime；索引写入 symlink 元数据对象(kind=2)；`delete_tree` 回归测试通过 | FIXED |
| R9-076 | 高 | 新索引读查询未区分“不在 scope”与“缺失”，Smart/全局缓存/残留检测静默丢规则 | `summary` 返回 `out_of_scope` / `not_found_in_inventory` / `inventory_partial`；Smart 绑定索引全部活跃 scope；temp/log/cache/browser 缺失产生 warning；orphan 仅对 out_of_scope 保持不确定 | FIXED（自定义 scope 未索引的全局缓存仍有 out_of_scope 语义，见残留） |
| R9-077 | 高 | Go 只读探针写入 `$HOME/Library/Application Support/go/telemetry`，污染真实 HOME 并触发 watcher 事件 | Go 探针改用隔离临时 HOME + 显式 GOCACHE/GOMODCACHE/GOPATH/GOENV；真实 HOME 基准不再产生该目录事件 | FIXED |
| R9-078 | 中 | 局部 coverage（permission_denied）未传入业务模块，可能将不完整范围标为可清理 | `IndexInventorySource` 读取 active generation coverage；partial scope 的 summary/list 返回不可访问、asset_tree 返回 `inventory_partial`、开发者 sizing 记录错误 → 模块 incomplete/partial | FIXED |
| R9-079 | 中 | 递归 CTE 被 SQLite 选为 `SCAN d USING INDEX(scope)`，真实开发目录 discovery 达 141s | 递归子树改为 `FROM sub CROSS JOIN index_directories d`，强制 `(scope_fingerprint,parent_id)` 覆盖索引；真实开发目录 discovery 72ms | FIXED |
| R9-080 | 中 | refresh 取消/版本变化时旧快照已被清空；错误码字符串不匹配 | `prepare` 先 derive 校验，成功后 CAS bump 并原子替换；失败/取消保留旧快照；统一 `INVENTORY_VERSION_CHANGED` | FIXED |
| R9-081 | 中 | DiskCache 未绑定 inventory version；派生校验与安装非原子 | DiskCache 保存 `InventoryVersion`，`disk_state` 校验失败标 stale；prepare 校验+安装窗口缩小；协调器 TOCTOU 仍存在 | PARTIAL |
| R9-082 | 中 | Marker 查询把目录/符号链接名为 Cargo.toml/.git 误判为项目；rustmod 把 out_of_scope 当缺失 | 查询限定 kind IN (0,1)；scan 过滤目录 marker（.git 除外）；rustmod 仅将 not_found 视为未构建 | FIXED |
| R9-083 | 低 | Temp 目录年龄误用聚合最新后代时间作为目录自身 mtime | list_dir 目录 entry mtime 使用目录自身 mtime，summary 仍保留最新内容时间 | FIXED |
| R9-084 | 低 | Apps 残留视图/计划仍直接 `scan_leftovers` | 索引存在时改用 `scan_leftovers_with_source` | FIXED |
| R9-085 | 低 | 开发扫描缺少索引时静默回退 FS walk | `dev_inventory_source` 无索引返回 `INVENTORY_NOT_READY`；start_scan 预检失败；run_scan 失败状态 | FIXED |

## 3. 独立复审（子代理，针对集成后工作树）

结论：**无 P0；2 个 P1、5 个 P2**。

| 复审项 | 发现 | 处理 |
|---|---|---|
| P1 #1 TreeSnapshot 删除校验 | 已修复（见 R9-075），新增 symlink+delete_tree 测试 | CLOSED |
| P1 #2 未绑定 scope 路径静默丢失 | 已修复主干（R9-076）：out_of_scope 可区分、多 scope 绑定、warning；自定义 scope 下 home 未索引时仍需用户理解范围 | 主干 CLOSED，范围语义保留为已知限制 |
| P2 #3 Developer 性能热点 | Marker CTE 已剪枝依赖树；递归 CTE 查询计划已修复；size_projects 仍整 scope 单扫描（实测 1.4s）、asset_tree 仍逐条父链 | PARTIAL（时延已满足≤15s 分析目标；进一步优化留 A.1.2） |
| P2 #4 发布 TOCTOU/磁盘版本 | DiskCache 版本校验 + prepare CAS；协调器版本校验到安装之间仍非同一互斥段 | PARTIAL |
| P2 #5 refresh 失败清旧快照 | 已修复（R9-080） | CLOSED |
| P2 #6 Marker 类型与 rustmod | 已修复（R9-082） | CLOSED |
| P2 #7 残留独立枚举/coverage/mtime/版本字段 | Apps leftovers、manager fallback、coverage partial、temp mtime 已修复；`InventoryVersion.protection/config_revision` 仍为 0（仅占位，未纳入发布校验）；显式 refresh 后旧模块缓存依赖 generation bump | PARTIAL |

## 4. 当前已知残留

1. 外部子进程仍 571（开发目录）/643（HOME），未达 <200；主要来自数百项目的 Git/Cargo 必要探针，未做批量共享。
2. 真实 HOME 索引 61.2s、完整统一扫描 88.7s，未达 ≤35s/≤60s；真实整盘结果见基准证据。
3. 协调器“校验→安装”仍非同一临界区（P2）。
4. `InventoryVersion` 的 protection/configuration revision 未填充。
5. Windows 真机运行与 `muxlayer-index` Windows 交叉编译 BLOCKED（本机缺 MSVC SDK）；`muxlayer-cleanup` Windows 交叉编译 PASS。
6. 跨模块候选（Developer 与 Smart 同一目录）尚未合并为单一物理归属（A.1.2）。
