use std::collections::HashMap;

use axum::{
    body::Bytes,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::{de::DeserializeOwned, Deserialize};
use subtle::ConstantTimeEq;
use tokio::process::Command;

use crate::config::Config;

#[derive(Debug, Default, Deserialize)]
pub struct ExecRequest {
    pub cmd: String,
    /// `spawn` only: when present, `cmd` runs directly without a shell.
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: Option<HashMap<String, String>>,
    #[serde(default)]
    pub timeout: Option<i64>,
}

/// Shared checks for every POST endpoint: content type, token, JSON body.
pub fn read_json<T: DeserializeOwned>(
    cfg: &Config,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<T, Response> {
    if !headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"))
    {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content-type must be application/json",
        )
            .into_response());
    }

    if !authed(cfg, headers) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized").into_response());
    }

    serde_json::from_slice(body)
        .map_err(|_| (StatusCode::BAD_REQUEST, "invalid json").into_response())
}

pub fn read_request(
    cfg: &Config,
    headers: &HeaderMap,
    body: &Bytes,
    default_timeout: u64,
    max_timeout: u64,
) -> Result<(ExecRequest, u64), Response> {
    let req: ExecRequest = read_json(cfg, headers, body)?;

    if req.cmd.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "invalid json / empty cmd").into_response());
    }

    if let Some(env) = &req.env {
        if env.keys().any(|name| !is_env_name(name)) {
            return Err((StatusCode::BAD_REQUEST, "invalid env name").into_response());
        }
    }

    let secs = clamp_timeout(req.timeout.unwrap_or(0), default_timeout, max_timeout);
    Ok((req, secs))
}

fn authed(cfg: &Config, headers: &HeaderMap) -> bool {
    let got = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.strip_prefix("Bearer ").unwrap_or(""))
        .unwrap_or("");
    bool::from(got.as_bytes().ct_eq(cfg.token.as_bytes()))
}

fn is_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    match bytes.next() {
        Some(b) if b.is_ascii_alphabetic() || b == b'_' => {}
        _ => return false,
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn clamp_timeout(value: i64, default: u64, max: u64) -> u64 {
    if value <= 0 {
        default
    } else {
        (value as u64).min(max)
    }
}

pub fn build_command(req: &ExecRequest) -> Command {
    let mut cmd = match &req.args {
        Some(args) => {
            let mut cmd = Command::new(&req.cmd);
            cmd.args(args);
            cmd
        }
        None => {
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg(&req.cmd);
            cmd
        }
    };

    if let Some(cwd) = &req.cwd {
        cmd.current_dir(cwd);
    }
    if let Some(env) = &req.env {
        if !env.is_empty() {
            cmd.envs(env);
        }
    }
    cmd.process_group(0);
    cmd
}

/// Kill the whole process group. Negative pid targets the group.
pub fn kill_group(pid: i32) {
    if pid > 0 {
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_names() {
        assert!(is_env_name("A"));
        assert!(is_env_name("_x1"));
        assert!(!is_env_name("1A"));
        assert!(!is_env_name("A-B"));
        assert!(!is_env_name(""));
    }

    #[test]
    fn timeouts() {
        assert_eq!(clamp_timeout(0, 30, 120), 30);
        assert_eq!(clamp_timeout(-5, 30, 120), 30);
        assert_eq!(clamp_timeout(10, 30, 120), 10);
        assert_eq!(clamp_timeout(999, 30, 120), 120);
    }
}
