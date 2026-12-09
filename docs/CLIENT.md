# Android client — HayaiTTS remote voice

The client is the patched HayaiTTS engine (see `~/dev/webvox-kokoro-worklog.md`).
It advertises one extra voice, `remote:af`, which streams from the server
instead of synthesising locally. Everything else (voice selection, the TTS
framework contract, cancellation) stays the same.

## Server URL (runtime configurable)

The engine resolves the base URL on every utterance, in this order:

1. `Settings.Global` key `hayai_remote_tts_url` (where writable),
2. SharedPreferences `hayai_remote` / `url`,
3. `BuildConfig.REMOTE_TTS_URL` — the build-time default (`-PremoteTtsUrl=`),
   empty by default.

It can be edited in the app: **Settings → Performance & hardware → Remote TTS
server** (tap the row, enter the base URL, Save). The change applies to the
next utterance; no restart. Clearing the field disables the remote voice.

The same store can be written from adb for scripting:

```bash
adb shell am broadcast \
  -n dev.ahmedmohamed.hayaitts/.tts.RemoteConfigReceiver \
  -a dev.ahmedmohamed.hayaitts.SET_REMOTE_TTS \
  --es url http://tts.example.com:8777

# confirm the value was stored
adb logcat -d | grep HayaiRemote
```

The advertised `remote:af` voice appears once a URL is configured and the
framework next lists voices; synthesis picks up a new URL immediately.
`android:usesCleartextTraffic="true"` is required for plain HTTP. For anything
beyond a trusted network, terminate TLS in a proxy and use `https://`.

Build (the URL may also be baked in as a default):

```bash
cd /tmp/opencode/hayai-src        # patched HayaiTTS tree
./gradlew :app:assembleRelease -PremoteTtsUrl=http://10.0.2.2:8777
adb -s emulator-5554 install -r app/build/outputs/apk/release/app-x86_64-release.apk
```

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

HTTP reads can return an odd byte count; the engine carries the stray byte so
the 16-bit sample grid never shifts (that bug produced white noise).

Failure behaviour: HTTP/connect errors call `callback.error()`; the framework
falls back to the previously selected local voice (or the next engine).

## Timing log

Each utterance logs one line that splits client-visible latency:

```
I HayaiTtsService: remote timing connect=4ms headers=4ms first_byte=520ms total=528ms
```

| field | meaning |
|---|---|
| `connect` | DNS + TCP (+ any connection-pool wait) |
| `headers` | request sent → HTTP status/headers received (server dequeue + META) |
| `first_byte` | headers → first PCM (server first-chunk synthesis) |
| `total` | before `openConnection` → first PCM; equals `onStart` |

## Measured (phone → server, 197-char / 4-chunk request)

Paired 8-run medians; see `docs/DESIGN.md` §5.4 for ranges.

| path | connect | headers | first byte | total |
|---|---|---|---|---|
| same LAN (`192.0.2.10`) | 4 ms | 4 ms | 446 ms | **500 ms** |
| public hostname via tunnel | 72 ms | 91 ms | 446 ms | **640 ms** |
| local Kitten on the emulator | — | — | — | 1370 ms |
| local Kokoro int8 on the phone | — | — | — | 4200 ms |

The first byte is server-side synthesis; the public path adds roughly two
round trips. Use the LAN URL whenever the phone is on the same network.

## Voice metadata and discovery

`GET /voices` lists providers and voices with `sample_rate`, `language`,
`family`, `capabilities` and live `status` (`warm`/`cold`).

The engine consumes it: `onGetVoices()` advertises every voice the configured
server registers, named `remote:<id>` (today all eleven Kokoro speakers:
`remote:af`, `remote:af_bella`, … `remote:bm_lewis`). Discovery rules:

- the first voice-list query after a URL change fetches the list once, on a
  daemon thread with short timeouts (the calling thread waits up to 1.2 s);
- the list is cached for 60 s and refreshed in the background afterwards;
- until discovery succeeds, `remote:af` is advertised as a fallback;
- validation and synthesis use the same `remote:<id>` name, which the server
  maps to a speaker id, so adding a voice server-side needs no app change.

## Next

- Fallback to local synthesis on network failure instead of `callback.error()`
  (today the framework handles it at the engine level).
- Auth token (`Authorization: Bearer`) once the server leaves the LAN.
- Push a voice-list-changed notification so the framework refreshes without a
  settings visit (today the 60 s TTL covers it).
