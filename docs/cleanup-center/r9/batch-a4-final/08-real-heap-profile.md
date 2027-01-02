# F2.4 真实堆/内存归因

## 状态：NOT_EXECUTED（未执行真实 heap profile）
本轮未运行 Instruments/xctrace/vmmap/heap Rust 分配统计或诊断构建的内存归因，因此不能给出 DiskScanSnapshot、SharedScanSnapshot、DeveloperSnapshot、SQLite page cache、HashMap/PathBuf、GlobalCandidateSet/CandidatePlanHint、serde IPC 中间结构、Frontend Store 等对象的精确内存占比。

## 已测 RSS（Release，同一临时 appdata 新建）
| 场景 | 峰值 RSS |
|---|---:|
| 开发目录首扫 | 335,072 KiB ≈ 327.2 MiB |
| HOME 首扫 | 766,288 KiB ≈ 748.3 MiB |
| 内部盘首扫 | 1,172,672 KiB ≈ 1,145.2 MiB |
| HOME 自然复扫 | 1,011,648 KiB ≈ 987.9 MiB |
| 内部盘自然复扫 | 1,526,144 KiB ≈ 1,490.4 MiB |
| controlled fixture 首扫 | 66,304 KiB ≈ 64.8 MiB |

## 已知结构风险（未量化）
- `derive_inventory_views` 仍同时构造完整 `DiskScanSnapshot` 与 `SharedScanSnapshot`，且 `SharedScanSnapshot` 保存在 `CleanupShared.scan_snapshot` 中；内部盘首扫 RSS 仍超 1 GiB。
- `LargeScanCache`、`Dupes` 结果、Developer `ScanSnapshot`、Smart 结果各自保留完整业务对象；自然复扫时旧/新结果与 SQLite 读事务并存，RSS 更高。
- `CandidatePlanHint.dev_candidate` 会持有单个 DevCandidate 副本，未做对象级计量；尚未证明不是大快照复制来源。
