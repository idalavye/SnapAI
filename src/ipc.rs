//! Unix-socket control channel between the CLI and the running daemon.
//! Protocol: one request line, reply is the full response until EOF.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::util::socket_path;

/// Send `cmd` to a running daemon. `None` if no daemon is listening.
pub fn try_send(cmd: &str) -> Option<String> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path).ok()?;
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
    stream.write_all(format!("{cmd}\n").as_bytes()).ok()?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut reply = String::new();
    stream.read_to_string(&mut reply).ok()?;
    Some(reply.trim_end().to_string())
}

pub fn daemon_running() -> bool {
    matches!(try_send("ping").as_deref(), Some("ok pong"))
}

/// Bind the socket and dispatch requests to `handler` on worker threads.
/// The handler must eventually send exactly one reply on the channel.
pub fn serve(handler: impl Fn(String, mpsc::Sender<String>) + Send + Sync + 'static) -> Result<()> {
    let path = socket_path();
    if path.exists() {
        if daemon_running() {
            anyhow::bail!("another snapai daemon is already running");
        }
        let _ = std::fs::remove_file(&path);
    }
    let listener = UnixListener::bind(&path).with_context(|| format!("bind {}", path.display()))?;
    let handler = std::sync::Arc::new(handler);
    std::thread::Builder::new()
        .name("snapai-ipc".into())
        .spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { continue };
                let handler = handler.clone();
                std::thread::spawn(move || handle(conn, &*handler));
            }
        })
        .context("spawn ipc thread")?;
    Ok(())
}

fn handle(mut conn: UnixStream, handler: &(dyn Fn(String, mpsc::Sender<String>) + Send + Sync)) {
    let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
    let mut line = String::new();
    {
        let mut reader = BufReader::new(&conn);
        if reader.read_line(&mut line).is_err() {
            return;
        }
    }
    let cmd = line.trim().to_string();
    if cmd.is_empty() {
        return;
    }
    let (tx, rx) = mpsc::channel();
    handler(cmd, tx);
    let reply = rx
        .recv_timeout(Duration::from_secs(6 * 3600))
        .unwrap_or_else(|_| "err timeout".into());
    let _ = conn.write_all(reply.as_bytes());
    let _ = conn.write_all(b"\n");
    let _ = conn.flush();
}

pub fn cleanup() {
    let _ = std::fs::remove_file(socket_path());
}
