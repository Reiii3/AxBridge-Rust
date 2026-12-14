# AxBridge — Rust rewrite

Repo ini adalah fork migrasi dari [`Reiii3/AxBridge`](https://github.com/Reiii3/AxBridge).
Implementasi Go terakhir disimpan sebagai baseline dan diberi tag **`go-final`**.

## Status scaffold

| Bagian | Status |
| --- | --- |
| `GET /health` | selesai |
| `POST /exec` | selesai (batas 1 MiB/stream, timeout 30 s / max 120 s) |
| `POST /spawn` | selesai (NDJSON base64, timeout 300 s / max 3600 s, 16 MiB) |
| `POST /packages/list` | berjalan; multi-user masih `--user 0` |
| `POST /packages/info` | minimal: `pm list` + `pm dump`, label = package name |
| CLI `serve` / `token` | selesai |
| CLI `start` / `stop` / `restart` / `status` / `url` | **TODO** (lihat `server/cli.go`) |
| Test page bawaan | belum diport |
| APK label/version reader | **TODO** (Go memakai `androidbinary`) |

Kontrak HTTP mengikuti `docs/api/http.md`. Perbedaan yang diketahui ada di kolom
"Status" di atas; endpoint yang belum lengkap tidak boleh dianggap final.

## Build

```sh
cargo build --release
cargo test
./target/release/axbridge serve --addr 127.0.0.1:8787 \
  --origins https://app.example.com \
  --token-file axbridge-data/token
```

Token bisa juga lewat `AXBRIDGE_TOKEN`, atau dicetak/dibuat dengan
`axbridge token`.

## Catatan migrasi

- Kode Go tetap ada di `server/` sebagai referensi. Jangan hapus sebelum
  endpoint Rust mencapai parity dan lolos test yang sama.
- Binary Go lama tidak di-commit ulang; `binary/` masuk `.gitignore`.
- Untuk build ARM 32-bit nanti, siapkan target `armv7-linux-androideabi`
  (di Termux hanya target aarch64 yang terpasang secara default).
