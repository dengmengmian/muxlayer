# 未分类空间 Top100 与规则缺口

说明：路径启发式分类，Top100 完整结果在 `evidence/coverage-{develop,home,internal}.json` 的 `top100.unclassifiedExclusive`（互斥归并）与 `unclassifiedRawDirectories`（原始目录），以及 `files`/`level1Directories`/`deepDirectories`/`projects`。互斥 Top 将未分类子树归并到最上层未分类祖先，避免父子重复排名误导；原始 Top 保留单目录直接/子树视图。

| 数据集 | 未分类总直接分配 | 互斥 Top 数 | Top 5（互斥） |
|---|---:|---:|---|
| 开发目录 | 2,426,032,128B（2.26GiB） | 9 | `$HOME/Develop/app/go` 1.98GB；`mimoooo` 113MB；`CodeLeveler-r5-1-final` 107MB；`other` 76MB；`ios` 61MB |
| HOME | 39,144,124,416B（36.46GiB） | 97 | `$HOME/Library` 22.56GB；`.rustup` 5.69GB；`Develop` 2.56GB；`.atomcode` 1.37GB；`.leveler` 1.09GB |
| 内部盘 `/` | 29,659,590,656B（27.62GiB） | 9 | `/Users` 22.11GB；`/private` 5.17GB；`/usr` 1.13GB；`/Library` 1.11GB；`/opt` 129MB |

规则缺口与 Batch B 输入：coverage 仅只读分类，未将任何未分类资产变成可执行清理规则；可清理/保护资格未评估（unknown）。`FULL_DISK_COVERAGE/REVERSE_COVERAGE_RECONCILIATION` 仍为 PARTIAL，`UNCLASSIFIED_SPACE_ANALYSIS/UNCLASSIFIED_TOP100` 已完成只读清单输出。

未完成项：10 类 Top100 中目前完整生成一级目录/深层目录/文件/未分类/项目（生态）清单；未单独生成"未识别开发资产/未识别应用数据/最大缓存目录/已识别但不可清理/受保护资产/最大重复内容组"专用 Top100（需 Batch B 资产规则与重复组/保护结果联动），不虚报已覆盖。
