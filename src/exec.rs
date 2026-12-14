use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    body::Bytes,
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::time::timeout;

use crate::config::Config;
use crate::request::{self, kill_group};

const MAX_OUTPUT: usize = 1 << 20;
const DEFAULT_TIMEOUT: u64 = 30;
const MAX_TIMEOUT: u64 = 120;

#[derive(Serialize)]
struct ExecResponse {
    errno: i32,
    stdout: String,
    stderr: String,
}

pub async fn do_exec(State(cfg): State<Arc<Config>>, headers: HeaderMap, body: Bytes) -> Response {
    let (req, secs) =
        match request::read_request(&cfg, &headers, &body, DEFAULT_TIMEOUT, MAX_TIMEOUT) {
            Ok(parsed) => parsed,
            Err(res) => return res,
        };

    let mut cmd = request::build_command(&req);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return Json(ExecResponse {
                errno: -1,
                stdout: String::new(),
                stderr: err.to_string(),
            })
            .into_response()
        }
    };

    let pid = child.id().unwrap_or(0) as i32;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let out_task = tokio::spawn(read_capped(stdout, MAX_OUTPUT));
    let err_task = tokio::spawn(read_capped(stderr, MAX_OUTPUT));

    let mut timed_out = false;
    let code = match timeout(Duration::from_secs(secs), child.wait()).await {
        Ok(Ok(status)) => status.code().unwrap_or(-1),
        Ok(Err(_)) => -1,
        Err(_) => {
            timed_out = true;
            kill_group(pid);
            let _ = child.wait().await;
            124
        }
    };

    let mut stdout = out_task.await.unwrap_or_default();
    let mut stderr = err_task.await.unwrap_or_default();

    if timed_out {
        stderr.extend_from_slice(format!("\n[timeout after {secs}s]").as_bytes());
    }

    // The Go bridge caps each stream at 1 MiB; readers drain the rest.
    stdout.truncate(MAX_OUTPUT);
    stderr.truncate(MAX_OUTPUT);

    Json(ExecResponse {
        errno: code,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
    .into_response()
}

async fn read_capped<R>(reader: Option<R>, cap: usize) -> Vec<u8>
where
    R: AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let mut buf = vec![0u8; 32 << 10];

    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < cap {
                    let take = (cap - out.len()).min(n);
                    out.extend_from_slice(&buf[..take]);
                }
            }
            Err(_) => break,
        }
    }
    out
}
