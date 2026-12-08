//! phoneme-farm front (Rust): HTTP chunked PCM streaming, voice metadata,
//! metrics, JSON access logs, latency introspection.
//!
//! Feature parity with the Python front (src/phoneme_farm/front.py) plus
//! /debug/latency, which keeps a ring buffer of per-request layer timings.
mod config;
mod metrics;
mod pool;
mod protocol;
mod text;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use chrono::Local;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Mutex};
use tokio_stream::wrappers::ReceiverStream;

use config::{Config, SPEAKERS};
use metrics::Metrics;
use pool::Pool;
use protocol::{read_frame, send_json, DONE, ERROR, META, PCM, SYNTH};

macro_rules! log_json {
    ($v:expr) => {
        println!("{}", $v)
    };
}
pub(crate) use log_json;

struct AppState {
    cfg: Arc<Config>,
    metrics: Arc<Metrics>,
    pool: Arc<Pool>,
    latency: Mutex<VecDeque<LatencyRecord>>,
    latency_limit: usize,
    started: Instant,
    next_id: AtomicU64,
}

#[derive(Clone, Serialize)]
struct LatencyRecord {
    ts: String,
    request_id: String,
    voice: String,
    chars: usize,
    sentences: usize,
    /// ms spent waiting for a free worker (queue depth, not network)
    queue_ms: f64,
    /// ms from SYNTH sent to worker META (protocol + worker accept)
    dispatch_ms: f64,
    /// ms from request start to first PCM byte delivered to the client
    ttfb_ms: Option<f64>,
    /// ms from request start to DONE frame
    total_ms: f64,
    /// worker-reported synthesis wall time
    synth_ms: f64,
    audio_ms: f64,
    rtf: Option<f64>,
    /// worker-internal: synthesis start -> first sample callback
    first_pcm_ms: Option<f64>,
    worker: usize,
    status: String,
}

fn now_iso() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

fn request_id(app: &AppState) -> String {
    let n = app.next_id.fetch_add(1, Ordering::Relaxed);
    format!("{:012x}", rand::random::<u64>() ^ n)
}

async fn tts(State(app): State<Arc<AppState>>, Query(q): Query<HashMap<String, String>>) -> Response {
    let started = Instant::now();
    let id = request_id(&app);
    let text = q.get("text").cloned().unwrap_or_default();
    let text = text.trim().to_string();
    let voice = q
        .get("voice")
        .cloned()
        .unwrap_or_else(|| app.cfg.default_voice.clone())
        .trim()
        .to_string();
    let speed = q
        .get("speed")
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(app.cfg.speed)
        .clamp(0.25, 4.0);

    if text.is_empty() {
        app.metrics
            .http_requests
            .with_label_values(&["/tts", "GET", "400"])
            .inc();
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "text is required"}))).into_response();
    }
    let Some(sid) = app.cfg.sid_for(&voice) else {
        app.metrics
            .http_requests
            .with_label_values(&["/tts", "GET", "400"])
            .inc();
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("unknown voice {voice:?}"), "voices": SPEAKERS})),
        )
            .into_response();
    };
    if text.chars().count() > app.cfg.max_text_chars {
        app.metrics
            .http_requests
            .with_label_values(&["/tts", "GET", "413"])
            .inc();
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({"error": format!("text exceeds {} chars", app.cfg.max_text_chars)})),
        )
            .into_response();
    }

    let sentences = text::prepare(&text, 280, app.cfg.first_chunk_words);
    let Some((slot, mut conn, queue_ms)) = app.pool.acquire().await else {
        app.metrics
            .requests
            .with_label_values(&[&voice, "no_worker"])
            .inc();
        app.metrics
            .http_requests
            .with_label_values(&["/tts", "GET", "503"])
            .inc();
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "no free worker (queue timeout)"})),
        )
            .into_response();
    };
    app.metrics
        .queue_wait
        .with_label_values(&[&voice])
        .observe(queue_ms / 1000.0);

    let dispatch_started = Instant::now();
    let request = json!({
        "request_id": id,
        "text": text,
        "sentences": sentences,
        "sid": sid,
        "speed": speed,
    });
    if let Err(err) = send_json(&mut conn, SYNTH, &request).await {
        app.pool.fail(slot, &format!("send failed: {err}"));
        app.metrics
            .requests
            .with_label_values(&[&voice, "worker_error"])
            .inc();
        app.metrics
            .http_requests
            .with_label_values(&["/tts", "GET", "502"])
            .inc();
        return (StatusCode::BAD_GATEWAY, Json(json!({"error": "worker failed"}))).into_response();
    }

    let meta = tokio::time::timeout(Duration::from_secs(30), read_frame(&mut conn)).await;
    let (sample_rate, meta) = match meta {
        Ok(Ok((META, payload))) => {
            let value: Value = serde_json::from_slice(&payload).unwrap_or_else(|_| json!({}));
            let rate = value.get("sample_rate").and_then(Value::as_i64).unwrap_or(24000);
            (rate as u32, value)
        }
        Ok(Ok((ERROR, payload))) => {
            let value: Value = serde_json::from_slice(&payload).unwrap_or_else(|_| json!({}));
            app.pool.release(&slot, conn).await;
            app.metrics
                .requests
                .with_label_values(&[&voice, "bad_request"])
                .inc();
            app.metrics
                .http_requests
                .with_label_values(&["/tts", "GET", "400"])
                .inc();
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": value.get("message").cloned().unwrap_or(json!("error"))})),
            )
                .into_response();
        }
        Ok(Ok((kind, _))) => {
            app.pool.fail(slot, &format!("unexpected frame {kind:#x} before META"));
            app.metrics
                .requests
                .with_label_values(&[&voice, "protocol_error"])
                .inc();
            app.metrics
                .http_requests
                .with_label_values(&["/tts", "GET", "502"])
                .inc();
            return (StatusCode::BAD_GATEWAY, Json(json!({"error": "protocol error"}))).into_response();
        }
        Ok(Err(err)) => {
            app.pool.fail(slot, &format!("before META: {err}"));
            app.metrics
                .requests
                .with_label_values(&[&voice, "worker_error"])
                .inc();
            app.metrics
                .http_requests
                .with_label_values(&["/tts", "GET", "502"])
                .inc();
            return (StatusCode::BAD_GATEWAY, Json(json!({"error": "worker failed"}))).into_response();
        }
        Err(_) => {
            app.pool.fail(slot, "META timeout");
            app.metrics
                .requests
                .with_label_values(&[&voice, "worker_error"])
                .inc();
            app.metrics
                .http_requests
                .with_label_values(&["/tts", "GET", "502"])
                .inc();
            return (StatusCode::BAD_GATEWAY, Json(json!({"error": "worker failed"}))).into_response();
        }
    };
    let dispatch_ms = dispatch_started.elapsed().as_secs_f64() * 1000.0;
    app.metrics
        .dispatch
        .with_label_values(&[&voice])
        .observe(dispatch_ms / 1000.0);

    let header_value = |v: String| HeaderValue::from_str(&v).unwrap_or_else(|_| HeaderValue::from_static(""));
    let headers = [
        (header::CONTENT_TYPE, HeaderValue::from_static("audio/L16")),
        (header::HeaderName::from_static("x-sample-rate"), header_value(sample_rate.to_string())),
        (header::HeaderName::from_static("x-channels"), HeaderValue::from_static("1")),
        (header::HeaderName::from_static("x-voice"), header_value(voice.clone())),
        (header::HeaderName::from_static("x-request-id"), header_value(id.clone())),
        (header::HeaderName::from_static("x-worker"), header_value(slot.index.to_string())),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
    ];

    let (tx, rx) = mpsc::channel::<Result<bytes::Bytes, std::io::Error>>(8);
    let task_app = app.clone();
    let task_voice = voice.clone();
    let task_text_len = text.chars().count();
    let task_sentences = sentences.len();
    let task_meta = meta.clone();
    tokio::spawn(async move {
        let mut conn = conn;
        let mut ttfb_ms: Option<f64> = None;
        let mut bytes_out: u64 = 0;
        let outcome = loop {
            match tokio::time::timeout(
                Duration::from_secs_f64(task_app.cfg.request_timeout),
                read_frame(&mut conn),
            )
            .await
            {
                Ok(Ok((PCM, payload))) => {
                    if ttfb_ms.is_none() {
                        let t = started.elapsed().as_secs_f64() * 1000.0;
                        ttfb_ms = Some(t);
                        task_app
                            .metrics
                            .ttfb
                            .with_label_values(&[&task_voice])
                            .observe(t / 1000.0);
                    }
                    bytes_out += payload.len() as u64;
                    if tx.send(Ok(bytes::Bytes::from(payload))).await.is_err() {
                        break Outcome::ClientGone;
                    }
                }
                Ok(Ok((DONE, payload))) => {
                    let value: Value = serde_json::from_slice(&payload).unwrap_or_else(|_| json!({}));
                    break Outcome::Done(value);
                }
                Ok(Ok((ERROR, payload))) => {
                    let value: Value = serde_json::from_slice(&payload).unwrap_or_else(|_| json!({}));
                    let message = value
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("stream error")
                        .to_string();
                    break Outcome::WorkerError(message);
                }
                Ok(Ok((kind, _))) => break Outcome::Failed(format!("unexpected frame {kind:#x}")),
                Ok(Err(err)) => break Outcome::Failed(err.to_string()),
                Err(_) => break Outcome::Failed("worker timeout".into()),
            }
        };

        let status = match &outcome {
            Outcome::Done(_) => "ok",
            Outcome::WorkerError(_) => "stream_error",
            Outcome::Failed(_) => "worker_error",
            Outcome::ClientGone => "client_disconnect",
        };
        let (done, synth_ms, audio_ms, rtf) = match &outcome {
            Outcome::Done(value) => (
                value.clone(),
                value.get("synth_ms").and_then(Value::as_f64).unwrap_or(0.0),
                value.get("audio_ms").and_then(Value::as_f64).unwrap_or(0.0),
                value.get("rtf").and_then(Value::as_f64),
            ),
            _ => (json!({}), 0.0, 0.0, None),
        };
        if matches!(outcome, Outcome::Failed(_)) || matches!(outcome, Outcome::ClientGone) {
            let reason = match &outcome {
                Outcome::Failed(r) => r.clone(),
                _ => "client disconnected".to_string(),
            };
            log_json!(json!({
                "ts": now_iso(), "level": "ERROR", "logger": "phoneme_farm.front",
                "msg": format!("request {id} {status}: {reason}"),
            }));
            task_app.pool.fail(slot.clone(), &reason);
        } else {
            task_app.pool.release(&slot, conn).await;
        }

        let total_ms = started.elapsed().as_secs_f64() * 1000.0;
        if status == "ok" {
            task_app
                .metrics
                .synth
                .with_label_values(&[&task_voice])
                .observe(synth_ms / 1000.0);
            task_app
                .metrics
                .audio
                .with_label_values(&[&task_voice])
                .observe(audio_ms / 1000.0);
            if let Some(value) = rtf {
                task_app
                    .metrics
                    .rtf
                    .with_label_values(&[&task_voice])
                    .observe(value);
            }
            let access = json!({
                "event": "tts",
                "request_id": id,
                "voice": task_voice,
                "chars": task_text_len,
                "sentences": task_sentences,
                "ttfb_ms": ttfb_ms.map(|v| (v * 100.0).round() / 100.0),
                "total_ms": (total_ms * 100.0).round() / 100.0,
                "synth_ms": (synth_ms * 100.0).round() / 100.0,
                "audio_ms": (audio_ms * 100.0).round() / 100.0,
                "rtf": rtf.map(|v| (v * 1000.0).round() / 1000.0),
                "worker": slot.index,
                "status": status,
                "model": task_meta.get("model").cloned().unwrap_or(json!(null)),
            });
            log_json!(json!({
                "ts": now_iso(), "level": "INFO", "logger": "phoneme_farm.access",
                "msg": serde_json::to_string(&access).unwrap_or_default(),
            }));
        } else if status != "client_disconnect" {
            log_json!(json!({
                "ts": now_iso(), "level": "WARNING", "logger": "phoneme_farm.front",
                "msg": format!("request {id} finished with {status}"),
            }));
        }

        task_app
            .metrics
            .bytes_out
            .with_label_values(&[&task_voice])
            .inc_by(bytes_out);
        task_app
            .metrics
            .requests
            .with_label_values(&[&task_voice, status])
            .inc();
        task_app
            .metrics
            .http_requests
            .with_label_values(&["/tts", "GET", if status == "ok" { "200" } else { "502" }])
            .inc();
        task_app
            .metrics
            .stream_total
            .with_label_values(&[&task_voice])
            .observe(total_ms / 1000.0);

        let record = LatencyRecord {
            ts: now_iso(),
            request_id: id,
            voice: task_voice,
            chars: task_text_len,
            sentences: task_sentences,
            queue_ms,
            dispatch_ms,
            ttfb_ms,
            total_ms,
            synth_ms,
            audio_ms,
            rtf,
            first_pcm_ms: done.get("first_pcm_ms").and_then(Value::as_f64),
            worker: slot.index,
            status: status.to_string(),
        };
        let mut buffer = task_app.latency.lock().await;
        if buffer.len() >= task_app.latency_limit {
            buffer.pop_front();
        }
        buffer.push_back(record);
    });

    let stream = ReceiverStream::new(rx);
    let mut response = Body::from_stream(stream).into_response();
    let headers_mut = response.headers_mut();
    for (name, value) in headers {
        headers_mut.insert(name, value);
    }
    response
}

enum Outcome {
    Done(Value),
    WorkerError(String),
    Failed(String),
    ClientGone,
}

async fn health(State(app): State<Arc<AppState>>) -> Json<Value> {
    let pool = app.pool.state().await;
    let ready = pool
        .get("workers")
        .and_then(Value::as_array)
        .map(|workers| workers.iter().all(|w| w.get("up") == Some(&json!(true))))
        .unwrap_or(false);
    Json(json!({
        "ok": true,
        "ready": ready,
        "uptime_s": (app.started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        "workers": app.pool.slots.len(),
        "model": app.cfg.model_file,
        "voices": SPEAKERS.len(),
        "runtime": "rust",
    }))
}

async fn voices(State(app): State<Arc<AppState>>) -> Json<Value> {
    let state = app.pool.voice_state().await;
    let voices: Vec<Value> = SPEAKERS
        .iter()
        .enumerate()
        .map(|(sid, name)| {
            let live = state.get(*name).cloned().unwrap_or_else(|| json!({}));
            json!({
                "id": name,
                "sid": sid,
                "provider": "local-kokoro-en",
                "model": "kokoro-en-v0_19",
                "family": "kokoro",
                "language": app.cfg.language,
                "sample_rate": 24000,
                "capabilities": ["streaming", "multi_speaker"],
                "status": if live.get("loaded") == Some(&json!(true)) { "warm" } else { "cold" },
                "loaded_on": live.get("workers").cloned().unwrap_or_else(|| json!([])),
            })
        })
        .collect();
    Json(json!({
        "providers": [{
            "id": "local-kokoro-en",
            "kind": "local",
            "model": "kokoro-en-v0_19",
            "family": "kokoro",
            "language": app.cfg.language,
            "warm": true,
            "notes": "fp32 Kokoro on CPU; int8 measured ~3x slower on x86 and ARM",
            "voices": voices,
        }]
    }))
}

async fn status(State(app): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "pool": app.pool.state().await,
        "config": app.cfg.public(),
        "voices": app.pool.voice_state().await,
        "runtime": "rust",
    }))
}

async fn debug_config(State(app): State<Arc<AppState>>) -> Json<Value> {
    Json(app.cfg.public())
}

async fn debug_latency(
    State(app): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> Json<Value> {
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(20)
        .clamp(1, app.latency_limit);
    let buffer = app.latency.lock().await;
    let records: Vec<LatencyRecord> = buffer.iter().rev().take(limit).cloned().collect();
    let mut summary = serde_json::Map::new();
    for (field, values) in [
        ("queue_ms", collect(&records, |r| Some(r.queue_ms))),
        ("dispatch_ms", collect(&records, |r| Some(r.dispatch_ms))),
        ("ttfb_ms", collect(&records, |r| r.ttfb_ms)),
        ("total_ms", collect(&records, |r| Some(r.total_ms))),
        ("synth_ms", collect(&records, |r| Some(r.synth_ms))),
        ("first_pcm_ms", collect(&records, |r| r.first_pcm_ms)),
        ("rtf", collect(&records, |r| r.rtf)),
    ] {
        if values.is_empty() {
            continue;
        }
        summary.insert(field.to_string(), stats(&values));
    }
    Json(json!({
        "count": records.len(),
        "summary": summary,
        "records": records,
    }))
}

fn collect<F: Fn(&LatencyRecord) -> Option<f64>>(records: &[LatencyRecord], f: F) -> Vec<f64> {
    records.iter().filter_map(&f).collect()
}

fn percentile(values: &[f64], p: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let index = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

fn stats(values: &[f64]) -> Value {
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    json!({
        "n": values.len(),
        "min": percentile(values, 0.0),
        "p50": percentile(values, 0.5),
        "p95": percentile(values, 0.95),
        "max": percentile(values, 1.0),
        "mean": (mean * 100.0).round() / 100.0,
    })
}

async fn prometheus(State(app): State<Arc<AppState>>) -> Response {
    let (body, content_type) = app.metrics.render();
    (
        [(header::CONTENT_TYPE, HeaderValue::from_str(&content_type).unwrap_or(HeaderValue::from_static("text/plain")))],
        body,
    )
        .into_response()
}

async fn root(State(app): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "service": "phoneme-farm",
        "tagline": "Your phone's larynx, outsourced.",
        "runtime": "rust",
        "endpoints": ["/tts", "/voices", "/health", "/status", "/metrics", "/debug/config", "/debug/latency"],
        "voices": SPEAKERS,
        "default_voice": app.cfg.default_voice,
    }))
}

#[tokio::main]
async fn main() {
    let cfg = Arc::new(Config::from_env());
    let metrics = Arc::new(Metrics::new());
    let pool = Pool::new(cfg.clone(), metrics.clone());
    let app = Arc::new(AppState {
        cfg: cfg.clone(),
        metrics: metrics.clone(),
        pool: pool.clone(),
        latency: Mutex::new(VecDeque::with_capacity(cfg.latency_buffer)),
        latency_limit: cfg.latency_buffer,
        started: Instant::now(),
        next_id: AtomicU64::new(0),
    });

    if let Err(err) = pool.start().await {
        log_json!(json!({"level": "ERROR", "msg": format!("pool failed: {err}")}));
        std::process::exit(1);
    }

    let router = Router::new()
        .route("/", get(root))
        .route("/tts", get(tts))
        .route("/voices", get(voices))
        .route("/health", get(health))
        .route("/status", get(status))
        .route("/metrics", get(prometheus))
        .route("/debug/config", get(debug_config))
        .route("/debug/latency", get(debug_latency))
        .with_state(app);

    let addr = format!("{}:{}", cfg.host, cfg.port);
    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => listener,
        Err(err) => {
            log_json!(json!({"level": "ERROR", "msg": format!("bind {addr}: {err}")}));
            std::process::exit(1);
        }
    };
    log_json!(json!({
        "level": "INFO", "logger": "phoneme_farm.front",
        "msg": format!("listening on {addr} runtime=rust"),
    }));

    let shutdown_pool = pool.clone();
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let ctrl_c = async {
                let _ = tokio::signal::ctrl_c().await;
            };
            let term = async {
                use tokio::signal::unix::{signal, SignalKind};
                let mut sig = signal(SignalKind::terminate()).expect("SIGTERM handler");
                sig.recv().await;
            };
            tokio::select! {
                _ = ctrl_c => {},
                _ = term => {},
            }
        })
        .await
        .unwrap_or_else(|err| log_json!(json!({"level": "ERROR", "msg": err.to_string()})));

    shutdown_pool.stop().await;
    log_json!(json!({"level": "INFO", "logger": "phoneme_farm.front", "msg": "shutdown"}));
}
