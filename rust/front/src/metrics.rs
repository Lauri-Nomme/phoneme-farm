//! Prometheus metrics. Names and labels are the observability contract in
//! docs/DESIGN.md and match the Python front exactly.
use prometheus::{
    Encoder, HistogramVec, IntCounterVec, IntGaugeVec, Opts, Registry, TextEncoder,
};

pub struct Metrics {
    pub registry: Registry,
    pub requests: IntCounterVec,
    pub ttfb: HistogramVec,
    pub synth: HistogramVec,
    pub audio: HistogramVec,
    pub rtf: HistogramVec,
    pub queue_wait: HistogramVec,
    pub bytes_out: IntCounterVec,
    pub voice_load: HistogramVec,
    pub worker_busy: IntGaugeVec,
    pub worker_restarts: IntCounterVec,
    pub worker_up: IntGaugeVec,
    pub http_requests: IntCounterVec,
    /// Front-side layer breakdown (new in the Rust front).
    pub dispatch: HistogramVec,
    pub stream_total: HistogramVec,
}

impl Metrics {
    pub fn new() -> Self {
        let registry = Registry::new();
        let requests = IntCounterVec::new(
            Opts::new("tts_requests_total", "TTS requests by voice and terminal status"),
            &["voice", "status"],
        )
        .unwrap();
        let ttfb = HistogramVec::new(
            histogram("tts_ttfb_seconds", "Time from request start to first audio byte"),
            &["voice"],
        )
        .unwrap();
        let synth = HistogramVec::new(
            histogram("tts_synth_seconds", "Wall time spent synthesising in the worker"),
            &["voice"],
        )
        .unwrap();
        let audio = HistogramVec::new(
            histogram("tts_audio_seconds", "Duration of produced audio"),
            &["voice"],
        )
        .unwrap();
        let rtf = HistogramVec::new(
            histogram("tts_rtf", "Real-time factor (synthesis wall time / audio duration)"),
            &["voice"],
        )
        .unwrap();
        let queue_wait = HistogramVec::new(
            histogram("tts_queue_wait_seconds", "Time waiting for a free worker"),
            &["voice"],
        )
        .unwrap();
        let bytes_out = IntCounterVec::new(
            Opts::new("tts_bytes_out", "PCM bytes written to clients"),
            &["voice"],
        )
        .unwrap();
        let voice_load = HistogramVec::new(
            histogram("voice_load_seconds", "Time to load a voice/model in a worker"),
            &["voice"],
        )
        .unwrap();
        let worker_busy = IntGaugeVec::new(
            Opts::new("worker_busy", "1 while a worker is synthesising"),
            &["worker"],
        )
        .unwrap();
        let worker_restarts = IntCounterVec::new(
            Opts::new(
                "worker_restarts_total",
                "Worker process restarts (crash or connection loss)",
            ),
            &["worker"],
        )
        .unwrap();
        let worker_up = IntGaugeVec::new(
            Opts::new("worker_up", "1 while a worker process is alive and answering"),
            &["worker"],
        )
        .unwrap();
        let http_requests = IntCounterVec::new(
            Opts::new("http_requests_total", "HTTP requests by path/method/status"),
            &["path", "method", "status"],
        )
        .unwrap();
        let dispatch = HistogramVec::new(
            histogram("front_dispatch_seconds", "SYNTH send to worker META reply"),
            &["voice"],
        )
        .unwrap();
        let stream_total = HistogramVec::new(
            histogram("front_stream_seconds", "Request start to DONE frame"),
            &["voice"],
        )
        .unwrap();

        registry.register(Box::new(requests.clone())).unwrap();
        registry.register(Box::new(ttfb.clone())).unwrap();
        registry.register(Box::new(synth.clone())).unwrap();
        registry.register(Box::new(audio.clone())).unwrap();
        registry.register(Box::new(rtf.clone())).unwrap();
        registry.register(Box::new(queue_wait.clone())).unwrap();
        registry.register(Box::new(bytes_out.clone())).unwrap();
        registry.register(Box::new(voice_load.clone())).unwrap();
        registry.register(Box::new(worker_busy.clone())).unwrap();
        registry.register(Box::new(worker_restarts.clone())).unwrap();
        registry.register(Box::new(worker_up.clone())).unwrap();
        registry.register(Box::new(http_requests.clone())).unwrap();
        registry.register(Box::new(dispatch.clone())).unwrap();
        registry.register(Box::new(stream_total.clone())).unwrap();
        Self {
            registry,
            requests,
            ttfb,
            synth,
            audio,
            rtf,
            queue_wait,
            bytes_out,
            voice_load,
            worker_busy,
            worker_restarts,
            worker_up,
            http_requests,
            dispatch,
            stream_total,
        }
    }

    pub fn render(&self) -> (String, String) {
        let encoder = TextEncoder::new();
        let mut buf = Vec::new();
        encoder.encode(&self.registry.gather(), &mut buf).unwrap();
        (
            String::from_utf8(buf).unwrap_or_default(),
            encoder.format_type().to_string(),
        )
    }
}

fn histogram(name: &str, help: &str) -> prometheus::HistogramOpts {
    let buckets = match name {
        "tts_ttfb_seconds" => vec![0.05, 0.1, 0.2, 0.3, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 5.0, 8.0, 15.0],
        "tts_synth_seconds" => vec![0.1, 0.25, 0.5, 1.0, 2.0, 3.0, 5.0, 8.0, 15.0, 30.0],
        "tts_audio_seconds" => vec![0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 40.0, 80.0, 160.0],
        "tts_rtf" => vec![0.05, 0.1, 0.2, 0.3, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0],
        "tts_queue_wait_seconds" => vec![0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1.0, 5.0, 10.0],
        "voice_load_seconds" => vec![0.1, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0],
        _ => vec![0.001, 0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 15.0],
    };
    prometheus::HistogramOpts::new(name, help).buckets(buckets)
}
