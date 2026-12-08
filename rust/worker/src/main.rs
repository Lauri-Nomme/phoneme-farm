//! phoneme-farm worker in Rust.
//!
//! Speaks the same length-prefixed UDS frame protocol as the Python worker, so
//! the Python front (or a future Rust front) can talk to either. Synthesis goes
//! through the locally built sherpa-onnx C API, which includes espeak-ng — no
//! lexicon and no Python wheels.
use std::ffi::{c_char, c_void, CStr, CString};
use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const SYNTH: u8 = 0x01;
const PING: u8 = 0x04;
const LIST_VOICES: u8 = 0x05;
const META: u8 = 0x10;
const PCM: u8 = 0x11;
const DONE: u8 = 0x12;
const ERROR: u8 = 0x13;
const PONG: u8 = 0x14;
const VOICES: u8 = 0x15;

extern "C" {
    fn pf_create_tts(
        model: *const c_char,
        voices: *const c_char,
        tokens: *const c_char,
        data_dir: *const c_char,
        lexicon: *const c_char,
        lang: *const c_char,
        threads: i32,
    ) -> *const c_void;
    fn pf_sample_rate(tts: *const c_void) -> i32;
    fn pf_num_speakers(tts: *const c_void) -> i32;
    fn pf_free_tts(tts: *const c_void);
    fn pf_generate(
        tts: *const c_void,
        text: *const c_char,
        sid: i32,
        speed: f32,
        cb: extern "C" fn(*const f32, i32, *mut c_void) -> i32,
        arg: *mut c_void,
    ) -> i32;
}

struct Config {
    socket: PathBuf,
    model: PathBuf,
    voices: PathBuf,
    tokens: PathBuf,
    data_dir: PathBuf,
    lexicon: Option<PathBuf>,
    lang: String,
    threads: i32,
    index: i32,
}

fn parse_args() -> Config {
    let mut cfg = Config {
        socket: PathBuf::from("/tmp/phoneme-farm/w0.sock"),
        model: PathBuf::new(),
        voices: PathBuf::new(),
        tokens: PathBuf::new(),
        data_dir: PathBuf::new(),
        lexicon: None,
        lang: "en-us".into(),
        threads: 8,
        index: 0,
    };
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| die(&format!("{flag} needs a value")));
        match flag.as_str() {
            "--socket" => cfg.socket = PathBuf::from(value()),
            "--model" => cfg.model = PathBuf::from(value()),
            "--voices" => cfg.voices = PathBuf::from(value()),
            "--tokens" => cfg.tokens = PathBuf::from(value()),
            "--data-dir" => cfg.data_dir = PathBuf::from(value()),
            "--lexicon" => cfg.lexicon = Some(PathBuf::from(value())),
            "--lang" => cfg.lang = value(),
            "--threads" => cfg.threads = value().parse().unwrap_or(8),
            "--index" => cfg.index = value().parse().unwrap_or(0),
            other => die(&format!("unknown flag {other}")),
        }
    }
    if cfg.model.as_os_str().is_empty() {
        die("--model is required");
    }
    cfg
}

fn die(msg: &str) -> ! {
    eprintln!("{}", json!({"level": "ERROR", "msg": msg}));
    process::exit(2)
}

fn log(value: Value) {
    eprintln!("{}", value);
}

fn cstring(path: &Path) -> CString {
    CString::new(path.as_os_str().to_string_lossy().as_bytes()).expect("path contains a NUL")
}

// ── frames ──────────────────────────────────────────────────────────────────

fn read_frame(stream: &mut UnixStream) -> io::Result<(u8, Vec<u8>)> {
    let mut header = [0u8; 5];
    stream.read_exact(&mut header)?;
    let kind = header[0];
    let size = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut payload = vec![0u8; size];
    if size > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok((kind, payload))
}

fn send_frame(stream: &mut UnixStream, kind: u8, payload: &[u8]) -> io::Result<()> {
    let mut header = [0u8; 5];
    header[0] = kind;
    header[1..].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    stream.write_all(&header)?;
    stream.write_all(payload)
}

fn send_json(stream: &mut UnixStream, kind: u8, value: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).expect("json");
    send_frame(stream, kind, &bytes)
}

// ── synthesis ───────────────────────────────────────────────────────────────

struct Sink<'a> {
    stream: &'a mut UnixStream,
    stopped: &'a AtomicBool,
    started: Instant,
    first_ms: Option<f64>,
    samples: i64,
    write_failed: bool,
}

extern "C" fn on_chunk(samples: *const f32, n: i32, arg: *mut c_void) -> i32 {
    let sink = unsafe { &mut *(arg as *mut Sink) };
    if sink.stopped.load(Ordering::Relaxed) || n <= 0 {
        return 0;
    }
    let slice = unsafe { std::slice::from_raw_parts(samples, n as usize) };
    let mut pcm = Vec::with_capacity(n as usize * 2);
    for &s in slice {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        pcm.extend_from_slice(&v.to_le_bytes());
    }
    if sink.first_ms.is_none() {
        sink.first_ms = Some(sink.started.elapsed().as_secs_f64() * 1000.0);
    }
    sink.samples += i64::from(n);
    if send_frame(sink.stream, PCM, &pcm).is_err() {
        sink.write_failed = true;
        return 0;
    }
    1
}

extern "C" fn prime_chunk(_samples: *const f32, _n: i32, _arg: *mut c_void) -> i32 {
    1
}

fn synthesise(
    tts: *const c_void,
    stream: &mut UnixStream,
    stopped: &AtomicBool,
    model_name: &str,
    sample_rate: i32,
    num_speakers: i32,
    payload: &[u8],
) {
    let request: Value = match serde_json::from_slice(payload) {
        Ok(v) => v,
        Err(err) => {
            let _ = send_json(stream, ERROR, &json!({"message": format!("bad json: {err}")}));
            return;
        }
    };
    let text = request.get("text").and_then(Value::as_str).unwrap_or("");
    let sid = request.get("sid").and_then(Value::as_i64).unwrap_or(0) as i32;
    let speed = request.get("speed").and_then(Value::as_f64).unwrap_or(1.0) as f32;
    let sentences: Vec<String> = match request.get("sentences").and_then(Value::as_array) {
        Some(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        None => vec![text.to_string()],
    };
    if sentences.is_empty() || text.is_empty() {
        let _ = send_json(stream, ERROR, &json!({"message": "empty text"}));
        return;
    }
    if sid < 0 || sid >= num_speakers {
        let _ = send_json(
            stream,
            ERROR,
            &json!({"message": format!("sid {sid} out of range")}),
        );
        return;
    }

    if send_json(
        stream,
        META,
        &json!({"sample_rate": sample_rate, "sid": sid, "model": model_name}),
    )
    .is_err()
    {
        return;
    }

    let started = Instant::now();
    let mut sink = Sink {
        stream,
        stopped,
        started,
        first_ms: None,
        samples: 0,
        write_failed: false,
    };
    let mut per_sentence = Vec::new();
    let mut failed: Option<String> = None;

    for sentence in &sentences {
        if stopped.load(Ordering::Relaxed) {
            break;
        }
        let Ok(c_text) = CString::new(sentence.as_str()) else {
            continue;
        };
        let t0 = Instant::now();
        let n = unsafe {
            pf_generate(
                tts,
                c_text.as_ptr(),
                sid,
                speed,
                on_chunk,
                &mut sink as *mut Sink as *mut c_void,
            )
        };
        per_sentence.push((t0.elapsed().as_secs_f64() * 1000.0).round());
        if n < 0 {
            failed = Some("synthesis failed".into());
            break;
        }
        if sink.write_failed {
            break;
        }
    }

    let synth_ms = started.elapsed().as_secs_f64() * 1000.0;
    let audio_ms = sink.samples as f64 * 1000.0 / f64::from(sample_rate);
    if let Some(message) = failed {
        let _ = send_json(stream, ERROR, &json!({"message": message}));
        return;
    }
    let _ = send_json(
        sink.stream,
        DONE,
        &json!({
            "sentences": sentences.len(),
            "audio_ms": audio_ms,
            "synth_ms": synth_ms,
            "first_pcm_ms": sink.first_ms,
            "per_sentence_ms": per_sentence,
            "rtf": if audio_ms > 0.0 { synth_ms / audio_ms } else { 0.0 },
            "sid": sid,
        }),
    );
}

// ── main loop ───────────────────────────────────────────────────────────────

fn main() {
    let cfg = parse_args();
    let load_started = Instant::now();
    let model_c = cstring(&cfg.model);
    let voices_c = cstring(&cfg.voices);
    let tokens_c = cstring(&cfg.tokens);
    let data_c = cstring(&cfg.data_dir);
    let lang_c = CString::new(cfg.lang.as_str()).unwrap();
    let lexicon_c = cfg
        .lexicon
        .as_ref()
        .map(|p| cstring(p))
        .unwrap_or_else(|| CString::new("").unwrap());

    let tts = unsafe {
        pf_create_tts(
            model_c.as_ptr(),
            voices_c.as_ptr(),
            tokens_c.as_ptr(),
            data_c.as_ptr(),
            lexicon_c.as_ptr(),
            lang_c.as_ptr(),
            cfg.threads,
        )
    };
    if tts.is_null() {
        die("failed to create OfflineTts");
    }
    let sample_rate = unsafe { pf_sample_rate(tts) };
    let num_speakers = unsafe { pf_num_speakers(tts) };
    let load_ms = load_started.elapsed().as_secs_f64() * 1000.0;

    let prime_text = CString::new("Warm up.").unwrap();
    let prime_started = Instant::now();
    unsafe {
        pf_generate(
            tts,
            prime_text.as_ptr(),
            0,
            1.0,
            prime_chunk,
            std::ptr::null_mut(),
        );
    }
    let prime_ms = prime_started.elapsed().as_secs_f64() * 1000.0;

    let _ = std::fs::remove_file(&cfg.socket);
    if let Some(parent) = cfg.socket.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let listener = UnixListener::bind(&cfg.socket).unwrap_or_else(|e| die(&format!("bind: {e}")));
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&cfg.socket, std::fs::Permissions::from_mode(0o600));

    let model_name = cfg
        .model
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    log(json!({
        "level": "INFO", "worker": cfg.index, "pid": process::id(),
        "msg": format!(
            "worker ready model={} load_ms={:.0} prime_ms={:.0} sample_rate={} speakers={}",
            model_name, load_ms, prime_ms, sample_rate, num_speakers
        ),
        "model": model_name, "load_ms": load_ms, "prime_ms": prime_ms,
    }));

    let stopped = AtomicBool::new(false);
    for connection in listener.incoming() {
        let Ok(mut stream) = connection else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(300)));
        loop {
            let (kind, payload) = match read_frame(&mut stream) {
                Ok(frame) => frame,
                Err(_) => break,
            };
            match kind {
                PING => {
                    let _ = send_json(
                        &mut stream,
                        PONG,
                        &json!({
                            "worker": cfg.index,
                            "pid": process::id(),
                            "model": model_name,
                            "sample_rate": sample_rate,
                            "speakers": num_speakers,
                            "load_ms": load_ms,
                        }),
                    );
                }
                LIST_VOICES => {
                    let _ = send_json(
                        &mut stream,
                        VOICES,
                        &json!({
                            "model": model_name,
                            "sample_rate": sample_rate,
                            "speakers": num_speakers,
                        }),
                    );
                }
                SYNTH => synthesise(
                    tts,
                    &mut stream,
                    &stopped,
                    &model_name,
                    sample_rate,
                    num_speakers,
                    &payload,
                ),
                _ => {
                    let _ = send_json(
                        &mut stream,
                        ERROR,
                        &json!({"message": format!("unknown frame {kind:#x}")}),
                    );
                }
            }
        }
    }
    unsafe { pf_free_tts(tts) };
}
