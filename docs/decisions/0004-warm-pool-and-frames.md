# 0004 — Warm worker pool over a length-prefixed UDS frame protocol

Status: accepted.

## Context

Model load is ~1 s; per-request load would dominate short requests. Python
threads do not scale for CPU-bound synthesis (GIL), and sherpa engines are not
thread-safe.

## Decision

- Workers are **processes**, one engine each, started at boot and primed with a
  short utterance (`warm=true`, `load_ms` reported).
- The front talks to each worker over a **UNIX socket** using
  `u8 type | u32 len | payload` frames: `SYNTH`, `META`, `PCM`, `DONE`,
  `ERROR`, plus `LIST_VOICES` / `LOAD_VOICE` for the sub-provider model.
- Pool size × per-worker threads ≈ core count (default 4 × 8).
- Voice switching is an explicit `LOAD_VOICE`; load time is measured and
  exported as `voice_load_seconds`.

## Consequences

- True parallelism, no GIL contention, deterministic warm state.
- The frame protocol is ~40 lines to reimplement in Rust, which keeps the v2
  option open.
- One process per worker costs ~150–300 MB RSS for Kokoro fp32; sized by config.

## Addendum (2026-12-08)

The iPhone-style "one engine for everything" is not used: a single engine with
`num_threads=16` already saturates the box; the pool exists for *concurrency*
(multiple devices), not for a single request's speed.
