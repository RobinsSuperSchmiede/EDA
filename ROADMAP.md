# Roadmap

Legend: ✅ done · 🚧 partial · ⏳ planned

## Direction

OpenShell is **declarative app composition without containers**: describe frontend, services, databases and agent
functions in one `openshell.json`; the shell runs them as plain native processes, supervises them and ships them as one
app. Think *Docker Compose, but with no daemon, no VM, no images and no layers* – a few MB of RAM instead of a
virtualisation stack, and a start in about a second.

Core features (what everything else builds on):

1. **Declarative config** – one versioned file, validated, JSON Schema for editors and agents.
2. **Process supervision** – dependency order, health checks, restart policies, dynamic ports, logs, hot reload.
3. **Native desktop shell** – Tauri 2 window, tray, headless mode, per-app installers and portable `.osapp` bundles.
4. **Bundled runtimes** – Python, Node.js, JRE inside the app, version requirements checked up front.
5. **Agent-native** – MCP/HTTP tools, permission scopes, approvals, audit log; agents use *and* evolve the app.
6. **Platform-neutral core** – desktop, server, Termux and Android through one `RuntimeAdapter`.

Where it should *not* try to be Docker: no image format, no kernel emulation, no orchestration across hosts. Stronger
isolation is added in layers and stays optional (Phase 9), so the default path stays light.

### Baseline and 0.3.0 (measure before optimising)

`python scripts/bench.py` on Windows 11, `examples/todo-app` (`openshell dev --headless`, Python backend), median of
3 runs, measured from the OS. 0.2.1 is the released binary; 0.3.0 adds the sampler changes, at most 4 worker threads
and fat LTO.

| Metric | 0.2.1 | 0.3.0 |
|---|---|---|
| Start until all services are `running` | 472 ms | 461 ms |
| Shell memory (resident, without the app's services) | 16.0 MB | 15.3 MB |
| Idle CPU, nobody watching | 1.02 % of one core | **0.23 %** |
| Idle CPU, status polled every 2 s | 0.78 % | 0.55 % |
| Threads of the shell process | 32 | **14** |
| `openshell` binary (same code, ThinLTO → fat LTO) | 33.4 MB | **28.7 MB** |

## Phase 1 – Foundation ✅
- ✅ Cargo workspace (config, runtime, agent, core, cli, desktop)
- ✅ Tauri 2 desktop shell with WebView, loading screen, window settings from config
- ✅ Versioned configuration (`version: 1`), JSON + TOML, validation with precise paths, JSON Schema

## Phase 2 – Runtime Manager ✅
- ✅ Process start/stop/restart, process-tree termination, Windows job objects
- ✅ HTTP / TCP health checks, readiness, unhealthy detection
- ✅ Restart policies (`never`, `on-failure`, `always`), backoff, crash-loop limit
- ✅ Dependencies and startup order, reverse-order shutdown
- ✅ Dynamic ports, `${...}` variables, external services
- ✅ Log store (ring buffer + files), log queries
- ✅ Static frontend server with SPA fallback and reverse proxy

## Phase 3 – Developer Experience 🚧
- ✅ CLI: init, create, dev, start, stop, restart, run, status, logs, doctor, build, schema
- ✅ Templates: vanilla-python, react-python, react-node, vue-python, svelte-go, vanilla-java, vanilla-cpp, custom
- ✅ Build steps for compiled services (C++, Java, Go, Rust, .NET), rebuild on change, detection in `openshell init`
- ✅ Resource monitoring (CPU/memory per service process tree) in CLI, runtime panel, title bar and tray menus
- ✅ Development mode with file watching (service restart / window reload)
- 🚧 Publish CLI binaries: ✅ GitHub releases with install scripts (release workflow); ⏳ `cargo install`, npm wrapper `npx openshell`
- ✅ Building blocks: `openshell add frontend|backend|database|function`, `openshell create --with …` (interactive)
- ✅ Built-in SQLite databases with migrations, SDK and agent access; script functions (`run`) without a server
- ✅ Apps without frontend (console window) or without window (tray only); launch at login

## Phase 4 – Production 🚧
- ✅ Production mode, tray, close-to-tray / background mode, headless mode (`--headless`, `--detach`)
- ✅ `openshell package`: per-app installers (NSIS, MSI, DMG, DEB, RPM, AppImage) with name, icon (exe re-branding)
  and identifier; per-user data directory; single instance; `--mcp` / `--headless` modes of installed apps
- ✅ Code signing settings (`package.signing`: Windows thumbprint / sign command, macOS identity + notarisation)
- ✅ Portable app bundles (`.osapp`), `openshell install`, release workflow for every platform with
  `downloads.json` and a download page (`openshell release`)
- ✅ Updates: update check (`package.update_url`, `GET /v1/update`, `openshell update`); automatic install of
  signed bundles (`package.auto_update: install`, `trusted_keys`, applied at the next start); ⏳ silent install of
  native installers
- ✅ Bundled runtimes: Python, Node.js, Java JRE downloaded into the app (`runtimes`, `openshell runtime`),
  version requirements (`requires`) checked by `openshell doctor` and at start
- ✅ Template end-to-end tests on Windows, macOS and Linux in CI
- ✅ Deep links (`app.url_schemes`): registration per platform, hand-over to the running instance, SDK
  `onDeepLink`

## Phase 5 – Agent Interaction Layer 🚧
- ✅ Tool catalogue (32 built-in tools), HTTP/JSON API, MCP over stdio and Streamable HTTP
- ✅ Semantic UI bridge (snapshot, click, fill, press, read, wait, navigate, reload, eval)
- ✅ Capability discovery (config, OpenAPI import, frontend-registered actions)
- ✅ App profile ("use the app"): only the application's functions as MCP tools; installed apps start headless on demand
- ✅ Permission scopes per mode, approvals (dialog/CLI/API), audit log
- ✅ Local provider discovery (Ollama, LM Studio) and configured providers
- ⏳ Screenshot / vision fallback for canvas-heavy UIs
- ✅ Agent sessions with individual permissions and tokens (`openshell agents token`), effective permissions in the
  runtime panel, agent layer opt-in (`agents.enabled`)
- ⏳ Agent runner integration (hand tasks to a configured agent, stream progress into the UI)
- ✅ MCP resources (status, config, logs, capabilities, database schemas) and `tools/list_changed` notifications

## Phase 6 – Platforms: Android and connected devices 🚧
- ✅ Platform-neutral core: `RuntimeAdapter` (desktop, server, Android), capabilities in status and `app_info`
- ✅ `services[].platforms`, `services[].background` (`keep` / `pause`), lifecycle events (`openshell lifecycle`, `POST /v1/lifecycle`)
- ✅ Core and CLI build for Android (CI); verified headless on an Android 16 emulator; usable in Termux
- ✅ Remote gateway (`runtime.remote`): app profile over MCP for other devices, pairing token, `openshell remote`
- ✅ Remote security: per-device tokens with QR pairing, IP/CIDR allowlist, rate limit + lockout, TLS (self-signed
  with pinned fingerprint or own certificate), opt-in exposure of services (HTTP with token login, raw TCP), audit
- ✅ Post-quantum remote access (default): TLS 1.3 with `X25519MLKEM768` only, 256-bit ciphers, channel-bound
  mutual authentication (HMAC over TLS exporter), `openshell remote connect | tunnel | check`; ⏳ ML-DSA
  certificates once TLS stacks support them
- ✅ Termux: `TermuxAdapter` (toolchains from `pkg`, wake lock, install hints), Android CLI in releases
- 🚧 Android app: Kotlin host + JNI bridge (`apps/android`, `crates/android`), foreground service (`specialUse`),
  notification, app manager for `.osapp` bundles, AAB build for the Play Store in CI; not yet verified on a device
- ⏳ Play Store release (developer account, upload key, store review)
- ⏳ Bundled runtimes for Android (Node.js, Python as `lib*.so`), app manager for several apps on the phone
- 🚧 Device mesh: ✅ per-device pairing (QR), ✅ TLS; ⏳ mDNS discovery, remote control API (`--device`), project
  sync and deploy (`openshell deploy --device phone`)

## Phase 7 – Ecosystem ⏳
- 🚧 SDK (`@openshell/sdk`) – runtime, window, notifications, agent actions; publish to npm
- ✅ Extension system: shell plugins are MCP servers on stdio (`plugins[]`), tools as app functions, runtime events;
  ⏳ plugin registry, UI contributions (panels, menus)
- ⏳ More templates (Next.js, FastAPI with venv, Django, Rails, .NET)
- ✅ Website: landing page, pages for users, teams, developers and AI agents, download page, searchable documentation
  (`website/`, `scripts/build-website.py`); ⏳ publish it (GitHub Pages or similar)
- ⏳ Demo video ("an agent adds a feature to a running desktop app")

## Phase 8 – Performance 🚧
Rule: no optimisation without a number. Order = expected gain per effort.

- ✅ **Benchmark script** (`scripts/bench.py`): startup until all services run, the shell's resident memory, idle CPU
  unobserved and observed, threads – measured from the OS. `--compare` fails on > 20 % regressions, `--budget` on
  absolute budgets (CI job `bench` on Windows, macOS, Linux). ⏳ 10-service scenario, log throughput.
- ✅ **Idle CPU**: the sampler rediscovers process trees from parent links only every few ticks, refreshes only known
  processes in between, and samples every 10 s instead of 2 s while nobody looks and no limit is watched (also in
  background mode).
- ⏳ **Events instead of polling** (low priority – these loops only run while waiting for a start or stop): replace the 50/100/200 ms `sleep` loops (`lib.rs`, `supervisor.rs`) with
  `watch` / `Notify`; probe readiness quickly during startup, slowly when stable (health `interval` default 5 s).
- 🚧 **Threads and memory in headless mode**: ✅ at most 4 Tokio workers (`OPENSHELL_WORKER_THREADS`); ⏳ `tokio`
  features instead of `full`, bounded log channels with backpressure, fewer allocations per log line (`Arc<str>`),
  batched log file writes.
- 🚧 **Binary size**: ✅ fat LTO and one codegen unit for releases; ⏳ `cargo bloat` / `cargo tree -d` for duplicate
  dependencies, keep the thin CLI free of server-only crates. (`panic = "abort"` stays off: a panicking task must not
  take down the supervisor of every other service.)
- ⏳ **Desktop footprint**: destroy the WebView when the window is closed to tray (today: hidden), start the WebView
  only when a frontend exists, share the WebView2 runtime.
- ⏳ **Shared runtime cache**: content-addressed store in the user directory so ten apps with the same Python/Node
  version share one copy instead of bundling ten (dev and install time; bundles still ship their own).
- ⏳ **Faster dev loop**: smarter restart (only affected services and dependents), incremental build detection.

## Phase 9 – Lightweight "Docker" features 🚧
What Docker gives that apps want – isolation, reproducibility, distribution – delivered natively and opt-in.
Already covered: declarative multi-service config, dependency order, health checks, restart policies, service URLs
(`${services.x.url}`), bundled runtimes, portable `.osapp` bundles (≈ image), per-app data directory (≈ volume).

- ✅ **Resource limits** per service (`limits`: `memory_mb`, `cpu_percent`, `processes`): Windows job object per
  service (CPU rate, process count), watchdog for memory everywhere and process count on Unix; `platform.limits`
  reports the enforcement. ✅ Linux: cgroup v2 (delegated cgroup or `systemd-run --scope`) for CPU, memory and
  processes.
- ✅ **Reproducibility**: `openshell.lock` pins runtime versions, URLs and SHA-256 per platform;
  `openshell runtime install --locked` for CI, `--update` to upgrade, `openshell doctor` reports drift.
  ⏳ Pin dependency installs (`requirements.txt`, `package-lock.json`) as well.
- ✅ **Compose-style CLI**: `up`, `down`, `ps` aliases and `exec <service> -- <cmd>` with the service's environment.
- ✅ **Isolation levels** (`isolation: none | process | sandbox`): clean environment, private temp; Linux Landlock
  (files, TCP ports), macOS `sandbox-exec`, Windows low integrity + job UI restrictions. ⏳ Linux namespaces and
  seccomp, Windows AppContainer, network restrictions on Windows.
- ✅ **Distribution**: `openshell pull` / `push` for signed `.osapp` bundles (ML-DSA-65 + Ed25519, content-addressed
  store, feeds with `downloads.json`), automatic update install. ⏳ OCI registry as transport, delta updates,
  `push --device` to a paired phone.
- ✅ **Container backend as escape hatch**: `container: { image, … }` runs a single service through Podman/Docker,
  limits mapped to the engine – without making containers a core dependency.
- ⏳ **Networking**: private loopback ports per service, only the frontend and explicit `expose` entries reachable from
  outside, service names as hostnames.

## Suggested order
1. ✅ **Done in 0.3.0:** benchmark script, idle CPU and metrics sampling, release profile, resource limits,
   `openshell.lock`, compose-style CLI.
2. ✅ **Done after 0.3.0:** post-quantum remote access, isolation levels, Linux cgroup limits, container backend,
   signed bundles with `pull`/`push`, automatic updates, deep links, shell plugins.
3. **Next:** verify the Android app on a real device, events instead of polling, `cargo install` / npm wrapper,
   networking (private ports, service names as hostnames).
4. **Later:** namespaces/seccomp and AppContainer, OCI transport and delta updates, plugin UI contributions,
   shared runtime cache.
