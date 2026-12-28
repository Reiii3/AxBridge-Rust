# Pindah dari kernelsu

Client AxBridge berbentuk sama dengan paket [`kernelsu`](https://www.npmjs.com/package/kernelsu), jadi project web
yang sudah memakai `kernelsu` biasanya hanya butuh satu baris konfigurasi.

## Yang sepadan satu lawan satu

| `kernelsu` | `axbridge-api` | Catatan |
| --- | --- | --- |
| `exec(cmd, { cwd, env })` | `exec(cmd, { cwd, env, timeout })` | Hasil sama `{ errno, stdout, stderr }` |
| `spawn(cmd, args, { cwd, env })` | `spawn(cmd, args, { cwd, env, timeout })` | Event sama, plus `kill()` sungguhan |
| `listPackages(type)` | `listPackages(type)` / `pm.listPackages(type)` | Hasil sama, terurut. Promise di sini (HTTP), sinkron di WebView |
| `getPackagesInfo(packages)` | `getPackagesInfo(packages)` / `pm.getPackagesInfo(packages)` | Bentuk legacy tanpa `userId`, atau bentuk `pm` dengan satu entri per UID. Label aplikasi termasuk; ikon aplikasi tidak |
| `fullScreen(enable)` | `fullScreen(enable)` | Layar penuh browser, butuh interaksi pengguna |
| `toast(message)` | `toast(message)` | Toast DOM, bukan toast Android |

## Yang tidak tersedia

Ini butuh WebView milik aplikasi manager, yang tidak dimiliki browser.

| `kernelsu` | Di browser |
| --- | --- |
| `moduleInfo()`, `exit()`, `enableEdgeToEdge()` | Tidak ada padanannya |

## Opsi 1: alias (tanpa ubah kode)

::: code-group

```js [vite.config.js]
export default {
  resolve: { alias: { kernelsu: "axbridge-api" } },
};
```

```js [webpack.config.js]
module.exports = {
  resolve: { alias: { kernelsu: "axbridge-api" } },
};
```

:::

Setiap `import … from "kernelsu"` kini mengarah ke AxBridge di build itu.

## Opsi 2: satu aplikasi, dua lingkungan

Pakai `kernelsu` saat halamanmu berjalan di dalam WebView manager dan AxBridge di browser biasa:

```js
const api = window.ksu
  ? await import("kernelsu")
  : await import("axbridge-api");

const { stdout } = await api.exec("getprop ro.product.model");
```

Kedua modul punya `exec`, `spawn`, dan helper paket yang sama, jadi sisa kodemu tidak perlu peduli.

## Perbedaan yang perlu diingat

- Helper paket (`listPackages`, `getPackagesInfo`, `pm`) mengembalikan Promise di browser karena lewat HTTP,
  sedangkan versi WebView bersifat sinkron. Tambahkan `await` saat berpindah. Label aplikasi termasuk dalam hasil;
  ikon aplikasi tetap tidak tersedia.
- Di browser, pengguna harus mengizinkan situsmu dan menempel token sekali. Lihat [Pakai di website-mu](../guide/quick-start).
- Tangani `BridgeError` (server mati, token salah, situs tidak diizinkan). `kernelsu` tidak punya padanannya, karena
  di dalam WebView tidak ada yang bisa gagal.
- `exec` berhenti paling lama setelah 120 dtk. Pakai `spawn` untuk pekerjaan panjang.
