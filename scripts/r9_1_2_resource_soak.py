#!/usr/bin/env python3
"""Long-running connectivity/resource soak sampler for MuxLayer R9.1.2.

Samples processes, FDs, threads, optional heap object counts, connectivity
probes, TUN route/DNS state and writes a raw CSV + summary JSON. It never
changes network settings; it exits automatically when --duration elapses or
after --max-unhealthy consecutive unhealthy intervals.
"""
import argparse
import csv
import json
import pathlib
import re
import signal
import socket
import statistics
import subprocess
import sys
import time
import urllib.request


def run(cmd, timeout=5):
    try:
        return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout).stdout
    except Exception:
        return ""


def parse_footprint_kb(text):
    m = re.search(r"Footprint:\s+([\d\.]+)\s*(KB|MB|GB)\b", text)
    if not m:
        return None
    value = float(m.group(1))
    unit = m.group(2)
    scale = {"KB": 1, "MB": 1024, "GB": 1024 * 1024}[unit]
    return int(round(value * scale))


def footprint_kb(pid):
    out = run(["/usr/bin/footprint", "-p", str(pid)], timeout=10)
    if not out:
        return None
    parsed = parse_footprint_kb(out)
    if parsed is not None:
        return parsed
    out = run(["/usr/bin/vmmap", "-summary", "-p", str(pid)], timeout=15)
    m = re.search(r"Physical footprint:\s+([\d\.]+)([KMG])", out)
    if m:
        value = float(m.group(1))
        unit = m.group(2)
        if unit == "K":
            return int(value)
        if unit == "M":
            return int(value * 1024)
        return int(value * 1024 * 1024)
    return None


def parse_coalition_pids(text, pid):
    current = None
    for line in text.splitlines():
        m = re.match(r"\s*pid = (\d+)\b", line)
        if m:
            current = int(m.group(1))
            continue
        m = re.search(r"coalition:\s+\d+\s*\{([\d\s]+)\}", line)
        if m and current == pid:
            return {int(value) for value in m.group(1).split()}
    return set()


def parse_webcontent_pids(text, app_pid):
    blocks = re.split(r"(?=^\d+\) )", text, flags=re.M)
    app_name = None
    for block in blocks:
        if not re.search(rf"^\s*pid = {app_pid}\b", block, re.M):
            continue
        m = re.match(r'^\d+\) "(.*?)" ASN:', block)
        if m:
            app_name = m.group(1)
            break
    if not app_name:
        return set()
    pids = set()
    for block in blocks:
        m = re.match(r'^\d+\) "(.*?)" ASN:', block)
        if not m or not m.group(1).startswith(app_name + " "):
            continue
        if 'bundleID="com.apple.WebKit.WebContent' not in block:
            continue
        pm = re.search(r"^\s*pid = (\d+)\b", block, re.M)
        if pm:
            pids.add(int(pm.group(1)))
    return pids


def webcontent_pids_for_app(pid):
    out = run(["/usr/bin/lsappinfo", "list"], timeout=10)
    return parse_webcontent_pids(out, pid) if out else set()


def coalition_pids_for(pid):
    out = run(["/usr/bin/lsappinfo", "list"], timeout=10)
    return parse_coalition_pids(out, pid) if out else set()


def match_processes(regex, pid_filter=None):
    if not regex:
        return []
    try:
        pattern = re.compile(regex)
    except re.error:
        return []
    out = run(["/bin/ps", "-axo", "pid=,rss=,%cpu=,comm="])
    rows = []
    for line in out.splitlines():
        parts = line.strip().split(None, 3)
        if len(parts) < 4:
            continue
        pid, rss, cpu, comm = parts
        if not pattern.search(comm):
            continue
        if pid_filter is not None and int(pid) not in pid_filter:
            continue
        try:
            fds = max(0, len(run(["/usr/sbin/lsof", "-nP", "-p", pid]).splitlines()) - 1)
        except Exception:
            fds = None
        threads_out = run(["/bin/ps", "-M", "-p", pid])
        threads = max(0, len(threads_out.splitlines()) - 1) if threads_out else None
        rows.append({"pid": int(pid), "rss_kb": int(rss), "cpu_pct": float(cpu),
                     "fds": fds, "threads": threads, "comm": comm})
    return rows


def parse_heap_counts(text):
    counts = {}
    for name in ("NETunnelProviderSession", "CFString", "CFData", "CFArray",
                 "NSMutableDictionary", "NSPathStore2"):
        m = re.search(rf"^\s*(\d+)\s+\d+\s+[\d.]+\s+{re.escape(name)}\s", text, re.M)
        if m:
            counts[name] = int(m.group(1))
    total = re.search(r"All zones:\s+(\d+)\s+nodes", text)
    if total:
        counts["allocated_instances"] = int(total.group(1))
    return counts or None


def heap_objects(pid):
    out = run(["/usr/bin/heap", str(pid)], timeout=30)
    return parse_heap_counts(out)


def probe_url(url, timeout):
    start = time.perf_counter()
    try:
        req = urllib.request.Request(url, method="GET", headers={"User-Agent": "MuxLayer-Soak/1.0"})
        with urllib.request.urlopen(req, timeout=timeout) as response:
            code = response.status
            body = response.read(2048)
        return {"ok": 200 <= code < 400, "status": code, "ms": round((time.perf_counter() - start) * 1000, 1),
                "bytes": len(body)}
    except Exception as error:
        return {"ok": False, "status": 0, "ms": round((time.perf_counter() - start) * 1000, 1),
                "error": str(error)[:160]}


def dns_probe(server, name, timeout):
    host, port = server.rsplit(":", 1)
    port = int(port)
    query = bytearray(b"\x53\x01\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00")
    for label in name.split("."):
        query.append(len(label))
        query += label.encode()
    query.append(0)
    query += b"\x00\x01\x00\x01"
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.settimeout(timeout)
    start = time.perf_counter()
    try:
        sock.sendto(bytes(query), (host, port))
        data, _ = sock.recvfrom(4096)
        rcode = data[3] & 0x0F if len(data) >= 4 else -1
        ancount = int.from_bytes(data[6:8], "big") if len(data) >= 8 else 0
        return {"ok": rcode == 0 and ancount > 0, "rcode": rcode, "answers": ancount,
                "ms": round((time.perf_counter() - start) * 1000, 1)}
    except Exception as error:
        return {"ok": False, "rcode": None, "answers": 0,
                "ms": round((time.perf_counter() - start) * 1000, 1),
                "error": str(error)[:120]}
    finally:
        sock.close()


def tun_state():
    routes = run(["/usr/sbin/netstat", "-rn", "-f", "inet"])
    capture = 0
    for line in routes.splitlines():
        parts = line.split()
        if len(parts) >= 4 and parts[0] in ("0/1", "128.0/1") and parts[-1].startswith("utun"):
            capture += 1
    dns = run(["/usr/sbin/scutil", "--dns"])
    first = None
    for line in dns.splitlines():
        m = re.match(r"\s*nameserver\[\d+\]\s*:\s*(\S+)", line)
        if m:
            first = m.group(1)
            break
    return {"capture_routes": capture, "first_dns": first}


def slope(values, times):
    if len(values) < 2:
        return None
    xs = [t - times[0] for t in times]
    ys = values
    n = len(xs)
    mean_x = sum(xs) / n
    mean_y = sum(ys) / n
    denom = sum((x - mean_x) ** 2 for x in xs)
    if denom == 0:
        return None
    return sum((x - mean_x) * (y - mean_y) for x, y in zip(xs, ys)) / denom


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--duration", type=float, required=True, help="seconds")
    parser.add_argument("--interval", type=float, default=10.0)
    parser.add_argument("--app-regex", default="")
    parser.add_argument("--sidecar-regex", default="")
    parser.add_argument("--helper-regex", default="")
    parser.add_argument("--watchdog-regex", default="")
    parser.add_argument("--webcontent-regex", default="")
    parser.add_argument("--webcontent-pid", type=int, help="exact WebContent pid to sample")
    parser.add_argument("--webcontent-app-coalition", action="store_true",
                        help="limit webcontent-regex matches to WebContent in the app process coalition")
    parser.add_argument("--webcontent-app-owned", action="store_true",
                        help="limit webcontent-regex matches to WebKit processes named after the sampled app")
    parser.add_argument("--probe-url", action="append", default=[])
    parser.add_argument("--dns-server", help="host:port (e.g. 172.19.0.2:53)")
    parser.add_argument("--dns-name", default="www.baidu.com")
    parser.add_argument("--dns-probe", action="store_true", help="also probe DNS even without --dns-server")
    parser.add_argument("--heap-pid", type=int, help="pid for periodic heap object sampling")
    parser.add_argument("--heap-every", type=float, default=300.0)
    parser.add_argument("--probe-timeout", type=float, default=5.0)
    parser.add_argument("--max-unhealthy", type=int, default=6)
    parser.add_argument("--output-prefix", required=True)
    args = parser.parse_args()

    if args.duration <= 0 or args.interval <= 0:
        raise SystemExit("duration and interval must be positive")
    if not any([args.app_regex, args.sidecar_regex, args.helper_regex,
                args.watchdog_regex, args.webcontent_regex, args.webcontent_pid, args.probe_url,
                args.dns_server, args.heap_pid]):
        raise SystemExit("no sampling targets configured")

    prefix = pathlib.Path(args.output_prefix)
    prefix.parent.mkdir(parents=True, exist_ok=True)
    csv_path = pathlib.Path(str(prefix) + ".csv")
    summary_path = pathlib.Path(str(prefix) + ".json")

    fields = ["elapsed_s", "at", "app_rss_kb", "app_cpu", "app_fd", "app_threads",
              "app_footprint_kb", "sidecar_rss_kb", "helper_rss_kb", "watchdog_rss_kb",
              "webcontent_rss_kb", "capture_routes", "first_dns", "dns_ok", "dns_ms",
              "probes_ok", "probes_total", "probe_ms"]
    rows = []
    stopped = {"flag": False, "reason": None}

    def handle_signal(signum, _frame):
        stopped["flag"] = True
        stopped["reason"] = f"signal:{signum}"

    signal.signal(signal.SIGTERM, handle_signal)
    signal.signal(signal.SIGINT, handle_signal)

    start = time.monotonic()
    start_wall = time.time()
    next_heap = start
    unhealthy = 0
    heap_samples = []
    last_row = {}

    with csv_path.open("w", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=fields)
        writer.writeheader()
        while not stopped["flag"]:
            elapsed = time.monotonic() - start
            if elapsed >= args.duration:
                break
            app = match_processes(args.app_regex)
            sidecar = match_processes(args.sidecar_regex)
            helper = match_processes(args.helper_regex)
            watchdog = match_processes(args.watchdog_regex)
            if args.webcontent_pid:
                web = match_processes(args.webcontent_regex or ".", {args.webcontent_pid})
            elif args.webcontent_app_owned and app:
                owned = webcontent_pids_for_app(app[0]["pid"])
                web = match_processes(args.webcontent_regex, owned) if owned else []
            elif args.webcontent_app_coalition and app:
                allowed = coalition_pids_for(app[0]["pid"])
                web = match_processes(args.webcontent_regex, allowed) if allowed else []
            else:
                web = match_processes(args.webcontent_regex)
            app_rss = sum(item["rss_kb"] for item in app) or ""
            app_cpu = round(sum(item["cpu_pct"] for item in app), 2) if app else ""
            app_fd = sum(item["fds"] or 0 for item in app) if app else ""
            app_threads = sum(item["threads"] or 0 for item in app) if app else ""
            app_foot = footprint_kb(app[0]["pid"]) if app else None
            state = tun_state()
            probes = [probe_url(url, args.probe_timeout) for url in args.probe_url]
            dns_result = None
            if args.dns_server:
                dns_result = dns_probe(args.dns_server, args.dns_name, args.probe_timeout)
            row = {
                "elapsed_s": round(elapsed, 2),
                "at": round(start_wall + elapsed, 3),
                "app_rss_kb": app_rss,
                "app_cpu": app_cpu,
                "app_fd": app_fd,
                "app_threads": app_threads,
                "app_footprint_kb": app_foot if app_foot is not None else "",
                "sidecar_rss_kb": sum(item["rss_kb"] for item in sidecar) or "",
                "helper_rss_kb": sum(item["rss_kb"] for item in helper) or "",
                "watchdog_rss_kb": sum(item["rss_kb"] for item in watchdog) or "",
                "webcontent_rss_kb": sum(item["rss_kb"] for item in web) or "",
                "capture_routes": state["capture_routes"],
                "first_dns": state["first_dns"] or "",
                "dns_ok": "" if dns_result is None else int(dns_result["ok"]),
                "dns_ms": "" if dns_result is None else dns_result["ms"],
                "probes_ok": sum(1 for item in probes if item["ok"]),
                "probes_total": len(probes),
                "probe_ms": round(statistics.fmean([item["ms"] for item in probes]), 1) if probes else "",
            }
            writer.writerow(row)
            handle.flush()
            rows.append(row)
            last_row = row

            healthy = True
            if probes and any(not item["ok"] for item in probes):
                healthy = False
            if dns_result is not None and not dns_result["ok"]:
                healthy = False
            if args.app_regex and not app:
                healthy = False
            unhealthy = 0 if healthy else unhealthy + 1
            if unhealthy >= args.max_unhealthy:
                stopped["flag"] = True
                stopped["reason"] = f"unhealthy:{unhealthy}"
                break

            now = time.monotonic()
            if args.heap_pid and now >= next_heap:
                objects = heap_objects(args.heap_pid)
                heap_samples.append({"elapsed_s": round(now - start, 2), "objects": objects})
                next_heap = now + args.heap_every

            remaining = args.duration - (time.monotonic() - start)
            sleep_for = min(args.interval, max(0.0, remaining))
            if sleep_for > 0:
                time.sleep(sleep_for)

    summary = {
        "duration_s": round(time.monotonic() - start, 2),
        "requested_duration_s": args.duration,
        "stop_reason": stopped["reason"] or "completed",
        "samples": len(rows),
        "csv": str(csv_path),
        "heap_samples": heap_samples,
        "last": last_row,
        "config": {
            "app_regex": args.app_regex, "sidecar_regex": args.sidecar_regex,
            "helper_regex": args.helper_regex, "watchdog_regex": args.watchdog_regex,
            "webcontent_regex": args.webcontent_regex,
            "webcontent_pid": args.webcontent_pid,
            "webcontent_app_coalition": args.webcontent_app_coalition,
            "webcontent_app_owned": args.webcontent_app_owned,
            "probe_urls": args.probe_url, "dns_server": args.dns_server,
            "dns_name": args.dns_name, "interval": args.interval,
        },
    }
    for key in ("app_rss_kb", "app_footprint_kb", "app_fd", "app_threads", "sidecar_rss_kb",
                "helper_rss_kb", "watchdog_rss_kb", "webcontent_rss_kb"):
        values = []
        times = []
        for row in rows:
            if row[key] not in ("", None):
                values.append(float(row[key]))
                times.append(float(row["elapsed_s"]))
        if values:
            summary[key] = {
                "first": values[0], "last": values[-1],
                "min": min(values), "max": max(values),
                "mean": round(statistics.fmean(values), 2),
                "slope_per_hour": round(slope(values, times) * 3600, 2) if slope(values, times) is not None else None,
            }
    summary_path.write_text(json.dumps(summary, ensure_ascii=False, indent=2))
    print(json.dumps({"summary": str(summary_path), "samples": len(rows),
                      "stop_reason": summary["stop_reason"]}, ensure_ascii=False))
    return 0 if summary["stop_reason"] == "completed" else 3


if __name__ == "__main__":
    raise SystemExit(main())