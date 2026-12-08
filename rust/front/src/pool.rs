//! Warm worker pool: process lifecycle, UDS connections, routing.
//!
//! Each slot owns one worker process and one persistent connection; the idle
//! queue hands out slot indices. A worker that loses its connection is killed
//! and respawned in the background, then returned to the queue.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, Mutex};
use tokio::time::{sleep, timeout};

use crate::config::Config;
use crate::log_json;
use crate::metrics::Metrics;
use crate::protocol::{read_frame, send_frame, PING, PONG};

pub struct SlotState {
    pub conn: Option<UnixStream>,
    pub proc: Option<Child>,
    pub info: Value,
    pub busy: bool,
    pub requests: u64,
    pub errors: u64,
}

pub struct WorkerSlot {
    pub index: usize,
    pub path: PathBuf,
    pub state: Mutex<SlotState>,
}

async fn ping(conn: &mut UnixStream) -> bool {
    let check = async {
        send_frame(conn, PING, &[]).await?;
        let (kind, _) = read_frame(conn).await?;
        Ok::<bool, std::io::Error>(kind == PONG)
    };
    matches!(timeout(Duration::from_secs(1), check).await, Ok(Ok(true)))
}

pub struct Pool {
    pub cfg: Arc<Config>,
    pub slots: Vec<Arc<WorkerSlot>>,
    idle_tx: mpsc::Sender<usize>,
    idle_rx: Mutex<mpsc::Receiver<usize>>,
    pub metrics: Arc<Metrics>,
    closing: AtomicBool,
}

impl Pool {
    pub fn new(cfg: Arc<Config>, metrics: Arc<Metrics>) -> Arc<Self> {
        let (idle_tx, idle_rx) = mpsc::channel(cfg.workers.max(1));
        let slots = (0..cfg.workers)
            .map(|index| {
                Arc::new(WorkerSlot {
                    index,
                    path: cfg.socket_dir.join(format!("w{index}.sock")),
                    state: Mutex::new(SlotState {
                        conn: None,
                        proc: None,
                        info: json!({}),
                        busy: false,
                        requests: 0,
                        errors: 0,
                    }),
                })
            })
            .collect();
        Arc::new(Self {
            cfg,
            slots,
            idle_tx,
            idle_rx: Mutex::new(idle_rx),
            metrics,
            closing: AtomicBool::new(false),
        })
    }

    pub async fn start(self: &Arc<Self>) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.cfg.socket_dir)?;
        for slot in &self.slots {
            if let Err(err) = self.spawn(slot).await {
                log_json!(json!({"level": "ERROR", "msg": format!("worker {} spawn failed: {err}", slot.index)}));
                return Err(err);
            }
        }
        for slot in &self.slots {
            self.connect(slot, Instant::now() + Duration::from_secs(60))
                .await?;
            self.metrics
                .worker_up
                .with_label_values(&[&slot.index.to_string()])
                .set(1);
            let _ = self.idle_tx.try_send(slot.index);
        }
        log_json!(json!({
            "level": "INFO", "logger": "phoneme_farm.pool",
            "msg": format!(
                "pool ready workers={} threads={} sockets={}",
                self.slots.len(), self.cfg.threads_per_worker, self.cfg.socket_dir.display()
            ),
        }));
        Ok(())
    }

    async fn spawn(&self, slot: &Arc<WorkerSlot>) -> std::io::Result<()> {
        let _ = std::fs::remove_file(&slot.path);
        if self.cfg.worker_bin.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "PF_WORKER_BIN must point at phoneme-worker",
            ));
        }
        let model = self.cfg.model_dir.join(&self.cfg.model_file);
        let child = Command::new(&self.cfg.worker_bin)
            .arg("--socket")
            .arg(&slot.path)
            .arg("--index")
            .arg(slot.index.to_string())
            .arg("--model")
            .arg(model)
            .arg("--voices")
            .arg(self.cfg.model_dir.join("voices.bin"))
            .arg("--tokens")
            .arg(self.cfg.model_dir.join("tokens.txt"))
            .arg("--data-dir")
            .arg(self.cfg.model_dir.join("espeak-ng-data"))
            .arg("--lang")
            .arg(&self.cfg.language)
            .arg("--threads")
            .arg(self.cfg.threads_per_worker.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut state = slot.state.lock().await;
        state.proc = Some(child);
        Ok(())
    }

    async fn connect(&self, slot: &Arc<WorkerSlot>, deadline: Instant) -> std::io::Result<()> {
        let mut last = String::new();
        while Instant::now() < deadline {
            match UnixStream::connect(&slot.path).await {
                Ok(mut conn) => {
                    let ping = timeout(
                        Duration::from_secs(10),
                        async {
                            send_frame(&mut conn, PING, &[]).await?;
                            read_frame(&mut conn).await
                        },
                    )
                    .await;
                    if let Ok(Ok((PONG, payload))) = ping {
                        let info: Value =
                            serde_json::from_slice(&payload).unwrap_or_else(|_| json!({}));
                        let mut state = slot.state.lock().await;
                        state.conn = Some(conn);
                        state.info = info;
                        return Ok(());
                    }
                    last = "ping failed".into();
                }
                Err(err) => last = err.to_string(),
            }
            sleep(Duration::from_millis(100)).await;
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!("worker {} not ready: {last}", slot.index),
        ))
    }

    pub async fn acquire(self: &Arc<Self>) -> Option<(Arc<WorkerSlot>, UnixStream, f64)> {
        let started = Instant::now();
        let index = {
            let mut rx = self.idle_rx.lock().await;
            match timeout(Duration::from_secs_f64(self.cfg.queue_timeout), rx.recv()).await {
                Ok(Some(index)) => index,
                _ => return None,
            }
        };
        let wait_ms = started.elapsed().as_secs_f64() * 1000.0;
        let slot = self.slots[index].clone();
        let cached = {
            let mut state = slot.state.lock().await;
            state.conn.take()
        };
        // The worker closes idle connections after its 300 s read timeout. A
        // PING costs microseconds over UDS and turns "first request after a
        // quiet spell fails with EPIPE" into a transparent reconnect.
        let cached = match cached {
            Some(mut conn) => {
                if ping(&mut conn).await {
                    Some(conn)
                } else {
                    None
                }
            }
            None => None,
        };
        let conn = match cached {
            Some(conn) => conn,
            None => match UnixStream::connect(&slot.path).await {
                Ok(mut fresh) => {
                    if ping(&mut fresh).await {
                        fresh
                    } else {
                        self.fail(slot, "stale connection");
                        return None;
                    }
                }
                Err(_) => {
                    self.fail(slot, "reconnect failed");
                    return None;
                }
            },
        };
        {
            let mut state = slot.state.lock().await;
            state.busy = true;
        }
        self.metrics
            .worker_busy
            .with_label_values(&[&index.to_string()])
            .set(1);
        Some((slot, conn, wait_ms))
    }

    pub async fn release(&self, slot: &Arc<WorkerSlot>, conn: UnixStream) {
        {
            let mut state = slot.state.lock().await;
            state.conn = Some(conn);
            state.busy = false;
            state.requests += 1;
        }
        self.metrics
            .worker_busy
            .with_label_values(&[&slot.index.to_string()])
            .set(0);
        let _ = self.idle_tx.try_send(slot.index);
    }

    pub fn fail(self: &Arc<Self>, slot: Arc<WorkerSlot>, reason: &str) {
        let reason = reason.to_string();
        let pool = self.clone();
        tokio::spawn(async move {
            {
                let mut state = slot.state.lock().await;
                state.conn = None;
                state.busy = false;
                state.errors += 1;
            }
            pool.metrics
                .worker_busy
                .with_label_values(&[&slot.index.to_string()])
                .set(0);
            pool.metrics
                .worker_up
                .with_label_values(&[&slot.index.to_string()])
                .set(0);
            pool.metrics
                .worker_restarts
                .with_label_values(&[&slot.index.to_string()])
                .inc();
            log_json!(json!({
                "level": "WARNING", "logger": "phoneme_farm.pool",
                "msg": format!("restarting worker={} ({reason})", slot.index),
            }));
            if pool.closing.load(Ordering::Relaxed) {
                return;
            }
            {
                let mut state = slot.state.lock().await;
                if let Some(mut child) = state.proc.take() {
                    let _ = child.start_kill();
                    let _ = timeout(Duration::from_secs(2), child.wait()).await;
                }
            }
            loop {
                if pool.closing.load(Ordering::Relaxed) {
                    return;
                }
                if let Ok(()) = pool.spawn(&slot).await {
                    if pool
                        .connect(&slot, Instant::now() + Duration::from_secs(60))
                        .await
                        .is_ok()
                    {
                        pool.metrics
                            .worker_up
                            .with_label_values(&[&slot.index.to_string()])
                            .set(1);
                        let _ = pool.idle_tx.try_send(slot.index);
                        return;
                    }
                }
                log_json!(json!({
                    "level": "ERROR", "logger": "phoneme_farm.pool",
                    "msg": format!("worker {} failed to restart, retrying in 5s", slot.index),
                }));
                sleep(Duration::from_secs(5)).await;
            }
        });
    }

    pub async fn stop(&self) {
        self.closing.store(true, Ordering::Relaxed);
        for slot in &self.slots {
            let mut state = slot.state.lock().await;
            state.conn = None;
            if let Some(mut child) = state.proc.take() {
                let _ = child.start_kill();
                let _ = timeout(Duration::from_secs(2), child.wait()).await;
            }
        }
    }

    pub async fn state(&self) -> Value {
        let mut workers = Vec::new();
        let mut busy = 0;
        for slot in &self.slots {
            let state = slot.state.lock().await;
            if state.busy {
                busy += 1;
            }
            workers.push(json!({
                "index": slot.index,
                "pid": state.info.get("pid"),
                "model": state.info.get("model"),
                "load_ms": state.info.get("load_ms"),
                "requests": state.requests,
                "errors": state.errors,
                "busy": state.busy,
                "up": state.conn.is_some(),
            }));
        }
        let idle = self.idle_rx.lock().await.len();
        json!({
            "workers": workers,
            "idle_workers": idle,
            "busy_workers": busy,
            "threads_per_worker": self.cfg.threads_per_worker,
        })
    }

    pub async fn voice_state(&self) -> Value {
        let up = {
            let mut any = false;
            for slot in &self.slots {
                if slot.state.lock().await.conn.is_some() {
                    any = true;
                    break;
                }
            }
            any
        };
        let mut out = serde_json::Map::new();
        let indices: Vec<usize> = if up {
            (0..self.slots.len()).collect()
        } else {
            Vec::new()
        };
        for name in crate::config::SPEAKERS {
            out.insert(
                (*name).to_string(),
                json!({"loaded": up, "workers": indices}),
            );
        }
        Value::Object(out)
    }
}
