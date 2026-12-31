# 22 规则引擎设计

## 1. 目标

新增普通清理规则**无需修改核心引擎**；支持 macOS/Windows/通用、版本、风险等级（L0–L4）、国际化键、默认策略、保护条件、测试夹具、停用与回滚；**规则永远不能绕过公共保护与执行前复核**。

## 2. 混合模型

| 规则类型 | 适用 | 实现 |
|---|---|---|
| 声明式规则（数据文件，编译进二进制或签名资源） | 固定路径/glob/扩展名/年龄阈值/仅文件或仅目录/只读展示/低风险缓存 | Rust 内置规则表（TOML/JSON 解析到强类型 struct），路径变量（`$HOME`/`$LOCALAPPDATA`/`$XDG_CACHE_HOME` 等）展开，受保护路径由 core 校验 |
| 原生 Rust 校验器（规则引用其 ID） | 需要结构证据：`node_modules`+lockfile、Python `pyvenv.cfg`、Cargo profile/指纹/硬链接、应用归属、容器/VM | 独立模块实现，输入统一 `FileInventory`/`AppInventory`/`TreeSnapshot`，输出 `RuleMatch` + `evidence` |
| 官方命令动作（白名单） | `pnpm store prune`、`go clean -cache`、`pip cache purge` 等 | 显式 action + 路径/工具版本/revalidate，不在规则里写 shell |

禁止：规则执行任意 shell/脚本；任意递归删除；通过规则配置绕过公共保护；加载未签名远程规则。外部规则更新（若未来需要）必须签名校验 + 用户确认 + 版本回滚，且默认只启用内置规则集。

## 3. 规则 schema（建议）

```toml
[[rule]]
id = "macos.app_cache.v2"
version = 2
platform = ["macos"]
category = "app_cache"
name_key = "cleanup.rule.app_cache"
explanation_key = "cleanup.why.app_cache"
level = "L0"                  # L0–L4
default_mode = "auto"         # auto | manual | never
action = "quarantine"         # quarantine | delete_generated（仅证据验证的构建产物）| official_command
validator = "app_bundle_cache" # 原生校验器 ID；simple 规则可省略
requires_reinstall = false
requires_network = false
min_age_days = 0
platform_guards = ["app_not_running", "not_sensitive_bundle"]
match = { roots = ["$HOME/Library/Caches"], include_dirs = ["*"], require_bundle_id = true }
test_fixtures = ["fixtures/smart/app_cache_running", "fixtures/smart/app_cache_stopped"]
```

字段：`id/version/platform/category/name_key/explanation_key/level/default_mode/action/validator/min_age_days/requires_*/guards/match/enabled/test_fixtures`。版本化 groups（rule id + version）；规则内容变化 bump rule set 版本并驱动快照 stale。

## 4. 风险等级与执行约束（与现有 tier A–D 的映射）

| L | 含义 | 默认/动作 | 现有映射 |
|---|---|---|---|
| L0 | 纯可再生低风险缓存 | 满足 guard 可默认选中；隔离区或已验证生成目录 | tier A + `auto` |
| L1 | 可再生但需重装/重构建/联网 | 默认不选；显示影响；隔离区 | tier A/B manual、node_modules/venv、Rust incremental |
| L2 | 依赖/安装包/关联文件/需用户判断 | 逐项确认；不可批量默认；隔离区 | tier C manual、installers、leftovers |
| L3 | 重要资产/工作副本/模型/环境/归档 | 强保护/专项确认；默认禁止；不提供普通清理 | tier D、worktree 阻断项、Swift .build |
| L4 | 用户源码/文档/聊天记录/凭证/密钥/系统组件/未知归属 | 永不作为清理对象；core 硬阻断 | 内置保护 + 未知残留保护 |

保护与排除由 `ProtectionPolicy` 在后端统一叠加：任何规则输出都必须通过 policy；执行前再次校验。规则引擎不得包含自己的“删除白名单”覆盖保护。

## 5. 平台与国际化

- `platform` + `platform_guards` 处理 macOS/Windows 路径差异；同一能力用独立规则或同规则多平台 candidate 生成器。
- 文案只存 `name_key/explanation_key/impact_key`，由前端 i18n 渲染；规则证据/原因用结构化 code + 详情（可翻译），不把本地化文本写进规则。
- 规则测试：每条规则至少 1 个正例 + 拒绝例（受保护/运行中/变更/共享/非归属）；CI 用临时夹具（禁止真实 HOME）跑 `rule conformance`。
- 规则停用/回滚：内置 rule set 带版本；用户可在设置停用某条规则（只减不增）；版本回滚通过 rule set 版本切换/参数；远程更新若做必须签名与审核。

## 6. 从现有实现迁移

1. 先把 `rules.rs` 13 条智能规则、`ecosystem.rs` 的固定目录规则抽为声明式（路径/扩展/年龄/guard），复杂校验(`validate_pycache`、`node_modules` 证据、Rust 分析、app 归属)留在 Rust validator。
2. 每条规则加 `rule_id/version/level/guards/test_fixtures`，保留现有 risk/tier 映射兼容前端。
3. `SMART_RULES_VERSION` 改为规则集哈希/版本，快照 record rule_set_version；规则变更自动 stale，不可用旧计划执行。
4. 新增规则优先用 schema 表达；确实需要结构证据时才写 validator，避免把业务逻辑散落在规则表里。
