"""HTTP front: chunked PCM streaming, voice metadata, metrics, access logs."""
from __future__ import annotations

import asyncio
import contextlib
import json
import logging
import os
import time
import uuid
from pathlib import Path

from aiohttp import web
from prometheus_client import CONTENT_TYPE_LATEST, generate_latest

from . import metrics
from .config import CONFIG
from .pool import Pool
from .protocol import (
    DONE,
    ERROR,
    META,
    PCM,
    SYNTH,
    FrameError,
    read_frame_async,
    send_json_async,
)
from .text import prepare
from .voices import build_registry, providers_payload, voice_index

log = logging.getLogger("phoneme_farm.front")
access = logging.getLogger("phoneme_farm.access")


def _setup_logging(level: str) -> None:
    class JsonFormatter(logging.Formatter):
        def format(self, record: logging.LogRecord) -> str:
            return json.dumps(
                {
                    "ts": self.formatTime(record, "%Y-%m-%dT%H:%M:%S"),
                    "level": record.levelname,
                    "logger": record.name,
                    "msg": record.getMessage(),
                },
                separators=(",", ":"),
            )

    handler = logging.StreamHandler()
    handler.setFormatter(JsonFormatter())
    root = logging.getLogger("phoneme_farm")
    root.handlers[:] = [handler]
    root.setLevel(getattr(logging, level.upper(), logging.INFO))


class App:
    def __init__(self, cfg=CONFIG) -> None:
        self.cfg = cfg
        self.registry = build_registry(cfg)
        self.voice_index = voice_index(self.registry)
        self.pool = Pool(cfg)
        self.started_at = time.time()

    # ── handlers ───────────────────────────────────────────────────────────
    async def health(self, request: web.Request) -> web.Response:
        ready = all(
            w.writer is not None and not w.writer.is_closing() for w in self.pool.workers
        )
        return web.json_response(
            {
                "ok": True,
                "ready": ready,
                "uptime_s": round(time.time() - self.started_at, 1),
                "workers": len(self.pool.workers),
                "model": self.cfg.model_file,
                "voices": len(self.voice_index),
            }
        )

    async def voices_handler(self, request: web.Request) -> web.Response:
        return web.json_response(
            providers_payload(self.registry, pool_state=self.pool.voice_state())
        )

    async def status(self, request: web.Request) -> web.Response:
        return web.json_response(
            {
                "pool": self.pool.state(),
                "config": self.cfg.public(),
                "voices": self.pool.voice_state(),
            }
        )

    async def debug_config(self, request: web.Request) -> web.Response:
        return web.json_response(self.cfg.public())

    async def prometheus(self, request: web.Request) -> web.Response:
        return web.Response(
            body=generate_latest(), headers={"Content-Type": CONTENT_TYPE_LATEST}
        )

    async def tts(self, request: web.Request) -> web.StreamResponse:
        request_id = uuid.uuid4().hex[:12]
        started = time.perf_counter()
        params = request.query
        text = (params.get("text") or "").strip()
        voice = (params.get("voice") or self.cfg.default_voice).strip()
        speed_raw = params.get("speed")

        if not text:
            metrics.HTTP_REQUESTS.labels("/tts", "GET", "400").inc()
            return web.json_response({"error": "text is required"}, status=400)
        if voice not in self.voice_index:
            metrics.HTTP_REQUESTS.labels("/tts", "GET", "400").inc()
            return web.json_response(
                {"error": f"unknown voice {voice!r}", "voices": sorted(self.voices)},
                status=400,
            )
        if len(text) > self.cfg.max_text_chars:
            metrics.HTTP_REQUESTS.labels("/tts", "GET", "413").inc()
            return web.json_response(
                {"error": f"text exceeds {self.cfg.max_text_chars} chars"}, status=413
            )

        sid = self.voice_index[voice].sid
        try:
            speed = float(speed_raw) if speed_raw else self.cfg.speed
        except ValueError:
            speed = self.cfg.speed
        speed = min(max(speed, 0.25), 4.0)

        try:
            worker, wait_s = await self.pool.acquire()
        except RuntimeError as exc:
            metrics.REQUESTS.labels(voice=voice, status="no_worker").inc()
            metrics.HTTP_REQUESTS.labels("/tts", "GET", "503").inc()
            return web.json_response({"error": str(exc)}, status=503)
        metrics.QUEUE_WAIT.observe(wait_s)

        try:
            await send_json_async(
                worker.writer,
                SYNTH,
                {
                    "request_id": request_id,
                    "text": text,
                    "sentences": prepare(text, first_chunk_words=self.cfg.first_chunk_words),
                    "sid": sid,
                    "speed": speed,
                },
            )
            kind, payload = await asyncio.wait_for(
                read_frame_async(worker.reader), timeout=30
            )
        except (FrameError, OSError, asyncio.TimeoutError) as exc:
            log.error("worker %d failed before META: %s", worker.index, exc)
            self.pool.fail(worker)
            metrics.REQUESTS.labels(voice=voice, status="worker_error").inc()
            metrics.HTTP_REQUESTS.labels("/tts", "GET", "502").inc()
            return web.json_response({"error": "worker failed"}, status=502)

        if kind == ERROR:
            self.pool.release(worker)
            metrics.REQUESTS.labels(voice=voice, status="bad_request").inc()
            metrics.HTTP_REQUESTS.labels("/tts", "GET", "400").inc()
            return web.json_response({"error": payload.get("message", "error")}, status=400)
        if kind != META:
            self.pool.fail(worker)
            metrics.REQUESTS.labels(voice=voice, status="protocol_error").inc()
            metrics.HTTP_REQUESTS.labels("/tts", "GET", "502").inc()
            return web.json_response({"error": "protocol error"}, status=502)

        sample_rate = int(payload.get("sample_rate", 24000))
        response = web.StreamResponse(
            status=200,
            headers={
                "Content-Type": "audio/L16",
                "X-Sample-Rate": str(sample_rate),
                "X-Channels": "1",
                "X-Voice": voice,
                "X-Request-Id": request_id,
                "Cache-Control": "no-store",
            },
        )
        await response.prepare(request)

        ttfb_ms: float | None = None
        bytes_out = 0
        status = "ok"
        try:
            while True:
                kind, payload = await asyncio.wait_for(
                    read_frame_async(worker.reader), timeout=self.cfg.request_timeout
                )
                if kind == PCM:
                    if ttfb_ms is None:
                        ttfb_ms = (time.perf_counter() - started) * 1000.0
                        metrics.TTFB.labels(voice=voice).observe(ttfb_ms / 1000.0)
                    bytes_out += len(payload)
                    await response.write(payload)
                elif kind == DONE:
                    self._log_request(
                        request_id, voice, text, ttfb_ms, started, payload, worker, status
                    )
                    metrics.SYNTH.labels(voice=voice).observe(
                        payload.get("synth_ms", 0) / 1000.0
                    )
                    metrics.AUDIO.labels(voice=voice).observe(
                        payload.get("audio_ms", 0) / 1000.0
                    )
                    if payload.get("rtf") is not None:
                        metrics.RTF.labels(voice=voice).observe(payload["rtf"])
                    break
                elif kind == ERROR:
                    status = "stream_error"
                    log.error(
                        "request %s stream error: %s", request_id, payload.get("message")
                    )
                    break
                else:
                    log.warning("request %s unexpected frame %#x", request_id, kind)
                    break
        except (ConnectionResetError, asyncio.CancelledError):
            status = "client_disconnect"
            log.info("request %s client disconnected", request_id)
            # the worker is mid-generation: drop its connection so it stops
            self.pool.fail(worker)
        except (FrameError, OSError, asyncio.TimeoutError) as exc:
            status = "worker_error"
            log.error("request %s worker error: %s", request_id, exc)
            self.pool.fail(worker)
        finally:
            metrics.BYTES_OUT.labels(voice=voice).inc(bytes_out)
            metrics.REQUESTS.labels(voice=voice, status=status).inc()
            metrics.HTTP_REQUESTS.labels("/tts", "GET", "200" if status == "ok" else "502").inc()
            if status == "ok":
                self.pool.release(worker)
            with contextlib.suppress(Exception):
                await response.write_eof()

        return response

    @staticmethod
    def _log_request(
        request_id: str,
        voice: str,
        text: str,
        ttfb_ms: float | None,
        started: float,
        payload: dict,
        worker,
        status: str,
    ) -> None:
        access.info(
            json.dumps(
                {
                    "event": "tts",
                    "request_id": request_id,
                    "voice": voice,
                    "chars": len(text),
                    "sentences": payload.get("sentences"),
                    "ttfb_ms": round(ttfb_ms, 2) if ttfb_ms is not None else None,
                    "total_ms": round((time.perf_counter() - started) * 1000.0, 2),
                    "synth_ms": round(payload.get("synth_ms", 0), 2),
                    "audio_ms": round(payload.get("audio_ms", 0), 2),
                    "rtf": round(payload["rtf"], 3) if payload.get("rtf") else None,
                    "worker": worker.index,
                    "status": status,
                },
                separators=(",", ":"),
            )
        )


def create_app(cfg=CONFIG) -> web.Application:
    _setup_logging(cfg.log_level)
    app_state = App(cfg)
    app = web.Application()
    app["state"] = app_state
    app.router.add_get("/health", app_state.health)
    app.router.add_get("/voices", app_state.voices_handler)
    app.router.add_get("/tts", app_state.tts)
    app.router.add_get("/metrics", app_state.prometheus)
    app.router.add_get("/status", app_state.status)
    app.router.add_get("/debug/config", app_state.debug_config)

    async def on_startup(app):
        await app_state.pool.start()

    async def on_cleanup(app):
        await app_state.pool.stop()

    app.on_startup.append(on_startup)
    app.on_cleanup.append(on_cleanup)
    return app


def main() -> None:
    cfg = CONFIG
    web.run_app(create_app(cfg), host=cfg.host, port=cfg.port, print=None)


if __name__ == "__main__":
    main()
