# Build from source (Rust)

You need the **Rust toolchain** (1.95+ for `apk-info`), an Android NDK for cross-compiling, and **Node 18+** for
the client and these docs.

```sh
cargo test                                  # unit tests (HTTP contract, pm/APK parsing, CLI helpers)
cargo build --release                       # native binary in target/release/axbridge
cargo build --release --target aarch64-linux-android
cargo build --release --target armv7-linux-androideabi
```

The release workflow (`.github/workflows/release.yml`) builds both Android ABIs with NDK r27c and attaches
`axbridge-arm64` / `axbridge-arm` ZIPs to every `v*` tag. Binaries are git-ignored.

`axbridge` is both the HTTP server **and** a tiny service manager (`start` / `stop` / `status` / `token` /
`url`), so another plugin can ship the binary in its own folder. See [Embed the binary](./embed-binary).
The baseline Go implementation is still in `server/` as a reference until full parity is verified; see `RUST.md`.

## Run the server on your computer

```sh
cargo run -- --origins http://localhost:5173   # prints where the token file is
curl -s http://127.0.0.1:8787/health
```

| Flag / env | |
| --- | --- |
| `--addr` | Listen address. Default `127.0.0.1:8787`. **Keep it on loopback.** |
| `--port` | Shorthand for `--addr 127.0.0.1:<port>` |
| `--origins`, `AXBRIDGE_ORIGINS` | Comma-separated allowed origins |
| `--data-dir`, `AXBRIDGE_DATA` | Runtime folder (token, pid, saved address, log) |
| `--token-file`, `AXBRIDGE_TOKEN_FILE` | Where the token is stored |
| `--pid-file` | Write the process id here |
| `AXBRIDGE_TOKEN` | Set the token explicitly instead of generating one |

## Tests

`cargo test` covers the security matrix (token, origin, content type, host), env/timeouts, `exec` and `spawn`,
and `pm` line parsing, multi-user, locale/label resolution and package-info ordering.

## Build these docs

```sh
cd docs
npm install
npm run dev        # http://localhost:5173/AxBridge/
npm run build      # output in docs/.vitepress/dist
```

Set `DOCS_BASE=/` if you serve the site from the root of a domain.
