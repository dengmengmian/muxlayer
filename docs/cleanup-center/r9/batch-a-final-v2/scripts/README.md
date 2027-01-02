# R9 Batch A Final v2 证据复现命令

```bash
# 合成索引 100k/1M/5M（含崩溃矩阵与 profile）
MUXLAYER_INDEX_PROFILE=1 ./target/release/muxlayer-index-bench \
  --scales 100000,1000000,5000000 --work-dir /private/tmp/r9-index --out storage-benchmarks.json

# 真实只读索引与覆盖/反向对账（DB 写入任务自有临时目录，真实目录只读）
./target/release/muxlayer-index-real "$ROOT" /private/tmp/r9-db.sqlite --keep
python3 ../../../../../scripts/cleanup-engine-audit/a3_coverage_report.py \
  --db /private/tmp/r9-db.sqlite --root "$ROOT" --reference-root "$ROOT" --out coverage.json

# 真实生产协调器（release，逐个 ignored 测试；避免同进程 HOME 污染）
cargo test --release --test cleanup_r9_a11_final_bench -- --ignored --exact \
  real_develop_dir_benchmark --nocapture --test-threads=1

# 30 分钟长稳（隔离 TempDir）
R9_SOAK_SECONDS=1800 cargo test --release --test cleanup_r9_a3_soak_test -- \
  --ignored --exact thirty_minute_mixed_stability_soak --nocapture --test-threads=1
```

`a3_coverage_report.py` 主副本在仓库 `scripts/cleanup-engine-audit/a3_coverage_report.py`。
证据 JSON 为脱敏副本（`$HOME` 替换），原始临时日志/数据库不提交。
