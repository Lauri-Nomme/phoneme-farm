import socket
import unittest

from phoneme_farm.protocol import (
    DONE,
    META,
    PCM,
    PING,
    PONG,
    SYNTH,
    read_frame,
    send_json,
    send_pcm,
)


class FrameTest(unittest.TestCase):
    def setUp(self):
        self.a, self.b = socket.socketpair()

    def tearDown(self):
        self.a.close()
        self.b.close()

    def test_json_roundtrip(self):
        send_json(self.a, PING, {"hello": "world"})
        kind, payload = read_frame(self.b)
        self.assertEqual(kind, PING)
        self.assertEqual(payload, {"hello": "world"})

    def test_pcm_is_not_json_decoded(self):
        data = b"\x01\x02\x03\x04"
        send_pcm(self.a, data)
        kind, payload = read_frame(self.b)
        self.assertEqual(kind, PCM)
        self.assertEqual(payload, data)

    def test_sequence(self):
        send_json(self.a, SYNTH, {"text": "hi", "sid": 0, "speed": 1.0})
        send_json(self.a, META, {"sample_rate": 24000})
        send_pcm(self.a, b"\x00\x00")
        send_json(self.a, DONE, {"audio_ms": 10})
        kinds = [read_frame(self.b) for _ in range(4)]
        self.assertEqual([k for k, _ in kinds], [SYNTH, META, PCM, DONE])


if __name__ == "__main__":
    unittest.main()
