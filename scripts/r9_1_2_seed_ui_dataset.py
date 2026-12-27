#!/usr/bin/env python3
"""Seed an isolated HOME with a large MuxLayer dataset for real UI validation.

Writes profile JSON only under the given isolated HOME; never touches the
user's real configuration, Keychain, helper or system network settings.
"""
import argparse
import json
import os
import pathlib
import time


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--home", required=True, help="isolated HOME directory")
    parser.add_argument("--nodes", type=int, default=140)
    parser.add_argument("--rules", type=int, default=5200)
    parser.add_argument("--warnings", type=int, default=80)
    parser.add_argument("--rule-sets", type=int, default=20)
    parser.add_argument("--rules-per-set", type=int, default=100)
    parser.add_argument("--mixed-port", type=int, default=17680)
    args = parser.parse_args()

    if args.nodes > 256 or args.rules > 8192:
        raise SystemExit("nodes <=256 and rules <=8192 are enforced by the product config")
    home = pathlib.Path(args.home).expanduser()
    if str(home.resolve()) in (str(pathlib.Path.home().resolve()), "/"):
        raise SystemExit("refusing to seed the real home directory")
    state_dir = home / "Library/Application Support/com.mengmian.agentgate/network"
    state_dir.mkdir(parents=True, exist_ok=True)
    os.chmod(state_dir, 0o700)
    now_ms = int(time.time() * 1000)

    nodes = []
    for index in range(args.nodes):
        nodes.append({
            "id": f"node_ui_{index:03d}",
            "label": (
                f"大型数据集节点 {index:03d} · 上海-东京-洛杉矶长名称链路测试 "
                f"Long Node Label {index:03d} — MuxLayer R9.1.2"
            ),
            "protocol": "socks5" if index % 3 else "http_connect",
            "host": f"node-{index:03d}.invalid",
            "port": 1080 + (index % 5),
            "method": None,
            "secret_ref": None,
            "tls_sni": None,
            "tls_insecure": False,
            "credential_fingerprint": None,
            "enabled": index % 17 != 0,
            "favorite": index % 11 == 0,
            "tags": ["大型数据集", f"分组-{index % 12}", "long-tag-name-for-ui"],
            "subscription_id": None,
            "source": "manual",
            "created_at_ms": now_ms,
            "updated_at_ms": now_ms,
        })

    rules = []
    for index in range(args.rules):
        if index % 5 == 0:
            kind, value = "domain", f"exact-{index:05d}.large-dataset.example.test"
        elif index % 5 == 1:
            kind, value = "domain_suffix", f"suffix-{index:05d}.large-dataset.example.test"
        elif index % 5 == 2:
            kind, value = "domain_keyword", f"keyword-{index:05d}-长文本"
        elif index % 5 == 3:
            kind, value = "ip_cidr", f"198.51.{(index // 250) % 256}.{index % 250}/32"
        else:
            kind, value = "domain_suffix", f"公司内部-{index:05d}.large-dataset.example.test"
        if kind == "domain_keyword":
            value = f"keyword-{index:05d}-long-text"
        rules.append({
            "id": f"rule_ui_{index:05d}",
            "kind": kind,
            "value": value,
            "target": {"kind": "direct"},
            "no_resolve": kind == "ip_cidr" and index % 2 == 0,
            "enabled": index % 19 != 0,
        })

    rule_sets = []
    for set_index in range(args.rule_sets):
        entries = [f"set{set_index:02d}-domain-{entry:03d}.large-dataset.example.test"
                   for entry in range(args.rules_per_set)]
        rule_sets.append({
            "id": f"rs_ui_{set_index:02d}",
            "name": f"大型规则集 {set_index:02d} · Large Rule Set {set_index:02d}",
            "kind": "domain",
            "entries": entries,
            "origin": "inline",
        })

    warnings = []
    for index in range(args.warnings):
        warnings.append({
            "severity": "warning",
            "code": "dns_behavior_difference",
            "field": f"dns.option_{index}",
            "message": (
                f"兼容性提示 {index:02d}：外部配置字段未逐项复刻，"
                f"Large dataset compatibility warning {index:02d} — 请核对规则语义与回退行为。"
            ),
            "related_id": f"rule_ui_{index % max(1, args.rules):05d}",
        })

    profile = {
        "id": "profile_ui_large",
        "name": "大型数据集 · Large Dataset UI",
        "created_at_ms": now_ms,
        "updated_at_ms": now_ms,
        "revision": 1,
        "nodes": nodes,
        "groups": [],
        "rules": rules,
        "rule_sets": rule_sets,
        "app_policies": [],
        "dns": {
            "default_route": {"kind": "system"},
            "servers": [],
            "split": [],
            "cache": True,
            "cache_ttl_seconds": 3600,
            "ipv4": True,
            "ipv6": True,
            "leak_policy": "fail_closed",
            "fake_ip": False,
        },
        "inbound": {
            "mixed_port": args.mixed_port,
            "allow_lan": False,
            "lan_auth_ref": None,
            "system_proxy": False,
            "auto_connect": False,
            "tun_enabled": False,
            "transparent_enabled": False,
        },
        "capture": {},
        "coexistence": {},
        "runtime": {
            "mode": "rule",
            "default_target": {"kind": "direct"},
            "probe_target": "www.gstatic.com:80",
            "probe_interval_seconds": 3600,
        },
        "subscriptions": [],
        "ai_routing": {},
        "import_issues": warnings,
    }
    config = {
        "version": 1,
        "profiles": [profile],
        "active_profile": profile["id"],
    }
    profiles = state_dir / "profiles.json"
    profiles.write_text(json.dumps(config, ensure_ascii=False, indent=2))
    os.chmod(profiles, 0o600)
    (state_dir / "profiles.backup.json").write_text(
        json.dumps(config, ensure_ascii=False, indent=2)
    )
    os.chmod(state_dir / "profiles.backup.json", 0o600)
    print(json.dumps({
        "isolated_home": str(home),
        "profiles_json": str(profiles),
        "nodes": len(nodes),
        "rules": len(rules),
        "rule_sets": len(rule_sets),
        "warnings": len(warnings),
        "mixed_port": args.mixed_port,
    }, ensure_ascii=False))


if __name__ == "__main__":
    main()