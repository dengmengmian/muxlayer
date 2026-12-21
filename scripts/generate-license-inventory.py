#!/usr/bin/env python3
"""Generates docs/security/dependencies.md from cargo metadata.

Workspace crates are UNLICENSED by project decision; third-party packages must
carry a recognised license string. This inventory is a review input, not a legal
opinion or a full SBOM.
"""
import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "docs" / "security" / "dependencies.md"


def metadata(manifest: Path) -> dict:
    result = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--manifest-path", str(manifest)],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    )
    return json.loads(result.stdout)


def collect(manifest: Path, seen: dict):
    data = metadata(manifest)
    for package in data["packages"]:
        key = (package["name"], package["version"])
        if package.get("source") is None:
            continue
        seen[key] = package


def main() -> None:
    seen: dict = {}
    collect(ROOT / "Cargo.toml", seen)
    collect(ROOT / "apps" / "client" / "src-tauri" / "Cargo.toml", seen)
    rows = []
    unknown = []
    for (name, version), package in sorted(seen.items()):
        license_name = package.get("license") or "UNKNOWN"
        if license_name == "UNKNOWN":
            unknown.append(f"{name} {version}")
        repository = package.get("repository") or ""
        rows.append(f"| `{name}` | {version} | {license_name} | {repository} |")
    lines = [
        "# 第三方依赖许可证清单（P0/P1）",
        "",
        "生成方式：`python3 scripts/generate-license-inventory.py`（读取根工作区与 Tauri 的 `cargo metadata`）。",
        "",
        "本清单是许可证审查输入，不构成法律意见，也不是完整 SBOM。工作区内部 crate 使用 `UNLICENSED` 且不发布，未列入。P1 新增的 Controller/Relay/Noise/HTTP 依赖已包含在根工作区清单中。",
        "Wintun DLL 不通过 Cargo 引入，见 ADR-0004。",
        "",
        f"- 第三方包数量：{len(rows)}",
        f"- 缺少许可证字段：{len(unknown)}",
        "",
    ]
    if unknown:
        lines += ["## 缺少许可证字段", "", *[f"- {item}" for item in unknown], ""]
    lines += [
        "## 清单",
        "",
        "| Crate | Version | License | Repository |",
        "| --- | --- | --- | --- |",
        *rows,
        "",
        "## 非 Cargo 组件",
        "",
        "| 组件 | 版本 | 许可证/条件 | 分发状态 |",
        "| --- | --- | --- | --- |",
        "| Wintun `wintun.dll` | 0.14.1 | 预编译 DLL 专用许可（随 ZIP 分发）；源码 GPL-2.0 | **不提交、不随 P0 分发**；ADR-0004 门禁 |",
        "",
        "## 结论",
        "",
        "P0/P1 仅对依赖清单与直接依赖做初步核对；发布前仍必须完成完整许可证审计、SBOM 与法律复核。`cargo deny check` 的许可证/来源/公告结果需与发布门禁一同复验。",
        "",
    ]
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text("\n".join(lines))
    print(f"wrote {OUT} ({len(rows)} third-party packages, {len(unknown)} unknown)")


if __name__ == "__main__":
    main()
