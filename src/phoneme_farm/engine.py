"""sherpa-onnx engine wrapper: warm load, per-sentence streaming synthesis."""
from __future__ import annotations

import logging
import re
import time
from pathlib import Path
from typing import Callable

import numpy as np
import sherpa_onnx

from .config import Config
from .text import prepare

log = logging.getLogger("phoneme_farm.engine")

PcmSink = Callable[[bytes], None]


def _pcm16(samples: np.ndarray) -> bytes:
    return (np.clip(samples, -1.0, 1.0) * 32767.0).astype("<i2").tobytes()


class Engine:
    """One model, loaded once, synthesised sentence by sentence."""

    def __init__(self, cfg: Config) -> None:
        started = time.perf_counter()
        model_path = cfg.model_dir / cfg.model_file
        if not model_path.is_file():
            raise FileNotFoundError(f"model not found: {model_path}")
        if not cfg.lexicon.is_file():
            raise FileNotFoundError(f"lexicon not found: {cfg.lexicon}")

        model = sherpa_onnx.OfflineTtsModelConfig(
            kokoro=sherpa_onnx.OfflineTtsKokoroModelConfig(
                model=str(model_path),
                voices=str(cfg.model_dir / "voices.bin"),
                tokens=str(cfg.model_dir / "tokens.txt"),
                data_dir=str(cfg.model_dir / "espeak-ng-data"),
                lexicon=str(cfg.lexicon),
                lang=cfg.language,
                length_scale=1.0,
            ),
            num_threads=cfg.threads_per_worker,
            debug=False,
            provider="cpu",
        )
        self._tts = sherpa_onnx.OfflineTts(
            sherpa_onnx.OfflineTtsConfig(model=model, max_num_sentences=1)
        )
        self.sample_rate = self._tts.sample_rate
        self.num_speakers = self._tts.num_speakers
        self.load_ms = (time.perf_counter() - started) * 1000.0
        self.model = cfg.model_file
        self.lexicon_words = self._load_lexicon_words(cfg.lexicon)
        log.info(
            "engine ready model=%s load_ms=%.0f sample_rate=%d lexicon=%d words",
            self.model,
            self.load_ms,
            self.sample_rate,
            len(self.lexicon_words),
        )

    @staticmethod
    def _load_lexicon_words(path: Path) -> set[str]:
        words: set[str] = set()
        with path.open(encoding="utf-8", errors="ignore") as fh:
            for line in fh:
                word = line.split(" ", 1)[0]
                if word:
                    words.add(word.lower())
        return words

    def prime(self, sid: int = 0) -> float:
        """Synthesise once and discard, so the first real request is warm."""
        started = time.perf_counter()
        self._tts.generate("Warm up.", sid, 1.0)
        return (time.perf_counter() - started) * 1000.0

    def synth(
        self,
        text: str,
        sid: int,
        speed: float,
        emit: PcmSink,
        *,
        max_chars: int,
        sentences: list[str] | None = None,
    ) -> dict:
        """Stream PCM to `emit`; returns timing statistics."""
        sentences = sentences or prepare(text, max_chars=max_chars)
        if not sentences:
            return {
                "sentences": 0,
                "audio_ms": 0.0,
                "synth_ms": 0.0,
                "first_pcm_ms": None,
                "per_sentence_ms": [],
                "rtf": None,
            }

        started = time.perf_counter()
        first_pcm: float | None = None
        samples_total = 0
        per_sentence: list[float] = []

        oov: list[str] = []
        for sentence in sentences:
            for token in re.findall(r"[A-Za-z][A-Za-z'\-]*", sentence):
                if token.lower() not in self.lexicon_words:
                    oov.append(token)
        if oov:
            log.warning("oov words (%d): %s", len(oov), sorted(set(oov))[:8])

        for sentence in sentences:
            sentence_started = time.perf_counter()

            def on_chunk(chunk: np.ndarray, _progress: float) -> int:
                nonlocal first_pcm, samples_total
                data = _pcm16(np.asarray(chunk, dtype=np.float32))
                if first_pcm is None:
                    first_pcm = (time.perf_counter() - started) * 1000.0
                samples_total += len(data) // 2
                emit(data)
                return 1

            self._tts.generate(sentence, sid, speed, on_chunk)
            per_sentence.append((time.perf_counter() - sentence_started) * 1000.0)

        elapsed = (time.perf_counter() - started) * 1000.0
        audio_ms = samples_total * 1000.0 / self.sample_rate if self.sample_rate else 0.0
        return {
            "sentences": len(sentences),
            "audio_ms": audio_ms,
            "synth_ms": elapsed,
            "first_pcm_ms": first_pcm,
            "per_sentence_ms": per_sentence,
            "rtf": (elapsed / audio_ms) if audio_ms else None,
            "oov": sorted(set(oov)),
        }
