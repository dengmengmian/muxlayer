# MuxLayer Remote · Phase 0 证据

这些文件是 2026-11-15 审计的脱敏结果。只保留实验标识、协议事件名和错误码。不含用户会话正文、认证材料或 API Key。

| 文件 | 内容 |
| --- | --- |
| `codeleveler-evidence.json` | 隔离 Runtime 的 ping、双客户端订阅、取消与 steer 结果。标记文本只记有无，不记模型全文。 |
| `codex-evidence.json` | 隔离 app-server 的 thread/turn 标识，以及第二个 writer 被拒绝的错误。 |

能力矩阵和判定在 `docs/muxlayer-remote-phase0.md`。Claude 的 stdout 含模型输出，留在当时的临时目录，不入库。

探针进程和隔离目录里的认证副本在审计结束时已删除。这里没有可执行探针。
