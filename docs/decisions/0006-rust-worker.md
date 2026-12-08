# 0006 — Synthesis worker in Rust, built against sherpa-onnx from source

Status: accepted (v1.1).

## Context

Two problems with the Python worker:

1. The pip wheel of sherpa-onnx cannot tokenise English Kokoro without a
   lexicon, so OOV words are dropped (ADR 0005) and we had to ship a 1.17 M-entry
   augmented lexicon (49 MB, +3.6 s engine load).
2. The runtime depended on a Python wheel for the hottest path, and the front
   already had to speak a custom frame protocol to it.

The sherpa-onnx source builds espeak-ng in whenever `SHERPA_ONNX_ENABLE_TTS=ON`
(`include(espeak-ng-for-piper)`), which is exactly what the Android AAR does.
A local build therefore synthesises OOV words and numbers with no lexicon:
verified with `sherpa-onnx-offline-tts` — "They discussed tariffs of 3.5
percent." produced 2.80 s of audio, RTF 0.195, no OOV warnings.

## Decision

- Build sherpa-onnx from source with TTS (`scripts/build_sherpa.sh`);
- implement the worker in **Rust** (`rust/worker/`) speaking the existing
  frame protocol, calling the C API through a 60-line C shim
  (`pf_shim.c`) that owns the config struct tree;
- keep the Python worker as a fallback (`PF_WORKER_BIN` unset), for machines
  where building the C++ is not desirable.

## Consequences

| | Python worker + lexicon | Rust worker + espeak |
|---|---|---|
| engine load | 3.6 s | 0.71 s |
| first audio (197 chars) | 879 ms p50 | 925 ms p50 (same run conditions ±noise) |
| RTF | 0.196 | 0.183 |
| OOV words | needs 49 MB augmentation | espeak, none dropped |
| runtime deps | sherpa-onnx wheel | libsherpa-onnx-c-api.so + onnxruntime |

The front stays Python (aiohttp, metrics); only the synthesis hop is Rust, so
the v2 "Rust front" question remains open and separate.
