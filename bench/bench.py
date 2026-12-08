#!/usr/bin/env python3
"""Latency/throughput harness for phoneme-farm.

Measures, per request: time to first audio byte, total time, bytes, audio
duration and RTF. Runs N requests at a given concurrency and prints p50/p95.

Usage:
  bench/bench.py --runs 20 --concurrency 1
  bench/bench.py --runs 50 --concurrency 4 --text-file bench/sample.txt --json out.json
"""
from __future__ import annotations

import argparse
import asyncio
import json
import statistics
import sys
import time
import urllib.parse

import aiohttp

DEFAULT_TEXT = (
    "Robert J. Green met with the U.S. delegation at 8 p.m. on Jan. 5. "
    "They discussed the E.U. export rules, the U.N. report, and the price of "
    "3.5 percent tariffs. The meeting ended without a statement."
)


async def one(
    session: aiohttp.ClientSession, url: str, text: str, voice: str, speed: float
) -> dict:
    params = {"text": text, "voice": voice, "speed": str(speed)}
    started = time.perf_counter()
    first_byte = None
    total = 0
    try:
        async with session.get(url, params=params) as resp:
            if resp.status != 200:
                body = await resp.text()
                return {
                    "ok": False,
                    "status": resp.status,
                    "error": body[:200],
                    "ttfb_ms": None,
                    "total_ms": (time.perf_counter() - started) * 1000,
                    "bytes": 0,
                }
            async for chunk in resp.content.iter_any():
                if first_byte is None:
                    first_byte = time.perf_counter()
                total += len(chunk)
    except Exception as exc:  # noqa: BLE001
        return {
            "ok": False,
            "status": None,
            "error": repr(exc),
            "ttfb_ms": None,
            "total_ms": (time.perf_counter() - started) * 1000,
            "bytes": 0,
        }
    ended = time.perf_counter()
    sample_rate = int(resp.headers.get("X-Sample-Rate", "24000"))
    audio_s = total / 2 / sample_rate
    ttfb = (first_byte - started) if first_byte else None
    wall = ended - started
    return {
        "ok": True,
        "status": 200,
        "ttfb_ms": ttfb * 1000 if ttfb is not None else None,
        "total_ms": wall * 1000,
        "bytes": total,
        "audio_s": audio_s,
        "rtf": wall / audio_s if audio_s else None,
    }


def pct(values: list[float], p: float) -> float | None:
    if not values:
        return None
    values = sorted(values)
    idx = min(len(values) - 1, int(round((p / 100) * (len(values) - 1))))
    return values[idx]


async def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--url", default="http://127.0.0.1:8777/tts")
    ap.add_argument("--voice", default="af")
    ap.add_argument("--speed", type=float, default=1.0)
    ap.add_argument("--runs", type=int, default=10)
    ap.add_argument("--concurrency", type=int, default=1)
    ap.add_argument("--warmup", type=int, default=1)
    ap.add_argument("--text", default=DEFAULT_TEXT)
    ap.add_argument("--text-file")
    ap.add_argument("--json")
    args = ap.parse_args()

    text = open(args.text_file).read() if args.text_file else args.text
    text = " ".join(text.split())
    if not text:
        print("empty text", file=sys.stderr)
        return 2

    async with aiohttp.ClientSession(
        timeout=aiohttp.ClientTimeout(total=300)
    ) as session:
        for _ in range(args.warmup):
            await one(session, args.url, text, args.voice, args.speed)

        sem = asyncio.Semaphore(args.concurrency)
        results: list[dict] = []

        async def run() -> None:
            async with sem:
                results.append(
                    await one(session, args.url, text, args.voice, args.speed)
                )

        started = time.perf_counter()
        await asyncio.gather(*(run() for _ in range(args.runs)))
        wall = time.perf_counter() - started

    ok = [r for r in results if r["ok"]]
    failed = [r for r in results if not r["ok"]]
    ttfb = [r["ttfb_ms"] for r in ok if r["ttfb_ms"] is not None]
    total = [r["total_ms"] for r in ok]
    rtf = [r["rtf"] for r in ok if r["rtf"]]
    audio = [r["audio_s"] for r in ok if r.get("audio_s")]

    summary = {
        "runs": args.runs,
        "concurrency": args.concurrency,
        "ok": len(ok),
        "failed": len(failed),
        "wall_s": round(wall, 2),
        "chars": len(text),
        "audio_s_p50": round(statistics.median(audio), 2) if audio else None,
        "ttfb_ms": {
            "p50": round(pct(ttfb, 50), 1) if ttfb else None,
            "p95": round(pct(ttfb, 95), 1) if ttfb else None,
            "min": round(min(ttfb), 1) if ttfb else None,
            "max": round(max(ttfb), 1) if ttfb else None,
        },
        "total_ms": {
            "p50": round(pct(total, 50), 1) if total else None,
            "p95": round(pct(total, 95), 1) if total else None,
        },
        "rtf_p50": round(statistics.median(rtf), 3) if rtf else None,
        "errors": [r.get("error") for r in failed][:5],
    }
    print(json.dumps(summary, indent=2))
    if args.json:
        with open(args.json, "w") as fh:
            json.dump({"summary": summary, "results": results}, fh, indent=2)
    return 0 if not failed else 1


if __name__ == "__main__":
    raise SystemExit(asyncio.run(main()))
