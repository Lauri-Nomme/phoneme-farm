# 0005 — English Kokoro requires a lexicon; OOV words are silently dropped

Status: superseded by ADR 0006 for the default worker; kept for the Python-worker fallback and as a record of the failure mode.

## Context

The first server prototype synthesised "They discussed the E.U. export rules"
as "They the E.U. export rules": sherpa-onnx's English Kokoro path tokenises
with a **lexicon only** (espeak is used for non-English languages). Words the
lexicon does not contain are logged and skipped:

```
TokenizeFromLexiconStr:753 OOV word skipped: 'discussed'
TokenizeFromLexiconStr:753 OOV word skipped: 'tariffs'
TokenizeFromLexiconStr:753 OOV word skipped: '3'
```

The stock lexicon (`lexicon-us-en.txt`, 178,401 entries) contains base forms
but no inflections and no digits: 7.8 % of tokens were dropped on a sample of
normal news prose. The Android AAR ships espeak and never hits this, so the
phone and the server would otherwise say different things.

Without a lexicon the engine refuses to tokenise English at all:

```
TokenizeSentence:570 No lexicon available. Please provide --kokoro-lexicon.
Generate:443 Failed to convert '…' to token IDs
```

There is no prebuilt Linux sherpa-onnx binary with espeak (releases only ship
`-no-tts` builds), and the pip wheel is built without espeak.

## Options

1. Rebuild sherpa-onnx with `-DSHERPA_ONNX_ENABLE_ESPEAK_NG=ON` and call the C
   API via ctypes. Correct, but a C++ build plus a new binding layer.
2. Augment the lexicon at build time with espeak-generated pronunciations for
   rule-based inflections, and expand digits in the text front-end.
3. Switch the server to a Piper/VITS voice (espeak G2P, no lexicon) — loses the
   Kokoro quality that motivated the project.

## Decision

Option 2 for v1: `scripts/build_lexicon.py` generates inflections
(-s/-es/-ed/-ing/-er/-est/-ly) for the 178k base words, phonemises them in bulk
with the system `espeak-ng` (line-by-line stdin), and writes
`lexicon-aug.txt`. `text.normalise()` expands numbers, decimals, currency and
percent before synthesis, because digits are not words.

Pronunciation cache and a runtime "append + reload" path are deliberately
deferred; the front logs `oov_words` per request so we can see whether the
augmented lexicon is enough before adding complexity.

## Consequences

- One-off build cost (minutes), ~2× lexicon size, slightly longer engine load.
- Remaining OOV: proper nouns, jargon, neologisms — logged, not hidden.
- Pronunciation of inflected forms comes from espeak, base forms from the stock
  lexicon; both are IPA and feed the same token table, so timbre is unchanged.
- If OOV remains material, option 1 (espeak in sherpa) is the clean fix and can
  be dropped in behind the same engine API.
