// AxBridge — Rust rewrite.
//
// Behavioural target: the Go implementation tagged `go-final` in this repo.
// HTTP contract and CLI behaviour follow the Go implementation tagged
// `go-final`; see RUST.md for the migration status.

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
