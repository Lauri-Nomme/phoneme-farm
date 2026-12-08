# Design — phoneme-farm

Status: v1.2 — Rust front + Rust workers, protocol unchanged (ADR 0007).
Last measurement: 2026-12-08.

## 1. Problem

Kokoro-82M on a OnePlus 8 Pro (SD865, Android 14) runs at **RTF ≈ 1.6** with 4
threads: 4.2 s to first audio for a 197-character request even with native
streaming, and audible gaps when a sentence takes longer to generate than to
play. The same model on an i7-14700K runs at **RTF ≈ 0.28**, first audio
**≈ 0.6 s**.

Borrowing the server's CPU turns the phone into a thin client. The phone keeps
its local engine as a fallback.

## 2. Goals / non-goals

Goals:

- One stable wire protocol for streaming speech to Android, usable from a TTS
  engine (`onSynthesizeText` → `audioAvailable`) and from a normal app.
- Warm models: no per-request model load; voice switches are explicit and
  measured.
- Voice metadata rich enough for a client to list voices, languages, speakers
  and capabilities, and to act as a sub-provider inside a larger engine.
- Observability good enough to answer "why was that request slow?" without
  guessing: TTFB, synthesis time, audio duration, RTF, queue wait, per-worker
  state, errors, voice load time.
- A documented path from Python (correct, fast to iterate) to Rust (latency),
  driven by measurements rather than fashion.

Non-goals (v1): authentication beyond a shared token, multi-tenant quotas,
voice cloning, SSML, prosody control, offline app-side caching.

## 3. Architecture v1

```
┌────────────┐  HTTP/1.1, chunked PCM16LE mono
│  Android   │──────────────────────────────────────┐
│ TTS engine │  GET /tts?text&voice&speed&sid       │
└────────────┘                                      ▼
                                        ┌──────────────────────┐
                                        │ front (axum, Rust)   │
                                        │  /tts /voices /health│
                                        │  /metrics /status    │
                                        │  /debug/config       │
                                        │  /debug/latency      │
                                        └──────────┬───────────┘
                                                   │ acquire warm worker
                                                   │ frame protocol over UDS
                     ┌─────────────────────────────┼──────────────────────────┐
                     ▼                             ▼                          ▼
              ┌────────────┐                ┌────────────┐             ┌────────────┐
              │ worker 0   │                │ worker 1   │    …        │ worker N-1 │
              │ sherpa-onnx│                │ sherpa-onnx│             │ sherpa-onnx│
              │ warm model │                │ warm model │             │ warm model │
              └────────────┘                └────────────┘             └────────────┘
```

- **Front** is async, owns HTTP, metrics, access logs, chunking, cancellation
  (client disconnect → close worker socket). Since v1.2 it is Rust (`axum`),
  with the same endpoints, metric names and JSON log shape as the Python front
  it replaced; the Python front remains in the tree as the reference
  implementation and for comparison.
- **Workers** are separate *processes* (Rust by default since v1.1, Python as
  fallback) — both speak the same frame protocol: sherpa-onnx synthesis is CPU-bound and
  Python holds the GIL; processes give true parallelism and let each engine use
  `num_threads` without contention. Each worker loads its model once at boot
  and synthesises a priming sentence (`load_ms`, `warm=true` in `/status`).
- **Pool** size × per-worker threads is kept near the core count
  (default: 4 workers × 8 threads).

### 3.1 Voice registry (sub-provider model)

`voices.py` exposes providers → voices. A voice id is a short stable name
(`af`, `af_bella`, …); metadata:

```json
{
  "id": "af",
  "provider": "local-kokoro-en",
  "model": "kokoro-en-v0_19",
  "family": "kokoro",
  "language": "en-us",
  "sample_rate": 24000,
  "speakers": [{"id": 0, "name": "af"}, …],
  "capabilities": {"streaming": true, "multi_speaker": true},
  "status": "warm"
}
```

The front merges registry metadata with pool state (`warm`, `loaded_on`), so a
client (HayaiTTS) can present remote voices in the same list as local ones.

Future providers (a second box, a cloud API, a different model family) register
the same way; the engine treats them as sub-providers and routes by voice id.

### 3.2 Wire protocol v1 (client ↔ front)

`GET /tts?text=…&voice=…&speed=…&sid=…`

- `200`, `Transfer-Encoding: chunked`, `Content-Type: audio/L16`,
  `X-Sample-Rate: 24000`, `X-Channels: 1`, `X-Voice: af`, `X-Request-Id: …`.
- Body: raw signed 16-bit little-endian mono PCM, chunk boundaries arbitrary
  (one chunk per synthesised sentence today).
- Cancellation: close the connection. The front closes the worker socket; the
  worker stops generating at the next callback.
- Errors: `4xx` before headers; mid-stream failures end the body and are
  counted as `tts_requests_total{status="stream_error"}`.

Rationale and alternatives: `docs/decisions/0001-wire-protocol.md`.

### 3.3 Worker protocol (front ↔ worker)

Length-prefixed binary frames over a UNIX socket (one socket per worker):

```
request : u8 type=0x01, u32 len, JSON {request_id, text, voice, sid, speed}
response: u8 type, u32 len, payload
  0x10 META  JSON {sample_rate, voice, sid, load_ms, worker_pid}
  0x11 PCM   raw s16le
  0x12 DONE  JSON {audio_ms, synth_ms, rtf}
  0x13 ERROR JSON {message}
```

Why not threads: GIL + per-model memory. Why not HTTP: this is a private,
latency-sensitive hop we can bend later; the frame protocol is trivial to
re-implement in Rust.

## 4. Observability contract

Metrics (Prometheus, `phoneme_farm_` prefix):

| metric | type | labels |
|---|---|---|
| `tts_requests_total` | counter | `voice`, `status` |
| `tts_ttfb_seconds` | histogram | `voice` |
| `tts_synth_seconds` | histogram | `voice` |
| `tts_audio_seconds` | histogram | `voice` |
| `tts_rtf` | histogram | `voice` |
| `tts_queue_wait_seconds` | histogram | — |
| `tts_bytes_out` | counter | `voice` |
| `voice_load_seconds` | histogram | `voice` |
| `worker_busy` | gauge | `worker` |
| `worker_up` | gauge | `worker` |
| `http_requests_total` | counter | `path`, `method`, `status` |

Access log (JSON, stdout):

```json
{"ts":"…","event":"tts","request_id":"…","voice":"af","chars":197,
 "ttfb_ms":586,"total_ms":3320,"audio_ms":11670,"rtf":0.285,
 "worker":2,"status":"ok"}
```

`GET /status` returns the pool as JSON: per-worker pid, model, loaded voice,
warm flag, load time, requests served, current busy state. `/debug/config`
returns effective settings (no secrets).

Traces: `X-Request-Id` is generated per request and propagated into worker
frames and logs, so a slow request can be followed across the hop.

## 5. Measurements

### 5.1 Model / precision (this box, 16 threads, 55-char text)

| model | audio | synth | RTF |
|---|---|---|---|
| kokoro-int8-multi-lang-v1_1 | 5.06 s | 3.22 s | 0.637 |
| kokoro-en-v0_19 (fp32) | 5.48 s | 1.22 s | **0.222** |

int8 is ~3× slower on x86 as well (the model is mixed precision and pays
activation-quantisation overhead). The server uses **fp32**.

### 5.2 End-to-end, Python v1 (front + pool, 8 threads/worker, 197 chars)

| scenario | TTFB p50 / p95 | total p50 | RTF p50 |
|---|---|---|---|
| 1 worker, 1 request at a time | 879 / 1013 ms | 2.52 s | 0.196 |
| 2 workers, 4 concurrent requests | 4 397 / 5 490 ms | 6.60 s | 0.514 |

Single-request TTFB is the first sentence's synthesis; concurrency 4 with 2
workers is queue bound, as expected (add workers for throughput).

### 5.4 Per-layer latency, v1.2 (Rust front, phone as client)

Method: 8 paired runs per path; `/debug/latency` on the server and the
engine's `remote timing connect=… headers=… first_byte=…` log line on the
phone for the *same* request.

Server internals:

| layer | median | range |
|---|---|---|
| queue wait | 0.001 ms | 0–0.002 |
| SYNTH frame → worker META (`dispatch_ms`) | 0.09 ms | 0.05–0.20 |
| worker first-chunk synthesis (`first_pcm_ms`) | 446 ms | 437–489 |
| front TTFB − `first_pcm_ms` | ≈ 0.5 ms | 0.3–1.5 |
| front total − worker `synth_ms` | ≈ 0.6 ms | 0.3–1.8 |

Phone → server, same LAN:

| layer | median | range |
|---|---|---|
| DNS + TCP connect | 4 ms | 1–6 |
| request → response headers | 4 ms | 3–8 |
| headers → first audio (network + flush) | 45 ms | 8–88 |
| **total to first audio** | **500 ms** | 446–538 |

Phone → server via the public hostname (packets leave the LAN and come back
through the tunnel):

| layer | median | range |
|---|---|---|
| DNS + TCP connect | 72 ms | 0–100 (0 = pooled connection) |
| request → response headers | 91 ms | 65–138 |
| headers → first audio | 45 ms | 8–88 |
| **total to first audio** | **640 ms** | 594–754 |

Conclusions:

- **~90 % of TTFB is Kokoro's first chunk** (`first_pcm_ms`); everything the
  server controls (queue, protocol, HTTP framing, front runtime) is ≈ 1 ms.
- The 8-word first chunk is what moved TTFB from 850 ms to ~450–500 ms; going
  shorter trades prosody for tens of milliseconds.
- The public path costs about two round trips (≈150–200 ms). A phone on the
  same LAN should use the LAN address.
- Python front → Rust front changed client-visible TTFB by less than the
  run-to-run noise; the reasons for Rust are consistency and instrumentation,
  not raw speed.

### 5.2.1 Rust worker (v1.1, no lexicon, espeak)

| scenario | TTFB p50 / p95 | total p50 | RTF p50 |
|---|---|---|---|
| 2 workers, serial, 10 runs | 925 / 1095 ms | 2.32 s | 0.183 |

Engine load 0.71 s (vs 3.57 s with the augmented lexicon). Same audio for the
same text, OOV words included. The Rust worker is the default; the Python
worker remains for hosts without the C++ build.

HTTP overhead is ~2 ms: access log `synth_ms=2275` vs `total_ms=2277` for the
same request. The wire protocol is not the bottleneck for single requests.

TTFB = first sentence synthesis. Because RTF < 1, playback never starves after
the first chunk.

### 5.3 Lexicon iteration (2026-12-08, superseded by ADR 0006)

The first end-to-end run dropped 7.8 % of words because English Kokoro
tokenises via a lexicon and skips unknown words (ADR 0005). After building
`lexicon-aug.txt` (1 169 224 entries, espeak-generated inflections) and adding
number expansion:

- same text, audio 10.95 s → 12.90 s (the previously dropped words are spoken)
- OOV warnings for that text: none
- engine load 1.07 s → 3.57 s (parsing 1.17 M lexicon lines, once per worker)



### 5.3 Reference points (the phone we are replacing)

| path | first audio | RTF |
|---|---|---|
| phone, Kokoro int8, native streaming | 4.2 s | ~1.6 |
| phone, Kokoro fp32 | 3.6 s | ~1.5 |
| phone, Kitten micro | 1.4 s | ~0.4 |

## 6. Where the time goes (v1 profiling)

Per 197-char request: TTFB 586 ms, total 3 320 ms, audio 11 670 ms.

- ≥95 % of wall time is sherpa-onnx compute inside the worker.
- HTTP framing, JSON parsing and UDS frame copies are single-digit ms.
- Model load is 0 (warm) and voice switches are the only cold path.

Therefore the next latency lever is **not** the protocol, but the model and
parallelism; the protocol work matters for *jitter* and for many small
requests (sentence-at-a-time clients).

## 7. Iteration plan

1. **v1 (done)** — HTTP chunked PCM, warm pool, metrics, JSON logs.
2. **v1.1** — per-sentence server-side splitting + normalisation (initials,
   abbreviations) so TTFB is bounded by the *first clause*, not the first
   sentence; cache by (text, voice, speed) hash; `/voices` capability flags.
3. **v2 protocol** — measure HTTP/1.1 chunked vs a persistent binary stream
   (length-prefixed: `u32 request_id | JSON header | PCM frames | END`) over
   TCP; keep HTTP for compatibility. Success criterion: lower p99 TTFB and
   lower per-request overhead at 20+ concurrent requests, not raw RTF.
   Note from v1: HTTP overhead is ~2 ms per request; the case for v2 is
   connection reuse and cancellation semantics, not throughput.
4. **Rust front** — same wire protocol, `tokio` + `axum` (or raw `tokio` TCP),
   proxying to the Python workers over the frame protocol. Success criterion:
   p99 TTFB and CPU overhead at high concurrency; synthesis stays in workers.
   If the Rust front cannot beat Python by >15 % on p99, stop at Python.
5. **Native Rust end-to-end** (optional) — done for the hot path in v1.1
   (Rust worker via the C API); the Python front remains as a reference.

Measured outcomes: the Rust front and the Python front differ by ~1 ms per
request, and the HTTP+UDS protocol by <2 ms, so the v2 binary protocol was
rejected (ADR 0007). See `docs/decisions/0002-python-first.md`,
`0006-rust-worker.md` and `0007-protocol-and-layers.md`.

## 7.1 Iteration log

| date | change | evidence |
|---|---|---|
| 2026-12-08 | v1 front + warm pool + metrics | TTFB 879 ms p50, RTF 0.196, HTTP overhead 2 ms |
| 2026-12-08 | lexicon augmentation (ADR 0005) | OOV 7.8 % → 0 on sample; load 1.1 s → 3.6 s |
| 2026-12-08 | number expansion in the text front-end | "3.5 percent" is now spoken |
| 2026-12-08 | sherpa-onnx built from source with espeak (ADR 0006) | OOV solved without a lexicon |
| 2026-12-08 | Rust synthesis worker (same frame protocol) | load 3.6 s → 0.71 s, RTF 0.196 → 0.183 |
| 2026-12-08 | first streaming chunk capped at 8 words | TTFB 850 ms → 450–480 ms on the phone |
| 2026-12-08 | Rust front (axum), `/debug/latency` (ADR 0007) | same endpoints/metrics; protocol+HTTP ≈ 1 ms |
| 2026-12-08 | systemd + public port + runtime client URL | survives reboot; URL set by broadcast, no rebuild |

## 8. Failure modes

| failure | behaviour |
|---|---|
| worker crash | pool marks it down, respawns; in-flight request errors with 502; metric `worker_up{…}=0` |
| voice load failure | 400 with message; worker stays on previous voice |
| client disconnect | worker socket closed, generation stops at next chunk callback |
| server down | Android engine falls back to the local voice (engine-side) |
| slow network | TTFB grows by RTT; audio pacing unaffected (RTF < 1) |
| worker busy (one connection per worker) | requests queue; `tts_queue_wait_seconds` shows it |
| idle worker closes its 300 s socket | pool PINGs on acquire, reconnects transparently; no 502 |
| stale client URL after a move | client re-reads the URL per utterance; no restart needed |

## 9. Security

LAN-only by default (`0.0.0.0:8777`, no auth). For off-LAN use: nginx TLS +
`Authorization: Bearer` checked by the front (planned), rate limit, and never
log the text at info level (only char counts + a hash prefix).
