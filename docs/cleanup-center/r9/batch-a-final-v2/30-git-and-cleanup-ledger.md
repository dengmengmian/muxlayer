# Git 与资源清理记录

- 分支：`cleanup-engine-r9`；初始 HEAD `6a27ffe`；main `4aa588c`（未修改）。
- 本地提交：
  - `2852d7e1adaf0a05033f5ab630cedec63762f5d3`：R9 v2 生产实现、测试与审计脚本（生产 runtime 候选）
  - `fe54aada0684763e7ef654ebb6719f38eb984ac3`：补充 Smart 文件保守全局会计回归测试（代码候选，tree `624085...`）
  - `ae90840`、`1d53420`、`1f25742`：只读 coverage 参考 walk 修正（目录符号链接、根卷边界、System/Volumes firmlink）；仅 `scripts/cleanup-engine-audit/a3_coverage_report.py`
  - 文档/证据最终本地提交（本目录）：不修改 `crates/`、`src-tauri/src`、`src/`、`src-tauri/tests`；提交后 `git status` 干净
- 未执行：merge main、rebase main、push、tag、release、系统安装替换。
- 资源清理：任务自有 `/private/tmp/muxlayer-r9-a3-r9a3-20270102-133547/` 证据临时数据库/夹具、`/private/tmp/muxlayer-r9-bench-*` 等由本任务创建目录在归档结构化证据后删除；未删除无法确认归属的临时文件；未修改真实用户文件/配置；未保留真实文件内容或大数据库。
- 数据保护：真实 HOME/开发目录/内部盘只读；破坏性测试仅隔离 `/private/tmp/muxlayer-r9-a3-*` 与 TempDir；未绕过锁屏/TCC/AX，未授予权限，未运行第三方项目脚本，未触发云端占位下载。
