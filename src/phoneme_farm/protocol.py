"""Frame protocol between the front and the workers.

    request : u8 type | u32 len (big endian) | payload
    response: u8 type | u32 len | payload

Types are grouped: 0x0* requests, 0x1* responses. Payload is UTF-8 JSON except
for PCM frames, which carry raw s16le mono samples.

The protocol is deliberately trivial: the same 40 lines can be reimplemented in
Rust when the front is ported (docs/decisions/0004).
"""
from __future__ import annotations

import json
import socket
import struct
from typing import Any

# requests
SYNTH = 0x01
LOAD_VOICE = 0x03
PING = 0x04
LIST_VOICES = 0x05

# responses
META = 0x10
PCM = 0x11
DONE = 0x12
ERROR = 0x13
PONG = 0x14
VOICES = 0x15
OK = 0x16

_HEADER = struct.Struct(">BI")


class FrameError(RuntimeError):
    pass


def _recv_exact(sock: socket.socket, size: int) -> bytes:
    buf = bytearray()
    while len(buf) < size:
        chunk = sock.recv(size - len(buf))
        if not chunk:
            raise FrameError("connection closed")
        buf.extend(chunk)
    return bytes(buf)


def send_frame(sock: socket.socket, kind: int, payload: bytes = b"") -> None:
    sock.sendall(_HEADER.pack(kind, len(payload)) + payload)


def send_json(sock: socket.socket, kind: int, obj: Any) -> None:
    send_frame(sock, kind, json.dumps(obj, separators=(",", ":")).encode())


def send_pcm(sock: socket.socket, data: bytes) -> None:
    send_frame(sock, PCM, data)


def read_frame(sock: socket.socket) -> tuple[int, bytes]:
    kind, size = _HEADER.unpack(_recv_exact(sock, _HEADER.size))
    payload = _recv_exact(sock, size) if size else b""
    if kind != PCM:
        try:
            return kind, json.loads(payload)  # type: ignore[return-value]
        except json.JSONDecodeError:
            pass
    return kind, payload


# ── asyncio variants (front side) ─────────────────────────────────────────────

async def send_frame_async(writer, kind: int, payload: bytes = b"") -> None:
    writer.write(_HEADER.pack(kind, len(payload)) + payload)
    await writer.drain()


async def send_json_async(writer, kind: int, obj: Any) -> None:
    await send_frame_async(writer, kind, json.dumps(obj, separators=(",", ":")).encode())


async def read_frame_async(reader) -> tuple[int, Any]:
    header = await reader.readexactly(_HEADER.size)
    kind, size = _HEADER.unpack(header)
    payload = await reader.readexactly(size) if size else b""
    if kind != PCM:
        try:
            return kind, json.loads(payload)
        except json.JSONDecodeError:
            pass
    return kind, payload
