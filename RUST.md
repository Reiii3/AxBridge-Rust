# AxBridge — Rust rewrite

Repo ini adalah fork migrasi dari [`Reiii3/AxBridge`](https://github.com/Reiii3/AxBridge).
Implementasi Go terakhir disimpan sebagai baseline dan diberi tag **`go-final`**.

## Status parity

| Bagian | Status |
| --- | --- |
| `GET /health` | selesai |
| `GET /`, `GET /index.html` | selesai (test page Material 3, `include_str!`): playground 5 endpoint + contoh API curl/fetch/`axbridge-api`, referensi status & limit |
| `POST /exec` | selesai (batas 1 MiB/stream, timeout 30 s / max 120 s) |
| `POST /spawn` | selesai (NDJSON base64, timeout 300 s / max 3600 s, 16 MiB) |
| `POST /packages/list` | selesai (multi-user via `pm list users`, filter `system`/`user`/all) |
| `POST /packages/info` | selesai (label/versi dari APK memakai `apk-info`, locale perangkat, `versionCode` pm → APK → 0, `isSystem`, `uid`/`userId`, urut input + entri error) |
| CLI `serve` / `start` / `stop` / `restart` / `status` / `token` / `url` / `version` | selesai (pointer `.axbridge-last-data`, hint stderr, flag `-gaya Go` dan `--gaya Rust`) |
| Keamanan (token, Origin, Host check, content-type JSON) | selesai, mengikuti `docs/api/http.md` |
| Client `axbridge-api` | kompatibel protokol; metadata/docs disinkron ke `npm-v1.0.1` |

Kontrak HTTP mengikuti `docs/api/http.md` dan perilaku referensi di tag `go-final`.
`cargo test` menjalankan 16 unit test (keamanan request, env/timeout, allowed self-origin untuk test page, parsing `pm`, locale, multi-user, CLI).

## Build

```sh
cargo build --release
cargo test
./target/release/axbridge serve --addr 127.0.0.1:8787 \
  --origins https://app.example.com \
  --token-file axbridge-data/token
```

Token bisa juga lewat `AXBRIDGE_TOKEN`, atau dicetak/dibuat dengan
`axbridge token`. Build untuk perangkat (ARM64 + ARMv7) dijalankan oleh
workflow `.github/workflows/release.yml` pada setiap tag `v*`.

## Catatan migrasi

- Kode Go tetap ada di `server/` sebagai referensi parity. Jangan hapus sebelum
  diputuskan sendiri.
- Binary Go lama tidak di-commit ulang; `binary/` masuk `.gitignore` (kecuali
  `binary/README.md` yang di-paksa dengan `git add -f`).
- `apk-info v1.1.1` membaca `resources.arsc` dan `AndroidManifest.xml` biner.
  AXML diparse tanpa ARSC agar resource ID mentah (`@7f........`) dipakai
  langsung; ini menghindari salah pilih entri pada APK dengan nama resource
  ter-redact seperti WhatsApp.
- Untuk build ARM 32-bit, CI memakai target `armv7-linux-androideabi`
  (di Termux hanya target aarch64 yang terpasang secara default).
