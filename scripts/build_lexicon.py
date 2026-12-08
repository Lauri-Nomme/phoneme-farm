#!/usr/bin/env python3
"""Build an augmented Kokoro English lexicon.

sherpa-onnx's English Kokoro path uses the lexicon *instead of* espeak for
tokenisation, and silently drops words it does not find ("OOV word skipped").
The stock 178k-entry lexicon has no inflections ("discussed", "tariffs") and no
digits, so real text loses ~8 % of its words.

This script takes the stock lexicon and adds rule-generated inflections
(-s/-es/-ed/-ing/-er/-est/-ly) phonemised by the system `espeak-ng`, which is the
same G2P the Android build uses. One-off cost: a few minutes; the result is a
lexicon that covers normal English prose.

Usage:
  scripts/build_lexicon.py \
      --base models/kokoro-en-v0_19/lexicon-us-en.txt \
      --out  models/kokoro-en-v0_19/lexicon-aug.txt
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
from pathlib import Path

VOWELS = set("aeiou")


def inflections(word: str) -> set[str]:
    """Rule-based inflected forms; pronunciation comes from espeak, not us."""
    w = word.lower()
    if not w.isalpha() or len(w) < 3 or len(w) > 20:
        return set()
    out: set[str] = set()
    if w.endswith(("s", "x", "z", "ch", "sh")):
        out |= {w + "es", w + "ed", w + "ing", w + "er", w + "est"}
    elif w.endswith("y") and len(w) > 3 and w[-2] not in VOWELS:
        out |= {w[:-1] + "ies", w[:-1] + "ied", w + "ing", w + "er", w + "est"}
    elif w.endswith("e"):
        out |= {w + "s", w + "d", w[:-1] + "ing", w + "r", w + "st"}
    else:
        out |= {w + "s", w + "ed", w + "ing", w + "er", w + "est"}
    out |= {w + "ly"}
    return {c for c in out if len(c) <= 24}


def load_words(path: Path) -> dict[str, str]:
    words: dict[str, str] = {}
    with path.open(encoding="utf-8", errors="ignore") as fh:
        for line in fh:
            line = line.rstrip("\n")
            if not line:
                continue
            word = line.split(" ", 1)[0]
            if word:
                words[word.lower()] = line
    return words


def phonemise_batch(words: list[str]) -> list[str]:
    """espeak-ng reads stdin line by line when no -f/--stdin is given."""
    proc = subprocess.run(
        ["espeak-ng", "--ipa=3", "-q"],
        input="\n".join(words) + "\n",
        capture_output=True,
        text=True,
        check=True,
    )
    lines = [ln.strip() for ln in proc.stdout.splitlines()]
    if len(lines) < len(words):
        lines += [""] * (len(words) - len(lines))
    return lines[: len(words)]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", required=True, type=Path)
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--batch", type=int, default=5000)
    ap.add_argument("--limit", type=int, default=0, help="debug: only N base words")
    args = ap.parse_args()

    if not args.base.is_file():
        print(f"base lexicon not found: {args.base}", file=sys.stderr)
        return 1

    started = time.time()
    base = load_words(args.base)
    print(f"base entries: {len(base)}")

    candidates: list[str] = []
    seen: set[str] = set()
    for word in base:
        for form in inflections(word):
            if form in base or form in seen:
                continue
            seen.add(form)
            candidates.append(form)
            if args.limit and len(candidates) >= args.limit:
                break
        if args.limit and len(candidates) >= args.limit:
            break
    print(f"candidates: {len(candidates)}")

    added = 0
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.out.open("w", encoding="utf-8") as out:
        for line in base.values():
            out.write(line + "\n")
        for start in range(0, len(candidates), args.batch):
            batch = candidates[start : start + args.batch]
            phonemes = phonemise_batch(batch)
            for word, ipa in zip(batch, phonemes):
                if not ipa:
                    continue
                out.write(f"{word} {' '.join(ipa)}\n")
                added += 1
            done = start + len(batch)
            if done % 50000 < args.batch:
                print(f"  {done}/{len(candidates)} ({time.time()-started:.0f}s)")

    stats = {
        "base_entries": len(base),
        "candidates": len(candidates),
        "added": added,
        "total": len(base) + added,
        "elapsed_s": round(time.time() - started, 1),
        "out": str(args.out),
    }
    args.out.with_suffix(".stats.json").write_text(json.dumps(stats, indent=2))
    print(json.dumps(stats, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
