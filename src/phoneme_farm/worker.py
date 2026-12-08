"""Worker process: one warm engine, one UNIX socket, sequential requests."""
from __future__ import annotations

import json
import logging
import os
import socket
import time
from pathlib import Path

from .config import Config
from .engine import Engine
from .protocol import (
    DONE,
    ERROR,
    LIST_VOICES,
    META,
    OK,
    PCM,
    PING,
    PONG,
    SYNTH,
    VOICES,
    FrameError,
    read_frame,
    send_frame,
    send_json,
)

log = logging.getLogger("phoneme_farm.worker")


class Cancelled(Exception):
    """The client went away; stop synthesising."""


def _json_log(worker: int) -> None:
    class Formatter(logging.Formatter):
        def format(self, record: logging.LogRecord) -> str:
            return json.dumps(
                {
                    "ts": self.formatTime(record, "%Y-%m-%dT%H:%M:%S"),
                    "level": record.levelname,
                    "worker": worker,
                    "pid": os.getpid(),
                    "msg": record.getMessage(),
                },
                separators=(",", ":"),
            )

    handler = logging.StreamHandler()
    handler.setFormatter(Formatter())
    root = logging.getLogger("phoneme_farm")
    root.handlers[:] = [handler]
    root.setLevel(logging.INFO)


def worker_main(index: int, socket_path: str, cfg: Config) -> None:
    _json_log(index)
    started = time.perf_counter()
    engine = Engine(cfg)
    prime_ms = engine.prime(sid=0)
    log.info(
        "worker ready model=%s load_ms=%.0f prime_ms=%.0f sample_rate=%d speakers=%d",
        engine.model,
        engine.load_ms,
        prime_ms,
        engine.sample_rate,
        engine.num_speakers,
    )

    path = Path(socket_path)
    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        path.unlink()
    except FileNotFoundError:
        pass
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(str(path))
    srv.listen(4)
    os.chmod(path, 0o600)

    requests = 0
    while True:
        conn, _ = srv.accept()
        try:
            conn.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 1 << 16)
            _serve(conn, engine, index, cfg, started, requests)
            requests += 1
        except FrameError:
            pass
        except Exception:  # noqa: BLE001
            log.exception("connection failed")
        finally:
            try:
                conn.close()
            except OSError:
                pass


def _serve(
    conn: socket.socket,
    engine: Engine,
    index: int,
    cfg: Config,
    started: float,
    requests: int,
) -> None:
    while True:
        kind, payload = read_frame(conn)
        if kind == PING:
            send_json(
                conn,
                PONG,
                {
                    "worker": index,
                    "pid": os.getpid(),
                    "model": engine.model,
                    "sample_rate": engine.sample_rate,
                    "speakers": engine.num_speakers,
                    "load_ms": round(engine.load_ms, 2),
                    "uptime_s": round(time.perf_counter() - started, 1),
                    "requests": requests,
                },
            )
        elif kind == LIST_VOICES:
            send_json(
                conn,
                VOICES,
                {
                    "model": engine.model,
                    "sample_rate": engine.sample_rate,
                    "speakers": engine.num_speakers,
                },
            )
        elif kind == SYNTH:
            _synthesise(conn, engine, payload, cfg)
        else:
            send_json(conn, ERROR, {"message": f"unknown frame type {kind:#x}"})


def _synthesise(
    conn: socket.socket,
    engine: Engine,
    payload: bytes,
    cfg: Config,
) -> None:
    try:
        req = payload if isinstance(payload, dict) else json.loads(payload)
        text = str(req["text"])
        sentences = req.get("sentences")
        if sentences is not None and not isinstance(sentences, list):
            sentences = None
        sid = int(req.get("sid", 0))
        speed = float(req.get("speed", cfg.speed))
    except (KeyError, ValueError, TypeError, json.JSONDecodeError) as exc:
        send_json(conn, ERROR, {"message": f"bad request: {exc}"})
        return

    if not text.strip():
        send_json(conn, ERROR, {"message": "empty text"})
        return
    if len(text) > cfg.max_text_chars:
        send_json(conn, ERROR, {"message": f"text exceeds {cfg.max_text_chars} chars"})
        return
    if not (0 <= sid < engine.num_speakers):
        send_json(conn, ERROR, {"message": f"sid {sid} out of range"})
        return

    send_json(
        conn,
        META,
        {
            "sample_rate": engine.sample_rate,
            "sid": sid,
            "voice": cfg.voice_id_for(sid),
            "model": engine.model,
        },
    )

    def emit(data: bytes) -> None:
        try:
            send_frame(conn, PCM, data)
        except OSError as exc:  # client disconnected
            raise Cancelled(str(exc)) from exc

    try:
        stats = engine.synth(
            text,
            sid,
            speed,
            emit,
            max_chars=cfg.max_text_chars,
            sentences=[str(x) for x in sentences] if sentences else None,
        )
        stats.update({"sid": sid, "voice": cfg.voice_id_for(sid)})
        send_json(conn, DONE, stats)
    except Cancelled:
        log.info("cancelled sid=%d", sid)
    except Exception as exc:  # noqa: BLE001
        log.exception("synthesis failed")
        try:
            send_json(conn, ERROR, {"message": str(exc)})
        except OSError:
            pass
