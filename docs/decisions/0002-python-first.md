# 0002 — Python first, Rust only where measurements justify it

Status: accepted.

## Context

The server is dominated by sherpa-onnx compute (RTF ~0.28). Python is fastest
to iterate, has the reference bindings (`pip install sherpa-onnx`) and makes
observability trivial. A Rust port costs days and can regress if the model stays
in Python anyway.

## Decision

Implement v1 in Python (aiohttp front + multiprocessing workers). Instrument
every hop. Port only the component that measurements show to be a bottleneck,
behind the same wire protocol.

## Consequences

- If p99 TTFB degrades under concurrency because of the GIL/HTTP layer, a Rust
  front can replace the `aiohttp` front while workers stay Python.
- If synthesis itself must scale beyond a few parallel requests, add workers
  (processes) before rewriting anything.
- Rust end-to-end (sherpa FFI) is explicitly deferred until the front is proven
  to matter.
