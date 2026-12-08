//! Frame protocol shared with the workers (u8 type | u32 BE len | payload).
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

pub const SYNTH: u8 = 0x01;
pub const PING: u8 = 0x04;
pub const LIST_VOICES: u8 = 0x05;
pub const META: u8 = 0x10;
pub const PCM: u8 = 0x11;
pub const DONE: u8 = 0x12;
pub const ERROR: u8 = 0x13;
pub const PONG: u8 = 0x14;
pub const VOICES: u8 = 0x15;

pub async fn read_frame(stream: &mut UnixStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut header = [0u8; 5];
    stream.read_exact(&mut header).await?;
    let kind = header[0];
    let size = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut payload = vec![0u8; size];
    if size > 0 {
        stream.read_exact(&mut payload).await?;
    }
    Ok((kind, payload))
}

pub async fn send_frame(stream: &mut UnixStream, kind: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut header = [0u8; 5];
    header[0] = kind;
    header[1..].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    stream.write_all(&header).await?;
    stream.write_all(payload).await
}

pub async fn send_json(stream: &mut UnixStream, kind: u8, value: &serde_json::Value) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(value).expect("json");
    send_frame(stream, kind, &bytes).await
}
