# 依赖追踪与失效

- ChangeSet 事实 → 项目闭包（`affected_projects`）→ Dev 仅重分析闭包；Smart 按 `smart_rules_for_path`（home/temp/cache/browser/app/logs/support/leftovers 目录映射）选择受影响规则；Dupes 按指纹缓存校验失效；配置/保护 revision 与 scope/generation 不匹配时模块/索引失效；ChangeSet truncated/失效子树/事件丢失触发全量回退。
- 回归修复：REV-02 补齐嵌套 temp 影响 dir 规则、Saved Application State/Preferences/LaunchAgents/系统 LaunchAgents+LaunchDaemons 映射 leftovers。
- 限制：Smart 时间阈值规则只按 day bucket 失效；Deep asset/workspace 依赖未建模；真实自然变化 HOME 仍重跑 Dev（134 子进程）。
