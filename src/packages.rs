// Package discovery for the /packages endpoints.
//
// Behavioural target: the Go implementation tagged `go-final` in this repo.
// The package list comes from `pm` (all Android users), and the user-visible
// app label plus version name are read from each requested APK's binary
// manifest/resource table. That works without the AxManager WebView and
// without a running Android runtime inside the server.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use apk_info::structs::{ResTableConfig, ResTableEntry, ResourceValue, ResourceValueType};
use apk_info::{Apk, ARSC, AXML};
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

const PM_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_PACKAGES: usize = 512;
const MAX_RECURSION: usize = 8;

/// One installed package for one Android user. A package installed for two
/// users has two entries with different UIDs (KernelSU pm API contract).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    name: String,
    path: String,
    version_code: i64, // -1 when pm did not report one
    uid: i32,          // -1 when pm did not report one
    user_id: i32,      // -1 when uid is unknown
    system: bool,
}

struct PackageSnapshot {
    entries: HashMap<String, Vec<Entry>>,
    names: Vec<String>, // unique, sorted
    locale: String,     // device locale, e.g. "id-ID"; used for the app label
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ApkMeta {
    label: String,
    version_name: String,
    version_code: i64, // -1 when unknown
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ApkCacheKey {
    path: String,
    locale: String,
}

fn apk_cache() -> &'static Mutex<HashMap<ApkCacheKey, ApkMeta>> {
    static CACHE: OnceLock<Mutex<HashMap<ApkCacheKey, ApkMeta>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn apk_meta_for_path(path: &str, locale: &str) -> ApkMeta {
    if path.is_empty() {
        return ApkMeta::default();
    }
    let key = ApkCacheKey {
        path: path.to_string(),
        locale: locale.to_string(),
    };
    if let Some(meta) = apk_cache().lock().ok().and_then(|c| c.get(&key).cloned()) {
        return meta;
    }
    let meta = read_apk_meta(path, locale);
    if let Ok(mut cache) = apk_cache().lock() {
        if cache.len() > 4096 {
            cache.clear();
        }
        cache.insert(key, meta.clone());
    }
    meta
}

#[derive(Deserialize, Default)]
struct ListRequest {
    #[serde(default, rename = "type")]
    kind: String,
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

pub async fn list(State(cfg): State<std::sync::Arc<Config>>, headers: HeaderMap, body: Bytes) -> Response {
    let req: ListRequest = match request::read_json(&cfg, &headers, &body) {
        Ok(req) => req,
        Err(res) => return res,
    };

    let snap = match load_snapshot().await {
        Ok(snap) => snap,
        Err(err) => {
            eprintln!("axbridge: package list: {err}");
            return (StatusCode::BAD_GATEWAY, "package information unavailable").into_response();
        }
    };

    Json(filter_package_names(&snap, &req.kind)).into_response()
}

pub async fn info(State(cfg): State<std::sync::Arc<Config>>, headers: HeaderMap, body: Bytes) -> Response {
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

    let snap = match load_snapshot().await {
        Ok(snap) => snap,
        Err(err) => {
            eprintln!("axbridge: package info: {err}");
            return (StatusCode::BAD_GATEWAY, "package information unavailable").into_response();
        }
    };

    Json(build_package_infos(&snap, &names, apk_meta_for_path)).into_response()
}

// ---------------------------------------------------------------------------
// Package discovery via pm
// ---------------------------------------------------------------------------

async fn load_snapshot() -> Result<PackageSnapshot, String> {
    let users = list_android_users().await;
    let system = list_system_packages().await.unwrap_or_default();
    let locale = device_locale().await;

    let mut map: HashMap<String, Vec<Entry>> = HashMap::new();
    let mut first_err: Option<String> = None;
    for user in &users {
        match list_packages_for_user(*user, &system).await {
            Ok(entries) => {
                for entry in entries {
                    map.entry(entry.name.clone()).or_default().push(entry);
                }
            }
            Err(err) => {
                eprintln!("axbridge: pm list packages --user {user} failed: {err}");
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }
    if map.is_empty() {
        return Err(first_err.unwrap_or_else(|| "pm list packages returned no packages".into()));
    }

    let mut names: Vec<String> = map.keys().cloned().collect();
    names.sort();
    for entries in map.values_mut() {
        entries.sort_by_key(|e| (e.uid, e.user_id));
    }
    Ok(PackageSnapshot {
        entries: map,
        names,
        locale,
    })
}

async fn list_android_users() -> Vec<i32> {
    match run_pm(&["list", "users"]).await {
        Ok(out) => {
            let mut ids = parse_user_ids(&out);
            if ids.is_empty() {
                return vec![0];
            }
            ids.sort_unstable();
            ids.dedup();
            ids
        }
        Err(err) => {
            eprintln!("axbridge: pm list users: {err}");
            vec![0]
        }
    }
}

/// Extracts user IDs from `UserInfo{0:Owner...}` / `UserInfo{10:...}` lines.
fn parse_user_ids(out: &str) -> Vec<i32> {
    let mut ids = Vec::new();
    for part in out.split("UserInfo{").skip(1) {
        let digits: String = part
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(id) = digits.parse::<i32>() {
            ids.push(id);
        }
    }
    ids
}

async fn device_locale() -> String {
    if Path::new("/system/bin/getprop").exists() {
        for prop in ["persist.sys.locale", "ro.product.locale"] {
            match Command::new("/system/bin/getprop").arg(prop).output().await {
                Ok(out) if out.status.success() => {
                    let raw = String::from_utf8_lossy(&out.stdout);
                    if let Some(locale) = normalize_locale(&raw) {
                        return locale;
                    }
                }
                _ => {}
            }
        }
    }
    "en".to_string()
}

/// Turns "id-ID", "id_ID" or "id" into the normalized locale used for labels.
/// Returns None (not "en") when the value cannot be parsed.
fn normalize_locale(raw: &str) -> Option<String> {
    let normalized = raw.trim().replace('_', "-");
    let parts: Vec<&str> = normalized.split('-').collect();
    let lang = *parts.first()?;
    if lang.len() != 2 || !lang.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    if let Some(region) = parts.get(1) {
        if region.len() == 2 && region.bytes().all(|b| b.is_ascii_uppercase()) {
            return Some(format!("{lang}-{region}"));
        }
    }
    Some(lang.to_string())
}

async fn list_system_packages() -> Result<HashSet<String>, String> {
    let out = run_pm(&["list", "packages", "-s"]).await?;
    Ok(parse_lines(&out, &HashSet::new())
        .into_iter()
        .map(|e| e.name)
        .collect())
}

async fn list_packages_for_user(user: i32, system: &HashSet<String>) -> Result<Vec<Entry>, String> {
    let base = ["list", "packages", "--user", &user.to_string(), "-f", "-U"];
    let variants: [&[&str]; 3] = [
        &[base[0], base[1], base[2], base[3], base[4], base[5], "--show-versioncode"],
        &base,
        &["list", "packages", "--user", &user.to_string(), "-f"],
    ];

    let mut last_err = String::from("pm list packages failed");
    for args in variants {
        match run_pm(args).await {
            Ok(out) => {
                let entries = parse_lines(&out, system);
                if !entries.is_empty() {
                    return Ok(entries);
                }
                last_err = "pm returned no package lines".to_string();
            }
            Err(err) => last_err = err,
        }
    }
    Err(last_err)
}

fn parse_lines(out: &str, system: &HashSet<String>) -> Vec<Entry> {
    out.lines()
        .filter_map(|line| parse_line(line, system))
        .collect()
}

/// Accepts every `pm list packages -f -U` shape seen on Android 10–16:
///
/// ```text
/// package:/data/app/~~x==/com.foo-y==/base.apk=com.foo versionCode:42 uid:10123
/// package:/system/app/Foo/Foo.apk=com.foo
/// package:com.foo versionCode:42 uid:10123
/// package:com.foo
/// ```
fn parse_line(line: &str, system: &HashSet<String>) -> Option<Entry> {
    let line = line.trim().trim_end_matches('\r');
    let mut rest = line.strip_prefix("package:")?;

    let mut uid = -1i32;
    if let Some(index) = rest.rfind(" uid:") {
        if let Ok(value) = rest[index + 5..].trim().parse::<i32>() {
            uid = value;
        }
        rest = &rest[..index];
    }

    let mut version_code = -1i64;
    if let Some(index) = rest.rfind(" versionCode:") {
        if let Ok(value) = rest[index + 13..].trim().parse::<i64>() {
            version_code = value;
        }
        rest = &rest[..index];
    }

    // The separator is the LAST '=' because the APK path itself can contain '='.
    let (path, name) = match rest.rfind('=') {
        Some(index) => (&rest[..index], &rest[index + 1..]),
        None => ("", rest),
    };

    let name = name.trim();
    if name.is_empty() || name.contains([' ', '\t']) {
        return None;
    }

    let user_id = if uid >= 0 { uid / 100_000 } else { -1 };
    Some(Entry {
        name: name.to_string(),
        path: path.to_string(),
        version_code,
        uid,
        user_id,
        system: is_system_package(name, path, system),
    })
}

fn is_system_package(name: &str, path: &str, system: &HashSet<String>) -> bool {
    if system.contains(name) {
        return true;
    }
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
        .env("PATH", "/system/bin:/system/xbin:/sbin")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = timeout(PM_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "pm timed out".to_string())?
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

// ---------------------------------------------------------------------------
// Package details (APK label/version)
// ---------------------------------------------------------------------------

/// Follows KernelSU's contract: input package order, one entry per UID,
/// UIDs ascending. A package that cannot be found yields an error entry.
fn build_package_infos<F>(
    snap: &PackageSnapshot,
    packages: &[String],
    reader: F,
) -> Vec<serde_json::Value>
where
    F: Fn(&str, &str) -> ApkMeta,
{
    let mut out = Vec::with_capacity(packages.len());
    for name in packages {
        let Some(entries) = snap.entries.get(name) else {
            out.push(serde_json::json!({
                "packageName": name,
                "error": "Package not found or inaccessible",
            }));
            continue;
        };
        for entry in entries {
            let meta = reader(&entry.path, &snap.locale);
            let version_code = if entry.version_code >= 0 {
                entry.version_code
            } else if meta.version_code >= 0 {
                meta.version_code
            } else {
                0
            };
            let label = if meta.label.is_empty() {
                entry.name.clone()
            } else {
                meta.label.clone()
            };
            out.push(serde_json::json!({
                "packageName": entry.name,
                "versionName": meta.version_name,
                "versionCode": version_code,
                "appLabel": label,
                "isSystem": entry.system,
                "uid": if entry.uid >= 0 { Some(entry.uid) } else { None },
                "userId": if entry.uid >= 0 { Some(entry.user_id) } else { None },
            }));
        }
    }
    out
}

fn filter_package_names(snap: &PackageSnapshot, typ: &str) -> Vec<String> {
    let kind = typ.trim().to_ascii_lowercase();
    snap.names
        .iter()
        .filter(|name| {
            let system = snap
                .entries
                .get(name.as_str())
                .is_some_and(|entries| entries.iter().any(|e| e.system));
            match kind.as_str() {
                "system" => system,
                "user" => !system,
                _ => true,
            }
        })
        .cloned()
        .collect()
}

fn read_apk_meta(path: &str, locale: &str) -> ApkMeta {
    let mut meta = ApkMeta::default();
    let apk = match Apk::new(path) {
        Ok(apk) => apk,
        Err(err) => {
            eprintln!("axbridge: read {}: {err}", Path::new(path).file_name().unwrap_or_default().to_string_lossy());
            return meta;
        }
    };

    if let Some(name) = apk.get_version_name() {
        meta.version_name = name.trim().to_string();
    }
    if let Some(code) = apk.get_version_code() {
        meta.version_code = parse_version_code(&code).unwrap_or(-1);
    }

    // Prefer the device-locale label resolved from the exact raw resource id
    // in AndroidManifest.xml (AXML parsed without ARSC so obfuscated APKs like
    // WhatsApp expose `@7f........` instead of a redacted/ambiguous name).
    // `apk-info`'s own resolution is the fallback for the default config.
    let exact_label = apk
        .get_application_label()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    meta.label = apk_label_locale(&apk, locale)
        .or(exact_label)
        .unwrap_or_default();
    meta
}

fn parse_version_code(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).ok()
    } else {
        raw.parse::<i64>().ok()
    }
}

fn locale_config(locale: &str) -> Option<ResTableConfig> {
    let norm = normalize_locale(locale)?;
    let lang = norm.as_bytes();
    let region = norm.get(3..5).and_then(|r| r.as_bytes().get(..2));
    let bytes = [
        lang[0],
        lang[1],
        region.map(|r| r[0]).unwrap_or(0),
        region.map(|r| r[1]).unwrap_or(0),
    ];
    Some(ResTableConfig {
        locale: u32::from_le_bytes(bytes),
        ..ResTableConfig::default()
    })
}

fn apk_label_locale(apk: &Apk, locale: &str) -> Option<String> {
    let (axml_bytes, _) = apk.read("AndroidManifest.xml").ok()?;
    let mut axml_slice = axml_bytes.as_slice();
    let axml = AXML::new(&mut axml_slice, None).ok()?;
    let raw = axml
        .root
        .descendants()
        .find(|el| el.name() == "application")
        .and_then(|el| el.attr("label"))?
        .trim()
        .to_string();

    let Some(stripped) = raw.strip_prefix('@') else {
        // Literal label, e.g. android:label="My App".
        return (!raw.is_empty()).then_some(raw);
    };

    let (arsc_bytes, _) = apk.read("resources.arsc").ok()?;
    let mut arsc_slice = arsc_bytes.as_slice();
    let arsc = ARSC::new(&mut arsc_slice).ok()?;

    let id = if let Some(hex) = stripped
        .strip_prefix("0x")
        .or_else(|| stripped.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok()
    } else if stripped.len() == 8 && stripped.bytes().all(|b| b.is_ascii_hexdigit()) {
        // AXML without ARSC prints raw resource ids as `@7f126317`.
        u32::from_str_radix(stripped, 16).ok()
    } else {
        arsc.get_resource_id(stripped)
    };

    if let Some(id) = id {
        let config = locale_config(locale);
        resolve_resource(&arsc, id, config.as_ref(), 0)
            .or_else(|| resolve_resource(&arsc, id, None, 0))
            .or_else(|| arsc.get_resource_value(id))
    } else {
        arsc.get_resource_value_by_name(stripped)
    }
}

fn resolve_resource(
    arsc: &ARSC,
    id: u32,
    config: Option<&ResTableConfig>,
    depth: usize,
) -> Option<String> {
    if depth > MAX_RECURSION {
        return None;
    }
    let pkg_id = (id >> 24) as u8;
    let type_id = ((id >> 16) & 0xff) as u8;
    let entry_id = (id & 0xffff) as u16;

    let package = arsc
        .packages()
        .find(|p| (p.header.id & 0xff) as u8 == pkg_id)?;
    let default = ResTableConfig::default();
    let entry = config
        .and_then(|cfg| package.find_entry(cfg, type_id, entry_id))
        .or_else(|| package.find_entry(&default, type_id, entry_id))?;

    match entry {
        ResTableEntry::Default(e) => {
            if is_reference(&e.value.data_type) {
                if e.value.data == id {
                    return None;
                }
                resolve_resource(arsc, e.value.data, config, depth + 1)
            } else {
                value_text(arsc, &e.value)
            }
        }
        ResTableEntry::Compact(e) => {
            let data_type = ResourceValueType::from((e.flags & 0xff) as u8);
            if is_reference(&data_type) {
                if e.data == id {
                    return None;
                }
                resolve_resource(arsc, e.data, config, depth + 1)
            } else {
                let value = ResourceValue {
                    size: 8,
                    res: 0,
                    data_type,
                    data: e.data,
                };
                value_text(arsc, &value)
            }
        }
        _ => None,
    }
}

fn is_reference(kind: &ResourceValueType) -> bool {
    matches!(
        kind,
        ResourceValueType::Reference | ResourceValueType::DynamicReference
    )
}

fn value_text(arsc: &ARSC, value: &ResourceValue) -> Option<String> {
    let text = arsc.value_to_string(value);
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system_set() -> HashSet<String> {
        HashSet::from(["com.android.settings".to_string()])
    }

    #[test]
    fn parses_full_line() {
        let entry = parse_line(
            "package:/data/app/~~x==/com.foo-y==/base.apk=com.foo versionCode:42 uid:10123",
            &system_set(),
        )
        .expect("line");
        assert_eq!(entry.name, "com.foo");
        assert_eq!(entry.uid, 10123);
        assert_eq!(entry.user_id, 0);
        assert_eq!(entry.version_code, 42);
        assert!(!entry.system);
    }

    #[test]
    fn parses_short_lines() {
        let entry = parse_line("package:com.foo", &system_set()).expect("line");
        assert_eq!(entry.name, "com.foo");
        assert_eq!(entry.uid, -1);
        assert_eq!(entry.user_id, -1);
        assert_eq!(entry.version_code, -1);
        assert!(!entry.system);
    }

    #[test]
    fn flags_system_paths() {
        let entry = parse_line("package:/system/app/Foo/Foo.apk=com.foo", &system_set())
            .expect("line");
        assert!(entry.system);
        let entry = parse_line("package:com.android.settings", &system_set()).expect("line");
        assert!(entry.system);
    }

    #[test]
    fn rejects_noise() {
        assert!(parse_line("Warning: something", &system_set()).is_none());
        assert!(parse_line("package:", &system_set()).is_none());
        assert!(parse_line("package:bad name", &system_set()).is_none());
    }

    #[test]
    fn parses_user_ids() {
        assert_eq!(
            parse_user_ids("Users:\n  UserInfo{0:Owner:c13}\n  UserInfo{10:Work:c13}\n"),
            vec![0, 10]
        );
        assert!(parse_user_ids("no users here").is_empty());
    }

    #[test]
    fn normalizes_locale() {
        assert_eq!(normalize_locale("id-ID\n"), Some("id-ID".into()));
        assert_eq!(normalize_locale("id_ID"), Some("id-ID".into()));
        assert_eq!(normalize_locale("en"), Some("en".into()));
        assert_eq!(normalize_locale(""), None);
        assert_eq!(normalize_locale("123"), None);
    }

    #[test]
    fn locale_config_packs_language_and_country() {
        let cfg = locale_config("id-ID").expect("config");
        assert_eq!(cfg.locale.to_le_bytes(), *b"idID");
        assert_eq!(locale_config("en").unwrap().locale.to_le_bytes(), [b'e', b'n', 0, 0]);
        assert!(locale_config("??").is_none());
    }

    #[test]
    fn parses_version_code() {
        assert_eq!(parse_version_code("42"), Some(42));
        assert_eq!(parse_version_code("0x2a"), Some(42));
        assert_eq!(parse_version_code("nope"), None);
    }

    #[test]
    fn builds_infos_per_uid_in_order_with_error_entries() {
        let mut entries = HashMap::new();
        entries.insert(
            "com.foo".to_string(),
            vec![
                Entry {
                    name: "com.foo".into(),
                    path: "/data/app/base.apk".into(),
                    version_code: -1,
                    uid: 10123,
                    user_id: 101,
                    system: false,
                },
                Entry {
                    name: "com.foo".into(),
                    path: "/data/app/base.apk".into(),
                    version_code: -1,
                    uid: 1010123,
                    user_id: 10,
                    system: false,
                },
            ],
        );
        let snap = PackageSnapshot {
            entries,
            names: vec!["com.foo".into()],
            locale: "id-ID".into(),
        };
        let infos = build_package_infos(&snap, &["com.foo".into(), "com.missing".into()], |_path, locale| {
            assert_eq!(locale, "id-ID");
            ApkMeta {
                label: "Aplikasi Foo".into(),
                version_name: "1.2.3".into(),
                version_code: 99,
            }
        });
        assert_eq!(infos.len(), 3);
        assert_eq!(infos[0]["appLabel"], "Aplikasi Foo");
        assert_eq!(infos[0]["versionName"], "1.2.3");
        assert_eq!(infos[0]["versionCode"], 99);
        assert_eq!(infos[0]["uid"], 10123);
        assert_eq!(infos[1]["uid"], 1010123);
        assert_eq!(infos[2]["error"], "Package not found or inaccessible");
    }

    #[test]
    fn filters_package_names_by_type() {
        let e_user = Entry {
            name: "com.user".into(), path: String::new(), version_code: -1,
            uid: 10123, user_id: 0, system: false,
        };
        let e_sys = Entry {
            name: "com.sys".into(), path: String::new(), version_code: -1,
            uid: 1000, user_id: 0, system: true,
        };
        let snap = PackageSnapshot {
            entries: HashMap::from([
                ("com.user".into(), vec![e_user]),
                ("com.sys".into(), vec![e_sys]),
            ]),
            names: vec!["com.sys".into(), "com.user".into()],
            locale: "en".into(),
        };
        assert_eq!(filter_package_names(&snap, "user"), vec!["com.user"]);
        assert_eq!(filter_package_names(&snap, "system"), vec!["com.sys"]);
        assert_eq!(filter_package_names(&snap, "").len(), 2);
    }
}
