![AxBridge](docs/public/banner.png)
# AxBridge

**Jalankan perintah shell [AxManager](https://axmanager.app) dari browser biasa, atau dari website hosting-mu sendiri.**

[English](README.md) · [Dokumentasi](https://reiii3.github.io/AxBridge/id/) (sumber di [`docs/`](docs))

Objek JavaScript `ksu` / `Axeron` milik AxManager hanya ada di jendela WebUI plugin. AxBridge adalah plugin AxManager
yang menyalakan server HTTP kecil di perangkat (`127.0.0.1:8787`), sehingga halaman web apa pun yang dibuka di
browser HP yang sama bisa menjalankan perintah shell lewat server itu, dengan hak akses yang sama dengan server
AxManager (shell, atau root di mode root).

```
 Chrome / situsmu (https)               AxBridge (di HP)                      Shell Android
 ───────────────────────────  POST   ───────────────────────────  sh -c   ──────────────
 exec("getprop ro.build...")  ─────▶  127.0.0.1:8787/exec        ───────▶  jalankan perintah
                              ◀─────  { errno, stdout, stderr }  ◀───────
```

> Berbasis [RiProG-ADB-Panel](https://github.com/RiProG-id) (MIT). AxBridge menambahkan autentikasi, allowlist origin,
> penanganan CORS/Private-Network-Access, batasan, dan plugin AxManager di sekelilingnya.

## Model keamanan: wajib dibaca

Ini adalah shell yang bisa dijangkau lewat HTTP. Ia aman hanya karena lapisan-lapisan ini, jadi jangan dihapus:

| Lapisan | Yang diblokir |
| --- | --- |
| Hanya bind ke `127.0.0.1` | Perangkat lain di WiFi yang sama |
| **Token** bearer (acak, 192-bit, per perangkat) | Situs yang tidak tahu token |
| **Allowlist origin** (diatur pemilik perangkat lewat WebUI) | Website sembarang yang memanggil bridge dari browser user |
| Wajib `Content-Type: application/json` | CSRF "simple request" dengan `text/plain` |
| Cek header **Host** | DNS-rebinding |
| Timeout 30 dtk (maks 120), request 64 KB, output 1 MB | Perintah yang lepas kendali |

Catatan untuk developer aplikasi:

- Token disimpan di `localStorage` halamanmu. Script pihak ketiga di halaman itu bisa membacanya dan menjalankan
  perintah di HP user. Jaga halaman yang memakai AxBridge tetap bebas dari script tak tepercaya.
- Siapa pun yang memegang token (dan origin yang diizinkan) punya akses shell. Perlakukan seperti password.
- Kalau kamu merilis situs berbasis ini, pertimbangkan membuka **aksi spesifik** dari kodemu sendiri, bukan
  meneruskan perintah bebas dari input user.

## Pasang

1. Unduh `axbridge-<versi>.zip` dari [Releases](../../releases) (atau build sendiri, lihat bawah).
2. Di AxManager: **Plugin → pasang dari ZIP**.
3. Buka **WebUI** plugin. Tap **Restart** kalau chip status menunjukkan *Stopped*.
4. Tap **Open in browser** untuk mencoba halaman test bawaan.

Syarat: Android dengan AxManager (arm64 atau arm). Plugin memakai `axeronPlugin=19100`; turunkan di `module.prop`
kalau server AxManager-mu lebih lama.

## Pakai di website-mu

1. Di WebUI plugin → **Allowed websites**, tambah origin situsmu, misalnya `https://myapp.vercel.app`
   (pakai `http://localhost:5173` untuk dev lokal di HP yang sama).
2. Pasang client: `npm i axbridge-api` (atau salin [`client/axbridge.js`](client/axbridge.js) dan opsional [`axbridge.d.ts`](client/axbridge.d.ts) ke project-mu).
3. Di WebUI → **Token → Copy**, tempel ke situsmu sekali saja (disimpan di `localStorage`).

```js
import { exec, spawn, ping, setToken } from "axbridge-api";

if (!(await ping())) alert("AxBridge belum jalan");
setToken("<token dari WebUI plugin>");

// perintah sekali jalan
const { errno, stdout, stderr } = await exec("getprop ro.product.model");
console.log(stdout.trim());

// perintah panjang, output datang selagi berjalan
const child = spawn("logcat", ["-v", "brief"]);
child.stdout.on("data", (text) => console.log(text));
child.on("exit", (code) => console.log("selesai", code));
// child.kill();   // menghentikannya di perangkat juga
```

Bentuk client sama dengan paket [`kernelsu`](https://www.npmjs.com/package/kernelsu)
(`exec`, `spawn`, `listPackages`, `getPackagesInfo`, `pm`, `fullScreen`, `toast`), jadi kode yang ditulis untuknya tetap jalan. Di project Vite, arahkan
import ke AxBridge lewat alias: `resolve: { alias: { kernelsu: "axbridge-api" } }`.

Halaman harus dibuka **di browser pada perangkat yang sama** (`127.0.0.1` adalah perangkat itu sendiri).
Disarankan Chrome/Chromium Android; Chrome bisa menampilkan prompt izin "akses jaringan lokal" saat pertama kali.
Safari tidak mengizinkan halaman https memanggil `http://127.0.0.1`.

### API client

| Fungsi | |
| --- | --- |
| `exec(cmd, { cwd?, env?, timeout? })` | Menjalankan `cmd` dengan `sh -c`. Mengembalikan `{ errno, stdout, stderr }` (bentuk sama dengan `exec` di `kernelsu`). `timeout` dalam detik (default 30, maks 120). |
| `listPackages(type?)` | Nama paket yang terpasang, terurut dan unik. `type` adalah `all` (default), `user`, atau `system`. Sama dengan helper `kernelsu` yang sudah deprecated. |
| `getPackagesInfo(pkg)` | Info satu paket atau array paket. Bentuknya sama dengan helper `kernelsu` yang sudah deprecated: satu entri per paket. |
| `pm` | Helper paket multi-user: `pm.support`, `pm.version`, `pm.listPackages(type?)`, dan `pm.getPackagesInfo(packages)`. Paket yang terpasang di beberapa user menghasilkan satu entri per uid dari `pm.getPackagesInfo`, ditambah `userId`. |
| `spawn(cmd, args?, { cwd?, env?, timeout? })` | Menjalankan proses dan mengalirkan outputnya. Mengembalikan `ChildProcess` dengan `stdout.on("data")`, `stderr.on("data")`, `on("exit", code)`, `on("error", err)`, dan `kill()`. Kalau `args` berisi, perintah dijalankan langsung (tanpa shell); kalau tidak, `cmd` dianggap baris shell. `timeout` default 300 dtk, maks 3600 dtk. `code` bernilai `null` kalau di-kill atau koneksi putus. |
| `fullScreen(enable)` | Layar penuh browser (butuh interaksi pengguna). Tidak melempar error kalau ditolak. |
| `toast(message)` | Pesan kecil di bagian bawah halaman. |
| `ping()` | `true` kalau server menjawab. |
| `setToken(t)` / `getToken()` / `clearToken()` | Penyimpanan token (`localStorage`, dengan cadangan di memori). |
| `setBaseUrl(url)` | Ganti `http://127.0.0.1:8787`. |
| `BridgeError` | Dilempar oleh `exec` dan di-emit oleh `spawn`. `error.code` berisi `network`, `unauthorized`, `forbidden`, atau `http`. |

Helper paket, termasuk `pm.*`, mengembalikan Promise karena memanggil server lewat HTTP; gunakan `await`. Versi
`kernelsu` di WebView bersifat sinkron. Tidak ada: `exit`, `moduleInfo`, `enableEdgeToEdge` (butuh WebView
AxManager). Info paket sudah tersedia; server
memanggil `pm`, membaca APK untuk label dan nama versi, dan mendukung beberapa user Android.

### API HTTP

```
GET  /health                      -> {"ok":true}                     (tanpa auth)

POST /exec                        Authorization: Bearer <token>
     Content-Type: application/json
     {"cmd":"id","cwd":"/","env":{"A":"1"},"timeout":30}
                                  -> {"errno":0,"stdout":"…","stderr":""}

POST /spawn                       header sama; field tambahan "args":["-l"] (cmd dijalankan langsung, tanpa shell)
                                  -> application/x-ndjson, satu objek JSON per baris:
     {"t":"out","b":"<base64>"}   potongan stdout
     {"t":"err","b":"<base64>"}   potongan stderr
     {"t":"exit","code":0}        selalu baris terakhir

POST /packages/list               {"type":"user"}   type: all | user | system
                                  -> ["com.example.app", …]   terurut, unik

POST /packages/info               {"packages":["com.example.app"]}
                                  -> [{"packageName":"com.example.app","versionName":"1.2.3",
                                       "versionCode":42,"appLabel":"Example","isSystem":false,
                                       "uid":10123,"userId":0}, …]
```
`errno` / `code` adalah exit code; `124` berarti kena timeout. Menutup koneksi akan mematikan proses (beserta
semua anaknya). Default `timeout`: `/exec` 30 dtk (maks 120), `/spawn` 300 dtk (maks 3600).
Potongan memakai base64 supaya karakter yang terbelah antar pembacaan tetap utuh; client yang mendekodenya.

Info paket mengikuti kontrak `pm` KernelSU: urutan input, satu entri per uid, uid menaik dalam satu paket. Paket
yang tidak terpasang menghasilkan `{"packageName":"…","error":"Package not found or inaccessible"}`. Server
membaca label dan nama versi dari APK, jadi tetap jalan dari tab browser biasa tanpa WebView AxManager. Label
mengikuti locale perangkat, dengan fallback ke resource default aplikasi.
`/packages/info` menerima maksimal 512 nama paket per request.

## File di perangkat

| Path | |
| --- | --- |
| `$AXERONDIR/axbridge/token` | Token (mode 600, dibuat saat start pertama) |
| `$AXERONDIR/axbridge/origins` | Origin yang diizinkan, satu per baris (diubah dari WebUI) |
| `$AXERONDIR/logs/axbridge.log` | Log server dan proses start |

## Struktur repo

```
src/       Server HTTP Rust + CLI (+ halaman tes tertanam) inti
client/    axbridge.js / axbridge.d.ts ..................... client browser
plugin/    Plugin AxManager: module.prop, script, WebUI (tanpa binary)
scripts/   package.sh (membuat ZIP yang bisa di-flash)
```

WebUI plugin berupa HTML, CSS, dan ES module biasa, tanpa build step:

```
plugin/webroot/
├── index.html          markup saja
├── css/
│   ├── tokens.css      warna, radius, font (terang + gelap)
│   ├── base.css        reset, layout halaman, top bar, judul
│   └── components.css  kartu status, row, field form, tombol, snackbar
└── js/
    ├── main.js         entry point, menyambungkan semua modul
    ├── ctl.js          menjalankan ctl.sh lewat ksu.exec
    ├── status.js · server.js · origins.js · token.js · diagnostics.js   satu file per bagian layar
    └── layout.js · icons.js · dom.js                                    helper kecil bersama
```

## Build dari source

Butuh toolchain Rust dan Android NDK untuk cross-compile.

```sh
cargo test                                          # unit test
cargo build --release                               # target/release/axbridge
cargo build --release --target aarch64-linux-android
cargo build --release --target armv7-linux-androideabi
```

Jalankan lokal (tanpa HP):

```sh
cargo run -- --origins http://localhost:5173
curl -s http://127.0.0.1:8787/health
```

Flag: `-addr` (default `127.0.0.1:8787`, jangan keluar dari loopback), `-origins` (dipisah koma, atau env
`AXBRIDGE_ORIGINS`), `-token-file`, `-pid-file`. Env `AXBRIDGE_TOKEN` menentukan token secara eksplisit.

## Pemecahan masalah

- **WebUI menunjukkan *Stopped*:** tap **Restart**, lalu **Run diagnostics** dan baca hasilnya. Isinya ABI, izin file,
  tes eksekusi, dan akhir log. Kalau binary tidak bisa dieksekusi dari folder plugin, script start otomatis mencoba
  lagi dari `/data/local/tmp`.
- **`Failed to fetch` dari situsmu:** server mati, origin belum ada di *Allowed websites* (harus persis, termasuk
  `https://` dan tanpa slash di akhir), atau browser memblokir akses jaringan lokal.
- **`wrong or missing token`:** salin ulang token dari WebUI.

## Kredit & lisensi

MIT. Konsep server awal: [RiProG-ADB-Panel](https://github.com/RiProG-id) oleh RiProG-id. Lihat [LICENSE](LICENSE).
