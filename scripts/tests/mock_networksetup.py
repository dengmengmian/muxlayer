#!/usr/bin/env python3
"""Minimal networksetup mock backed by a JSON state file (test only)."""
import json, os, sys

state_path = os.environ["MOCK_NETWORKSETUP_STATE"]
with open(state_path) as f:
    state = json.load(f)

args = sys.argv[1:]
fail = state.get("fail", [])
if args and args[0] in fail:
    sys.stderr.write(f"mock failure for {args[0]}\n")
    sys.exit(1)
fail_off = state.get("fail_when_off", [])
if args and args[0] in fail_off and len(args) > 2 and args[-1] == "off":
    sys.stderr.write(f"mock off failure for {args[0]}\n")
    sys.exit(1)

services = state["services"]

def out(text):
    sys.stdout.write(text)
    sys.exit(0)

def need_service(name):
    if name not in services:
        sys.stderr.write(f"Unknown network service: {name}\n")
        sys.exit(4)
    return services[name]

def proxy_text(setting):
    return (
        f"Enabled: {'Yes' if setting.get('enabled') else 'No'}\n"
        f"Server: {setting.get('host', '')}\n"
        f"Port: {setting.get('port', 0)}\n"
        f"Authenticated Proxy Enabled: {1 if setting.get('authenticated') else 0}\n"
    )

if not args:
    sys.exit(2)
cmd = args[0]
if cmd == "-listallnetworkservices":
    out("An asterisk (*) denotes that a network service is disabled.\n" + "\n".join(services.keys()) + "\n")
if cmd in ("-getwebproxy", "-getsecurewebproxy", "-getsocksfirewallproxy"):
    field = {"-getwebproxy": "web", "-getsecurewebproxy": "secure_web", "-getsocksfirewallproxy": "socks"}[cmd]
    svc = need_service(args[1])
    out(proxy_text(svc[field]))
if cmd == "-getautoproxyurl":
    svc = need_service(args[1]); ap = svc["auto_proxy"]
    out(f"URL: {ap.get('url', '')}\nEnabled: {'Yes' if ap.get('enabled') else 'No'}\n")
if cmd == "-getproxyautodiscovery":
    svc = need_service(args[1])
    out(f"Auto Proxy Discovery: {'On' if svc.get('auto_discovery') else 'Off'}\n")
if cmd == "-getproxybypassdomains":
    svc = need_service(args[1]); bypass = svc.get("bypass", [])
    out("There aren't any bypass domains set on this network service.\n" if not bypass else "\n".join(bypass) + "\n")
if cmd == "-getdnsservers":
    svc = need_service(args[1]); dns = svc.get("dns", [])
    out("There aren't any DNS Servers set on this network service.\n" if not dns else "\n".join(dns) + "\n")

def save():
    tmp = state_path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(state, f)
    os.replace(tmp, state_path)

if cmd in ("-setwebproxy", "-setsecurewebproxy", "-setsocksfirewallproxy"):
    field = {"-setwebproxy": "web", "-setsecurewebproxy": "secure_web", "-setsocksfirewallproxy": "socks"}[cmd]
    svc = need_service(args[1])
    svc[field] = {"enabled": True, "host": args[2], "port": int(args[3]), "authenticated": False}
    if len(args) > 5 and args[4] == "authenticated":
        svc[field]["authenticated"] = args[5] == "on"
    save(); sys.exit(0)
if cmd in ("-setwebproxystate", "-setsecurewebproxystate", "-setsocksfirewallproxystate"):
    field = {"-setwebproxystate": "web", "-setsecurewebproxystate": "secure_web", "-setsocksfirewallproxystate": "socks"}[cmd]
    svc = need_service(args[1])
    svc[field]["enabled"] = args[2] == "on"
    save(); sys.exit(0)
if cmd == "-setautoproxyurl":
    svc = need_service(args[1]); svc["auto_proxy"] = {"enabled": True, "url": args[2]}; save(); sys.exit(0)
if cmd == "-setautoproxystate":
    svc = need_service(args[1]); svc["auto_proxy"]["enabled"] = args[2] == "on"; save(); sys.exit(0)
if cmd == "-setproxyautodiscovery":
    svc = need_service(args[1]); svc["auto_discovery"] = args[2] == "on"; save(); sys.exit(0)
if cmd == "-setproxybypassdomains":
    svc = need_service(args[1]); rest = args[2:]
    svc["bypass"] = [] if rest == ["Empty"] else rest; save(); sys.exit(0)
if cmd == "-setdnsservers":
    svc = need_service(args[1]); rest = args[2:]
    svc["dns"] = [] if rest == ["Empty"] else rest; save(); sys.exit(0)
sys.stderr.write(f"unsupported mock command: {args}\n")
sys.exit(2)
