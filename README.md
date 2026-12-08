# phoneme-farm

> Your phone's larynx, outsourced.

A warm, streaming text-to-speech server that lets an Android TTS engine
(HayaiTTS fork) borrow the CPU of a real machine instead of burning its battery
on an 82M-parameter model.

```
Android TTS engine ──HTTP chunked PCM──▶ phoneme-farm front
                                             │  length-prefixed frames
                                             ▼
                                     worker pool (warm engines)
```

## Why

Kokoro-82M runs at ~1.6× real time on a 2020 phone: 4 s to first audio and
audible gaps. On this box (i7-14700K) the same model runs at RTF ~0.28 with
~0.6 s to first audio, so the phone becomes a thin client.

## Status

- v1: Python front + worker pool, warm models, voice registry, Prometheus
  metrics, JSON logs, chunked PCM16 protocol. **Usable.**
- v1.1: Rust synthesis worker built against sherpa-onnx from source with
  espeak-ng — no lexicon, no Python wheel on the hot path. Engine load 0.7 s,
  RTF 0.18. Python worker remains as a fallback.
- v1.2: Rust front (`axum`) with the same endpoints, metric names and JSON
  logs, plus `/debug/latency` (queue → dispatch → first chunk → total).
  Per-layer measurements are in `docs/DESIGN.md` §5.4; the HTTP+UDS protocol
  costs ~1 ms, so it stays (ADR 0007). systemd unit in `packaging/`, deployment
  in `docs/DEPLOY.md`, client URL configurable at runtime (`docs/CLIENT.md`).

## Quick start

```bash
python3 -m venv venv && . venv/bin/activate
pip install -r requirements.txt

# models (not in git): Kokoro fp32 (no lexicon needed with the Rust worker)
export PHONEME_FARM_MODEL_DIR=$HOME/dev/phoneme-farm/models/kokoro-en-v0_19

# Rust worker: sherpa-onnx from source (espeak-ng included) ~10 min
./scripts/build_sherpa.sh
./scripts/build_worker_rs.sh
cargo build --release --manifest-path rust/front/Cargo.toml

PF_WORKER_BIN=$PWD/rust/worker/target/release/phoneme-worker \
  ./rust/front/target/release/phoneme-front   # :8777, 2 warm workers
curl 'http://127.0.0.1:8777/health' | jq
curl 'http://127.0.0.1:8777/voices' | jq
curl -N 'http://127.0.0.1:8777/tts?text=Hello%20world&voice=af' -o out.pcm
```

The Python front (`python -m phoneme_farm.front`) remains as the reference
implementation and spawns the Python worker when `PF_WORKER_BIN` is empty; that
path needs the sherpa-onnx wheel and (for English Kokoro) the augmented lexicon
— see `scripts/build_lexicon.py` and ADR 0005.

## Endpoints

| path | purpose |
|---|---|
| `GET /health` | liveness + pool readiness |
| `GET /debug/latency?limit=20` | per-request layer timings + p50/p95 summary |
| `GET /voices` | voice metadata (provider, model, language, speakers, sample rate) |
| `GET /tts?text=&voice=&speed=&sid=` | chunked PCM16LE mono stream (`X-Sample-Rate`) |
| `GET /metrics` | Prometheus metrics |
| `GET /status` | warm pool state, per-worker model/voice, counters |
| `GET /debug/config` | effective configuration (no secrets) |

## Layout

```
src/phoneme_farm/
  config.py        env-driven settings
  voices.py        provider/voice registry + metadata
  engine.py        sherpa-onnx wrapper, warm load, streaming synth
  worker.py        one process per engine; UDS frame protocol
  pool.py          warm pool, routing, health
  front.py         aiohttp HTTP front, chunked PCM, metrics, access log
  metrics.py       Prometheus registry
docs/
  DESIGN.md        architecture, measurements, iterations
  decisions/       ADRs (protocol, python-first, observability, rust)
rust/worker/       Rust synthesis worker (sherpa C API via pf_shim.c)
bench/
  bench.py         latency/throughput harness (TTFB, RTF, concurrency)
scripts/
  run.sh           front + workers
models/            (gitignored) model bundles
```

## Licence

AGPL-3.0 (sherpa-onnx is Apache-2.0; Kokoro weights Apache-2.0). Personal use.
