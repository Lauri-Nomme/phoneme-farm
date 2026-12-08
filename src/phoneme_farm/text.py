"""Text preparation for speech: normalisation and conservative sentence splitting.

The splitter exists because sherpa-onnx's own splitter breaks on abbreviations and
initials ("Robert J. Green" -> "Robert J.", "Green"), which both hurts prosody and
makes per-sentence streaming useless. Normalising first and splitting on real
sentence ends gives us a stable unit for streaming.
"""
from __future__ import annotations

import re

from .numbers import number_to_words

_ABBREVIATIONS = {
    "mr", "mrs", "ms", "dr", "prof", "rev", "sen", "rep", "gov", "gen", "lt",
    "col", "capt", "sgt", "jr", "sr", "st", "vs", "etc", "approx", "fig", "no",
    "inc", "ltd", "co", "dept", "univ", "ave", "blvd", "rd", "jan", "feb", "mar",
    "apr", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec", "am", "pm",
}  # fmt: skip

_EXPANSIONS = {
    r"\bMr\.": "Mister",
    r"\bMrs\.": "Missus",
    r"\bMs\.": "Miz",
    r"\bDr\.": "Doctor",
    r"\bProf\.": "Professor",
    r"\bRev\.": "Reverend",
    r"\bSen\.": "Senator",
    r"\bRep\.": "Representative",
    r"\bGov\.": "Governor",
    r"\bGen\.": "General",
    r"\bLt\.": "Lieutenant",
    r"\bCol\.": "Colonel",
    r"\bCapt\.": "Captain",
    r"\bSgt\.": "Sergeant",
    r"\bJr\.": "Junior",
    r"\bSr\.": "Senior",
    r"\bSt\.": "Saint",
    r"\bvs\.": "versus",
    r"\betc\.": "et cetera",
    r"\bapprox\.": "approximately",
    r"\bFig\.": "Figure",
    r"\bNo\.": "Number",
    r"\bInc\.": "Incorporated",
    r"\bLtd\.": "Limited",
    r"\bDept\.": "Department",
    r"\bUniv\.": "University",
    r"\bAve\.": "Avenue",
    r"\bBlvd\.": "Boulevard",
    r"\bRd\.": "Road",
    r"\bJan\.": "January",
    r"\bFeb\.": "February",
    r"\bMar\.": "March",
    r"\bApr\.": "April",
    r"\bJun\.": "June",
    r"\bJul\.": "July",
    r"\bAug\.": "August",
    r"\bSept?\.": "September",
    r"\bOct\.": "October",
    r"\bNov\.": "November",
    r"\bDec\.": "December",
    r"\be\.g\.": "for example",
    r"\bi\.e\.": "that is",
}


def normalise(text: str) -> str:
    """Rewrite the spoken form without touching the caller's text."""
    out = text.strip()
    if not out:
        return out
    # markdown / list leftovers
    out = re.sub(r"^#{1,6}\s*", "", out)
    out = re.sub(r"^[•\-*]\s+", "", out)
    out = re.sub(r"\*+([^*]+)\*+", r"\1", out)
    out = re.sub(r"\[[^\]]{0,40}\]", " ", out)
    for pattern, replacement in _EXPANSIONS.items():
        out = re.sub(pattern, replacement, out)
    # dotted initialisms: U.S.A. -> U S A ; p.m. -> p m
    out = re.sub(
        r"\b(?:[A-Za-z]\.){2,}",
        lambda m: m.group(0).replace(".", " ").strip(),
        out,
    )
    # single initial before a name / at the end
    out = re.sub(r"\b([A-Z])\.(?=\s+[A-Z])", r"\1", out)
    out = re.sub(r"\b([A-Z])\.(?=\s*$)", r"\1", out)
    # pauses
    out = re.sub(r"…|\.\.\.", ", ", out)
    out = re.sub(r"\s*[—–]\s*", ", ", out)
    out = out.replace("·", ", ")
    out = re.sub(r"\s*&\s*", " and ", out)
    out = out.replace("%", " percent")
    out = re.sub(r"https?://\S+", "link", out)
    out = re.sub(r"\bwww\.\S+", "link", out)
    out = number_to_words(out)
    out = re.sub(r"[ \t]+", " ", out)
    return out.strip()


def split_sentences(text: str, max_chars: int = 220) -> list[str]:
    """Split at real sentence ends; never inside initials/abbreviations/decimals."""
    pieces: list[str] = []
    current: list[str] = []
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        current.append(ch)
        if ch not in ".!?…":
            i += 1
            continue
        j = i + 1
        while j < n and text[j] in ".!?…\"”’)]":
            current.append(text[j])
            j += 1
        next_is_space = j >= n or text[j].isspace()
        before = "".join(current).rstrip(".!?…\"”’)]")
        m = re.search(r"([A-Za-z][A-Za-z.'\-]*)$", before) if before else None
        token = m.group(1) if m else ""
        word = token.lower()
        # Only an uppercase single letter is a name initial ("J. Green").
        # Lowercase "m." at the end of "p m." (a normalised initialism) does
        # end the sentence.
        single_initial = len(token) == 1 and token.isalpha() and token.isupper()
        # "U.S." / "p.m." — the dot is part of an initialism, not a sentence end
        dotted = "." in token
        decimal = 0 < i < n - 1 and text[i - 1].isdigit() and text[i + 1].isdigit()
        real_end = (
            next_is_space
            and not single_initial
            and not decimal
            and not dotted
            and word not in _ABBREVIATIONS
        )
        if real_end or len(current) >= max_chars:
            piece = "".join(current).strip()
            if piece:
                pieces.append(piece)
            current = []
        i = j
    if current:
        piece = "".join(current).strip()
        if piece:
            pieces.append(piece)

    bounded: list[str] = []
    for piece in pieces:
        rest = piece
        while len(rest) > max_chars:
            window = rest[:max_chars]
            cut = max(window.rfind(","), window.rfind(";"), window.rfind(":"))
            if cut < 40:
                bounded.append(rest[:max_chars].strip())
                rest = rest[max_chars:].strip()
            else:
                bounded.append(rest[: cut + 1].strip())
                rest = rest[cut + 1 :].strip()
        if rest:
            bounded.append(rest)
    return bounded


def prepare(
    text: str,
    max_chars: int = 220,
    first_chunk_words: int = 0,
) -> list[str]:
    """Normalise then split; the unit the engine streams.

    `first_chunk_words` caps the first chunk at a word boundary and appends a
    comma for clause intonation. Kokoro emits no audio before a sentence is
    fully generated, so time-to-first-audio equals the first chunk's synthesis
    time; a shorter first chunk is the only way to start sooner.
    """
    pieces = split_sentences(normalise(text), max_chars=max_chars)
    if first_chunk_words > 0 and pieces:
        words = pieces[0].split()
        if len(words) > first_chunk_words:
            head = " ".join(words[:first_chunk_words]).rstrip(",:;")
            tail = " ".join(words[first_chunk_words:])
            if not head.endswith((".", "!", "?")):
                head += ","
            pieces = [head, tail] + pieces[1:]
    return [p for p in pieces if p]
