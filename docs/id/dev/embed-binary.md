# Tanam binary di plugin kamu

::: warning Selalu ulangi `-data-dir` yang sama
Berikan **`-data-dir` yang sama** (dan path absolut ke binary *ini*) ke **setiap** command — `start`, `status`,
`token`, `url`, `stop`. Folder data menyimpan pid, token, alamat tersimpan, dan log; tanpanya, command berikutnya
melihat folder default dan melaporkan `stopped` atau mengembalikan token folder lain. Build terbaru mengingat
folder data terakhir yang dipakai di sebelah binary sebagai fallback, tapi di script selalu berikan secara eksplisit.
:::

Satu binary statis adalah server HTTP AxBridge sekaligus pengelola service kecil. Sertakan di folder plugin kamu
sendiri, nyalakan dari `service.sh`, dan user tidak perlu memasang plugin AxBridge hanya untuk membuka WebUI kamu.
Workflow release (`.github/workflows/release.yml`, lihat [Build dari source](./build)) membangun keduanya:

| File | Untuk |
| --- | --- |
| `axbridge-arm64` | ARM 64-bit (`arm64-v8a`) |
| `axbridge-arm` | ARM 32-bit (ARMv7) |

## Cara menanamnya

1. **Pilih binary sesuai ABI perangkat** di `customize.sh`, seperti plugin AxBridge: simpan yang cocok dengan
   `$ARCH`, hapus yang lain, ganti namanya menjadi `axbridge`, `chmod 755`.
2. **Nyalakan dari `service.sh`** dengan port dan folder data yang unik untuk plugin kamu:

   ```sh
   MODDIR=$(cd "${0%/*}" && pwd)
   DATA="$AXERONDIR/myplugin"
   mkdir -p "$DATA"
   "$MODDIR/axbridge" start -port 8891 -data-dir "$DATA" \
       -origins https://app.example.com
   ```

   `start` menjalankan server di background dan menunggu sampai server menjawab di `/health`. Matikan saat
   uninstall dengan `axbridge stop -data-dir "$DATA"`.

   **Berikan `-data-dir` yang sama ke setiap command** (`status`, `token`, `url`, `stop`): folder itu menyimpan
   pid, token, alamat tersimpan, dan log. `status` tanpa flag setelah `start -data-dir X` akan melihat folder
   default (`<folder-binary>/axbridge-data`) dan melaporkan `stopped` padahal server kamu sedang jalan — build
   terbaru mengingat folder data terakhir di sebelah binary sebagai fallback, tapi di script selalu berikan
   flag-nya secara eksplisit. Kamu **tidak** perlu mengulang `-port` setelah `start`: alamatnya tersimpan di
   folder data.
3. **Pakai dari website kamu.** Sertakan `client/axbridge.js`, arahkan ke instance kamu dengan `setBaseUrl(...)`,
   dan ambil token dari WebUI dengan memanggil binary tanaman kamu memakai **path absolut** dan **`-data-dir`
   yang sama dengan `service.sh`** — misalnya `"$MODDIR/axbridge" token -data-dir "$AXERONDIR/myplugin"` — lalu
   `setToken(...)`. Jangan pernah memanggil `axbridge token` polos: `PATH` bisa menyelesaikan namanya ke binary
   plugin lain dan mengembalikan token plugin itu, bukan milikmu (atau baca langsung `<data-dir>/token`).

## Aturan

- **Port-nya yang mana? Bebas, pilih yang kosong.** Port adalah port TCP loopback tempat server plugin kamu
  listen; tidak ada keharusan `8787` — itu hanya default plugin AxBridge sendiri kalau `-port` tidak diberikan.
  Pakai `8787` hanya kalau plugin kamu satu-satunya instance AxBridge di perangkat. Selain itu pilih port sendiri
  (misalnya `8891`) dan pakai konsisten di `service.sh` dan `setBaseUrl(...)`: dua server tidak bisa berbagi satu
  port, tapi dua plugin di dua port bisa jalan bersamaan. Untuk mengganti port nanti, `stop` dulu, lalu `start`
  dengan `-port` baru.
- **Folder data unik per plugin, dan diulang di setiap command.** Isinya `token`, `axbridge.pid`,
  `axbridge.log`, `addr`, dan file `origins` opsional. Tanpa `-data-dir` defaultnya `<folder-binary>/axbridge-data`
  — default itu hanya benar kalau flag-nya tidak pernah diberikan sejak `start` pertama.
- **Origin yang diizinkan tetap diatur kamu.** Pakai `-origins`, atau satu origin per baris di `<data-dir>/origins`.
- **Biarkan bind di loopback** (default). Token, allowlist Origin, cek Host, dan syarat content-type JSON berlaku
  persis seperti binary plugin.
- Kalau folder plugin `noexec`, copy binary ke `/data/local/tmp` dan jalankan dari sana (lihat pola di
  `service.sh` plugin AxBridge), lalu berikan `-data-dir` secara eksplisit.

## Command

| Command | |
| --- | --- |
| `axbridge serve` | Jalankan server di foreground |
| `axbridge start` | Jalankan di background, tunggu `/health` |
| `axbridge stop` / `restart` | Matikan (SIGTERM, lalu SIGKILL) / matikan lalu nyalakan |
| `axbridge status` | `running (pid …)` atau `stopped` (exit 3 kalau stopped) |
| `axbridge token` | Cetak token bearer |
| `axbridge url` | Cetak URL server (`-with-token` menambahkan `#token=…`) |
| `axbridge version` / `help` | Cetak versi / tampilkan bantuan |

Pemanggilan dengan flag saja (`axbridge -addr … -token-file …`) tetap menjalankan server di foreground, tidak
berubah. Daftar flag lengkap, environment variable, dan layout folder data ada di `binary/README.md` di
[repo](https://github.com/Reiii3/AxBridge/blob/main/binary/README.md).
