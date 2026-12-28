# MuxLayer Cleanup Center 设计档案

本目录长期保存 Cleanup Center 的正式产品设计、安全策略、架构契约、原型源码与 R1 验收摘要；随仓库进入本地版本管理（未改 `.gitignore`、未强制添加 `docs/dev/`）。

## 目录

- `r0/`：R0 产品需求、信息架构、专项设计、架构与契约、安全、合规、路线/门禁、UI 规范与交互状态（按 R0.1 修订后的权威版本）。
- `r0-1/`：R0.1 决策（D1–D12）、安全/架构修正、产品评审、实施路线、最终门禁、R1 准备度、文档同步与原型 manifest。
- `design/prototype/`：R0/R0.1 唯一静态原型源码（HTML/CSS/JS + Geist 字体及许可，不含截图/评审 ZIP/临时数据）。
- `r1/`：Cleanup Center R1 正式实现摘要、自主研发/依赖审计、T1–T5 真实验证、负控、真实重构建、Desktop E2E、视觉审查、性能、回归、独立审计与问题台账。截图/日志等大体积证据保留在本地 `docs/dev/cleanup-center-r1/evidence/`，不入库。

## 说明

- R0/R0.1 原始目录保留在本地 `docs/dev/cleanup-center-r0{,-1}/`，本目录仅复制正式文档与原型源码；两处含本机仓库前缀的文档在副本中替换为 `<repo-root>`，副本内相对链接已检查无死链。
- R1 实现位于 `crates/muxlayer-cleanup/`、`src-tauri/src/cleanup/`、`src/pages/cleanup/` 等；新业务模块 `publish = false`、`license = "UNLICENSED"`，不引入任何第三方清理项目代码/规则/CLI。
