"""Number expansion for speech.

The English Kokoro lexicon contains words, not digits, and OOV tokens are
dropped. Expanding numbers before synthesis keeps them audible.
"""
from __future__ import annotations

import re

_ONES = (
    "zero one two three four five six seven eight nine ten eleven twelve "
    "thirteen fourteen fifteen sixteen seventeen eighteen nineteen"
).split()
_TENS = "_ _ twenty thirty forty fifty sixty seventy eighty ninety".split()


def _below_1000(n: int) -> str:
    parts: list[str] = []
    if n >= 100:
        parts.append(f"{_ONES[n // 100]} hundred")
        n %= 100
        if n:
            parts.append("and")
    if n >= 20:
        tens, ones = divmod(n, 10)
        parts.append(_TENS[tens] + (f"-{_ONES[ones]}" if ones else ""))
    elif n:
        parts.append(_ONES[n])
    return " ".join(parts)


def int_to_words(n: int) -> str:
    if n < 0:
        return "minus " + int_to_words(-n)
    if n == 0:
        return "zero"
    scales = ((1_000_000_000, "billion"), (1_000_000, "million"), (1000, "thousand"))
    parts: list[str] = []
    for value, name in scales:
        if n >= value:
            parts.append(f"{_below_1000(n // value)} {name}")
            n %= value
    if n:
        parts.append(_below_1000(n))
    return " ".join(parts)


def number_to_words(text: str) -> str:
    def repl(match: re.Match[str]) -> str:
        raw = match.group(0)
        raw = raw.replace(",", "")
        if "." in raw:
            whole, frac = raw.split(".", 1)
            whole_words = int_to_words(int(whole)) if whole else "zero"
            frac_words = " ".join(_ONES[int(d)] for d in frac if d.isdigit())
            return f"{whole_words} point {frac_words}"
        try:
            return int_to_words(int(raw))
        except ValueError:
            return raw

    # currency before plain numbers
    text = re.sub(r"\$\s?(\d[\d,]*(?:\.\d+)?)", lambda m: number_to_words(m.group(1)) + " dollars", text)
    text = re.sub(r"€\s?(\d[\d,]*(?:\.\d+)?)", lambda m: number_to_words(m.group(1)) + " euros", text)
    text = re.sub(r"\b\d[\d,]*(?:\.\d+)?\b", repl, text)
    return text
