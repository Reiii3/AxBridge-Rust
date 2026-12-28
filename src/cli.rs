use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::time::{Duration, Instant};

use axum::{
    middleware,
    routing::{get, post},
    Router,
};
use clap::{Parser, Subcommand};

use crate::auth;
use crate::config::Config;
use crate::{exec, packages, spawn};

const DATA_DIR_NAME: &str = "axbridge-data";
const LAST_DATA_NAME: &str = ".axbridge-last-data";
const START_TIMEOUT: Duration = Duration::from_secs(6);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Parser)]
#[command(
    name = "axbridge",
    version,
    about = "Local HTTP bridge for AxManager (Rust rewrite)"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Listen address. Keep it on loopback.
    #[arg(
        long,
        global = true,
        default_value = "127.0.0.1:8787",
        env = "AXBRIDGE_ADDR"
    )]
    pub addr: String,

    /// Shorthand for -addr 127.0.0.1:<port>.
    #[arg(long, global = true, default_value_t = 0)]
    pub port: u16,

    /// Comma-separated browser origins that may call the bridge.
    #[arg(long, global = true, default_value = "", env = "AXBRIDGE_ORIGINS")]
    pub origins: String,

    /// Runtime folder (default: <binary-dir>/axbridge-data).
    #[arg(long, global = true, env = "AXBRIDGE_DATA")]
    pub data_dir: Option<PathBuf>,

    /// Where the bearer token is stored.
    #[arg(long, global = true, env = "AXBRIDGE_TOKEN_FILE")]
    pub token_file: Option<PathBuf>,

    /// Where the pid is stored.
    #[arg(long, global = true)]
    pub pid_file: Option<PathBuf>,

    /// Stop even when the pid is not this binary.
    #[arg(long, global = true, default_value_t = false)]
    pub force: bool,

    /// url only: append #token=...
    #[arg(long, global = true, default_value_t = false)]
    pub with_token: bool,
}

#[derive(Subcommand, Clone)]
pub enum Command {
    /// Run the HTTP bridge in the foreground.
    Serve,
    /// Start the server in the background.
    Start,
    /// Stop the background server.
    Stop,
    /// Stop, then start.
    Restart,
    /// Print running/stopped.
    Status,
    /// Print the bearer token.
    Token,
    /// Print the server URL.
    Url,
    /// Print the version.
    Version,
}

/// Go's `flag` package accepts both `-name` and `--name`; clap only accepts
/// `--name` for long options. Normalize single-dash long flags so existing
/// AxBridge plugin scripts (`service.sh`, `ctl.sh`, embedded plugins) keep
/// working unchanged.
fn normalize_argv<I>(args: I) -> Vec<std::ffi::OsString>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    const LONG_FLAGS: &[&str] = &[
        "addr",
        "port",
        "origins",
        "data-dir",
        "token-file",
        "pid-file",
        "force",
        "with-token",
        "help",
        "version",
    ];
    args.into_iter()
        .map(|arg| {
            let bytes = arg.as_bytes();
            if bytes.len() <= 2 || bytes[0] != b'-' || bytes[1] == b'-' {
                return arg;
            }
            let name = bytes[1..]
                .split(|b| *b == b'=')
                .next()
                .unwrap_or_default();
            if LONG_FLAGS.iter().any(|f| f.as_bytes() == name) {
                let mut out = vec![b'-'];
                out.extend_from_slice(bytes);
                OsString::from_vec(out)
            } else {
                arg
            }
        })
        .collect()
}

pub async fn run() -> i32 {
    let cli = Cli::parse_from(normalize_argv(std::env::args_os()));
    let command = cli.command.clone().unwrap_or(Command::Serve);

    let addr = match resolve_addr(&cli) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("axbridge: {e}");
            return 2;
        }
    };

    match command {
        Command::Serve => cmd_serve(&cli, addr).await,
        Command::Start => cmd_start(&cli, addr),
        Command::Stop => cmd_stop(&cli, addr),
        Command::Restart => {
            let code = cmd_stop(&cli, addr.clone());
            if code != 0 {
                return code;
            }
            cmd_start(&cli, addr)
        }
        Command::Status => cmd_status(&cli, addr),
        Command::Token => cmd_token(&cli),
        Command::Url => cmd_url(&cli, addr),
        Command::Version => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            0
        }
    }
}

fn resolve_addr(cli: &Cli) -> Result<String, String> {
    if cli.port != 0 {
        if cli.addr != "127.0.0.1:8787" {
            return Err("use either -addr or -port, not both".to_string());
        }
        return Ok(format!("127.0.0.1:{}", cli.port));
    }
    let addr = cli.addr.trim().to_string();
    if addr.is_empty() {
        return Ok("127.0.0.1:8787".to_string());
    }
    if !addr.contains(':') {
        if addr.parse::<u16>().is_ok() {
            return Ok(format!("127.0.0.1:{addr}"));
        }
        return Err(format!("listen address {addr:?} needs a port"));
    }
    addr.parse::<SocketAddr>()
        .map(|a| a.to_string())
        .map_err(|e| format!("invalid listen address {addr:?}: {e}"))
}

fn exe_path() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok().or(Some(p)))
}

fn default_data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("AXBRIDGE_DATA") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    if let Some(exe) = exe_path() {
        let exe_dir = exe.parent().unwrap_or_else(|| Path::new("."));
        if let Some(last) = read_last_data_dir(exe_dir) {
            return last;
        }
        return exe_dir.join(DATA_DIR_NAME);
    }
    PathBuf::from(DATA_DIR_NAME)
}

fn read_last_data_dir(exe_dir: &Path) -> Option<PathBuf> {
    let b = fs::read_to_string(exe_dir.join(LAST_DATA_NAME)).ok()?;
    let d = b.trim();
    if d.is_empty() || !Path::new(d).is_absolute() {
        return None;
    }
    Some(PathBuf::from(d))
}

fn remember_data_dir(data_dir: &Path) {
    let Some(exe) = exe_path() else {
        return;
    };
    let Some(exe_dir) = exe.parent() else {
        return;
    };
    let _ = fs::write(
        exe_dir.join(LAST_DATA_NAME),
        format!("{}\n", data_dir.display()),
    );
}

fn resolve_data_dir(cli: &Cli) -> PathBuf {
    cli.data_dir.clone().unwrap_or_else(default_data_dir)
}
fn resolve_token_file(cli: &Cli, data_dir: &Path) -> PathBuf {
    cli.token_file
        .clone()
        .unwrap_or_else(|| data_dir.join("token"))
}
fn resolve_pid_file(cli: &Cli, data_dir: &Path) -> PathBuf {
    cli.pid_file
        .clone()
        .unwrap_or_else(|| data_dir.join("axbridge.pid"))
}
fn log_file(data_dir: &Path) -> PathBuf {
    data_dir.join("axbridge.log")
}
fn addr_file(data_dir: &Path) -> PathBuf {
    data_dir.join("addr")
}

fn read_origins_file(data_dir: &Path) -> String {
    let Ok(s) = fs::read_to_string(data_dir.join("origins")) else {
        return String::new();
    };
    let mut out = Vec::new();
    for line in s.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        out.push(line.to_string());
    }
    out.join(",")
}

fn saved_addr(data_dir: &Path) -> Option<String> {
    fs::read_to_string(addr_file(data_dir))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn display_url(addr: &str) -> String {
    match addr.parse::<SocketAddr>() {
        Ok(sa) => {
            let host = match sa.ip().to_string().as_str() {
                "0.0.0.0" | "::" | "::1" => "127.0.0.1".to_string(),
                other => other.to_string(),
            };
            format!("http://{}:{}", host, sa.port())
        }
        Err(_) => format!("http://{addr}"),
    }
}

fn health_url(addr: &str) -> String {
    match addr.parse::<SocketAddr>() {
        Ok(sa) => {
            let host = match sa.ip().to_string().as_str() {
                "0.0.0.0" | "::" | "::1" | "localhost" => "127.0.0.1".to_string(),
                other => other.to_string(),
            };
            format!("http://{}:{}", host, sa.port())
        }
        Err(_) => display_url(addr),
    }
}

fn read_pid(path: &Path) -> Option<i32> {
    let s = fs::read_to_string(path).ok()?;
    let pid: i32 = s.trim().parse().ok()?;
    if pid <= 0 {
        return None;
    }
    Some(pid)
}

fn pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    let res = unsafe { libc::kill(pid, 0) };
    if res == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn process_matches(pid: i32) -> bool {
    let Some(self_exe) = exe_path() else {
        return false;
    };
    let exe_link = format!("/proc/{pid}/exe");
    if let Ok(target) = fs::read_link(&exe_link) {
        if target == self_exe {
            return true;
        }
    }
    if let Ok(mut f) = fs::File::open(format!("/proc/{pid}/cmdline")) {
        let mut buf = Vec::new();
        if f.read_to_end(&mut buf).is_ok() {
            let cmd = buf.split(|b| *b == 0).next().unwrap_or(&[]);
            if !cmd.is_empty() {
                let cmd = PathBuf::from(String::from_utf8_lossy(cmd).to_string());
                let cmd = cmd.canonicalize().unwrap_or(cmd);
                if cmd == self_exe {
                    return true;
                }
            }
        }
    }
    false
}

fn ensure_parent(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    Ok(())
}

fn write_pid(path: &Path) -> io::Result<()> {
    ensure_parent(path)?;
    let mut f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    writeln!(f, "{}", std::process::id())?;
    Ok(())
}

fn remove_own_pid(path: &Path) {
    if let Some(pid) = read_pid(path) {
        if pid as u32 == std::process::id() {
            let _ = fs::remove_file(path);
        }
    }
}

fn read_token_file(cli: &Cli) -> Option<String> {
    if let Ok(t) = std::env::var("AXBRIDGE_TOKEN") {
        if !t.is_empty() {
            return Some(t);
        }
    }
    let data_dir = resolve_data_dir(cli);
    let path = resolve_token_file(cli, &data_dir);
    let t = fs::read_to_string(path).ok()?.trim().to_string();
    if t.len() < 32 {
        return None;
    }
    Some(t)
}

async fn cmd_serve(cli: &Cli, addr: String) -> i32 {
    let data_dir = cli.data_dir.clone();
    let (token_file, _pid_file, origins, data_dir_for_write) = if let Some(dd) = &data_dir {
        if let Err(e) = fs::create_dir_all(dd) {
            eprintln!("axbridge serve: {e}");
            return 1;
        }
        remember_data_dir(dd);
        let tf = resolve_token_file(cli, dd);
        let pf = resolve_pid_file(cli, dd);
        let mut org = cli.origins.clone();
        if org.is_empty() {
            org = read_origins_file(dd);
        }
        (tf, pf, org, Some(dd.clone()))
    } else {
        let tf = cli
            .token_file
            .clone()
            .unwrap_or_else(|| PathBuf::from("token"));
        let pf = cli.pid_file.clone();
        (tf, pf.unwrap_or_default(), cli.origins.clone(), None)
    };

    // pid file: only when data_dir or explicit pid_file given
    let pf_opt = if data_dir.is_some() || cli.pid_file.is_some() {
        Some(if let Some(ref dd) = data_dir_for_write {
            resolve_pid_file(cli, dd)
        } else {
            token_file
                .parent()
                .unwrap_or(Path::new("."))
                .join("axbridge.pid")
        })
    } else {
        None
    };

    let sa: SocketAddr = match addr.parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("axbridge serve: invalid listen address: {e}");
            return 1;
        }
    };

    let cfg = match Config::load(sa, &origins, &token_file) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("axbridge serve: {err}");
            return 1;
        }
    };
    let state = std::sync::Arc::new(cfg);

    if let Some(ref pf) = pf_opt {
        if let Err(e) = write_pid(pf) {
            eprintln!("axbridge: cannot write pid file: {e}");
            return 1;
        }
    }
    if let Some(ref dd) = data_dir_for_write {
        let _ = fs::write(addr_file(dd), format!("{}\n", addr));
    }

    let app: Router = Router::new()
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/health", get(health))
        .route("/exec", post(exec::do_exec))
        .route("/spawn", post(spawn::do_spawn))
        .route("/packages/list", post(packages::list))
        .route("/packages/info", post(packages::info))
        .with_state(state.clone())
        .layer(middleware::from_fn_with_state(state.clone(), auth::guard));

    let listener = match tokio::net::TcpListener::bind(sa).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("axbridge serve: cannot bind {addr}: {err}");
            return 1;
        }
    };

    eprintln!(
        "axbridge: listening on http://{addr} (token: {}) origins={}",
        token_file.display(),
        state.origins.len()
    );

    let result = axum::serve(listener, app).await;
    if let Some(ref pf) = pf_opt {
        remove_own_pid(pf);
    }
    if let Err(err) = result {
        eprintln!("axbridge serve: {err}");
        return 1;
    }
    0
}

fn cmd_start(cli: &Cli, addr: String) -> i32 {
    let data_dir = resolve_data_dir(cli);
    if let Err(e) = fs::create_dir_all(&data_dir) {
        eprintln!("axbridge start: {e}");
        return 1;
    }
    remember_data_dir(&data_dir);

    let pid_file = resolve_pid_file(cli, &data_dir);
    if let Some(pid) = read_pid(&pid_file) {
        if pid_alive(pid) {
            if process_matches(pid) {
                let show_addr = saved_addr(&data_dir).unwrap_or_else(|| addr.clone());
                if show_addr != addr {
                    eprintln!("axbridge start: already running on {}; stop it first to change the address", display_url(&show_addr));
                }
                println!("already running (pid {pid})");
                println!("url: {}", display_url(&show_addr));
                return 0;
            } else {
                let _ = fs::remove_file(&pid_file);
            }
        } else {
            let _ = fs::remove_file(&pid_file);
        }
    }

    let _ = fs::write(addr_file(&data_dir), format!("{}\n", addr));
    let Some(exe) = exe_path() else {
        eprintln!("axbridge start: cannot locate executable");
        return 1;
    };
    let log_path = log_file(&data_dir);
    let logf = match OpenOptions::new().create(true).append(true).open(&log_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("axbridge start: {e}");
            return 1;
        }
    };
    let logf_err = logf.try_clone().unwrap();

    let token_file = resolve_token_file(cli, &data_dir);
    let mut args = vec![
        "serve".to_string(),
        "--addr".to_string(),
        addr.clone(),
        "--data-dir".to_string(),
        data_dir.display().to_string(),
        "--token-file".to_string(),
        token_file.display().to_string(),
        "--pid-file".to_string(),
        pid_file.display().to_string(),
    ];
    let mut origins = cli.origins.clone();
    if origins.is_empty() {
        origins = read_origins_file(&data_dir);
    }
    if !origins.is_empty() {
        args.push("--origins".to_string());
        args.push(origins);
    }

    let mut cmd = ProcessCommand::new(&exe);
    cmd.args(&args)
        .current_dir(&data_dir)
        .stdout(Stdio::from(logf))
        .stderr(Stdio::from(logf_err));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("axbridge start: {e}");
            return 1;
        }
    };

    // wait for health
    let deadline = Instant::now() + START_TIMEOUT;
    let url = format!("{}/health", health_url(&addr));
    let mut healthy = false;
    loop {
        // if child exited
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        // try health
        if let Ok(resp) = ureq_get(&url) {
            if resp {
                healthy = true;
                break;
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    if !healthy {
        // if process already dead, report
        let exited = child.try_wait().ok().flatten().is_some();
        if !exited {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_file(&pid_file);
        eprintln!(
            "axbridge start: server did not answer on {url} within {}s",
            START_TIMEOUT.as_secs()
        );
        if let Ok(log) = fs::read_to_string(&log_path) {
            let lines: Vec<&str> = log.lines().collect();
            let start = lines.len().saturating_sub(8);
            for line in &lines[start..] {
                eprintln!("{line}");
            }
        }
        return 1;
    }
    // race: child may have died right after healthy
    if let Ok(Some(_)) = child.try_wait() {
        let _ = fs::remove_file(&pid_file);
        eprintln!(
            "axbridge start: server exited before becoming healthy (address already in use?)"
        );
        return 1;
    }

    println!("started (pid {})", child.id());
    println!("url: {}", display_url(&addr));
    println!("data: {}", data_dir.display());
    0
}

// Minimal HTTP GET using std to avoid extra deps; returns true on 200.
fn ureq_get(url: &str) -> Result<bool, ()> {
    // very small blocking GET
    use std::io::{Read as _, Write as _};
    use std::net::TcpStream;
    let url = url.trim_start_matches("http://");
    let (hostport, path) = match url.find('/') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, "/"),
    };
    let mut stream = TcpStream::connect_timeout(
        &hostport.parse().map_err(|_| ())?,
        Duration::from_millis(700),
    )
    .map_err(|_| ())?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(700)));
    let req = format!("GET {path} HTTP/1.0\r\nHost: {hostport}\r\n\r\n");
    stream.write_all(req.as_bytes()).map_err(|_| ())?;
    let mut buf = [0u8; 64];
    let n = stream.read(&mut buf).map_err(|_| ())?;
    let head = String::from_utf8_lossy(&buf[..n]);
    Ok(head.starts_with("HTTP/1.0 200") || head.starts_with("HTTP/1.1 200"))
}

fn cmd_stop(cli: &Cli, _addr: String) -> i32 {
    let data_dir = resolve_data_dir(cli);
    let pid_file = resolve_pid_file(cli, &data_dir);
    let Some(pid) = read_pid(&pid_file) else {
        println!("stopped");
        eprintln!(
            "axbridge stop: no pid file in {} (pass the same -data-dir used with start)",
            data_dir.display()
        );
        return 0;
    };
    if !pid_alive(pid) {
        let _ = fs::remove_file(&pid_file);
        println!("stopped");
        return 0;
    }
    if !cli.force && !process_matches(pid) {
        eprintln!("axbridge stop: pid {pid} does not look like this binary; use --force to stop it anyway");
        return 1;
    }
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let deadline = Instant::now() + STOP_TIMEOUT;
    while pid_alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    if pid_alive(pid) {
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while pid_alive(pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let _ = fs::remove_file(&pid_file);
    println!("stopped");
    0
}

fn cmd_status(cli: &Cli, addr: String) -> i32 {
    let data_dir = resolve_data_dir(cli);
    let pid_file = resolve_pid_file(cli, &data_dir);
    let pid = read_pid(&pid_file);
    let alive = pid.map(pid_alive).unwrap_or(false);
    if !alive {
        println!("stopped");
        eprintln!("axbridge status: no running server found in {} (pass the same -data-dir used with start)", data_dir.display());
        return 3;
    }
    let show_addr = saved_addr(&data_dir).unwrap_or(addr);
    println!("running (pid {}) {}", pid.unwrap(), display_url(&show_addr));
    0
}

fn cmd_token(cli: &Cli) -> i32 {
    match read_token_file(cli) {
        Some(t) => {
            println!("{t}");
            0
        }
        None => {
            let data_dir = resolve_data_dir(cli);
            let path = resolve_token_file(cli, &data_dir);
            eprintln!("axbridge token: no token in {} (start the server first; pass the same -data-dir used with start)", path.display());
            1
        }
    }
}

fn cmd_url(cli: &Cli, addr: String) -> i32 {
    let data_dir = resolve_data_dir(cli);
    let show_addr = saved_addr(&data_dir).unwrap_or(addr);
    let mut u = display_url(&show_addr);
    if cli.with_token {
        match read_token_file(cli) {
            Some(t) => {
                u = format!("{u}#token={t}");
            }
            None => {
                let path = resolve_token_file(cli, &data_dir);
                eprintln!(
                    "axbridge url: no token in {} (start the server first)",
                    path.display()
                );
                return 1;
            }
        }
    }
    println!("{u}");
    0
}

async fn health() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({ "ok": true }))
}

async fn index() -> axum::response::Html<&'static str> {
    axum::response::Html(include_str!("index.html"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn normalizes_go_style_flags() {
        let got = normalize_argv(args(&[
            "axbridge",
            "start",
            "-port",
            "8891",
            "-data-dir=/tmp/data dir",
            "-with-token",
            "--addr",
            "127.0.0.1:8788",
            "-h",
        ]));
        assert_eq!(
            got,
            args(&[
                "axbridge",
                "start",
                "--port",
                "8891",
                "--data-dir=/tmp/data dir",
                "--with-token",
                "--addr",
                "127.0.0.1:8788",
                "-h",
            ])
        );
    }

    #[test]
    fn parses_go_style_cli() {
        let parsed = Cli::parse_from(normalize_argv(args(&[
            "axbridge",
            "start",
            "-data-dir",
            "/data/local/tmp/axb",
            "-port",
            "8891",
            "-with-token",
        ])));
        assert_eq!(parsed.data_dir, Some(PathBuf::from("/data/local/tmp/axb")));
        assert!(parsed.with_token);
        let addr = resolve_addr(&parsed).expect("addr");
        assert_eq!(addr, "127.0.0.1:8891");
    }

    #[test]
    fn reads_last_data_dir_pointer() {
        let dir = std::env::temp_dir().join(format!("axb-ptr-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join(LAST_DATA_NAME);
        let _ = fs::remove_file(&p);
        assert_eq!(read_last_data_dir(&dir), None);
        fs::write(&p, "/data/local/tmp/axbridge-rust-data\n").unwrap();
        assert_eq!(
            read_last_data_dir(&dir),
            Some(PathBuf::from("/data/local/tmp/axbridge-rust-data"))
        );
        fs::write(&p, "relative/path\n").unwrap();
        assert_eq!(read_last_data_dir(&dir), None);
        let _ = fs::remove_file(&p);
        let _ = fs::remove_dir(&dir);
    }
}
