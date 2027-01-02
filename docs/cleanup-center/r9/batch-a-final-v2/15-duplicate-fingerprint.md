# 重复文件持久指纹

- 实现：`ContentFingerprint`（version, size, sample_hash, full_hash, dev/ino_hi/ino/size/mtime_ns/ctime_ms/algo）+ `DupFingerprintCache`（dirty key 集合、最多 200k 条目、按算法/身份/时间失效）；SQLite `index_content_fingerprints`（schema v4 表保留）由 `muxlayer-index::fingerprints` 读写，`dupesj` 加载/保存。
- 测试（5 场景）：冷扫填充/热扫全复用；单文件变化只重哈希该文件并更新组；恢复 mtime 仍因 ctime 变化失效；同大小同 mtime 身份替换失效；旧算法版本失效。Stage4 逐字节比较仅对“组内全部命中缓存”跳过；任何失败/未知保守回退。
- 限制：执行前仍全量复核；真实 dupes 运行对候选组重哈希（未做跨 scope 指纹共享）；DUPLICATE_GROUP_INCREMENTAL PASS（模块/对象缓存层），PHYSICAL 执行前复核保留。
