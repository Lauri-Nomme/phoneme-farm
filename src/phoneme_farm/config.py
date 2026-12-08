"""Effective configuration for phoneme-farm, driven by environment variables."""
from __future__ import annotations

import os
from dataclasses import dataclass, field
from pathlib import Path


def _env_int(name: str, default: int) -> int:
    try:
        return int(os.environ.get(name, default))
    except ValueError:
        return default


def _env_float(name: str, default: float) -> float:
    try:
        return float(os.environ.get(name, default))
    except ValueError:
        return default


@dataclass(frozen=True)
class Config:
    host: str = os.environ.get("PF_HOST", "0.0.0.0")
    port: int = _env_int("PF_PORT", 8777)

    workers: int = _env_int("PF_WORKERS", 4)
    threads_per_worker: int = _env_int("PF_THREADS", 8)

    model_dir: Path = Path(
        os.environ.get(
            "PF_MODEL_DIR",
            str(Path(__file__).resolve().parents[2] / "models" / "kokoro-en-v0_19"),
        )
    )
    model_file: str = os.environ.get("PF_MODEL_FILE", "model.onnx")
    lexicon: Path = Path(
        os.environ.get("PF_LEXICON", "")
        or str(
            Path(__file__).resolve().parents[2]
            / "models"
            / "kokoro-en-v0_19"
            / (
                "lexicon-aug.txt"
                if (
                    Path(__file__).resolve().parents[2]
                    / "models"
                    / "kokoro-en-v0_19"
                    / "lexicon-aug.txt"
                ).is_file()
                else "lexicon-us-en.txt"
            )
        )
    )
    language: str = os.environ.get("PF_LANG", "en-us")
    default_voice: str = os.environ.get("PF_VOICE", "af")
    speed: float = _env_float("PF_SPEED", 1.0)

    max_text_chars: int = _env_int("PF_MAX_TEXT", 4000)
    # Cap the first streaming chunk (words) so time-to-first-audio is bounded.
    first_chunk_words: int = _env_int("PF_FIRST_CHUNK_WORDS", 8)
    socket_dir: Path = Path(
        os.environ.get("PF_SOCKET_DIR", "/tmp/phoneme-farm")
    )
    queue_timeout: float = _env_float("PF_QUEUE_TIMEOUT", 30.0)
    request_timeout: float = _env_float("PF_REQUEST_TIMEOUT", 120.0)
    log_level: str = os.environ.get("PF_LOG_LEVEL", "INFO")

    # Path to the Rust worker binary. When empty the Python worker is used
    # (requires the sherpa-onnx wheel and a lexicon for English Kokoro).
    worker_bin: str = os.environ.get("PF_WORKER_BIN", "")

    # speakers of kokoro-en-v0_19, in model order (sid == index)
    speakers: tuple[str, ...] = field(
        default=(
            "af",
            "af_bella",
            "af_nicole",
            "af_sarah",
            "af_sky",
            "am_adam",
            "am_michael",
            "bf_emma",
            "bf_isabella",
            "bm_george",
            "bm_lewis",
        )
    )

    def voice_id_for(self, sid: int) -> str:
        if 0 <= sid < len(self.speakers):
            return self.speakers[sid]
        return self.speakers[0]

    def sid_for(self, voice: str) -> int | None:
        try:
            return self.speakers.index(voice)
        except ValueError:
            return None

    def public(self) -> dict:
        return {
            "host": self.host,
            "port": self.port,
            "workers": self.workers,
            "threads_per_worker": self.threads_per_worker,
            "model_dir": str(self.model_dir),
            "model_file": self.model_file,
            "lexicon": str(self.lexicon),
            "language": self.language,
            "default_voice": self.default_voice,
            "speed": self.speed,
            "max_text_chars": self.max_text_chars,
            "first_chunk_words": self.first_chunk_words,
            "speakers": list(self.speakers),
            "worker_bin": self.worker_bin,
        }


CONFIG = Config()
