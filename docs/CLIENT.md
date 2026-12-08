# Android client — HayaiTTS remote voice

The client is the patched HayaiTTS engine (see `~/dev/webvox-kokoro-worklog.md`).
It advertises one extra voice, `remote:af`, which streams from the server
instead of synthesising locally. Everything else (voice selection, the TTS
framework contract, cancellation) stays the same.

## Build

```bash
cd /tmp/opencode/hayai-src        # patched HayaiTTS tree
./gradlew :app:assembleRelease -PremoteTtsUrl=http://10.0.2.2:8777
adb -s emulator-5554 install -r app/build/outputs/apk/release/app-x86_64-release.apk
```

- `remoteTtsUrl` lands in `BuildConfig.REMOTE_TTS_URL`; empty (default) disables
  the feature and the voice disappears from `onGetVoices()`.
- The emulator reaches the host as `10.0.2.2`; a phone uses the LAN IP
  (e.g. `http://192.0.2.10:8777`).
- `android:usesCleartextTraffic="true"` is required for plain HTTP. For
  anything beyond the LAN, terminate TLS in the proxy and use `https://`.

## How it works

```
TextToSpeechService.onSynthesizeText(voice="remote:af")
  → GET {base}/tts?text=…&voice=af&speed=…
  → X-Sample-Rate header
  → first PCM chunk arrives  → SynthesisCallback.start(rate)
  → each chunk               → SynthesisCallback.audioAvailable(…)
  → EOF                      → SynthesisCallback.done()
onStop() → disconnect the connection (server stops at the next chunk)
```

`callback.start()` is deferred until the first audio chunk: the server sends
HTTP headers before it starts synthesising, so starting on headers would
re-introduce the "playing while silent" bug.

Failure behaviour: HTTP/connect errors call `callback.error()`; the framework
falls back to the previously selected local voice (or the next engine).

## Measured (emulator → server, 197-char / 3-sentence request)

| path | first audio | notes |
|---|---|---|
| local Kitten on the emulator | 1.37 s | RTF 0.24 |
| **remote Kokoro (this server)** | **0.98 s** | TTFB 974 ms, server RTF 0.22 |
| local Kokoro int8 on the phone | 4.2 s | RTF ~1.6 |

The client's `onStart` (985 ms) matches the server's `ttfb_ms` (974 ms), i.e. the
reported start is the moment audio exists.

## Voice metadata

`GET /voices` lists providers and voices with `sample_rate`, `language`,
`speakers`, `capabilities` and live `status` (`warm`/`cold`). A future engine
build can fetch this list and expose every remote voice instead of the single
hard-coded `remote:af`.

## Next

- Voice list from `/voices` (no hard-coded `af`).
- Fallback to local synthesis on network failure instead of `callback.error()`
  (today the framework handles it at the engine level).
- Auth token (`Authorization: Bearer`) once the server leaves the LAN.
