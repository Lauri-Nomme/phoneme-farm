//! Configuration from the environment, matching the Python front's PF_* names.
use std::path::PathBuf;

fn env_str(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn env_parse<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Speakers of kokoro-en-v0_19, in model order (sid == index).
pub const SPEAKERS: &[&str] = &[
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
];

#[derive(Clone, Debug)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub workers: usize,
    pub threads_per_worker: usize,
    pub model_dir: PathBuf,
    pub model_file: String,
    pub language: String,
    pub default_voice: String,
    pub speed: f32,
    pub max_text_chars: usize,
    pub first_chunk_words: usize,
    pub socket_dir: PathBuf,
    pub queue_timeout: f64,
    pub request_timeout: f64,
    pub log_level: String,
    pub worker_bin: String,
    pub latency_buffer: usize,
}

impl Config {
    pub fn from_env() -> Self {
        // rust/front -> repo root
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        let model_dir = std::env::var("PF_MODEL_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| repo_root.join("models/kokoro-en-v0_19"));
        Self {
            host: env_str("PF_HOST", "0.0.0.0"),
            port: env_parse("PF_PORT", 8777),
            workers: env_parse("PF_WORKERS", 2),
            threads_per_worker: env_parse("PF_THREADS", 8),
            model_dir,
            model_file: env_str("PF_MODEL_FILE", "model.onnx"),
            language: env_str("PF_LANG", "en-us"),
            default_voice: env_str("PF_VOICE", "af"),
            speed: env_parse("PF_SPEED", 1.0),
            max_text_chars: env_parse("PF_MAX_TEXT", 4000),
            first_chunk_words: env_parse("PF_FIRST_CHUNK_WORDS", 8),
            socket_dir: PathBuf::from(env_str("PF_SOCKET_DIR", "/tmp/phoneme-farm")),
            queue_timeout: env_parse("PF_QUEUE_TIMEOUT", 30.0),
            request_timeout: env_parse("PF_REQUEST_TIMEOUT", 120.0),
            log_level: env_str("PF_LOG_LEVEL", "INFO"),
            worker_bin: env_str("PF_WORKER_BIN", ""),
            latency_buffer: env_parse("PF_LATENCY_BUFFER", 200),
        }
    }

    pub fn sid_for(&self, voice: &str) -> Option<usize> {
        SPEAKERS.iter().position(|s| *s == voice)
    }

    pub fn public(&self) -> serde_json::Value {
        serde_json::json!({
            "host": self.host,
            "port": self.port,
            "workers": self.workers,
            "threads_per_worker": self.threads_per_worker,
            "model_dir": self.model_dir.display().to_string(),
            "model_file": self.model_file,
            "language": self.language,
            "default_voice": self.default_voice,
            "speed": self.speed,
            "max_text_chars": self.max_text_chars,
            "first_chunk_words": self.first_chunk_words,
            "socket_dir": self.socket_dir.display().to_string(),
            "worker_bin": self.worker_bin,
            "speakers": SPEAKERS,
        })
    }
}
