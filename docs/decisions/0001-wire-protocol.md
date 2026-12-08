# 0001 — Wire protocol: HTTP/1.1 chunked PCM16

Status: accepted (v1), revisited in v2.

## Context

The client is an Android `TextToSpeechService`: it receives text and must push
PCM into `SynthesisCallback` as it arrives. Latency to first byte dominates
perceived quality; steady-state must outpace playback (RTF < 1).

## Options

1. **HTTP/1.1 chunked PCM16** — one request per utterance, raw mono PCM,
   `X-Sample-Rate` header. Zero client dependencies, curl-debuggable, cancel by
   closing the socket.
2. HTTP WAV/MP3 (OpenAI-compatible) — needs a decoder; headers only after the
   first buffer; MP3 adds codec latency.
3. WebSocket + JSON control — adds cancel/queue/barge-in; needs a client lib;
   binary framing on top anyway.
4. Wyoming (line-JSON + PCM over TCP) — off-the-shelf for Home Assistant, no
   Android client; we would write the same loop.
5. Raw TCP with length-prefixed frames — lowest overhead, but every proxy,
   firewall and debugging tool understands HTTP; keep it for the internal hop.

## Decision

v1 uses HTTP/1.1 chunked PCM16LE mono with `X-Sample-Rate`, `X-Channels`,
`X-Voice`, `X-Request-Id`. Cancellation = connection close.

## Consequences

- TTFB measured from the first `write`; keep-alive reuses sockets.
- No server push of metadata mid-stream; sample rate is a header known before
  the body.
- A v2 persistent binary stream can be added alongside without breaking v1
  clients (the Android engine can negotiate later).
