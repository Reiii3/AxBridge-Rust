// AxBridge — Rust rewrite.
//
// Behavioural target: the Go implementation tagged `go-final` in this repo.
// This scaffold keeps the same HTTP contract; daemon management commands
// (start/stop/status/url) are still TODO, see RUST.md.

mod auth;
mod cli;
mod config;
mod exec;
mod packages;
mod request;
mod spawn;

#[tokio::main]
async fn main() {
    std::process::exit(cli::run().await);
}
