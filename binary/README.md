# AxBridge CLI binary — embed it in your plugin

> ⚠️ **Every command must repeat the same `-data-dir`** (and use the absolute
> path to *this* binary): `start`, `status`, `token`, `url`, `stop`. The data
> dir holds the pid, token, saved address and log. Forget it on a later
> command and it looks in the default folder instead — `status` wrongly says
> `stopped`, or `token` returns a different folder's token. Newer builds
> remember the last data dir used next to the binary as a fallback, but
> always pass it explicitly in scripts. See the golden rule in step 2 below.

One static binary that is both the AxBridge HTTP server **and** a tiny
service manager. Copy it into your own plugin's folder, start it from your
`service.sh`, and your users never need the AxBridge plugin installed just to
open your WebUI.

The release workflow builds both (on every `v*` tag):

| File | For |
| --- | --- |
| `axbridge-arm64` | 64-bit ARM (`arm64-v8a`) |
| `axbridge-arm` | 32-bit ARM (ARMv7) |

Binaries are git-ignored (built, not committed) — `axbridge --version` prints the version.

## Embed it

1. **Pick the binary for the device ABI** in `customize.sh`, the same way the
   AxBridge plugin does:

   ```sh
   case "$ARCH" in
     arm64) KEEP=axbridge-arm64; DROP=axbridge-arm ;;
     arm)   KEEP=axbridge-arm;   DROP=axbridge-arm64 ;;
     *) abort "! Unsupported architecture: $ARCH" ;;
   esac
   mv "$MODPATH/axbridge-$KEEP" "$MODPATH/axbridge" || abort "! Binary missing"
   rm -f "$MODPATH/axbridge-$DROP"
   set_perm "$MODPATH/axbridge" 0 0 0755
   ```

2. **Start it from your `service.sh`** with a port and data folder that are
   **unique to your plugin** (see rules below):

   ```sh
   #!/system/bin/sh
   MODDIR=$(cd "${0%/*}" && pwd)
   DATA="$AXERONDIR/myplugin"          # must be unique per plugin
   mkdir -p "$DATA"
   "$MODDIR/axbridge" start -port 8891 -data-dir "$DATA" \
       -origins https://app.example.com
   ```

   `start` daemonizes, waits until the server answers on `/health`, and
   prints the pid, URL and data folder. If startup fails it prints the last
   lines of the log.

   > **Golden rule: pass the same `-data-dir` to every command.**
   > The data dir is where the pid, token, saved address and log live.
   > `start -data-dir X` followed by a bare `status` looks in the *default*
   > folder (`<binary-dir>/axbridge-data`) and wrongly reports `stopped`
   > while the server is happily running in X. Newer builds remember the
   > last data dir used next to the binary (`.axbridge-last-data`), so a
   > bare `status`/`token`/`url`/`stop` finds it — but in your own scripts
   > always pass `-data-dir` explicitly, and always invoke the same binary
   > path. The saved address means you do **not** need to repeat `-port`
   > on `status`/`token`/`url`/`stop` — only `-data-dir` matters there.

   ```sh
   # full lifecycle — same -data-dir everywhere, -port only at start/restart
   "$MODDIR/axbridge" start  -port 8891 -data-dir "$DATA" -origins https://app.example.com
   "$MODDIR/axbridge" status -data-dir "$DATA"            # running (pid …)
   "$MODDIR/axbridge" token  -data-dir "$DATA"
   "$MODDIR/axbridge" url    -data-dir "$DATA" -with-token
   "$MODDIR/axbridge" stop   -data-dir "$DATA"
   ```

3. **Stop it on uninstall** (and optionally on disable):

   ```sh
   "$MODDIR/axbridge" stop -data-dir "$DATA"
   ```

4. **Use it from your WebUI/website.** Ship `client/axbridge.js` from this
   repo and point it at your instance:

   ```js
   import { setBaseUrl, setToken, exec, pm } from "./axbridge.js";

   setBaseUrl("http://127.0.0.1:8891");
   setToken(tokenFromYourWebUI); // see below: absolute binary path + same -data-dir
   await exec("id");
   await pm.listPackages("user");
   ```

   Get the token from your WebUI with the **absolute path to your embedded
   binary** and the **same `-data-dir` your `service.sh` uses**:

   ```sh
   "$MODDIR/axbridge" token -data-dir "$AXERONDIR/myplugin"
   ```

   Never call a bare `axbridge token`: with several plugins shipping a
   binary, `PATH` may resolve the name to *another plugin's* binary (whose
   last-used data dir, and therefore token, is different) — the classic
   symptom is a token that does not match `<data>/token`. Reading
   `<data>/token` directly from the shell is equally fine.
   `axbridge url -data-dir <data> -with-token` prints
   `http://127.0.0.1:8891/#token=…`, handy for opening the built-in test page.

## Which port?

The port is simply the loopback (`127.0.0.1`) TCP port **your plugin's**
server listens on. Rules:

- **Any free port works** — there is no required value. If you pass neither
  `-port` nor `-addr`, the default is `127.0.0.1:8787`.
- `8787` is only special because it is the AxBridge plugin's own default.
  Use it only if your plugin is the *only* AxBridge instance on the device
  and you deliberately want that address. If the AxBridge plugin (or any
  other embedded copy) is already running on `8787`, binding fails and
  `start` reports that the server exited — see `<data-dir>/axbridge.log`.
- **Embedding plugins should pick their own port** (e.g. `8891`) and use it
  consistently: in `service.sh` (`-port`), in the WebUI (`setBaseUrl`), and
  anywhere you check the server. Two plugins on two ports can run side by
  side; two servers on one port cannot.
- The port is chosen at `start`/`restart` time and saved in
  `<data-dir>/addr`, so later `status`/`token`/`url`/`stop` commands do not
  need it. To *change* the port: `stop` first, then `start` with the new
  port — running `start` again with a different port while the server is up
  just reports the address it is actually running on.

## Rules for embedding plugins

- **Unique port per plugin** (see above). `8787` belongs to the AxBridge
  plugin itself; pick another port (e.g. `8891`) so both can run side by side.
- **Unique `-data-dir` per plugin, repeated on every command.** It holds the
  token, pid, address and log (below). Default, when omitted *consistently
  from the first start*, is `<binary-dir>/axbridge-data` — fine if every
  plugin ships its own binary in its own folder, but be explicit if you ever
  share a folder. The folder must be writable; the binary itself only needs
  to be executable.
- **Allowed origins stay yours to manage.** Pass `-origins https://…,…`, or
  put one origin per line in `<data-dir>/origins`. Only these origins (plus
  the built-in test page on the same port) may call the API from a browser.
- **Keep the loopback bind** (the default). The server is still protected by
  the bearer token, the Origin allowlist, the Host check and the JSON
  content-type requirement — the same model as the plugin binary.
- If the plugin folder is mounted `noexec` (or SELinux refuses exec), copy
  the binary to `/data/local/tmp` and run it from there — AxBridge's own
  `plugin/service.sh` shows the pattern. Note the default data dir follows
  the binary location, so pass `-data-dir` explicitly in that case.

## Commands

| Command | What it does |
| --- | --- |
| `axbridge serve [flags]` | Run the server in the foreground |
| `axbridge start [flags]` | Start in the background, wait for `/health` |
| `axbridge stop [flags]` | Stop the background server (SIGTERM, then SIGKILL) |
| `axbridge restart [flags]` | Stop, then start |
| `axbridge status [flags]` | Print `running (pid …)` or `stopped` (exit 3 when stopped) |
| `axbridge token [flags]` | Print the bearer token |
| `axbridge url [flags]` | Print the server URL (`-with-token` appends `#token=…`) |
| `axbridge version` | Print the version |
| `axbridge help [command]` | Show help |

Running with flags only (`axbridge -addr … -token-file …`) still serves in
the foreground, exactly like before — existing `service.sh` scripts keep
working unchanged.

Flags (all commands): `-addr 127.0.0.1:8787`, `-port N` (shorthand),
`-origins LIST`, `-data-dir DIR`, `-token-file FILE`, `-pid-file FILE`.
`stop` also accepts `-force` (kill the pid even if it does not look like this
binary); `url` accepts `-with-token`.
Environment: `AXBRIDGE_DATA`, `AXBRIDGE_ORIGINS`, `AXBRIDGE_TOKEN`.

Once started, the saved address is remembered in `<data-dir>/addr`, so
`status` / `token` / `url` / `stop` work without repeating `-port` — but
they still need the same `-data-dir` (see the golden rule above). As a
safety net, `start`/`serve -data-dir …` also records that folder in
`.axbridge-last-data` next to the binary, and later commands without
`-data-dir` fall back to it. Do not rely on that in scripts: invoking a
different copy of the binary (e.g. a `/data/local/tmp` fallback) has its
own pointer file.

## Files in the data dir

| File | |
| --- | --- |
| `token` | Bearer token (mode 600, created on first start) |
| `axbridge.pid` | Server pid |
| `axbridge.log` | Server log (stdout/stderr of `serve`) |
| `addr` | Last used listen address |
| `origins` | Optional: one allowed origin per line |

## Troubleshooting

- **`status` says `stopped` right after a successful `start`** — you are
  almost certainly looking at a different data dir than the one `start`
  used (or invoking a different copy of the binary). Repeat `status` with
  the exact `-data-dir` from your `start` command, and check that
  `<that-dir>/axbridge.pid` names a live pid. Current builds print the
  folder they searched on stderr.
- **`start` fails immediately / “server exited before becoming healthy”** —
  read the tail of `<data-dir>/axbridge.log`. The usual cause is the port
  already being in use by another AxBridge instance: stop that one or pick
  a different `-port`.
- **`token` says there is no token** — same data-dir mismatch as above:
  the token lives in the data dir passed to `start`.

## Build

```sh
cargo build --release --target aarch64-linux-android
cargo build --release --target armv7-linux-androideabi
cargo build --release   # native binary in target/release/axbridge
```

Single-dash Go-style flags (`-data-dir`, `-port`, `-origins`, …) are accepted
for compatibility with existing AxBridge scripts; `--data-dir` etc. work too.

## Note on testing outside AxManager

The binary is meant to run from AxManager (root context), like the AxBridge
plugin binary. If you start it inside Termux's app sandbox instead, Android's
seccomp policy can interfere when resolving commands for `/exec` or `/spawn`.
Test through AxManager or an `adb shell` session rather than from Termux
itself. (The `/packages/*` endpoints call `/system/bin/pm` by absolute path
and are not affected.)
