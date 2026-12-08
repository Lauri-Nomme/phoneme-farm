#!/usr/bin/env python3
"""Fetch /debug/latency and print the per-layer summary.

    ./bench/layers.py [--url URL] [--limit N] [--json]
"""
from __future__ import annotations

import argparse
import json
import urllib.request

FIELDS = [
    ("queue_ms", "queue wait"),
    ("dispatch_ms", "SYNTH -> META"),
    ("first_pcm_ms", "first chunk synth"),
    ("ttfb_ms", "server TTFB"),
    ("synth_ms", "total synth"),
    ("total_ms", "server total"),
    ("rtf", "RTF"),
]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--url", default="http://127.0.0.1:8777")
    parser.add_argument("--limit", type=int, default=50)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()

    with urllib.request.urlopen(
        f"{args.url.rstrip('/')}/debug/latency?limit={args.limit}", timeout=10
    ) as response:
        payload = json.load(response)

    if args.json:
        print(json.dumps(payload, indent=2))
        return

    summary = payload.get("summary", {})
    print(f"{payload.get('count', 0)} requests\n")
    print(f"{'layer':<20}{'p50':>10}{'p95':>10}{'min':>10}{'max':>10}{'n':>5}")
    for key, label in FIELDS:
        stats = summary.get(key)
        if not stats:
            continue
        print(
            f"{label:<20}{stats['p50']:>10.2f}{stats['p95']:>10.2f}"
            f"{stats['min']:>10.2f}{stats['max']:>10.2f}{stats['n']:>5}"
        )


if __name__ == "__main__":
    main()
