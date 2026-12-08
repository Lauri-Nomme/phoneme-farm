# Deploying phoneme-farm

Two supported shapes:

1. **Dev**: `cargo run --release` or `scripts/run.sh`, model and worker in the
   repo, front on `0.0.0.0:8777`.
2. **Host service**: systemd unit, vendored sherpa runtime, model under
   `models/`, firewall rule for the public port.

Paths below assume `/srv/phoneme-farm`; adjust to your checkout.

## 1. Build

```bash
git clone https://github.com/Lauri-Nomme/phoneme-farm /srv/phoneme-farm
cd /srv/phoneme-farm

# Kokoro fp32 (not in git): model.onnx, voices.bin, tokens.txt, espeak-ng-data/
mkdir -p models/kokoro-en-v0_19      # see docs/DESIGN.md for the download

# sherpa-onnx from source with espeak-ng (~10 min), then both binaries
./scripts/build_sherpa.sh
./scripts/build_worker_rs.sh
cargo build --release --manifest-path rust/front/Cargo.toml
```

`build_worker_rs.sh` links against `vendor/sherpa-onnx/build/lib`; the worker
carries an rpath to it, so no `LD_LIBRARY_PATH` is needed if the checkout stays
in place. If you copy only the shared libraries, set `LD_LIBRARY_PATH` to the
directory containing `libsherpa-onnx-c-api.so` and `libonnxruntime.so`.

## 2. systemd

`packaging/phoneme-farm.service` is a template: it assumes the checkout at
`/srv/phoneme-farm` and a dedicated `phoneme-farm` user. Create the user and
edit paths/counts if yours differ, then:

```bash
sudo cp packaging/phoneme-farm.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now phoneme-farm
systemctl status phoneme-farm --no-pager
curl -s http://127.0.0.1:8777/health | jq
```

The service restarts on failure (`Restart=always`) and stops workers on
shutdown; the pool also restarts individual workers that lose their
connection (`worker_restarts_total`).

## 3. Exposing the port

The front binds `0.0.0.0:8777`; whether that is reachable depends on the host
firewall. On a host whose tunnel interface ends with a blanket `DROP`, insert
an `ACCEPT` **before** it:

```bash
# find the rule number of the blanket drop
sudo iptables -S INPUT | grep -n -- '-i tun0 -j DROP'

# accept the TTS port on the public interface, before that rule
sudo iptables -I INPUT <rule-number> -i tun0 -p tcp --dport 8777 -j ACCEPT
```

Persist it in whatever the host restores at boot (on Debian-style hosts with
`/etc/rc.local`: `iptables-restore < /etc/iptables`). Add the same line to the
saved rules file immediately before the `DROP` line:

```
-A INPUT -i tun0 -p tcp -m tcp --dport 8777 -j ACCEPT
```

Verify from another network, not from the host itself:

```bash
curl -s -o /dev/null -w '%{http_code} %{time_starttransfer}\n' \
  'http://tts.example.com:8777/health'
```

Plain HTTP is intentional for LAN/self-hosted use. For anything wider, put TLS
and authentication in front of it (see "Security" in `docs/DESIGN.md`).

## 4. Configuration

All settings are environment variables (`/status` and `/debug/config` show the
effective values):

| variable | default | meaning |
|---|---|---|
| `PF_HOST` / `PF_PORT` | `0.0.0.0` / `8777` | listen address |
| `PF_MODEL_DIR` | `models/kokoro-en-v0_19` | model, voices, tokens, espeak data |
| `PF_WORKERS` | 2 | worker processes |
| `PF_THREADS` | 8 | sherpa threads per worker |
| `PF_FIRST_CHUNK_WORDS` | 8 | first streaming chunk cap (TTFB knob) |
| `PF_WORKER_BIN` | — | path to `phoneme-worker` |
| `PF_LOG_LEVEL` | `INFO` | JSON log level |

## 5. Verifying a deployment

```bash
curl -s http://127.0.0.1:8777/health | jq
curl -s http://127.0.0.1:8777/voices | jq '.providers[0].voices[0]'
curl -s -N 'http://127.0.0.1:8777/tts?text=Hello&voice=af' -o /tmp/hello.pcm
curl -s 'http://127.0.0.1:8777/debug/latency?limit=5' | jq '.summary'
curl -s http://127.0.0.1:8777/metrics | grep -E 'tts_ttfb|worker_up|worker_restarts'
```

`/tmp/hello.pcm` is raw PCM16LE mono at `X-Sample-Rate` (24 kHz):
`ffplay -f s16le -ar 24000 -ac 1 /tmp/hello.pcm`.

## 6. Client

Point the Android engine at the server without rebuilding:

```bash
adb shell am broadcast \
  -n dev.ahmedmohamed.hayaitts/.tts.RemoteConfigReceiver \
  -a dev.ahmedmohamed.hayaitts.SET_REMOTE_TTS \
  --es url http://tts.example.com:8777
```

See `docs/CLIENT.md` for the full resolution order and the client-side timing
log line.
