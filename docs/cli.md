# CLI reference

Global option: `-p, --project <dir>` – project directory (default: current directory or the nearest parent with an
`openshell.json`). Environment: `OPENSHELL_LOG` (log filter, e.g. `debug`), `OPENSHELL_DESKTOP` (path of the desktop
binary), `OPENSHELL_WORKER_THREADS` (Tokio worker threads of the CLI and the headless shell, default `min(cores, 4)`), `NO_COLOR`, `OPENSHELL_HOME` (default `~/.openshell`: installed apps, keys, trusted keys, bundle store), `OPENSHELL_APPS_DIR` (installed bundles), `OPENSHELL_SIGNING_KEY` (bundle signing key or `@path`, for CI), `OPENSHELL_CGROUP` (a delegated cgroup v2 directory for limits on Linux), `OPENSHELL_ANDROID_MODE` (`termux` / `app`, see
[platforms.md](platforms.md#termux-apps-on-the-phone)).

## Project setup

| Command | Description |
|---|---|
| `openshell create <name> [-t <template>]` | New project from a template (`vanilla-python` default, `react-python`, `react-node`, `vue-python`, `svelte-go`, `vanilla-java`, `vanilla-cpp`, `custom`). `--list` shows all. |
| `openshell create <name> --with frontend,backend,database,functions [--lang python\|node]` | New project composed of [building blocks](building-blocks.md). Without `--template`/`--with` the terminal asks. |
| `openshell add frontend \| backend [--lang …] \| database [name] \| function <name> [--lang …]` | Add a building block to the current app (files + `openshell.json`). |
| `openshell init [--name <n>] [--toml] [--force]` | Generate a config for an existing project (auto-detection) and an `AGENTS.md` for coding agents if none exists. |
| `openshell doctor` | Validate config, commands, directories, ports, desktop binary, WebView2, toolchain. Exit code 1 on errors. |
| `openshell schema` | Print the JSON Schema of the configuration. |
| `openshell guide` | Print the guide for AI coding agents that build apps on OpenShell (docs/ai/app-development.md). |
| `openshell build` | Production build: `services[].build` (C++, Java, …) and `frontend.build` (with `frontend.setup` if needed). |
| `openshell package [-t nsis\|msi\|dmg\|deb\|…\|bundle] [-o dir] [--skip-build]` | Build a native installer, or with `-t bundle` the portable app bundle (`.osapp`, also on Android/Termux) – see [installers.md](installers.md). |
| `openshell release workflow [--force]` | Write `.github/workflows/openshell-release.yml`: a tag push builds Windows, macOS, Linux installers and the `.osapp` bundle and publishes them with a download page. |
| `openshell release manifest [dir] [--base-url <url>]` | Write `downloads.json` (platform, file, size, SHA-256) and a download page (`index.html`) for the files in `dir` (default `dist`). |
| `openshell install <file.osapp> [--start]` | Install an app bundle into `~/.openshell/apps/<identifier>` (`OPENSHELL_APPS_DIR`); app data survives updates. A `<file>.sig` next to it is verified. |
| `openshell pull <url\|file\|…/downloads.json> [--trust osk1:…] [--allow-unsigned] [--start]` | Download (content-addressed store), verify the post-quantum signature against trusted keys, install. See [distribution.md](distribution.md). |
| `openshell push <dir\|https://…> [--bundle file] [--header "Name: value"]` | Build and sign this app's bundle (or `--bundle`) and publish it into a feed (directory or HTTP PUT) with `downloads.json`. |
| `openshell keys generate [--out file] [--force]` / `openshell keys show` | Signing key (ML-DSA-65 + Ed25519) for bundles and updates; prints the public key `osk1:…`. |
| `openshell sign <file.osapp> [--key file]` | Sign a bundle: writes `<file>.sig`. |
| `openshell trust add <osk1:…> [--name n]` / `trust list` / `trust remove <name\|id>` | Keys whose bundles `openshell pull` accepts. |
| `openshell apps` | List installed app bundles. |
| `openshell update [--install]` | Check `package.update_url` for a newer release and print the download for this system. `--install`: download and verify a newer signed bundle and install it (at the next start if the app runs). |
| `openshell runtime` | Bundled runtimes: declared, installed version, `requires` checks. |
| `openshell runtime add <python\|node\|java> [version] [--path dir] [--no-install]` | Declare a runtime in `runtimes` and download it into the project (see [configuration.md](configuration.md#runtimes)). |
| `openshell runtime install [name] [--force] [--locked \| --update]` | Download the declared runtimes for this system (checksums verified; installed ones are skipped) and pin them in `openshell.lock`. `--locked` installs only pinned files (CI), `--update` re-resolves the newest matching version. See [configuration.md](configuration.md#openshelllock). |
| `openshell runtime remove <name> [--keep-files]` | Remove a runtime from `runtimes` and delete its folder. |
| `openshell languages` | Backend languages: support level (tested, less tested, by contract), runtime they need, templates. |

## Running

| Command | Description |
|---|---|
| `openshell dev [--headless]` | Development mode. Opens the desktop window (or runs headless for the browser) and streams logs. Ctrl+C stops everything. |
| `openshell start [--headless] [--detach]` | Production mode. `--detach` returns immediately and keeps the app running in the background. Alias: `openshell up [-d]`. |
| `openshell stop` | Stop the whole shell (all services, window). Alias: `openshell down`. |
| `openshell stop <service>` | Stop one service. |
| `openshell run <service>` | Start a stopped service (and its dependencies). |
| `openshell restart <service>` | Restart a service and wait until it is healthy. |
| `openshell exec <service> -- <command…>` | Run a command with the service's working directory and environment (`OPENSHELL_*`, `PORT`, `services[].env`, bundled runtimes first in `PATH`), e.g. `openshell exec backend -- python -m pip list`. Needs the running shell; the exit code is passed through. |

## Inspecting

| Command | Description |
|---|---|
| `openshell status [--json]` | Mode, URLs, the shell's own memory and CPU, services (state, pid, port, CPU, memory, restarts, errors), bridged pages, pending approvals. Alias: `openshell ps`. |
| `openshell logs [service] [-f] [-n 100] [--errors] [--grep <text>]` | Logs of all or one service. |
| `openshell audit [-n 30]` | Recent agent actions. |
| `openshell remote` | Remote gateway: URLs, MCP endpoint, TLS fingerprint, allowlist, exposed services, paired devices, blocked addresses, shared token and an MCP client configuration (`runtime.remote`). |
| `openshell remote pair <device> [--no-qr] [--scopes read,actions]` | Create a token for one device (shown once) with a QR code / pairing URI and links to exposed services. `--scopes` limits what the device may do. |
| `openshell remote devices` | Paired devices with last use. |
| `openshell remote revoke <device>` | Revoke one device's token. |
| `openshell remote unblock <address>` | Lift the block of an address after too many failed logins. |
| `openshell remote connect --pairing <uri\|@file>` | On another device: MCP server over stdio for local agents, connected to the remote app with post-quantum TLS and channel-bound login (`OPENSHELL_REMOTE` instead of `--pairing`; `--compatible` for gateways in `security: compatible`). |
| `openshell remote tunnel <service> --pairing <uri\|@file> [--port 5433] [--bind 127.0.0.1]` | Forward a local port to a service the remote app exposes as `tunnel`. |
| `openshell remote check --pairing <uri\|@file> [--json]` | Show the negotiated key exchange (`X25519MLKEM768`), cipher and whether both sides proved the pairing secret. |
| `openshell open <url>` | Hand a deep link (`app.url_schemes`) to the running app. |
| `openshell lifecycle <foreground\|background\|low-memory>` | Simulate a mobile lifecycle event, e.g. to test `"background": "pause"`. |

## Agents

| Command | Description |
|---|---|
| `openshell mcp [--app] [--start] [--token osa_…]` | MCP server over stdio. `--app`: only the application's own functions (agents that *use* the app). `--start`: start the app headless if it is not running. `--token` (or `OPENSHELL_AGENT_TOKEN`): use an agent session's token and scopes instead of the admin token. |
| `openshell agents` | Agent layer on/off, effective permissions per mode, agent sessions and paired devices. |
| `openshell agents enable` / `disable` | Set `agents.enabled` in openshell.json (agents are opt-in). |
| `openshell agents token <name> [--scopes read,actions] [--full]` | Create an agent session with its own token (shown once) and scopes; prints an MCP client configuration. `--full`: developer tools too. |
| `openshell agents tokens` / `revoke <name>` | List agent sessions / revoke one (takes effect at once, also while the app runs). |
| `openshell tools [--json]` | Tools with scope and current access (allowed / approval / denied). |
| `openshell call <tool> ['<json args>']` | Call a tool as agent `cli`, e.g. `openshell call ui_click '{"text":"Save"}'`. |
| `openshell approvals` | Pending approval requests. |
| `openshell approve <id>` / `openshell deny <id>` | Answer an approval request. |
