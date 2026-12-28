# 许可证审计（License Audit）

> 方法：主 Agent 直接读取各仓库实际 `LICENSE*` 原文（非 README 声明）；风险判断为工程合规分析，**不构成法律意见**；存疑处标注「待法务确认」。审计日期 2026-12-28，commit 见 `research/source-evidence-index.md`。

## 1. 总矩阵（R0 规格第二十六节要求列）

| 项目 | 实际许可证（原文证据） | 商业使用 | 直接依赖 | 源码复用（复制进闭源产品） | 修改分发 | 声明要求 | 风险 | 推荐方式 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 腾讯 lemon-cleaner | 主模块 GPLv3（`LICENSE.txt:1-5`）；LemonDaemon GPLv2（`LICENSE_LemonCleaner_LemonDaemon.txt:1-5`）；**localPod 15 个模块 LICENSE/podspec 为 MIT（`localPod/LemonUninstaller/LICENSE:1-6`、`podspec:26`），与根 LICENSE 冲突**；Pods 第三方 MIT/BSD 等（另有 FakeSMC 非商用） | GPL 模块：可商用但义务重；localPod 声明冲突 | ❌（GPL 传染；localPod 冲突不可依赖） | ❌（GPLv3 要求整体 GPL；localPod 冲突待法务亦不建议） | 分发修改版需按 GPL 开源对应部分（v3/v2 义务不同，混用需法律分析） | GPL 版权/许可/源码获取声明；冲突状态下无法确定 | **高**（GPL + 许可声明自相矛盾 + 无明确文件头） | **只作行为/思路参考，不复制任何代码/规则 XML/资源/文案**；`REFERENCE_ONLY` |
| Pearcleaner | **Apache-2.0 + Commons Clause v1.0**（`LICENSE.md:1-13`）："License does not grant to you the right to Sell the Software"；README 自称 source-available/fair-code；另 `CodesignCheck.swift` 标 "All rights reserved" 无授权文本；第三方依赖许可未随仓库提供 | 非 OSI 开源；Commons Clause 限制「Sell」——收费/对价且价值主要来自该软件功能的产品/服务（模糊边界见 §2） | ❌ | ❌（复制进闭源/商业 MuxLayer 需法务正面结论） | 分发修改版须保留版权/许可/Commons Clause 声明；若涉及「Sell」需法务判断 | Apache 声明 + Commons Clause 声明；`CodesignCheck.swift` 无授权 | **高**（非 OSI + 禁止出售条款 + 无授权文件） | **仅参考交互/证据模型；不复制代码、Swift 源码、图标资源、文案**；`REFERENCE_ONLY` / 代码 `REJECT` |
| Mole | **GPL-3.0-only**（`LICENSE` 全文 GPLv3；`package.nix:78`；插件同；`TRADEMARK.md` 商标限制） | 可商用，但分发衍生作品须整体 GPL-3.0 开源 | ❌（静态/动态链接均传染；捆绑其 Go 二进制亦构成分发） | ❌ | 修改/分发须按 GPL-3.0 提供源码/声明 | 版权/许可/修改说明/源码获取 | **高**（GPLv3 + 商标） | **仅参考设计（删除漏斗/保护模型/purge 规则语义）；规则与代码独立重写**；`REFERENCE_ONLY`；如让用户自行安装外部调用仅为可选交互（R0 不采用） |
| Agentdisk | **MIT OR Apache-2.0 双许可**（`LICENSE:1-21`、`LICENSE-APACHE:1-190`，用户任选） | ✅ 允许（任选 MIT 或 Apache 路径） | ✅ 许可允许（技术上暂不推荐，见 `research/agentdisk.md`） | ✅ 允许（MIT：保留版权许可声明；Apache：另需变更声明/NOTICE 检查——无 NOTICE） | 允许；保留声明 | MIT 版权+许可文本；或 Apache 许可文本+变更说明 | 低（许可层面）；零依赖 | 许可上可复用；**工程决策：R0 不直接依赖，独立实现；若未来 fork 保留 `Copyright (c) 2026 laaielichter` 与 MIT 声明** |
| cargo-sweep | **MIT**（`LICENSE:1-21`，Copyright 2018 Viktor Holmgren；`Cargo.toml:8`） | ✅ | ✅ 允许（技术上无 lib target，不采用） | ✅ 允许（保留版权+许可声明） | 允许，保留声明 | MIT 版权+许可文本 | 低 | 借鉴思路/少量代码片段需保留 MIT 声明；主方案自研 |
| Worktrunk | **MIT OR Apache-2.0**（`LICENSE-MIT:1-21` Copyright 2025 Maximilian Roos；`LICENSE-APACHE:1-190`；无 NOTICE） | ✅ | ✅ 允许（技术上不采用 CLI/库） | ✅ 允许 | 允许，保留声明 | MIT 版权+许可；或 Apache 文本+变更说明 | 低 | 算法思路借鉴并**独立实现**（更干净）；如直接复制代码段须保留 MIT/Apache 声明 |
| Kondo | **MIT**（`LICENSE:1-20`，Copyright 2020 Trent Billington） | ✅ | ✅ 允许（技术上不采用 kondo-lib） | ✅ 允许（需声明） | 允许，保留声明 | MIT 版权+许可文本 | 低 | 规则表思路参考；不复制代码（Kondo 规则/实现不可直接移用） |

## 2. 关键逐项说明

### 2.1 Tencent lemon-cleaner（GPL 范围与冲突）
- `LICENSE.txt:1-5`: "The files in modules Lemon Monitor and Lemon Cleaner is licensed under the GNU General Public License, version 3 except for the third-party components listed below." → 主 App/framework/Monitor = GPLv3。
- `LICENSE_LemonCleaner_LemonDaemon.txt:1-5`: "The files in LemonDaemon module is licensed under the GNU General Public License, version 2..." → Daemon = GPLv2（GPLv2-only？文本为 GPLv2 terms；与 GPLv3 文件组合有兼容性问题需法务）。
- `localPod/*/LICENSE`（如 `localPod/LemonUninstaller/LICENSE:1-6`）为 MIT 文本，podspec 写 `license = { :type => 'MIT', :file => 'LICENSE' }`；而根 `LemonClener/LICENSE.txt` 又称 Lemon Cleaner 整体 GPLv3 → **声明冲突**；此外源文件无 GPL 头。即便按 MIT 解读，存在根声明冲突也不应复制（待法务）。
- 第三方 Pods：`Podfile:4,30-31,82-93` 与 `Pools` 中 4 个 pod 为 MIT；`LICENSE.txt` 另列 BSD/MIT/MPL 以及 FakeSMC 非商用条款 → 不得复制这些资源。
- MuxLayer 根许可为 MIT（`LICENSE`），并入 GPL 模块将要求整体按 GPL 发布 → 与产品闭源/商业分发冲突；**REJECT 复制任何代码**。

### 2.2 Pearcleaner（Commons Clause 的边界）
- `LICENSE.md:1-13` 原文：授予权利**不包含** "the right to Sell the Software"；"Sell" 定义涵盖为第三方提供收费/对价的产品或服务且价值全部或实质来自 Software 功能。
- Commons Clause 叠加在 Apache 2.0 上：**不是 OSI 认可的开源许可**。如果 MuxLayer 是免费/开源分发，风险较低；若未来商业分发且清理功能被主张「实质来自 Pearcleaner 功能」的争议点，需法律判断。工程上**按最保守处理：不复制**。Commons Clause 本身不禁止私人使用/修改（但源码复用进另一产品再分发存在风险）。
- `CodesignCheck.swift` 嵌入了 Erik Berglund 的 "All rights reserved" 代码且仓库内无授权文本 → 第三方依赖许可不全 → 证明不能整仓复用。
- 图标/资源/png 不在任何开放许可声明内 → 不复制。

### 2.3 Mole
- GPL-3.0-only（全文 LICENSE；`package.nix:78` 明示 `license = lib.licenses.gpl3Only`）。商标 `TRADEMARK.md` 限制使用 "Mole" 名称/标识。
- 任何直接复用（包括复制 shell 函数/规则清单）都触发 GPL；MuxLayer 仅参考**设计行为**并独立实现，不复制文字规则/代码。是否把「在用户已安装 Mole 时调用其 CLI」作为可选集成：R0 决策 **不采用**（不仅因 GPL 分发风险，也因 Mole 需要 sudo/TTY、与本产品无 root 边界冲突）。

### 2.4 Agentdisk / cargo-sweep / Worktrunk / Kondo（MIT / Apache）
- 宽松许可允许商用/闭源/修改，但保留版权与许可声明（MIT）或 Apache 条款（NOTICE/变更声明）。我们选择「参考思路 + 独立实现」，不复制源文件，因此不触发分发义务；在文档中致谢（Kondo 规则思路、Worktrunk 集成判定思想、cargo-sweep 指纹字段解析经验）。
- 如未来确实复制 MIT 代码片段：在 `src-tauri`/`crates/muxlayer-cleanup` 增加 `THIRD_PARTY_NOTICES.md` 条目（项目名、Copyright、MIT 全文链接/文本、文件列表）。
- 依赖库许可证（`compliance/dependency-evaluation.md`）与 root `deny.toml` 白名单：walkdir（Unlicense/MIT）、rustix（Apache-2.0 OR MIT 等）、plist（MIT）、toml（MIT/Apache）、blake3（CC0/Apache-2.0）均在宽松范围；无 GPL/LGPL/AGPL（R1 提交前需用 `cargo deny check` 实测新依赖图，R0 未运行 cargo deny（避免修改锁文件/网络），列 R1 门禁）。

## 3. 对 MuxLayer 自身授权的影响

- MuxLayer 仓库根 `LICENSE` = MIT；根 workspace 的 MeshVia 迁移组件在 Cargo.toml 注释中标 UNLICENSED（既有事实，R0 不改）。新增 `crates/muxlayer-cleanup` 为**原创私有代码**（R0.1 D8：`publish = false`、`license = "UNLICENSED"`，与根 workspace 既有字段约束一致；**不继承/不声明 MIT**、不添加 MIT license-file）；**不修改任何现有 crate 许可或仓库根 LICENSE**；合法复用依赖保留原始许可证与版权声明（`THIRD_PARTY_NOTICES.md` 仅在复制 MIT/Apache 代码片段时添加）；R0.1 不修改正式 Cargo.toml。
- 不将任何七个项目源码/规则/资源复制进 MuxLayer 仓库；临时克隆在 R0 收尾已删除。
- 三处需法务确认：① Lemon localPod 声明冲突的解读（不影响我们的「不复制」结论）；② Pearcleaner Commons Clause 对「学习功能后独立实现」的边界（功能/思想不受版权保护，但需避免抄码/抄文案/抄资源）；③ 未来若 fork Agentdisk 时 Apache/MIT 声明的具体摆放。

## 4. 工程复用边界（最终）

1. **GPL/Commons Clause 项目（Lemon/Pearcleaner/Mole）**：零代码复用、零规则数据复制、零资源/文案复制；仅阅读行为后写独立规格与测试。
2. **MIT/Apache 项目（Agentdisk/cargo-sweep/Worktrunk/Kondo）**：不直接依赖（技术上不合适）；思路借鉴 + 独立实现；如未来复制代码片段，先登记 `THIRD_PARTY_NOTICES` 并保留版权声明。
3. **依赖**：只新增宽松许可、已在锁文件中的 crate；`cargo deny check` 纳入 R1 门禁。
4. **规则/测试数据**：全部自行编写；禁止把外部规则文件（XML/appfiles/TOML）翻译改写为「规避许可」；规则语义独立设计（见 `rule-engine.md`）。