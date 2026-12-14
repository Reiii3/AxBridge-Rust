use std::convert::Infallible;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_stream::{wrappers::ReceiverStream, StreamExt};

use crate::config::Config;
use crate::request::{self, kill_group};

const MAX_OUTPUT: usize = 16 << 20;
const DEFAULT_TIMEOUT: u64 = 300;
const MAX_TIMEOUT: u64 = 3600;

pub async fn do_spawn(State(cfg): State<Arc<Config>>, headers: HeaderMap, body: Bytes) -> Response {
    let (req, secs) =
        match request::read_request(&cfg, &headers, &body, DEFAULT_TIMEOUT, MAX_TIMEOUT) {
            Ok(parsed) => parsed,
            Err(res) => return res,
        };

    let mut cmd = request::build_command(&req);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(_) => {
            // Contract: a start failure is a single NDJSON exit line, code -1.
            let line = serde_json::json!({ "t": "exit", "code": -1 }).to_string() + "\n";
            return (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/x-ndjson")],
                line,
            )
                .into_response();
        }
    };

    let pid = child.id().unwrap_or(0) as i32;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, rx) = mpsc::channel::<Bytes>(64);
    let total = Arc::new(AtomicUsize::new(0));

    tokio::spawn(async move {
        let out_tx = tx.clone();
        let err_tx = tx.clone();
        let out_total = total.clone();
        let err_total = total.clone();

        let out_task = tokio::spawn(pump("out", stdout, out_tx, out_total, pid));
        let err_task = tokio::spawn(pump("err", stderr, err_tx, err_total, pid));

        let (timed_out, code) = match timeout(Duration::from_secs(secs), child.wait()).await {
            Ok(Ok(status)) => (false, status.code().unwrap_or(-1)),
            Ok(Err(_)) => (false, -1),
            Err(_) => {
                kill_group(pid);
                let _ = child.wait().await;
                (true, 124)
            }
        };

        // Pipes close after the process group is gone, so these finish.
        let _ = out_task.await;
        let _ = err_task.await;

        if timed_out {
            let _ = send_event(
                &tx,
                serde_json::json!({
                    "t": "err",
                    "b": STANDARD.encode(format!("\n[timeout after {secs}s]")),
                }),
            )
            .await;
        }

        let _ = send_event(&tx, serde_json::json!({ "t": "exit", "code": code })).await;
    });

    let stream = ReceiverStream::new(rx).map(Ok::<Bytes, Infallible>);

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/x-ndjson")
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Accel-Buffering", "no")
        .body(Body::from_stream(stream))
        .expect("valid response")
}

async fn pump<R>(
    kind: &'static str,
    reader: Option<R>,
    tx: mpsc::Sender<Bytes>,
    total: Arc<AtomicUsize>,
    pid: i32,
) where
    R: AsyncRead + Unpin + Send + 'static,
{
    let Some(mut reader) = reader else { return };
    let mut buf = vec![0u8; 32 << 10];

    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                let before = total.fetch_add(n, Ordering::Relaxed);
                if before + n > MAX_OUTPUT {
                    kill_group(pid);
                    break;
                }
                let event = serde_json::json!({
                    "t": kind,
                    "b": STANDARD.encode(&buf[..n]),
                });
                if send_event(&tx, event).await.is_err() {
                    // Client went away: closing the connection kills the process.
                    kill_group(pid);
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

async fn send_event(tx: &mpsc::Sender<Bytes>, event: serde_json::Value) -> Result<(), ()> {
    let mut line = event.to_string();
    line.push('\n');
    tx.send(Bytes::from(line)).await.map_err(|_| ())
}
