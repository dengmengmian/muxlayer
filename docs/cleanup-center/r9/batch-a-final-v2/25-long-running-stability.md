# 长时间运行与压力测试

- 测试程序：`src-tauri/tests/cleanup_r9_a3_soak_test.rs::thirty_minute_mixed_stability_soak`（Release，`R9_SOAK_SECONDS=1800`，隔离 TempDir，绝不在真实数据写入）。
- 覆盖：30 次无变化、20 次取消/重启、20 次多 scope 切换、20 次配置变化、100 轮增量修改、10,000 文件突发（创建/删除后重扫）、持续只读 SQLite 并发查询、随机混合修改循环直到 ≥1800s、每轮采样 RSS/FD/子进程/WAL/watcher、结束前增量 vs 新全量对象 dump 对账。
- 结果（`evidence/soak.json`，PASS）：elapsed 1801s，混合循环 2768 次；no_change 30（skipped 29，1 次因配置/变化失效合法重算）、cancel 20（全部 cancelled；调用 max 0ms / 停止 max 7ms）、incremental 100、scope 20、config 20、burst 10,000；并发只读 SQLite 56,193 次 / 错误 0；RSS min 25,568 / max 48,864 / last 38,816 KiB，前 1/3 均值 33,657 → 后 1/3 均值 37,576 KiB（+3,919KiB < 32MiB）；FD max 65、子进程 max 2、watcher 2、WAL max 5,467,272B；最终 incremental dump vs fresh full dump parity=true；所有扫描 completed。断言（时长/取消≤1s/watcher≤2/RSS 增长/最终 parity）全部通过。
- 历史说明：受控短测 30 次无变化+20 次取消 RSS 40–41MiB 稳定；真实桌面窗口进入/离开、真实 IPC 渲染项因锁屏未执行（区别于 fixture soak）。
