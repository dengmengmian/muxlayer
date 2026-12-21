#!/usr/bin/env python3
"""Summarize a p1-ticket-soak JSONL sample file.

Usage: python3 scripts/analyze-ticket-soak.py SAMPLES PING [OUTPUT_JSON]

The summary is derived only from observed status samples and the ping log; it
does not infer success from a connected flag alone.
"""

import json
import sys
from pathlib import Path


def load_samples(path):
    return [json.loads(line) for line in Path(path).read_text().splitlines() if line.strip()]


def parse_ping(path):
    text = Path(path).read_text(errors="replace")
    transmitted = received = 0
    loss = None
    rtt = None
    for line in text.splitlines():
        if "packets transmitted" in line:
            parts = [part.strip() for part in line.split(",")]
            try:
                transmitted = int(parts[0].split()[0])
                received = int(parts[1].split()[0])
                loss = float(parts[2].split("%")[0])
            except (ValueError, IndexError):
                pass
        if line.startswith("rtt "):
            rtt = line.strip()
    return {"transmitted": transmitted, "received": received,
            "loss_percent": loss, "rtt": rtt}


def summarize_side(name, samples):
    renewals = []
    states = {}
    errors = {}
    generations = set()
    registrations = {}
    last_expiry = 0
    renewal_failures = 0
    rekeys = 0
    keepalive = 0
    send_failures = 0
    wss_reconnects = 0
    decrypt_failures = 0
    direct_probes = 0
    sessions = set()
    last_renew_at = None
    for sample in samples:
        status = sample.get(name) or {}
        state = status.get("state")
        states[state] = states.get(state, 0) + 1
        error = status.get("error")
        if error:
            key = str(error.get("code"))
            errors[key] = errors.get(key, 0) + 1
        ticket = status.get("relay_ticket") or {}
        if ticket:
            generation = ticket.get("generation")
            if generation is not None:
                generations.add(generation)
            registrations[ticket.get("registration")] = \
                registrations.get(ticket.get("registration"), 0) + 1
            last_expiry = max(last_expiry, ticket.get("expires_at_ms") or 0)
            renewal_failures = max(renewal_failures, ticket.get("renewal_failures") or 0)
            renew_at = ticket.get("last_renewal_at_ms")
            if renew_at and renew_at != last_renew_at:
                renewals.append({"at_ms": renew_at, "generation": generation})
                last_renew_at = renew_at
        rekeys = max(rekeys, status.get("rekeys_completed") or 0)
        keepalive = max(keepalive, status.get("keepalive_timeouts") or 0)
        send_failures = max(send_failures, status.get("send_failures") or 0)
        wss_reconnects = max(wss_reconnects, status.get("wss_reconnects") or 0)
        decrypt_failures = max(decrypt_failures, status.get("decrypt_failures") or 0)
        direct_probes = max(direct_probes, status.get("direct_probes") or 0)
        if status.get("session_id"):
            sessions.add(status["session_id"])
    intervals = []
    for previous, current in zip(renewals, renewals[1:]):
        intervals.append(current["at_ms"] - previous["at_ms"])
    return {
        "states": states,
        "error_codes": errors,
        "sessions": sorted(sessions),
        "ticket_generations": sorted(generations),
        "ticket_registrations": registrations,
        "renewal_events": renewals,
        "renewal_intervals_ms": intervals,
        "renewal_failures": renewal_failures,
        "last_expires_at_ms": last_expiry,
        "rekeys_completed": rekeys,
        "keepalive_timeouts": keepalive,
        "send_failures": send_failures,
        "wss_reconnects": wss_reconnects,
        "decrypt_failures": decrypt_failures,
        "direct_probes": direct_probes,
    }


def main():
    if len(sys.argv) < 3:
        print(__doc__, file=sys.stderr)
        return 2
    samples = load_samples(sys.argv[1])
    ping = parse_ping(sys.argv[2])
    first = samples[0] if samples else {}
    last = samples[-1] if samples else {}
    summary = {
        "sample_count": len(samples),
        "first_sample_ts": first.get("ts"),
        "last_sample_ts": last.get("ts"),
        "duration_seconds": (last.get("ts", 0) - first.get("ts", 0)) if samples else 0,
        "initiator": summarize_side("initiator", samples),
        "responder": summarize_side("responder", samples),
        "relay_first": first.get("relay"),
        "relay_last": last.get("relay"),
        "cpu_rss_samples": {
            "initiator": [s.get("initiator_process") for s in samples
                          if s.get("initiator_process")],
            "responder": [s.get("responder_process") for s in samples
                          if s.get("responder_process")],
        },
        "ping": ping,
    }
    text = json.dumps(summary, indent=2)
    if len(sys.argv) > 3:
        Path(sys.argv[3]).write_text(text + "\n")
    print(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
