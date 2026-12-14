use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use tokio::process::Command;
use tokio::time::timeout;

use crate::config::Config;
use crate::request;

const PM_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_PACKAGES: usize = 512;

#[derive(Deserialize, Default)]
struct ListRequest {
    #[serde(default, rename = "type")]
    kind: String,
}

#[derive(Clone, Debug)]
struct Entry {
    name: String,
    uid: i32,
    system: bool,
}

pub async fn list(State(cfg): State<Arc<Config>>, headers: HeaderMap, body: Bytes) -> Response {
    let req: ListRequest = match request::read_json(&cfg, &headers, &body) {
        Ok(req) => req,
        Err(res) => return res,
    };

    let entries = match snapshot().await {
        Ok(entries) => entries,
        Err(err) => {
            eprintln!("axbridge: package list: {err}");
            return (StatusCode::BAD_GATEWAY, "package information unavailable").into_response();
        }
    };

    let mut names = BTreeSet::new();
    for entry in &entries {
        let keep = match req.kind.as_str() {
            "user" => !entry.system,
            "system" => entry.system,
            _ => true,
        };
        if keep {
            names.insert(entry.name.clone());
        }
    }

    Json(names.into_iter().collect::<Vec<_>>()).into_response()
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PackageNames {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct InfoRequest {
    packages: PackageNames,
}

pub async fn info(State(cfg): State<Arc<Config>>, headers: HeaderMap, body: Bytes) -> Response {
    let req: InfoRequest = match request::read_json(&cfg, &headers, &body) {
        Ok(req) => req,
        Err(res) => return res,
    };

    let names = match req.packages {
        PackageNames::One(name) => vec![name],
        PackageNames::Many(names) => names,
    };
    if names.len() > MAX_PACKAGES {
        return (StatusCode::BAD_REQUEST, "too many packages").into_response();
    }

    // TODO(rust): read label/version from the APK like the Go build does.
    // Scaffold falls back to `pm list` + `pm dump`, with the package name as label.
    let entries = snapshot().await.unwrap_or_default();
    let mut by_name: HashMap<&str, &Entry> = HashMap::new();
    for entry in &entries {
        by_name.entry(entry.name.as_str()).or_insert(entry);
    }

    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let Some(entry) = by_name.get(name.as_str()).copied() else {
            out.push(serde_json::json!({
                "packageName": name,
                "error": "Package not found or inaccessible",
            }));
            continue;
        };

        let (version_name, version_code) = dump_version(&name).await;
        let uid = (entry.uid >= 0).then_some(entry.uid);
        let user_id = uid.map(|uid| uid / 100_000);

        out.push(serde_json::json!({
            "packageName": name,
            "versionName": version_name,
            "versionCode": version_code,
            "appLabel": name,
            "isSystem": entry.system,
            "uid": uid,
            "userId": user_id,
        }));
    }

    Json(out).into_response()
}

async fn snapshot() -> Result<Vec<Entry>, String> {
    let variants: [&[&str]; 3] = [
        &[
            "list",
            "packages",
            "--user",
            "0",
            "-f",
            "-U",
            "--show-versioncode",
        ],
        &["list", "packages", "--user", "0", "-f", "-U"],
        &["list", "packages", "--user", "0", "-f"],
    ];

    let mut last = String::from("pm list packages failed");
    for args in variants {
        match run_pm(args).await {
            Ok(out) => {
                let entries = parse_lines(&out);
                if !entries.is_empty() {
                    return Ok(entries);
                }
                last = String::from("pm returned no package lines");
            }
            Err(err) => last = err,
        }
    }
    Err(last)
}

async fn run_pm(args: &[&str]) -> Result<String, String> {
    let (program, prefix): (&str, &[&str]) = if Path::new("/system/bin/cmd").exists() {
        ("/system/bin/cmd", &["package"])
    } else if Path::new("/system/bin/pm").exists() {
        ("/system/bin/pm", &[])
    } else {
        ("pm", &[])
    };

    let mut cmd = Command::new(program);
    cmd.args(prefix)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = timeout(PM_TIMEOUT, cmd.output())
        .await
        .map_err(|_| String::from("pm timed out"))?
        .map_err(|err| err.to_string())?;

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let msg = if stderr.is_empty() {
            stdout.trim().to_string()
        } else {
            stderr
        };
        return Err(format!("{}: {msg}", args.join(" ")));
    }

    let trimmed = stdout.trim();
    if !trimmed.is_empty()
        && !stdout.contains("package:")
        && (trimmed.contains("Error:") || trimmed.contains("Exception occurred"))
    {
        return Err(trimmed.to_string());
    }

    Ok(stdout)
}

async fn dump_version(pkg: &str) -> (String, i64) {
    let Ok(out) = run_pm(&["dump", pkg]).await else {
        return (String::new(), -1);
    };

    let mut version_name = String::new();
    let mut version_code = -1i64;

    for line in out.lines() {
        let line = line.trim();
        if version_name.is_empty() {
            if let Some(value) = line.strip_prefix("versionName=") {
                version_name = value.to_string();
            }
        }
        if version_code < 0 {
            if let Some(value) = line.strip_prefix("versionCode=") {
                let value = value.split_whitespace().next().unwrap_or(value);
                if let Ok(code) = value.parse() {
                    version_code = code;
                }
            }
        }
        if !version_name.is_empty() && version_code >= 0 {
            break;
        }
    }

    (version_name, version_code)
}

fn parse_lines(out: &str) -> Vec<Entry> {
    out.lines().filter_map(parse_line).collect()
}

/// Accepts every `pm list packages -f -U` shape seen on Android 10–16:
///
/// ```text
/// package:/data/app/~~x==/com.foo-y==/base.apk=com.foo versionCode:42 uid:10123
/// package:/system/app/Foo/Foo.apk=com.foo
/// package:com.foo versionCode:42 uid:10123
/// package:com.foo
/// ```
fn parse_line(line: &str) -> Option<Entry> {
    let line = line.trim().trim_end_matches('\r');
    let mut rest = line.strip_prefix("package:")?;

    let mut uid = -1i32;
    if let Some(index) = rest.rfind(" uid:") {
        if let Ok(value) = rest[index + 5..].trim().parse::<i32>() {
            uid = value;
        }
        rest = &rest[..index];
    }

    if let Some(index) = rest.rfind(" versionCode:") {
        rest = &rest[..index];
    }

    let (path, name) = match rest.rfind('=') {
        Some(index) => (&rest[..index], &rest[index + 1..]),
        None => ("", rest),
    };

    let name = name.trim();
    if name.is_empty() || name.contains([' ', '\t']) {
        return None;
    }

    Some(Entry {
        name: name.to_string(),
        uid,
        system: is_system(path),
    })
}

fn is_system(path: &str) -> bool {
    [
        "/system/",
        "/system_ext/",
        "/product/",
        "/vendor/",
        "/odm/",
        "/apex/",
        "/vendor_dlkm/",
        "/odm_dlkm/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_line() {
        let entry = parse_line(
            "package:/data/app/~~x==/com.foo-y==/base.apk=com.foo versionCode:42 uid:10123",
        )
        .expect("line");
        assert_eq!(entry.name, "com.foo");
        assert_eq!(entry.uid, 10123);
        assert!(!entry.system);
    }

    #[test]
    fn parses_short_lines() {
        let entry = parse_line("package:com.foo").expect("line");
        assert_eq!(entry.name, "com.foo");
        assert_eq!(entry.uid, -1);
        assert!(!entry.system);
    }

    #[test]
    fn flags_system_paths() {
        let entry = parse_line("package:/system/app/Foo/Foo.apk=com.foo").expect("line");
        assert!(entry.system);
    }

    #[test]
    fn rejects_noise() {
        assert!(parse_line("Warning: something").is_none());
        assert!(parse_line("package:").is_none());
        assert!(parse_line("package:bad name").is_none());
    }
}
