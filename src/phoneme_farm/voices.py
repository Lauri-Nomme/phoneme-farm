"""Voice registry: providers expose voices as sub-providers.

A provider is a source of voices (a local model today, another box or a cloud API
later). The front merges registry metadata with live pool state so clients can
list remote voices next to local ones.
"""
from __future__ import annotations

from dataclasses import dataclass, field

from .config import Config


@dataclass(frozen=True)
class Voice:
    id: str
    sid: int
    provider: str
    model: str
    family: str
    language: str
    sample_rate: int = 24000
    capabilities: tuple[str, ...] = ("streaming",)

    def as_dict(self) -> dict:
        return {
            "id": self.id,
            "sid": self.sid,
            "provider": self.provider,
            "model": self.model,
            "family": self.family,
            "language": self.language,
            "sample_rate": self.sample_rate,
            "capabilities": list(self.capabilities),
        }


@dataclass(frozen=True)
class Provider:
    id: str
    kind: str
    model: str
    family: str
    language: str
    voices: tuple[Voice, ...]
    warm: bool = True
    notes: str = ""


def build_registry(cfg: Config) -> tuple[Provider, ...]:
    voices = tuple(
        Voice(
            id=name,
            sid=sid,
            provider="local-kokoro-en",
            model="kokoro-en-v0_19",
            family="kokoro",
            language=cfg.language,
            sample_rate=24000,
            capabilities=("streaming", "multi_speaker"),
        )
        for sid, name in enumerate(cfg.speakers)
    )
    return (
        Provider(
            id="local-kokoro-en",
            kind="local",
            model="kokoro-en-v0_19",
            family="kokoro",
            language=cfg.language,
            voices=voices,
            notes="fp32 Kokoro on CPU; int8 measured ~3x slower on x86 and ARM",
        ),
    )


def voice_index(registry: tuple[Provider, ...]) -> dict[str, Voice]:
    return {v.id: v for p in registry for v in p.voices}


def providers_payload(
    registry: tuple[Provider, ...],
    *,
    pool_state: dict | None = None,
) -> dict:
    pool_state = pool_state or {}
    out = []
    for provider in registry:
        voices = []
        for voice in provider.voices:
            item = voice.as_dict()
            state = pool_state.get(voice.id, {})
            item["status"] = "warm" if state.get("loaded") else "cold"
            item["loaded_on"] = state.get("workers", [])
            voices.append(item)
        out.append(
            {
                "id": provider.id,
                "kind": provider.kind,
                "model": provider.model,
                "family": provider.family,
                "language": provider.language,
                "warm": provider.warm,
                "notes": provider.notes,
                "voices": voices,
            }
        )
    return {"providers": out}
