use std::net::SocketAddr;
use std::path::PathBuf;

use axum::{
    middleware,
    routing::{get, post},
    Router,
};
use clap::{Parser, Subcommand};

use crate::auth;
use crate::config::{self, Config};
use crate::{exec, packages, spawn};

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
    pub addr: SocketAddr,

    /// Comma-separated browser origins that may call the bridge.
    #[arg(long, global = true, default_value = "", env = "AXBRIDGE_ORIGINS")]
    pub origins: String,

    /// Where the bearer token is stored.
    #[arg(long, global = true, env = "AXBRIDGE_TOKEN_FILE")]
    pub token_file: Option<PathBuf>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Run the HTTP bridge in the foreground.
    Serve,
    /// Print the token, creating it when missing.
    Token,
}

pub async fn run() -> i32 {
    let cli = Cli::parse();
    let token_file = cli
        .token_file
        .clone()
        .unwrap_or_else(|| PathBuf::from("axbridge-data/token"));

    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(cli.addr, &cli.origins, token_file).await,
        Command::Token => match config::load_or_create_token(&token_file) {
            Ok(token) => {
                println!("{token}");
                0
            }
            Err(err) => {
                eprintln!("axbridge token: {err}");
                1
            }
        },
    }
}

async fn serve(addr: SocketAddr, origins: &str, token_file: PathBuf) -> i32 {
    let cfg = match Config::load(addr, origins, &token_file) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("axbridge serve: {err}");
            return 1;
        }
    };
    let state = std::sync::Arc::new(cfg);

    let app: Router = Router::new()
        .route("/", get(index))
        .route("/health", get(health))
        .route("/exec", post(exec::do_exec))
        .route("/spawn", post(spawn::do_spawn))
        .route("/packages/list", post(packages::list))
        .route("/packages/info", post(packages::info))
        .with_state(state.clone())
        .layer(middleware::from_fn_with_state(state.clone(), auth::guard));

    let listener = match tokio::net::TcpListener::bind(addr).await {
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

    if let Err(err) = axum::serve(listener, app).await {
        eprintln!("axbridge serve: {err}");
        return 1;
    }
    0
}

async fn health() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({ "ok": true }))
}

async fn index() -> axum::response::Html<&'static str> {
    axum::response::Html(
        r#"<!doctype html>
<meta charset="utf-8">
<title>AxBridge (Rust)</title>
<h1>AxBridge — Rust rewrite</h1>
<p>Scaffold is running. See <code>RUST.md</code> for migration status.</p>"#,
    )
}
