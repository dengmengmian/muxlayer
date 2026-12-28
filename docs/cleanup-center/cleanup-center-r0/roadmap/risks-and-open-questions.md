# 风险与开放问题（R0.1）

> R0 原 12 项待确认决策（D1–D12）已在 R0.1 全部收敛；本文件不再保留它们为「待确认」。权威记录见 `docs/dev/cleanup-center-r0-1/decisions.md`。

## 1. 已收敛的 12 项决策（摘要）

| 编号 | 决策 | 结果 |
| --- | --- | --- |
| D1 | 独立一级入口「清理中心 / Cleanup Center」 | ACCEPTED |
| D2 | Rust 清理前移至 R1 并扩展为多根/多项目/Worktree 只读/增量清理 | ACCEPTED_AND_EXPANDED |
| D3 | 确认归属/可再生/全条件的 A 类确认后直接删除；A 只是推荐资格不是绕过 | CONDITIONAL_ACCEPTED |
| D4 | 第一版不清理 AI Agent 会话/记忆/配置/凭据（永久优先保护） | ACCEPTED |
| D5 | 启动项管理后置 R6，第一版不暴露入口 | ACCEPTED |
| D6 | 暂缓 Cleanup MCP，不允许 Agent 直接清理 | ACCEPTED |
| D7 | 最小系统权限：无 root/无管理员 GUI/无常驻特权服务/无 Helper/不强制 FDA/不改系统 | ACCEPTED |
| D8 | 新 Cleanup 核心模块保持私有授权（不继承 MIT）；不改根/MeshVia 许可；`publish=false` + `license="UNLICENSED"` | REVISED |
| D9 | 深度卸载默认不勾选个人数据/偏好/容器/Group Containers/账户/凭据/不确定 | ACCEPTED |
| D10 | 未实现功能不向用户暴露；R0.1 提供完整与 R1 两套原型状态 | ACCEPTED |
| D11 | 平台层可按需使用最小 FFI（如 getattrlist），核心保持安全 Rust，R1 不默认要求 | CONDITIONAL_ACCEPTED |
| D12 | 大文件/Downloads 保守处理：大小/旧/位置/扩展名/同名副本/长期未开均不能单独作为删除依据 | ACCEPTED |

## 2. 尚未解决的工程风险 / 前置验证（未决事项，不是产品决策）

| # | 风险 | 影响 | 处理阶段 | 验证/缓解 |
| --- | --- | --- | --- | --- |
| O1 | Cargo 锁在不同 Cargo 版本/子命令/自定义 build-dir 的行为未验证；旧版无 `.cargo-lock`；非 Cargo 构建（rustc/build.rs）不可检测 | R1 互斥承诺边界 | R1 前置 T1；失败则缩小范围/阻止 `Unknown` | 真实临时 Cargo 工程构建期间 flock 实测；未验证则保守阻止 |
| O2 | `incremental/<unit>` 真实内部布局（不同 rustc 版本）与未知文件/符号链接判定 | R1 清理候选安全 | R1 T2/T3 | 构建真实项目遍历产物；白名单 + 未知保留；失败则不开放清理 |
| O3 | 持锁删除与 `cargo build` 并发互斥、TOCTOU 目录替换/文件替换 | 数据安全 | R1 T3/T5 | 集成测试注入 rename/替换 + 并发构建；失败停止并重评审 |
| O4 | Cargo 旧版本/自定义 `build-dir` 字段缺失/共享 target 识别 | 发现准确性 | R1 T4 | 临时项目 + 旧版本对照；字段缺失回退 Unknown |
| O5 | Worktree 合并证据仅内容等价（squash/patch-id/tree/merge-tree）无法证明提交祖先关系 | 误删风险 | 已按 R0.1 降为「疑似」；R2 移除仅允许明确祖先关系 | 真实 Git 负控；R2 另测 |
| O6 | Worktree hooks/`.config/wt.toml`/Git hooks 未完全验证隔离（R0 研究提示 hooksPath 风险） | R2 移除安全 | R2 前置验证 | 真实仓库 hooks 注入负控；移除时 `core.hooksPath=/dev/null` 与不使用项目 hooks 验证 |
| O7 | 外部 Agent 活动不可观察（Cursor 等）；MuxLayer 会话仅覆盖自有 Agent | 状态误判 | R2 之前保持展示「无法确认」+强提示；第一版不移除 | 不声称空闲；确认弹窗强提示 |
| O8 | TCC（FDA/隐私目录）、容器元数据、`getattrlist` clone-id 等系统行为未在真实受限环境全部实测 | 应用卸载/重复文件/统计准确度 | R3/R5 前置验证；R1 不依赖 | 权限不足诚实展示；如需 FFI 按 D11 最小 unsafe + 测试 |
| O9 | 应用关联文件归属证据（名称启发式/共享容器/同 Team ID）误判风险 | R3 误删个人数据 | R3 用独立测试 App Bundle + 负控；默认不勾选不确定 | 真实可丢弃测试应用验收 |
| O10 | APFS 克隆/快照/硬链接共享空间无法精确统计 | 空间数字诚实性 | 全阶段 | 明确「估算/实际释放可能更少」；硬链接去重；clone-id 后续评估 |
| O11 | 大规模真实目录（1M 文件/大量 Worktree/大型 node_modules/pnpm 硬链接）性能未测 | 性能 | R1 小规模合成验证；R2+ 按需测量 | 流式/并发可取消；原型 500 项目/300 应用/100 Worktree 数据验证 UI 规模 |
| O12 | 真实 macOS TCC/FDA/权限撤销/外置卷/卸载残留环境差异 | 用户体验/能力边界 | R3/R4 | 仅普通用户权限；无法访问展示为「—」并说明 |
| O13 | 法务待确认：① Lemon localPod 许可声明冲突（不影响不复制结论）；② Pearcleaner Commons Clause 对独立实现边界；③ 未来 fork 声明 | 合规 | R1 前如需复用再咨询法务；当前全部独立实现 | 不复制受限制代码/文案/资源；见 `compliance/license-audit.md` |
| O14 | `rustix`/`objc2 NSOpenPanel`/Tauri 命令类型在 R1 编译验证 | 工程 | R1 T0 | 编译 + `cargo tree --locked` + 测试 |
| O15 | R1 原型已做真实浏览器验收，但正式产品 WKWebView/WebKit 兼容未验证 | 前端兼容 | R1 实施时验证 | R0.1 WebKit 二进制不可用仅 Chromium 验收，不外推（见 `validation/browser-environment.md`） |

## 3. 明确延后（不再作为 R0.1 决策问题）

- 启动项修改/禁用/移除方式（R6 评估）。
- Cleanup MCP 只读扫描/建议（暂缓，未来独立评估）。
- 分支删除（第一版不做；R2 之后独立评估）。
- 隔离区自动清除默认策略（默认永不；R4/正式实施再定）。
- Node/Go/Python/Xcode/Docker 等生态深层清理（R2+ 按价值排序）。
- 启动项/系统扩展深度管理（R6）。