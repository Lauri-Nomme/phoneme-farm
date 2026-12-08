# 0007 — Keep the wire protocol; measure every layer first

Status: accepted (v1.2).

## Context

The v1.1 plan left two open questions:

1. Does the Python→Rust front rewrite change client-visible latency, and where
   does the remaining time actually go?
2. Is the HTTP + UDS frame protocol worth replacing with a persistent binary
   stream (the "v2 protocol" idea)?

`/debug/latency` now records, per request, the queue wait, the SYNTH→META
dispatch time, the worker-internal synthesis start→first-sample time, TTFB and
total. The Android engine logs its own `connect` / `headers` / `first_byte`
breakdown for the same request.

## Measurements (197-char, 4-chunk request; 8 paired runs each)

Server internals, Rust front:

| layer | median | range |
|---|---|---|
| queue wait (free worker available) | 0.001 ms | 0–0.002 |
| dispatch: SYNTH frame → worker META | 0.09 ms | 0.05–0.20 |
| worker first-chunk synthesis (`first_pcm_ms`) | 446 ms | 437–489 |
| front TTFB minus worker `first_pcm_ms` | ≈ 0.5 ms | 0.3–1.5 |
| front total minus worker `synth_ms` | ≈ 0.6 ms | 0.3–1.8 |

Client-side, LAN (`http://192.0.2.10:8777`):

| layer | median | range |
|---|---|---|
| DNS + TCP connect | 4 ms | 1–6 |
| request → response headers (server dequeue + META) | 4 ms | 3–8 |
| headers → first audio (network + HTTP flush) | 45 ms | 8–88 |
| total to first audio | 500 ms | 446–538 |

Client-side, public host over the tunnel:

| layer | median | range |
|---|---|---|
| DNS + TCP connect | 72 ms | 0–100 (0 = pooled connection) |
| request → response headers | 91 ms | 65–138 |
| headers → first audio | 45 ms | 8–88 (same synthesis, more jitter) |
| total to first audio | 640 ms | 594–754 |

## Decision

- **Do not change the protocol.** JSON + length-prefixed frames over UDS and
  HTTP/1.1 chunked PCM cost **well under 2 ms per request** end to end. A
  binary v2 protocol would optimise the 1 % and cannot move the 90 % that is
  first-chunk Kokoro synthesis.
- Keep the front in Rust for consistency and observability (same metrics
  contract, `/debug/latency`), not because aiohttp was slow: both fronts add
  ~1–2 ms.
- Attack TTFB where it lives: shorter first chunk (already 8 words), faster
  first-chunk synthesis (threads/CPU), or a cache for repeated text prefixes.
- Prefer the LAN URL from the phone when it is on the same network; the public
  path adds roughly two round trips (≈150–200 ms) through the tunnel.

## Consequences

- The protocol stays simple and debuggable with `curl` and `nc`.
- Latency work is now measurement-driven: any future change must show up in
  `front_dispatch_seconds`, `tts_ttfb_seconds` or `first_pcm_ms`.
- If concurrency ever becomes the limit, the same `/debug/latency` and
  `tts_queue_wait_seconds` will show it before a protocol rewrite is justified.
