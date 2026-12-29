# Independent Review (Final) & Low Findings

独立只读 Subagent 审计最终候选 diff（`6b1316a..c3f85d8`）并抽查 cleanup core 安全边界、前端空间文案；结论 **无 Critical / High / Medium**。历史已接受边界（revalidate→git remove TOCTOU、cherry failure 保守归类、AX 焦点恢复不可观测）不重复计入。

| ID | 级别 | 位置 | 触发/影响 | 处置 |
|---|---|---|---|---|
| L-1 | Low | `crates/muxlayer-cleanup/src/worktree.rs:77-97` | `.git`/commondir 为 >4KB 巨型普通文件时先整读再判断长度，可能内存尖峰（恶意仓库）；只读探针 | 记录为保守/后续维护项；不改动已验收候选 |
| L-2 | Low | `crates/muxlayer-cleanup/src/worktree_remove.rs:1202-1254` | prune 前后 `for-each-ref` 均失败时 `None==None` 可能误报分支校验 verified；分支本身不被 prune 删除 | 记录为校验 fail-open Low，后续维护修复 |
| L-3 | Low | `crates/muxlayer-cleanup/src/rustunits.rs:1589-1620` | 同 crate loose CGU 组单个条目命中保护时 `let _ = blocked`；该条目本身仍被保留/计入 protected，仅同组其他对象仍可按证据清理 | 语义保守程度低于指纹整单元原子，记录维护项 |
| L-4 | Low(展示) | `src/lib/cleanupFormat.ts:3-8`、`rustunits.rs:95`、`PlanDialog.tsx` | `formatBytes` 用 1024 换算但标签写 KB/MB/GB/TB（实为 KiB/MiB/GiB/TiB）；后端 `human_bytes` 用 KiB 标签；另资产行未单独显示 planned shared hint | 展示约定问题；本轮正式文档统一说明 UI 标签为二进制 1024 口径并校正字节/GiB；不改动 36 场景已验收二进制 |

审计增量 diff 核对：`crates/muxlayer-cleanup/` 零改动；`network.rs` `!is_some_and(|r| !r.is_empty())` → `is_none_or(|r| r.is_empty())` 数学等价；`service_flow.rs` 仅为测试构造/读取返回值处理，`cargo test -p muxlayer-network --test service_flow` 47 passed/5 ignored。最终结论：无阻塞，符合收口条件。
