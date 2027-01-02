# F4.1 三次独立扫描对账

## 状态：NOT_EXECUTED
本轮未执行“独立参考 A → MuxLayer 正式扫描 → 独立参考 B”的三次对账；未产出 STABLE_REFERENCE_ONLY/STABLE_MUX_ONLY/IDENTITY_MISMATCH/... 的对象与字节分类；稳定漏扫对象数与字节数保持 unknown。
- 真实扫描自身覆盖计数（非独立对账）：开发目录 permission_denied=2；HOME permission_denied=3；内部盘 permission_denied=291、excluded=1。
- `a3_coverage_report.py` 及单测 3 passed 保留；未对当前真实数据重新生成三遍报告。
