# axbridge-api

Run Android shell commands from a **normal browser tab** — no special WebView, no app needed.

`axbridge-api` is the browser client for [AxBridge](https://github.com/Reiii3/AxBridge), an AxManager plugin. Your
web page talks to the plugin running on the phone, and the plugin runs the shell command for you. The API shape
matches the [`kernelsu`](https://www.npmjs.com/package/kernelsu) package, so existing `kernelsu` code keeps working
(just add `await` to the package helpers).

## Quick start

**You need first:** the [AxBridge plugin](https://reiii3.github.io/AxBridge/guide/install.html) installed and
running on the phone, your site added to **Allowed websites** in the plugin WebUI, and a browser **on that same
phone** (Chrome/Chromium recommended).

```sh
npm i axbridge-api
```

```js
import { exec, setToken, ping } from "axbridge-api";

setToken("paste the token from the AxBridge WebUI"); // once — saved in localStorage

if (await ping()) {
  const { errno, stdout } = await exec("getprop ro.product.model");
  console.log("exit code:", errno, "\noutput:", stdout);
}
```

That's it. Three things can go wrong, and each has a clear fix:

| Symptom | Fix |
| --- | --- |
| `ping()` is `false` / `network` error | The plugin is not running, or the browser blocked local-network access — open the page in Chromium on the phone |
| `unauthorized` | The token is missing or wrong — copy it again from the AxBridge WebUI and call `setToken(...)` |
| `forbidden` | Your site is not allowlisted yet — add its exact origin (e.g. `https://app.example.com`) under **Allowed websites** in the plugin WebUI |

## Run commands: `exec` and `spawn`

```js
import { exec, spawn } from "axbridge-api";

// Wait for a command to finish (shell syntax works):
const { errno, stdout, stderr } = await exec("ls -l /data", {
  cwd: "/data/local/tmp",   // optional working directory
  env: { FOO: "bar" },      // optional extra environment variables
  timeout: 10,              // seconds: default 30, max 120
});
console.log(errno); // the command's exit code — a *failing* command still resolves, it does not throw

// Stream a long-running command instead:
const child = spawn("logcat", ["-v", "brief"]);
child.stdout.on("data", (text) => console.log(text));
child.on("exit", (code) => console.log("done:", code));
child.kill(); // stops the process on the phone, including anything it started
```

`spawn(cmd)` with one argument runs a shell line (`sh -c`); `spawn(cmd, [args])` runs the command directly without
a shell — safer when arguments come from user input. Streaming needs a recent plugin (v0.1.6+).

## List installed apps: `listPackages`, `getPackagesInfo`, `pm`

```js
import { listPackages, getPackagesInfo, pm } from "axbridge-api";

const userApps = await listPackages("user");        // "all" (default) | "user" | "system"
const info = await getPackagesInfo("com.android.settings");
// → { packageName, versionName, versionCode, appLabel, isSystem, uid }

const infos = await pm.getPackagesInfo(["com.android.settings", "com.example.app"]);
// → one entry per user (uid), in input order: { …, userId } — or { packageName, error } if not installed
```

Note: unlike the `kernelsu` WebView versions, these return **Promises**, because they talk to the server over HTTP.
App labels are included; app icons are not available.

## API at a glance

| Function | What it does |
| --- | --- |
| `exec(cmd, options?)` | Run a command, wait for it → `{ errno, stdout, stderr }` |
| `spawn(cmd, args?, options?)` | Run a command and stream its output (`stdout`/`stderr` events, `exit`, `error`, `kill()`) |
| `listPackages(type?)` | Installed package names, sorted (`"all"` \| `"user"` \| `"system"`) |
| `getPackagesInfo(pkg)` | Name, version, label and uid for one package or a list of packages |
| `pm` | Multi-user version: `pm.support`, `pm.version`, `pm.listPackages()`, `pm.getPackagesInfo()` (one entry per uid) |
| `ping()` | `true` if the server answers — handy for a friendly “AxBridge is not running” message |
| `setToken(t)` / `getToken()` / `clearToken()` | Save / read / forget the token (localStorage, or memory if storage is blocked) |
| `setBaseUrl(url)` | Point at a non-default server (e.g. an embedded binary on another port); default is `http://127.0.0.1:8787` |
| `fullScreen(enable)` | Browser fullscreen (needs a user gesture) |
| `toast(message)` | Small on-page toast message |

Bridge problems reject with a `BridgeError` whose `code` is `network`, `unauthorized`, `forbidden` or `http`
(see the table in Quick start). A command that merely *fails* is not a bridge problem: `exec` resolves with its
exit code, and `spawn` reports it via `exit`.

## Migrating from `kernelsu`? One line.

```js
// vite.config.js
export default { resolve: { alias: { kernelsu: "axbridge-api" } } };
```

Everything you already import now resolves to AxBridge. Just remember the package helpers (`listPackages`,
`getPackagesInfo`, `pm`) need `await` here.

## Good to know

- **ESM only**, zero dependencies, TypeScript types included.
- Works in Node 18+ too (it uses global `fetch`) — e.g. against `adb forward tcp:8787 tcp:8787`. `fullScreen` and
  `toast` are browser-only.
- This package is only the client. The server side is the [AxBridge plugin](https://github.com/Reiii3/AxBridge)
  (or the standalone binary embedded in another plugin — then use `setBaseUrl("http://127.0.0.1:<port>")`).
- Full guide, security model and HTTP protocol: <https://reiii3.github.io/AxBridge/>

MIT. Based on RiProG-ADB-Panel (MIT, © 2025 RiProG-id).
