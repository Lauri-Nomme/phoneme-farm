"""Warm worker pool: process lifecycle, connections, routing."""
from __future__ import annotations

import asyncio
import contextlib
import logging
import multiprocessing as mp
import os
import subprocess
import time
from dataclasses import dataclass, field
from pathlib import Path

from . import metrics
from .config import Config
from .protocol import PING, PONG, FrameError, read_frame_async, send_frame_async
from .worker import worker_main

log = logging.getLogger("phoneme_farm.pool")


def _alive(proc) -> bool:
    poll = getattr(proc, "poll", None)
    if callable(poll):
        return poll() is None
    return proc.is_alive()


def _wait(proc, timeout: float) -> None:
    poll = getattr(proc, "poll", None)
    if callable(poll):
        proc.wait(timeout=timeout)
    else:
        proc.join(timeout=timeout)


@dataclass
class Worker:
    index: int
    path: Path
    proc: mp.Process | subprocess.Popen | None = None
    reader: asyncio.StreamReader | None = None
    writer: asyncio.StreamWriter | None = None
    info: dict = field(default_factory=dict)
    busy: bool = False
    requests: int = 0
    errors: int = 0
    started_at: float = 0.0


class Pool:
    def __init__(self, cfg: Config) -> None:
        self.cfg = cfg
        self.workers: list[Worker] = []
        self._queue: asyncio.Queue[Worker] = asyncio.Queue()
        self._ctx = mp.get_context("spawn")
        self._closed = False

    # ── lifecycle ──────────────────────────────────────────────────────────
    def _spawn(self, worker: Worker) -> None:
        worker.path.parent.mkdir(parents=True, exist_ok=True)
        with contextlib.suppress(FileNotFoundError):
            worker.path.unlink()
        if self.cfg.worker_bin:
            proc = subprocess.Popen(
                [
                    self.cfg.worker_bin,
                    "--socket", str(worker.path),
                    "--index", str(worker.index),
                    "--model", str(self.cfg.model_dir / self.cfg.model_file),
                    "--voices", str(self.cfg.model_dir / "voices.bin"),
                    "--tokens", str(self.cfg.model_dir / "tokens.txt"),
                    "--data-dir", str(self.cfg.model_dir / "espeak-ng-data"),
                    "--lang", self.cfg.language,
                    "--threads", str(self.cfg.threads_per_worker),
                ],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
        else:
            proc = self._ctx.Process(
                target=worker_main,
                args=(worker.index, str(worker.path), self.cfg),
                name=f"phoneme-worker-{worker.index}",
                daemon=True,
            )
            proc.start()
        worker.proc = proc
        worker.started_at = time.time()

    async def start(self, timeout: float = 60.0) -> None:
        for index in range(self.cfg.workers):
            self.workers.append(Worker(index=index, path=self.cfg.socket_dir / f"w{index}.sock"))
        for worker in self.workers:
            self._spawn(worker)
        deadline = time.monotonic() + timeout
        for worker in self.workers:
            await self._connect(worker, deadline)
            self._queue.put_nowait(worker)
            metrics.WORKER_UP.labels(worker=str(worker.index)).set(1)
        log.info(
            "pool ready workers=%d threads=%d sockets=%s",
            len(self.workers),
            self.cfg.threads_per_worker,
            self.cfg.socket_dir,
        )

    async def _connect(self, worker: Worker, deadline: float) -> None:
        last_error: Exception | None = None
        while time.monotonic() < deadline:
            try:
                reader, writer = await asyncio.open_unix_connection(str(worker.path))
                await send_frame_async(writer, PING)
                kind, payload = await asyncio.wait_for(read_frame_async(reader), timeout=10)
                if kind == PONG and isinstance(payload, dict):
                    worker.reader, worker.writer = reader, writer
                    worker.info = payload
                    return
            except (OSError, FrameError, asyncio.TimeoutError) as exc:
                last_error = exc
                await asyncio.sleep(0.25)
        raise RuntimeError(f"worker {worker.index} did not become ready: {last_error}")

    async def stop(self) -> None:
        self._closed = True
        for worker in self.workers:
            if worker.writer:
                with contextlib.suppress(Exception):
                    worker.writer.close()
            if worker.proc and _alive(worker.proc):
                worker.proc.terminate()
        for worker in self.workers:
            if worker.proc:
                with contextlib.suppress(Exception):
                    _wait(worker.proc, 3)

    async def _restart(self, worker: Worker) -> None:
        if self._closed:
            return
        metrics.WORKER_UP.labels(worker=str(worker.index)).set(0)
        metrics.WORKER_RESTARTS.labels(worker=str(worker.index)).inc()
        log.warning("restarting worker=%d", worker.index)
        if worker.writer:
            with contextlib.suppress(Exception):
                worker.writer.close()
        if worker.proc and _alive(worker.proc):
            worker.proc.terminate()
            with contextlib.suppress(Exception):
                _wait(worker.proc, 2)
        self._spawn(worker)
        try:
            await self._connect(worker, time.monotonic() + 60)
        except Exception:  # noqa: BLE001
            log.exception("worker %d failed to restart", worker.index)
            # try again later; keep the pool alive
            asyncio.get_running_loop().call_later(
                5, lambda: asyncio.create_task(self._restart(worker))
            )
            return
        metrics.WORKER_UP.labels(worker=str(worker.index)).set(1)
        self._queue.put_nowait(worker)

    # ── request path ───────────────────────────────────────────────────────
    async def acquire(self) -> tuple[Worker, float]:
        started = time.perf_counter()
        try:
            worker = await asyncio.wait_for(self._queue.get(), self.cfg.queue_timeout)
        except asyncio.TimeoutError:
            raise RuntimeError("no free worker (queue timeout)") from None
        wait = time.perf_counter() - started
        worker.busy = True
        metrics.WORKER_BUSY.labels(worker=str(worker.index)).set(1)
        return worker, wait

    def release(self, worker: Worker) -> None:
        worker.busy = False
        worker.requests += 1
        metrics.WORKER_BUSY.labels(worker=str(worker.index)).set(0)
        self._queue.put_nowait(worker)

    def fail(self, worker: Worker) -> None:
        worker.errors += 1
        worker.busy = False
        metrics.WORKER_BUSY.labels(worker=str(worker.index)).set(0)
        asyncio.create_task(self._restart(worker))

    def state(self) -> dict:
        return {
            "workers": [
                {
                    "index": w.index,
                    "pid": w.info.get("pid"),
                    "model": w.info.get("model"),
                    "load_ms": w.info.get("load_ms"),
                    "requests": w.requests,
                    "errors": w.errors,
                    "busy": w.busy,
                    "up": w.writer is not None and not w.writer.is_closing(),
                }
                for w in self.workers
            ],
            "idle_workers": self._queue.qsize(),
            "busy_workers": sum(1 for w in self.workers if w.busy),
            "threads_per_worker": self.cfg.threads_per_worker,
        }

    def voice_state(self) -> dict[str, dict]:
        loaded = any(
            w.writer is not None and not w.writer.is_closing() for w in self.workers
        )
        return {
            name: {"loaded": loaded, "workers": [w.index for w in self.workers] if loaded else []}
            for name in self.cfg.speakers
        }
