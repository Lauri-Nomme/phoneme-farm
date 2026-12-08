# 0003 — Observability: metrics, JSON logs, request ids

Status: accepted.

## Decision

- Prometheus metrics under `phoneme_farm_` (see DESIGN §4): TTFB, synth time,
  audio duration, RTF, queue wait, voice load, worker state, HTTP counts.
- One JSON line per request on stdout with the same numbers plus `request_id`,
  `voice`, `chars`, `worker`.
- `X-Request-Id` generated at the edge, propagated to the worker and echoed to
  the client.
- `/status` exposes pool state (per-worker warm/model/voice/busy) and
  `/debug/config` the effective settings.
- Never log utterance text; log `chars` and a short hash prefix.

## Consequences

Any "why was it slow?" question is answerable from logs alone: TTFB vs synth vs
audio vs queue wait. Worker-level logs share the request id.
