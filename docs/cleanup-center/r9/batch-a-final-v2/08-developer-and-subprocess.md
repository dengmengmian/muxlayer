# Developer 与子进程治理

- 项目级增量 12→1（单项目测试）：`cleanup_r9_a3_incremental_test` 通过；真实开发目录首次子进程 110（<150 PASS，较上轮 216 改善）；HOME 首次 206（>200 轻微 FAIL）；内部盘 137（<200 PASS）；严格无变化受控/开发目录 0 子进程。
- 真实开发目录 dev 模块 6.171s（首扫），HOME 12.958s，内部盘 14.858s；自然变化复扫仍触发 Dev（HOME 10.896s/内部盘 13.270s）。
- Cargo metadata/Git 复用：受控单项目刷新 11 子进程（12 项目中 1 个），未受影响项目不调用；未有独立 Cargo metadata 进程级缓存文件；Workspace/Asset 增量未实现（PARTIAL）。
