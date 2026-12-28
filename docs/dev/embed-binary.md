# Embed the binary in your plugin

::: warning Always repeat the same `-data-dir`
Pass the **same `-data-dir`** (and the absolute path to *this* binary) to **every** command — `start`, `status`,
`token`, `url`, `stop`. The data dir holds the pid, token, saved address and log; without it, later commands look
in the default folder and report `stopped` or return another folder's token. Newer builds remember the last data
dir used next to the binary as a fallback, but always pass it explicitly in scripts.
:::

One static binary is both the AxBridge HTTP server **and** a tiny service manager. Ship it inside your own
plugin's folder, start it from your `service.sh`, and your users never need the AxBridge plugin installed just to
open your WebUI. The release workflow (`.github/workflows/release.yml`, see [Build from source](./build)) builds both:

| File | For |
| --- | --- |
| `axbridge-arm64` | 64-bit ARM (`arm64-v8a`) |
| `axbridge-arm` | 32-bit ARM (ARMv7) |

## Embed it

1. **Pick the binary for the device ABI** in `customize.sh`, like the AxBridge plugin does: keep the one matching
   `$ARCH`, delete the other, rename it to `axbridge`, `chmod 755`.
2. **Start it from your `service.sh`** with a port and data folder unique to your plugin:

   ```sh
   MODDIR=$(cd "${0%/*}" && pwd)
   DATA="$AXERONDIR/myplugin"
   mkdir -p "$DATA"
   "$MODDIR/axbridge" start -port 8891 -data-dir "$DATA" \
       -origins https://app.example.com
   ```

   `start` daemonizes and waits until the server answers on `/health`. Stop it on uninstall with
   `axbridge stop -data-dir "$DATA"`.

   **Pass the same `-data-dir` to every command** (`status`, `token`, `url`, `stop`): that folder holds the pid,
   token, saved address and log. A bare `status` after `start -data-dir X` looks in the default folder
   (`<binary-dir>/axbridge-data`) and reports `stopped` even though your server is running — newer builds remember
   the last data dir next to the binary as a fallback, but always pass it explicitly in scripts. You do **not**
   need to repeat `-port` after `start`: the address is saved in the data dir.
3. **Use it from your website.** Ship `client/axbridge.js`, point it at your instance with `setBaseUrl(...)`, and
   get the token from your WebUI by calling your embedded binary by its **absolute path** with the **same
   `-data-dir` as `service.sh`** — e.g. `"$MODDIR/axbridge" token -data-dir "$AXERONDIR/myplugin"` — then
   `setToken(...)`. Never call a bare `axbridge token`: `PATH` may resolve to another plugin's binary and return
   that plugin's token instead of yours (or just read `<data-dir>/token` directly).

## Rules

- **Which port? Any free one.** The port is just the loopback TCP port your plugin's server listens on; nothing
  forces `8787` — that is only the AxBridge plugin's own default when `-port` is omitted. Use `8787` only if your
  plugin is the only AxBridge instance on the device. Otherwise pick your own port (e.g. `8891`) and use it
  consistently in `service.sh` and `setBaseUrl(...)`: two servers cannot share one port, but two plugins on two
  ports run side by side. To change the port later, `stop` first, then `start` with the new `-port`.
- **Unique data dir per plugin, repeated on every command.** It holds `token`, `axbridge.pid`, `axbridge.log`,
  `addr` and an optional `origins` file. Without `-data-dir` it defaults to `<binary-dir>/axbridge-data` — that
  default is only correct if you omit the flag consistently from the very first `start`.
- **Allowed origins stay yours.** Pass `-origins`, or one origin per line in `<data-dir>/origins`.
- **Keep the loopback bind** (the default). Token, Origin allowlist, Host check and JSON content-type requirements
  apply exactly like the plugin binary.
- If the plugin folder is `noexec`, copy the binary to `/data/local/tmp` and run it from there (see the AxBridge
  plugin's `service.sh` for the pattern), and pass `-data-dir` explicitly.

## Commands

| Command | |
| --- | --- |
| `axbridge serve` | Run the server in the foreground |
| `axbridge start` | Start in the background, wait for `/health` |
| `axbridge stop` / `restart` | Stop (SIGTERM, then SIGKILL) / stop then start |
| `axbridge status` | `running (pid …)` or `stopped` (exit 3 when stopped) |
| `axbridge token` | Print the bearer token |
| `axbridge url` | Print the server URL (`-with-token` appends `#token=…`) |
| `axbridge version` / `help` | Print the version / show help |

Flag-only invocation (`axbridge -addr … -token-file …`) still serves in the foreground, unchanged. The full flag
list, environment variables and data-dir layout are in `binary/README.md` in the [repository](https://github.com/Reiii3/AxBridge/blob/main/binary/README.md).
