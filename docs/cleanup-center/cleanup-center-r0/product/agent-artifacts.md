# AI Coding Agent 遗留分析（Agent Artifacts）

> 依据：`research/agentdisk.md`（adapter 清单/heuristics 局限/进程检查平台差异）、`architecture/existing-muxlayer-audit.md`（`session_host` 已有 Claude/Codex/CodeLeveler 扫描）、`product/git-worktree-cleanup.md`。阶段：R2 仅只读提示；**第一版（含 R1）永久优先保护且不清理任何 Agent 会话/记忆/配置/凭据数据（D4）**；Cleanup MCP 暂缓（D6），本轮与 R1 不建设。

## 1. 第一性原则

- Agent 数据目录里混有：会话历史、项目记忆、指令文件（CLAUDE.md/AGENTS.md）、Skills、MCP 配置、provider 配置、登录凭据、API Key、Checkpoint 中未保存的工作、验收报告/原始证据。**绝大多数不可再生**，误删损失远大于几 GB 空间。
- 「任务是否已结束」不能由文件路径、目录名、创建者标签（例如目录里含 claude/codex 名）、创建时间或「模型说完成了」推断（规格 12.5 明确禁止）。唯一可信的活跃证据是**我们自己的 Agent Gateway/session_host 持有的会话状态**，且它只覆盖 MuxLayer 管理的会话；外部 Agent（Cursor、独立终端里的 claude/codex 等）**无法观察** → 如实标「未知」。
- 因此：Agent 相关价值不在「清理会话」，而在 **把 Agent 产生的可重建构建缓存/临时 Worktree 线索归到开发清理（Rust/Worktree）里，由用户在对应页面基于证据确认**，以及「保护 Agent 数据不被动到」。

## 2. 要保护的 Agent 数据（默认保护规则清单，R2 写入保护策略内置表）

| Agent | 典型数据位置（需以本机实际版本为准，标 `UNKNOWN` 精确路径细节） | 必须保护的内容 | 是否清理 |
| --- | --- | --- | --- |
| Claude Code | `~/.claude/`（`projects/` 会话 JSONL、`memory/`、`skills/`、`settings.json`、`CLAUDE.md`）、项目内 `CLAUDE.md`/`.claude/` | 会话、记忆、配置、指令、skills、MCP、凭据（可能引用） | **永不清理**；`.claude/worktrees/` 下的 Worktree 本身走 Worktree 页（只按 Git 证据处理） |
| Codex | `~/.codex/`（`sessions/`、`config.toml`、`auth.json` 等）、项目内 `AGENTS.md` | 会话、配置、认证、指令 | 永不清理 |
| CodeLeveler | MuxLayer 管理的 CodeLeveler 数据（`~/.muxlayer` 相关/`LEVELER_HOME` 覆盖）；由 `session_host/leveler_*` 管理 | 会话、控制记录、投影、ledger、验收证据 | 永不清理 |
| Cursor / 其他 | `~/.cursor/`、项目 `.cursor/`、VS Code workspaceStorage 等（**不主动扫描用户私人目录**；仅保护规则覆盖） | 会话/规则/配置 | 不列入清理；保护规则覆盖已知路径 |
| 通用 | 项目内 `CLAUDE.md`、`AGENTS.md`、`.claude/**`、`.codex/**`、`.cursor/**`、`.github/copilot-instructions.md` | 指令/配置/记忆 | 开发清理规则**排除**；永不清理 |

- 保护实现：保护策略内置路径/模式（`**/.claude/**`、`**/.codex/**` 等在开发根范围内；`~/.claude`、`~/.codex`、`~/.cursor`、`~/.muxlayer` 整树）。**

## 3. 可提示的「Agent 开发遗留」（只读，不自动清理）

| 类别 | 识别依据（证据等级） | 展示 | 可执行动作 | 禁止 |
| --- | --- | --- | --- | --- |
| Worktree（可能就是 Agent 创建的） | Git 语义：porcelain + 合并/清洁/ignored 检查（`git-worktree-cleanup.md`）；**不把「Agent 创建」当证据**；不读 Agent 会话内容来猜归属 | Worktree 页统一列表（不单独分「Agent Worktree」删除入口）；Agent 遗留页仅显示「疑似 Agent 创建的临时 Worktree」计数 + 跳转链接（可选：仅当路径位于 `.claude/worktrees/` 等明显结构时展示为提示，不提升可删性） | 跳到 Worktree 页逐个确认 | 自动移除/按创建者一键清理 |
| 临时构建目录/缓存 | 项目上下文 + Cargo/Node 规则（`developer-cleanup.md`） | 开发清理/智能清理中的普通项 | 同普通清理 | 因来源是 Agent 而放宽规则 |
| 已结束任务的可重建缓存 | 与上同：只按「可重建 + 未在构建/使用 + 时间」 | 开发清理 | 用户确认 | 用 Agent 任务状态推断目录可删（仅可作为「该会话曾在该目录工作」的展示提示，不提升权限） |
| 长期未使用的开发依赖 | node_modules/target 等规则 | 开发清理 | 用户确认 | 同左 |
| Agent 会话/记忆/Checkpoint/报告/证据 | — | Agent 遗留页只读汇总：路径、大小、标签「受保护·永不清理」 | 无（可能只显示 Finder） | 清理、移动、压缩（v1–R2 均不做） |

- **使用 MuxLayer 的 Agent 活动状态**（R2）：通过适配层调用现有 `session_host` 只读状态（`registry/list/scan` 现有 API 与 `session_host/meta.rs` 的项目路径信息；**不读取消息内容**），暴露给 Worktree 判定：`ActiveAgentRef { agent, session_id, project_path, status: Active|Waiting|Idle|Unknown }`。用途：
  1. Worktree Inspector「活动任务」字段：有 → 显示「MuxLayer 管理的会话 <agent> 正在此目录（active/waiting）」并阻止移除；无 → 显示「未发现 MuxLayer 管理的会话；外部 Agent 无法确认（未知）」。
  2. Agent 遗留页提示「N 个 MuxLayer 管理的会话当前活跃」。
- **不修改 Agent Gateway/session_host 代码逻辑**；只调用其现有只读查询接口（若无合适只读函数，新增只读适配函数，不改行为）。
- **存活检查**：Agent 进程是否运行 ≠ 任务在目录活动；不把「claude 进程存在」当证据（多项目并发，无法可靠归属 cwd：macOS 上其他用户进程 cwd 需权限；同用户进程可通过 `lsof -p` 获取但成本/权限不定 → `UNKNOWN`；不依赖）。

## 4. 用户看到的页面（原型 `22-dev-agents.png`）

- 开发清理 › Agent 遗留：
  - 上半：Agent 数据（受保护）列表：Claude Code 会话/记忆/配置、Codex、CodeLeveler、外部不可观察 Agent 说明；每项标签「受保护 · 不参与清理」；显示大小（只统计，不清理）。大小扫描需要遍历这些目录（可读），⇒ 仅当用户进入该页或主动扫描时统计；不读取内容。
  - 下半：可确认的开发遗留入口：Worktree 提示（跳转）、Cargo 增量缓存（跳转 Rust 详请）、外部 Agent 状态「未知」。不出现可勾选清理按钮。
- 文案明确：「第一版永不清理 AI Agent 会话、记忆、配置、凭据、Checkpoint 与验收证据」；「无法仅凭路径/时间/创建者判断任务结束」。

## 5. 清理 MCP 评估（规格 6.4E：本轮不开发）

| 方案 | 评估 | 结论 |
| --- | --- | --- |
| 允许模型调用清理执行（apply） | 模型无法承担用户确认责任；Agentdisk 的确认 code 直接返回给 MCP 模型 → 可被模型自批准（`research/agentdisk.md` 风险 8） | **REJECT** |
| 只读扫描 + 清理建议 MCP 工具（模型可查询扫描摘要/Worktree 状态/可清理候选，但无删除、无 plan token） | 有潜在价值（让 Claude Code 提示「有 12 GB 可清」）；但增加权限面、数据外泄面（扫描结果含路径进入模型上下文）、维护成本；需独立安全评审 | **DEFER**（R2 完成后独立评估；前置：默认关闭、仅摘要不含敏感路径或需用户逐次授权、不暴露 confirmToken/计划写接口） |
| 无 MCP | 最安全 | R0.1 决策 D6：本阶段与 R1/R2 暂缓 Cleanup MCP；不允许 Agent 直接执行清理；未来如需只读扫描/空间分析/清理建议可独立评估（默认关闭、最小权限） |

## 6. 验收（R2）

- 负向用例：给 `.claude/worktrees/foo` 一个未合并的 Worktree → 不得因为路径含 `.claude` 而被建议移除；会话目录 `~/.claude/projects` 不得出现在任何扫描结果/计划中；`.env`/`CLAUDE.md`/`AGENTS.md` 不得被任何开发规则命中。
- 正向：MuxLayer 存在活跃会话指向 Worktree 时，Worktree 移除被阻止（测试用 fake AgentActivitySource）；无会话时展示「外部未知」而不阻断用户手动确认的已合并 Worktree（如果仅有外部未知——决策：未知不阻断有完整 Git 证据的已合并 Worktree？**安全裁决：未知不单独阻断，但确认弹窗必须提示“无法确认外部 Agent 是否在该目录工作”**；主 Agent 复核：规格 12.4 要求「存在活动任务」列入风险；12.5 要求无法观察的外部 Agent 如实标记；不要求未知阻断。我们选择：未知 → 允许但强提示；已知活动 → 阻止。写入 `security/worktree-safety.md` 与测试）。