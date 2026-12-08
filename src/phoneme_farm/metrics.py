"""Prometheus metrics for phoneme-farm.

Names and labels are part of the observability contract in docs/DESIGN.md.
"""
from __future__ import annotations

from prometheus_client import Counter, Gauge, Histogram

REQUESTS = Counter(
    "tts_requests_total",
    "TTS requests by voice and terminal status",
    ["voice", "status"],
)

TTFB = Histogram(
    "tts_ttfb_seconds",
    "Time from request start to first audio byte",
    ["voice"],
    buckets=(0.05, 0.1, 0.2, 0.3, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 5.0, 8.0, 15.0),
)

SYNTH = Histogram(
    "tts_synth_seconds",
    "Wall time spent synthesising in the worker",
    ["voice"],
    buckets=(0.1, 0.25, 0.5, 1.0, 2.0, 3.0, 5.0, 8.0, 15.0, 30.0),
)

AUDIO = Histogram(
    "tts_audio_seconds",
    "Duration of produced audio",
    ["voice"],
    buckets=(0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 40.0, 80.0, 160.0),
)

RTF = Histogram(
    "tts_rtf",
    "Real-time factor (synthesis wall time / audio duration)",
    ["voice"],
    buckets=(0.05, 0.1, 0.2, 0.3, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0),
)

QUEUE_WAIT = Histogram(
    "tts_queue_wait_seconds",
    "Time waiting for a free worker",
    buckets=(0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1.0, 5.0, 10.0),
)

BYTES_OUT = Counter(
    "tts_bytes_out",
    "PCM bytes written to clients",
    ["voice"],
)

VOICE_LOAD = Histogram(
    "voice_load_seconds",
    "Time to load a voice/model in a worker",
    ["voice"],
    buckets=(0.1, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0),
)

WORKER_BUSY = Gauge(
    "worker_busy",
    "1 while a worker is synthesising",
    ["worker"],
)

WORKER_RESTARTS = Counter(
    "worker_restarts_total",
    "Worker process restarts (crash or connection loss)",
    ["worker"],
)

WORKER_UP = Gauge(
    "worker_up",
    "1 while a worker process is alive and answering",
    ["worker"],
)

HTTP_REQUESTS = Counter(
    "http_requests_total",
    "HTTP requests by path/method/status",
    ["path", "method", "status"],
)
