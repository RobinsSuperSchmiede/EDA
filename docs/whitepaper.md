# OpenShell White Paper

**Full-stack apps that anyone can run – and that people and their own AI harnesses can keep changing, without
recompiling anything**

Version 0.3.0 · December 2026 · Status: alpha · Licence: MIT ·
Source: [github.com/RobinsSuperSchmiede/EDA](https://github.com/RobinsSuperSchmiede/EDA)

> OpenShell is developed in the repository `EDA` (the project's original codename, *Evolving Desktop App*).
> The product, the binaries and the documentation are called OpenShell.

## Abstract

A full-stack application – a web frontend, a backend in Python, Node.js, Java, C++, Go, Rust or .NET, perhaps a
database – is easy to build and hard to hand to someone else. To run it, a person needs the right interpreter, has to
start the backend, find its port, keep it running and stop it again. To change it, they need the developer's
toolchain and usually a rebuild of the whole program. Most people cannot do either, so most full-stack software never
leaves the computer it was written on.

OpenShell – the "EDA shell", short for *Evolving Desktop App* – closes both gaps. An application is a normal project
folder with one declarative file, `openshell.json`, that describes its frontend, services, databases and functions. A
generic shell, built once in Rust on Tauri 2, reads that file and does the rest: it starts and supervises every part as
a native process, shows the frontend in a native window, keeps data in the user's profile and packages the result as
an installer or a portable bundle. The user installs and opens an app like any other app; they need no programming
knowledge and no development tools.

What makes OpenShell different is that the application never becomes a sealed binary. It stays a project folder of
readable files – also inside an installer or a bundle. A person, or increasingly their own AI harness such as Claude
Code, Codex or Cursor, can change the frontend, a backend service, the database schema or the app's functions. Run in
development mode, the app picks every change up while it runs: the window reloads, services restart and compiled
services are rebuilt by the runtime. Packaging the changed app again takes one command. The shell itself is never
recompiled. A permission-checked agent layer (MCP and HTTP/JSON, with scopes, human approvals and an audit log)
gives those agents a safe, structured way to *use* an app through its own functions and to *develop* it through its
runtime, logs, files and user interface.

The same core runs on Windows, macOS, Linux, headless servers and Android. In Termux, a phone becomes a complete
development machine: an app can be created, run, changed by an AI agent and bundled without a computer, and the
bundle then runs unchanged on every other OpenShell host. In a time when software is increasingly adapted by AI
rather than shipped once and frozen, this flexibility – apps that stay open to change, on every device – is the core
idea of OpenShell.

This paper describes the problem, the design, the architecture and everything OpenShell can do as of version 0.3.0.
It is based on the source code and the reference documentation in the repository; where a feature is partial or
planned, the paper says so.

## 1. The problem

### 1.1 Full-stack apps are hard to use for anyone but their developer

Web technology has made it easy to build useful applications: a React, Vue, Svelte or plain HTML frontend and an HTTP
backend in whatever language suits the job – a Python script with a small API, a Java service, a C++ engine. With AI
coding agents, people who are not professional developers build such applications too.

Using one is another matter. A person who receives a full-stack project has to install the right runtimes, run setup
commands, start the processes in the right order, know which port to open in the browser, restart what crashes and
shut everything down again. That is a developer's routine, not a user's. The usual ways out each cover only part of
it:

| Option | What it provides | What is left to the developer – or the user |
|---|---|---|
| **Tauri** | A small native window around the system WebView, written in Rust | Starting, supervising and shipping a backend in another language |
| **Electron** | Chromium and Node.js in every copy of the app | The same, plus a large runtime footprint; non-Node backends are external |
| **Docker / Compose** | Declarative multi-service setups, isolation, images | A daemon, a VM on Windows and macOS, no window, no end-user installer – and a tool most users never install |
| **Hand-written launcher** | Whatever the team builds | Ports, health checks, restarts, logs, process-tree cleanup, packaging – per app |
| **A hosted website** | Nothing to install | A server to operate, data that leaves the user's device, no offline use |

The recurring work – the *process plumbing* behind the window – is not specific to any one application, yet every
team rewrites it, and end users are left with installation guides.

### 1.2 Compiled programs are frozen; AI-era software is not

Traditionally an application is built, packaged and frozen: changing it means getting its source, installing its
toolchain, editing, recompiling and reinstalling. Desktop frameworks inherit this – an Electron or Tauri app is
rebuilt and redistributed for every change.

AI changes the economics of change. A coding agent can add a feature, fix a bug or adapt an app to one person's
workflow in minutes. What stops this from happening in everyday software is not the agent but the program around it:
a compiled monolith gives the agent nothing to work with except a source tree and a build pipeline, and gives the
user nothing to watch except a reinstall. Software that should evolve with its user needs a different shape – parts
that stay editable while the app is installed and running, and a runtime that turns every edit into a working app
again on its own.

### 1.3 Agents need a safe way in

AI agents are also expected to *use* applications on a person's behalf ("add this to my notes") and to *develop*
them ("add a search field and check that it works"). Today they mostly do this by reading the screen and clicking,
or by being given broad shell access. The first is unreliable, the second unsafe. Agents need a structured interface
to an application's functions and runtime that is limited by permissions, can ask a human for approval and leaves an
audit trail.

### 1.4 Development is moving to every device

Phones are the computers most people carry, and they are powerful enough to run a backend, a database and a web
frontend. Yet building and running full-stack software on them has been impractical: no toolchains in the normal app
model, background limits, no way to package what was built. If an AI agent can write the code, the phone should be
able to run it, change it and share it – and the result should run on a laptop or server too, without porting.

### 1.5 What OpenShell sets out to do

> **Build the shell once. Build applications on top of it. Let people and their agents use and evolve them.**

- **Easy for users**: install and open a full-stack app like any other app – no runtimes to install, no terminal, no
  ports; data stays in the user's own profile.
- **Changeable without recompiling**: apps stay normal project folders; in development mode, edits by a person or an
  AI harness reach the running app through reloads, restarts and automatic rebuilds of individual services. The
  shell is never rebuilt, and re-packaging needs no compiler.
- **Agent-native, under control**: optional MCP and HTTP interfaces with permission scopes, approvals and an audit log.
- **Cross-platform from one project**: Windows, macOS, Linux, servers and Android through one core and platform
  adapters; portable bundles that run unchanged on every host.
- **Mobile development with AI**: create, run, change and bundle apps directly on a phone.
- **Technology-agnostic**: no assumptions about frontend frameworks, backend languages or AI vendors.

## 2. Design principles

| Principle | Consequence |
|---|---|
| **The shell is not the app** | Frontend and backend stay normal, independent projects that also run without OpenShell. The shell is never recompiled for an application; shell improvements reach every app by re-packaging. |
| **Apps stay open to change** | An app is always a project folder plus `openshell.json`, also inside an installer or bundle. In development mode interpreted parts change live and compiled services are rebuilt by the runtime – the fast, local loop AI harnesses need. |
| **Declarative, readable configuration** | One `openshell.json` (or TOML) is the only source of truth. Detection happens once, in `openshell init`, and produces a file the developer reviews. Unknown fields are errors. |
| **Native processes, not containers** | No daemon, no VM, no images. Services are ordinary processes with the user's rights; a start takes well under a second. |
| **Supervision as reconciliation** | Each service has a supervisor that drives it towards a *desired state*. Start, stop and restart are changes of that state, so races resolve naturally. |
| **Platform adapters, not platform forks** | One core for desktop, server and Android. Only command construction, capabilities and lifecycle differ. |
| **Agents are opt-in and policy-bound** | The agent layer is closed by default. When open, every tool call passes permission scopes, optional human approval and an audit log. |
| **Semantic interfaces over pixels** | Agents prefer the app's own functions; UI automation uses an accessibility-style snapshot with element references rather than screenshots. |
| **No magic, no lock-in** | Everything OpenShell does follows from the configuration. Leaving OpenShell means writing your own launcher and installer – not rewriting the app. |

## 3. Architecture overview

### 3.1 Components

```
             people                                    AI agents (Claude, OpenAI, Ollama, LM Studio, any MCP client)
                │                                                    │
        ┌───────▼────────────────────────────────────────────────────▼────────┐
        │  OpenShell desktop shell (Tauri 2)                                    │
        │  native window + WebView · tray · notifications · approval dialogs   │
        │  ┌───────────────────────────┐   ┌─────────────────────────────────┐ │
        │  │ Runtime Manager           │   │ Agent Interaction Layer          │ │
        │  │ start · health · restart  │   │ MCP + HTTP tools · UI bridge     │ │
        │  │ build · logs · metrics    │   │ capabilities · OpenAPI import    │ │
        │  │ ports · file watching     │   │ permissions · approvals · audit  │ │
        │  └─────────────┬─────────────┘   └─────────────────────────────────┘ │
        └────────────────┼─────────────────────────────────────────────────────┘
                         │ manages separate processes – never compiled into the shell
     ┌────────────┬──────┴──────┬────────────┬──────────────┐
     ▼            ▼             ▼            ▼              ▼
  frontend     backend       database     worker      local AI server
 React/Vue/  Python/Node/   SQLite/PG/    any         Ollama, LM Studio
 Svelte/HTML Java/C++/Go…   external…
```

OpenShell is a Cargo workspace. Each crate has one responsibility:

| Crate / package | Responsibility |
|---|---|
| `openshell-config` (`crates/config`) | The `openshell.json` model, validation with precise paths, `${...}` interpolation, the runtime and language tables |
| `openshell-runtime` (`crates/runtime`) | The plan (ports, URLs, probes), a supervisor per service, processes, platform adapters and capabilities, health checks, logs, metrics, resource limits, the static server, file watching, lifecycle |
| `openshell-agent` (`crates/agent`) | Permission policy, approvals, audit log, UI bridge hub and `bridge.js`, the tool catalogue, MCP JSON-RPC, AI provider discovery |
| `openshell-core` (`crates/core`) | `Shell` = runtime + agent layer; control API, remote gateway, tool implementations, OpenAPI import, built-in databases, agent sessions, bundles, MCP stdio proxy, headless runner, `runtime.json` |
| `openshell` (`crates/cli`) | The command-line interface; templates are embedded from `templates/` |
| `openshell-package` (`crates/package`) | Installers: staging, re-branding the executable icon, the Tauri bundler |
| `openshell-desktop` (`apps/desktop`) | The Tauri 2 application: window, host implementation, title-bar and tray menus, loading screen, runtime panel, `--mcp` and `--headless` modes |
| `openshell-android` (`crates/android`, `apps/android`) | JNI bridge and Kotlin host for Android |
| `@openshell/sdk` (`packages/sdk`) | Optional frontend SDK, also served by every shell at `/sdk.js` |

Data flows in one direction: CLI, SDK and agents talk to the **control API** (`crates/core/src/server.rs`, bound to
`127.0.0.1` and protected by tokens), which drives the `Shell`. The `Shell` changes desired states in the `Runtime`
(one `watch` channel per service, observed by that service's supervisor task) and routes agent calls through the
agent layer (policy → approval → tool → audit).

### 3.2 One core, three operating modes, several hosts

The same `openshell_core::Shell` runs inside the desktop application and inside the CLI. What differs is the **host**
– the implementation of the `Host` trait that provides windows, notifications and approval prompts – and the
permission defaults of the **mode**:

| Mode | Started by | Characteristics |
|---|---|---|
| **Development** | `openshell dev` | Window (or `--headless` for the browser), dev servers with hot reload, file watching, broad agent permissions |
| **Production** | `openshell start`, an installed app | Built frontend, no watching, restricted agent permissions |
| **Headless** | `--headless`, `--detach`, `my-app --mcp` | No window: a background service, a server or an on-demand MCP server |

Hosts exist for the desktop (Tauri), the terminal (headless CLI) and Android (Kotlin app via JNI).

### 3.3 Lifecycle of `openshell dev`

1. The CLI loads and validates `openshell.json`, checks that no instance runs and launches
   `openshell-desktop --project … --mode development` in its own process group.
2. The desktop shell calls `Shell::launch`: it builds the plan (ports, URLs, probes), binds the control API, writes
   `.openshell/runtime.json` and opens the main window with the loading page and an initialization script.
3. `Shell::start` sets every autostart service to *run*. Supervisors wait for dependencies, run setup and build
   steps, spawn processes, pipe logs and probe health.
4. When the frontend is healthy the window navigates to it; the injected UI bridge connects back over WebSocket.
5. File changes restart services or reload the window. Crashes lead to restarts with backoff, and to `failed` after
   too many crashes per minute.
6. The CLI follows logs and approval requests through the control API. Ctrl+C or `openshell stop` sends
   `POST /v1/shutdown`; services stop in reverse dependency order and the window closes.

### 3.4 How an app evolves with an AI harness

The separation between a prebuilt shell and an editable app is what lets an application change after it was
written – by its author, by a user, or by an AI harness acting for either of them:

1. **Open the app for development.** `openshell dev` runs the project with file watching, hot reload and broad agent
   permissions; `openshell init` makes an existing web project ready in one step and writes `AGENTS.md` and
   `CLAUDE.md`, so a coding agent finds the rules on its own.
2. **Connect the harness.** `claude mcp add my-app -- openshell mcp --project .` (or the equivalent for Codex,
   Cursor, Copilot or any MCP client) gives the agent the developer profile: status, logs, services, project files,
   UI automation and the app's own functions – each behind a permission scope, with approvals and an audit log.
3. **Change and verify.** The agent edits files with its own tools or `fs_write`. Services with `watch` restart,
   compiled services rebuild, the window reloads. The agent checks `runtime_status` and `logs_read`, then verifies
   the feature like a person would with `ui_snapshot`, `ui_click` and `ui_fill`.
4. **Hand it on.** `openshell package` or `openshell package --target bundle` produces a new installer or `.osapp`
   bundle – without compiling the shell or any desktop code. Installed apps and bundles keep their user data across
   updates.

Nothing in this loop requires the shell to be rebuilt, and nothing requires the person who asked for the change to
know how the app is built. Installed apps run in production mode – without file watching and with narrower agent
permissions (`read`, `ui`, `actions`) – so the app a user relies on does not change under them; changes happen in a
development copy and arrive as a new version.

## 4. The application model: `openshell.json`

### 4.1 Structure

An OpenShell application is a project folder with an `openshell.json` (or `openshell.toml`). The file is versioned
(`"version": 1`), validated with precise error paths, rejects unknown fields and has a JSON Schema
(`openshell schema`, `schema/openshell.schema.json`) for editor completion and for agents.

| Section | Purpose |
|---|---|
| `app` | Name, identifier, semantic version, description, icon |
| `window` | Size, title, tray, close-to-tray, own title bar (`title_bar: "overlay"`), devtools, or no window at all |
| `frontend` | What the window shows: a dev server (`command` + `url`), a URL, or built files (`dist`) served by OpenShell, with setup, build, proxy, watch and production overrides |
| `services[]` | Backends, workers, databases, AI servers – any process |
| `databases[]` | Built-in SQLite databases managed by OpenShell |
| `capabilities[]` | Functions the app offers to agents and to its own frontend |
| `tasks` | Named commands (`"test": "pytest"`) that agents may run with the `system` scope |
| `runtime` | Autostart, background mode, control port, log buffer, shutdown timeout, launch at login, remote access |
| `agents` | Opt-in switch, permissions per mode, approvals, SDK permissions, AI providers |
| `runtimes` | Language runtimes shipped inside the app (Python, Node.js, Java) |
| `package` | Installer metadata, file selection, signing, update feed |

A complete example with a dev-server frontend and a Python backend:

```json
{
  "version": 1,
  "app": { "name": "My App", "version": "1.0.0", "icon": "assets/icon.png" },
  "frontend": {
    "command": "npm run dev -- --port ${port} --strictPort",
    "cwd": "frontend",
    "port": "auto",
    "url": "http://127.0.0.1:${port}",
    "setup": { "command": "npm install", "creates": "frontend/node_modules" },
    "build": "npm run build",
    "dist": "frontend/dist",
    "proxy": { "/api": "${services.backend.url}" },
    "depends_on": ["backend"]
  },
  "services": [
    {
      "name": "backend",
      "command": ["python", "main.py"],
      "cwd": "backend",
      "port": "auto",
      "healthcheck": "http://127.0.0.1:${port}/health",
      "openapi": "/openapi.json",
      "watch": ["backend"],
      "requires": { "python": ">=3.10" },
      "limits": { "memory_mb": 512 }
    }
  ],
  "agents": { "enabled": true }
}
```

### 4.2 The app contract

A service needs to do very little to run under OpenShell:

- read its port from `PORT` and bind `127.0.0.1`,
- answer a health URL such as `/health` (or accept TCP connections on its port),
- keep its data in `OPENSHELL_DATA_DIR`.

Every process also receives `OPENSHELL=1`, `OPENSHELL_MODE`, `OPENSHELL_SERVICE`, `OPENSHELL_PROJECT_ROOT`,
`OPENSHELL_CONTROL_URL`, database paths (`OPENSHELL_DB_<NAME>`, `DATABASE_URL`) and `PYTHONUNBUFFERED=1`. The
frontend calls the backend through relative `/api` URLs, which OpenShell's static server proxies in production.

### 4.3 Variables

Ports are allocated before anything starts (`"port": "auto"`), so every URL is known up front and services can
reference each other. Commands, arguments, environment values, URLs, health checks and proxy targets can use
`${port}`, `${services.<name>.port}`, `${services.<name>.url}`, `${frontend.url}`, `${project.root}`, `${mode}` and
`${env.NAME}`; `$$` is a literal dollar sign.

### 4.4 Building blocks

An application is assembled from four independent, optional blocks:

| Block | What it is | Add it |
|---|---|---|
| **Frontend** | A web UI in the native window: static files, a dev server or a URL | `openshell add frontend` |
| **Backend** | An HTTP service in any language, supervised by OpenShell | `openshell add backend [--lang python\|node]` |
| **Database** | A built-in SQLite database with migrations | `openshell add database [name]` |
| **Functions** | Scripts that agents (and the frontend) call: JSON in on stdin, JSON out on stdout – no server | `openshell add function <name>` |

Any combination is valid: a UI that stores data without a backend, an AI interface over a database without any UI, a
pure background service, or all four. Blocks connect themselves when added – a new frontend proxies `/api` to an
existing backend, a backend receives the database path. Applications without a frontend show OpenShell's own console
(services, a database browser, functions with a *Run* button, logs, agent commands); `"window": { "enabled": false }`
runs an app in the tray only.

## 5. The runtime

The runtime (`openshell-runtime`) is the heart of OpenShell. It turns the configuration into running, observed and
recoverable processes.

### 5.1 The plan

Before anything starts, the runtime builds a **plan**: it selects the services for the current mode (`modes`) and
platform (`platforms`) – dependencies on services that are left out are dropped –, allocates ports, resolves every
`${...}` variable, derives service URLs and creates health probes. The plan is immutable while the shell runs; the
control API and agents read it as the effective configuration.

### 5.2 Supervisors and service states

Each service has its own supervisor task. External callers never set states directly: they change the service's
*desired state* (`run` or `stop`) through a `watch` channel, and the supervisor reconciles reality towards it. A
service moves through these states:

| State | Meaning |
|---|---|
| `stopped` | Not running and not supposed to run |
| `pending` | Waiting for its dependencies to become healthy |
| `setup` | Running its one-time setup command (`npm install`, skipped when `creates` exists) |
| `building` | Running its build step (compiled services) |
| `starting` | Process started, waiting for the health check |
| `running` | Running and healthy |
| `unhealthy` | Running, but the health check fails |
| `stopping` | Being stopped |
| `backoff` | Crashed; waiting before the next restart |
| `exited` / `crashed` | Exited with code 0 / with an error and not restarted |
| `failed` | Could not be started, or crashed too often |

**Dependencies.** `depends_on` orders the start: a service starts only when its dependencies are healthy, and stops
before them. Shutdown runs in reverse dependency order with a grace period (`stop_timeout_ms`, default
`runtime.shutdown_timeout_ms` = 5 s) before a forced kill.

**Health probes.** A health check is an HTTP URL (2xx/3xx is healthy) or a TCP connect; without one, the service's
port is probed over TCP. Defaults: an interval of 5 s, a timeout of 2 s, three consecutive failures before
`unhealthy`, and 60 s to become ready. All of them are configurable per service. During startup the probe polls
quickly; once the service is ready it uses the configured interval.

**Restart policies.** `restart` is `on-failure` (the default), `always` or `never`. After a crash the supervisor
waits with exponential backoff – 0.5 s, doubling per recent crash, at most 10 s – and logs why it restarts. More than
`max_restarts` crashes (default 5) within one minute mark the service `failed`, which stops crash loops.

**Setup and build steps.** One-time setup steps and build steps run *inside* the supervisor. Compile → start → watch
→ recompile is therefore one lifecycle: a compiler error becomes a `failed` state with the compiler output in the
logs, and the next file change retries. Builds run before every start in development and in `openshell build` /
`openshell package`.

**External services.** `"external": true` monitors a service that something else runs (`url` or `healthcheck`
required) without starting it.

### 5.3 Processes and process trees

Services are started as process trees and always stopped as trees, so a shell script that spawns a server does not
leave orphans:

- **Windows**: every service runs in a **job object**; child processes are created without console windows
  (`CREATE_NO_WINDOW`), and closing the job terminates the whole tree.
- **Unix**: every service gets its own **process group**; stopping signals the group, waits for the grace period and
  then kills it.

In argv form, `python` falls back to `python3` and vice versa. Detached background processes never inherit stdio
handles, so MCP clients that start OpenShell see a clean end of stream.

### 5.4 Logs

Standard output and standard error of every process are captured line by line into a **log store**: an in-memory
ring buffer (`runtime.log_buffer_lines`, default 10,000 lines) plus one file per service in `.openshell/logs/`.
Lines carry a sequence number, a timestamp, the service and the stream, and can be queried by service, sequence,
substring and errors only – from the CLI (`openshell logs backend -f --errors`), the control API, the runtime panel
and the `logs_read` agent tool. The supervisor writes its own system lines (restarts, health changes, limit
violations) into the same stream.

### 5.5 Metrics

The runtime measures CPU and resident memory of every service **as a process tree** and exposes them in
`openshell status`, `/v1/status`, the title-bar and tray menus and the runtime panel. It also reports the shell's own
footprint (memory, CPU, CPU time and sampling interval).

Sampling is designed to cost almost nothing when nobody looks. The sampler rediscovers the service trees from parent
links only every few ticks or when a service starts, refreshes only the processes it knows in between, and samples
every **2 seconds** while someone observes the services (CLI, runtime panel, API) or a resource limit has to be
enforced – otherwise every **10 seconds**.

### 5.6 Resource limits

Since 0.3.0 a service can be limited as a whole process tree:

```json
{ "name": "worker", "command": ["python", "worker.py"],
  "limits": { "memory_mb": 512, "cpu_percent": 50, "processes": 8 } }
```

| Limit | Meaning | Windows | macOS, Linux, Android |
|---|---|---|---|
| `memory_mb` | Resident memory of the whole tree | watchdog | watchdog |
| `cpu_percent` | Percent of one core (`200` = two cores) | hard (job object CPU rate) | not supported – a warning is logged |
| `processes` | Number of processes in the tree (fork-loop protection) | hard (job object) | watchdog |

*Hard* limits are enforced by the operating system. The *watchdog* measures the tree every 2 seconds and stops a
service that exceeds its limit; the service is then restarted according to its `restart` policy (crash-loop
protection applies) and `last_error` names the limit. `platform.limits` in `/v1/status` reports how each limit is
enforced on the current platform (`hard`, `watchdog` or `none`).

### 5.7 Frontend serving

OpenShell is framework-agnostic. In development it runs the frontend's own dev server (Vite, Next, Angular, …) with
hot module replacement and loads its URL. In production it serves built files with its own **static server**, which
provides an SPA fallback for client-side routes, a reverse proxy (`"proxy": { "/api": "${services.backend.url}" }`)
and the injection of the UI bridge into HTML pages – so agent UI automation also works in a normal browser
(`openshell dev --headless`). A frontend can also be any external URL.

### 5.8 File watching and hot reload

In development, `watch` paths restart a service or reload the window when files change. Changes are debounced
(400 ms), and dependency folders and build output (`node_modules`, `.git`, `__pycache__`, `target`, `.venv`, log
files) are ignored. Compiled services rebuild before they restart.

### 5.9 Built-in databases

`databases[]` declares SQLite databases that OpenShell itself manages – no database server is needed:

- the file lives in the app's data directory (per user for installed apps),
- `*.sql` migrations are applied once each, in file-name order, inside a transaction,
- services and functions get the path as `OPENSHELL_DB_<NAME>` and the main database as `DATABASE_URL`,
- the frontend uses `OpenShell.db.query/execute/schema/list` through the SDK,
- agents get `db_list`, `db_schema`, `db_query` (read-only) and `db_execute`, limited per database by
  `agent_access` (`none`, `read`, `write`).

### 5.10 Reproducible runtimes: bundled runtimes, `requires` and `openshell.lock`

An installed application should not depend on whatever interpreter happens to be on the user's machine.
OpenShell offers three mechanisms that build on each other:

1. **Bundled runtimes** (`runtimes` in `openshell.json`): `openshell runtime add python 3.12` downloads a Python
   (python-build-standalone), Node.js (nodejs.org) or Java JRE (Eclipse Temurin) into the project with SHA-256
   verification. Its executable folders come first in `PATH` for every service, setup and build step, function and
   task, and `openshell package` ships them with the app.
2. **Version requirements** (`services[].requires`, `frontend.requires`): `{ "python": ">=3.10, <3.14" }` for
   `python`, `node`, `java`, `dotnet`, `go` and `rust`, with the usual operators (`>=`, `<`, `=`, `^`, `~`).
   `openshell doctor` reports mismatches as errors (bundled runtimes included); the app logs a warning at start.
3. **`openshell.lock`** (0.3.0): `openshell runtime install` pins the exact version, download URL and SHA-256 of
   every bundled runtime per operating system and architecture. Committed to the repository, it makes every machine,
   CI run and release build download exactly the same files. `--locked` installs only pinned files and fails
   otherwise (for CI); `--update` re-resolves the newest matching version; `openshell doctor` warns when a runtime
   is not pinned or differs from its pin.

Compiled services (C++, Rust, Go, GraalVM native images, self-contained .NET) need none of this.

## 6. Platforms

### 6.1 Runtime adapters and capabilities

Platform differences that applications or agents can observe live in one place: a `RuntimeAdapter`
(`crates/runtime/src/platform.rs`) that builds every command (services, setup, build, functions, tasks) and reports
the platform's **capabilities**. The core never contains platform checks of its own.

| Adapter | Used for | Programs it may start |
|---|---|---|
| `DesktopAdapter` | Windows, macOS, Linux desktops; `server` variant without window and tray | Any program from `PATH` or the project |
| `AndroidAdapter` | The OpenShell Android app | System tools (`/system/bin`) and programs bundled with the app (`node` → `libnode.so`) |
| `TermuxAdapter` | Android inside Termux | Everything installed with `pkg install`; holds a Termux wake lock |

Capabilities are reported in `/v1/status`, `/v1/health` and the `app_info` agent tool, so an agent knows what is
possible before it tries:

| Capability | Desktop | Server | Android app | Termux |
|---|---|---|---|---|
| `processes` | `full` | `full` | `restricted` | `full` |
| `background` | `always` | `always` | `foreground_service` | `foreground_service` |
| `app_window` / `tray` | yes / yes | no / no | yes / no | no / no |
| `installers` | yes | no | no | no (`.osapp` bundles yes) |
| `toolchains` | yes | yes | no | yes |
| `wake_lock` | no | no | yes | yes |

When a command is not allowed – for example `cargo` inside the Android app, where files written at runtime cannot be
executed – the adapter returns an error that explains what to use instead.

### 6.2 Placement and lifecycle

`services[].platforms` (`desktop`, `android`, `server`) lets one project describe what runs where – a compiler
service only on the desktop, a sync worker everywhere. Hosts forward **lifecycle events** (`foreground`,
`background`, `low_memory`, `power_save`, `network`) to the runtime; services with `"background": "pause"` stop in
the background and on low memory and resume in the foreground. `Runtime::keep_alive()` lists the services that must
keep running, which the Android host uses to decide whether to hold a foreground service. Events can be simulated on
any platform with `openshell lifecycle` or `POST /v1/lifecycle`.

### 6.3 Android and Termux

The core and the CLI build for `aarch64-linux-android` and `x86_64-linux-android`, checked in CI on every push, and
were verified headless on an Android 16 emulator (static frontend, database migrations, functions through
`/system/bin/sh`, lifecycle pause and resume, the app profile served to a laptop through the remote gateway).

- **Termux** turns a phone into a development machine and host: the release ships a CLI for
  `aarch64-linux-android`, the install script detects Termux, every `pkg`-installed toolchain works,
  `openshell doctor` gives `pkg install` hints, and a wake lock keeps services running with the screen off.
- **The Android app** (`apps/android`, Kotlin, no third-party libraries) hosts the unchanged core through a JNI
  library: an app manager for `.osapp` bundles, a WebView without a JavaScript bridge for app pages, a foreground
  service (`specialUse`) with a notification and wake lock, lifecycle and network events, target SDK 36 and a
  16 KB-page-aligned native library. It builds as APK and AAB in CI; it has **not yet been verified on a real device**
  and is not in the Play Store.

### 6.4 Building on the phone with AI

Together, Termux support, the agent layer and portable bundles make the phone a place to *build* software, not only
to run it:

```bash
openshell create notes --with frontend,backend,database   # on the phone, in Termux
cd notes && openshell dev                                # dev server, file watching, agents – as on a desktop
openshell mcp --project .                                # developer profile for a coding agent running on the phone
openshell package --target bundle                        # notes-0.1.0.osapp
```

- A coding agent that runs in Termux connects to `openshell mcp` exactly as on a desktop and develops the app with
  the same 32 tools; the phone's browser shows the result.
- The app's functions are reachable from other devices through the remote gateway (app profile only, per-device
  tokens, TLS), so a laptop assistant can *use* what was built on the phone.
- The resulting `.osapp` bundle runs unchanged on a laptop, a server, another phone in Termux or the Android app.
  Platform adapters report what each host can do (`app_info`), and `services[].platforms` keeps toolchain-only
  services on the hosts that have toolchains.
- Planned: a device mesh with discovery, remote control of another device's apps and `openshell deploy --device
  phone`, so an agent can develop on one device and deploy to another.

### 6.5 Cross-platform from one project

One `openshell.json` describes the app for every host; the platform adapters decide how to start each part, and
capabilities tell the app and its agents what is available. The same project produces Windows, macOS and Linux
installers (one release workflow builds them all from a tag) and an `.osapp` bundle for servers, Termux and the
Android app. Bundled runtimes and `openshell.lock` make each build ship the same, verified interpreter.

## 7. The desktop shell

`openshell-desktop` is a generic Tauri 2 application. It contains no application logic; it hosts the `Shell` and
gives it a native face:

- **Window** from `window` settings, using the system WebView (WebView2 on Windows, WebKit on macOS, WebKitGTK on
  Linux). A **loading screen** shows startup progress and errors (for example a missing runtime) until the frontend
  is healthy.
- **Own title bar**: with `title_bar: "overlay"` the frontend draws its own bar; `window.__OPENSHELL__.window`
  offers minimize, maximize, close and the runtime menu, and `data-tauri-drag-region` moves the window. Window
  permissions are granted at runtime to the app's frontend origin only.
- **Title-bar menu and tray**: right-clicking the caption on Windows (or the tray icon everywhere, the menu bar on
  macOS) opens a menu with live service data – state, CPU, memory, uptime – and actions to restart services, open
  logs, reload, or copy the MCP command for agents.
- **Runtime panel**: services, logs, pending approvals and an *AI agents* section with the effective permissions per
  mode, agent sessions and paired devices.
- **Console** for applications without a frontend: services, a database browser, functions with *Run*, logs.
- **Notifications**, **approval dialogs**, **close to tray** and background mode, **single instance** (starting the
  app again focuses it), **launch at login** for installed apps, and HTML5 drag and drop that reaches the page.
- **Headless and MCP modes**: an installed app started with `--headless` runs without a window; `--mcp` makes it an
  MCP server that starts in the background on demand and is replaced by the window when the user opens the app.

## 8. The command-line interface

The `openshell` binary is the developer's and the operator's tool. It talks to the running shell through the control
API, whose address and token it finds in `.openshell/runtime.json`.

| Area | Commands |
|---|---|
| Create | `create` (8 templates or `--with frontend,backend,database,functions`), `add frontend\|backend\|database\|function`, `init` (detects Vite, Next, CRA, Angular, Vue frontends and Python, Node, Go, Rust, Java, C++, .NET backends), `schema`, `guide`, `languages` |
| Check | `doctor` (config, commands, folders, ports, toolchains, WebView, runtime versions and pins) |
| Run | `dev [--headless]`, `start [--headless] [--detach]`, `stop [service]`, `run <service>`, `restart <service>`; compose-style aliases `up [-d]`, `down`, `ps`; `exec <service> -- <command>` |
| Inspect | `status [--json]`, `logs [service] [-f] [--errors] [--grep]`, `audit`, `lifecycle` |
| Runtimes | `runtime`, `runtime add\|install\|remove` with `--locked` / `--update` |
| Ship | `build`, `package [-t nsis\|msi\|dmg\|deb\|rpm\|appimage\|bundle]`, `release workflow`, `release manifest`, `install <file.osapp>`, `apps`, `update` |
| Agents | `mcp [--app] [--start] [--token]`, `agents [enable\|disable\|token\|tokens\|revoke]`, `tools`, `call <tool> '<json>'`, `approvals`, `approve`, `deny` |
| Remote | `remote`, `remote pair <device> [--scopes]`, `remote devices`, `remote revoke`, `remote unblock` |

`openshell exec backend -- python -m pip list` runs a command with exactly the working directory and environment a
service gets (`OPENSHELL_*`, `PORT`, `services[].env`, bundled runtimes first in `PATH`) and passes the exit code
through – the equivalent of `docker compose exec` for native processes.

## 9. The Agent Interaction Layer

### 9.1 Opt-in

The agent layer is **closed by default**. An application opens it with `"agents": { "enabled": true }`; templates,
`openshell create`, `openshell init` and `openshell add function` write that setting, and `openshell agents enable` /
`disable` switch it. While it is closed, the MCP endpoints, the tools API, the UI bridge and the remote gateway's MCP
endpoint refuse every request and no bridge script is injected; the app, its frontend SDK and exposed services keep
working.

### 9.2 Two profiles

| | **App profile** – *use* the app | **Full profile** – *develop* the app |
|---|---|---|
| For | Assistants working with the application on a user's behalf | Coding agents building, testing and fixing it |
| Tools | The app's own functions (declared capabilities, imported OpenAPI operations, frontend actions, databases) and `app_status` | All 32 built-in tools plus one tool per capability |
| Connect | `openshell mcp --app --start`, an installed app's `--mcp`, the remote gateway | `openshell mcp`, `POST /mcp` |

The app profile is deliberately small and domain-specific: an assistant that should add a recipe sees `add_recipe`,
not a list of developer tools.

### 9.3 Transports

- **MCP over stdio** (`openshell mcp`): forwards to the running shell, reconnects automatically, lists tools even
  before the app runs and can start it on demand (`--start`). It sends `notifications/tools/list_changed` whenever the
  tool list changes.
- **MCP over Streamable HTTP**: `POST /mcp` (full) and `POST /mcp/app` (app profile) on the control API.
- **Plain HTTP/JSON**: `GET /v1/tools` and `POST /v1/tools/{name}`, so any script or non-MCP agent can use the same
  tools; `openshell call` does the same from a terminal.
- **MCP resources**: `openshell://status`, `config`, `logs`, `capabilities`, `app` and the schema of every readable
  database.

### 9.4 The tool catalogue

Each of the 32 built-in tools requires exactly one permission scope:

| Scope | Tools |
|---|---|
| `read` | `app_info`, `runtime_status`, `logs_read`, `capabilities_list`, `config_get`, `providers_list`, `audit_read`, `db_list`, `db_schema`, `db_query` |
| `ui` | `ui_pages`, `ui_snapshot`, `ui_click`, `ui_fill`, `ui_press`, `ui_read_text`, `ui_wait_for`, `ui_navigate`, `ui_reload`, `window_control`, `notify` |
| `actions` | `app_invoke` (and every capability with this scope), `db_execute` |
| `services` | `service_start`, `service_stop`, `service_restart` (wait until healthy, return recent logs on failure) |
| `files` | `fs_list`, `fs_read`, `fs_search` |
| `code` | `fs_write` |
| `system` | `task_run` (only tasks declared in the config), `ui_eval` |

### 9.5 Capabilities: the application's own functions

Agents should prefer an application's functions over its user interface – they are faster, more reliable and exactly
what the app profile exposes. Capabilities come from four sources:

1. **OpenAPI import** – `"openapi": "/openapi.json"` on a service (FastAPI, springdoc, Swashbuckle, any OpenAPI 3
   JSON). When the service becomes healthy, every operation becomes a tool: its name from `operationId`, its input
   schema from parameters and request body, `GET` as `read`, other methods as `actions`; filters and prefixes are
   configurable.
2. **Declared** in `capabilities[]`, backed by an HTTP endpoint, a **script** (`run`: JSON in on stdin, result on
   stdout, non-zero exit is an error) or a task.
3. **Databases** with `agent_access` `read` or `write`.
4. **Registered by the frontend** at runtime with `OpenShell.agent.registerAction(...)`, for actions only the page
   can perform.

Each capability appears as `cap_<name>` in the full profile, under its plain name in the app profile and through
`app_invoke`. The frontend calls the same functions with `OpenShell.invoke(name, input)`.

### 9.6 Semantic UI automation

For coding agents that need to verify a feature like a user would, `bridge.js` is injected into the desktop WebView
and into pages served by OpenShell. It connects to the shell over WebSocket and lets agents work with a semantic
snapshot instead of pixels:

```json
{
  "url": "http://127.0.0.1:52471/",
  "title": "Todo App",
  "elements": [
    { "ref": "e1", "role": "textbox", "name": "New todo", "value": "" },
    { "ref": "e2", "role": "button", "name": "Add" }
  ],
  "actions": [{ "name": "set_filter", "description": "…" }]
}
```

Agents then call `ui_click {"ref": "e2"}` or `ui_fill {"ref": "e1", "value": "…", "submit": true}`. References stay
stable while an element exists, the bridge works with any framework and in a normal browser, and password values are
never included in snapshots. A screenshot fallback for canvas-heavy interfaces is planned.

### 9.7 Permissions, approvals and audit

| Scope | Allows | Development | Production |
|---|---|---|---|
| `read` | State, logs, configuration, capability list | ✅ | ✅ |
| `ui` | UI automation, window control, notifications | ✅ | ✅ |
| `actions` | Capabilities that change data | ✅ | ✅ |
| `services` | Start, stop, restart services | ✅ | – |
| `files` | Read project files | ✅ | – |
| `code` | Write project files | ✅ | – |
| `system` | Declared tasks, JavaScript evaluation | – | – |

- **Policy**: `agents.permissions` grants scopes, as one list or per mode. Production grants less than development.
- **Approvals**: scopes in `agents.approval_required` (default `["system"]`) need a human decision – a dialog in the
  desktop app, a printed request in headless mode, `openshell approve` / `deny` or the API. Unanswered requests are
  denied after `approval_timeout_ms` (default 2 minutes).
- **Audit**: every call – allowed, denied, rejected or failed – is appended to `.openshell/audit.jsonl` with agent,
  channel, tool, scope, truncated arguments, outcome and duration (`openshell audit`).
- **Transparency**: `openshell agents`, `GET /v1/agents` and the runtime panel show the effective permissions per
  mode, the scopes that ask for approval, and every session and device with what it may effectively do. Denials name
  the scopes that were missing.

### 9.8 Agent sessions

By default an agent connected through `openshell mcp` uses the shell's admin token and the app's agent permissions.
To tell agents apart and limit each one, OpenShell issues **agent sessions**:

```bash
openshell agents token claude --scopes read,actions    # app profile, only these scopes
openshell agents token builder --full                   # developer tools as well
openshell agents revoke claude                          # stops working at once, also while the app runs
```

Session tokens (`osa_…`) are shown once and stored only as SHA-256 hashes. A session never gets more than
`agents.permissions` grants in the current mode, reaches only `/mcp/app` (with `--full` also `/mcp` and `/v1/tools`)
– never the admin API – and is audited as `session:<name>`.

### 9.9 Models and providers

OpenShell never ships or requires an AI model. It is infrastructure for any agent: Claude Code, Codex, Cursor,
Copilot, OpenAI- or Anthropic-based agents, local models or an own agent system. `providers_list` and the SDK report
configured providers (`ollama`, `lm-studio`, `openai-compatible`, `openai`, `anthropic`, `mcp`, `custom`) and detect
local Ollama (port 11434) and LM Studio (port 1234) servers with their models.

## 10. Control API and remote gateway

### 10.1 The control API

Every running shell exposes one local HTTP API that the CLI, the SDK, the desktop UI and agents share. It listens on
`127.0.0.1` only, on a random port (or `runtime.control_port`), and writes its URL and admin token to
`.openshell/runtime.json` (mode 0600 on Unix, ignored by git).

| Group | Endpoints |
|---|---|
| Health and assets | `GET /v1/health`, `GET /sdk.js`, `GET /bridge.js` |
| Runtime | `GET /v1/status`, `POST /v1/services/{name}/{start\|stop\|restart}`, `GET /v1/services/{name}/env`, `GET /v1/logs`, `POST /v1/shutdown`, `POST /v1/lifecycle`, `GET /v1/update` |
| Agents | `GET /v1/tools`, `POST /v1/tools/{name}`, `POST /mcp`, `POST /mcp/app`, `GET /v1/agents`, `GET /v1/approvals`, `POST /v1/approvals/{id}/{approve\|deny}`, `GET /v1/audit` |
| Frontend | `GET /v1/ui/bridge` (WebSocket), `GET /v1/sdk/info`, `POST /v1/sdk/call/{tool}` |
| Remote | `GET /v1/remote`, `GET`/`POST /v1/remote/devices`, `POST /v1/remote/devices/{name}/revoke`, `POST /v1/remote/unblock` |

Four kinds of token separate the callers:

| Token | Holder | Reaches |
|---|---|---|
| **Admin** | CLI and local tools (from `runtime.json`) | Everything |
| **App** | The application's own frontend | `/v1/sdk/*` and the UI bridge, limited by `agents.sdk_permissions` (default `read`, `ui`) |
| **Agent session** (`osa_…`) | One named agent | `/mcp/app`; with `--full` also `/mcp` and `/v1/tools`; with its own scopes |
| **Device** (`osd_…`) | One paired remote device | The remote gateway and exposed services; with its own scopes |

Requests with a foreign `Host` header (DNS rebinding) or a non-allow-listed `Origin` (other websites in the user's
browser) are rejected with 403.

### 10.2 The remote gateway

`runtime.remote` makes an application usable from other devices – a laptop agent using an app hosted on a phone, a
browser opening a site the phone serves, a desktop tool using a database on a server. The gateway is a **separate
listener** (default port 7420) with only three endpoints: `GET /v1/health`, `GET /v1/remote/info` and
`POST /mcp/app`. It exposes the app profile – never developer tools, files, logs or the admin API – and the local control
API is never reachable from other devices.

Optionally, individual services can be **exposed** on their own ports: `http` (websites and APIs, forwarded
unchanged including WebSockets and uploads, with token login by header, `HttpOnly` cookie or a one-time
`?openshell_token=`) or raw `tcp` (PostgreSQL, Redis, MQTT, …, protected by the address allowlist).

Every security layer is off by default and can be switched on separately:

| Layer | Setting |
|---|---|
| Off by default | `enabled` |
| Bind address (e.g. a Tailscale address for VPN-only access) | `bind` |
| Opt-in per service | `expose[]` |
| IP / CIDR allowlist, per gateway and per exposed port | `allow`, `expose[].allow` |
| Per-device tokens with QR pairing, stored hashed, revocable one by one; optional refusal of the shared token | `openshell remote pair`, `shared_token: false` |
| Per-device scopes | `openshell remote pair <device> --scopes read` |
| Rate limit and lockout after failed logins | `rate_limit` |
| TLS: self-signed with a pinned SHA-256 fingerprint, or an own certificate | `tls` |
| Browser protection (requests with an `Origin` header are rejected) | always on |
| Audit with the device name (channel `remote`) | always on |

`openshell remote pair laptop` prints the device's token once, the MCP endpoint, the TLS fingerprint, links to
exposed services and a QR code with a pairing URI (`openshell://pair?...`). A device mesh – mDNS discovery, a remote
control API for other devices' apps, project sync and deployment – is in progress; pairing and TLS are done.

## 11. The frontend SDK

The SDK (`@openshell/sdk`, plain ESM with TypeScript declarations) is optional: a frontend works unchanged inside
and outside OpenShell. Every shell serves it at `{control_url}/sdk.js`, so no installation is required. It offers:

- `OpenShell.available`, `mode`, `host` and `info()`,
- runtime status, logs and service control (`runtime.status/logs/restart/start/stop`),
- window control and native notifications,
- the built-in databases (`db.list/query/execute/schema`),
- the app's functions (`invoke(name, input)`) and AI providers (`providers()`),
- frontend actions for agents (`agent.registerAction/unregisterAction`),
- any tool allowed by `agents.sdk_permissions` (`call(tool, args)`).

Calls use the app token and the SDK policy; failures throw `OpenShellError`.

## 12. Packaging and distribution

### 12.1 Installers without per-app compilation

`openshell package` builds the app (`frontend.build`, `services[].build`), stages the shipped files into `app/`,
copies the generic `openshell-desktop` binary, renames it after the app and **re-brands its icon** (editing the
executable's resources – no compiler involved), and runs the Tauri bundler:

| Platform | Formats | Default |
|---|---|---|
| Windows | `nsis` (per-user `setup.exe`, no admin rights), `msi` | `nsis` |
| macOS | `app`, `dmg` | `app`, `dmg` |
| Linux | `deb`, `rpm`, `appimage` | `deb`, `appimage` |

Because no application code is compiled into the shell, every application gets shell improvements by re-packaging.
File selection uses sensible excludes (`.git`, `node_modules`, virtualenvs, caches) plus `include` / `exclude` globs.

### 12.2 Installed application behaviour

An installed app starts in production mode with the production agent permissions. All state – logs, audit log,
`runtime.json` and the `data/` directory that services receive as `OPENSHELL_DATA_DIR` – lives in a per-user
directory named after the bundle identifier, never in the installation directory, so data survives updates and
uninstalls. The app is a single instance, can run headless (`--headless`) and is an MCP server itself (`--mcp`).

### 12.3 Portable bundles, releases, signing and updates

- **`.osapp` bundles** (`openshell package --target bundle`): a zip with the shipped files and
  `openshell-bundle.json`. It runs unchanged on every OpenShell host – the Android app, Termux, servers and desktops
  with the CLI (`openshell install my-app.osapp --start`). Installing a newer bundle keeps the app's data.
- **One download link per system**: `openshell release workflow` writes a GitHub Actions workflow that, on a tag
  push, builds Windows, macOS (arm64 and x64) and Linux installers plus the bundle (installing bundled runtimes on
  each build machine) and publishes them with `downloads.json` (platform, architecture, size, SHA-256) and a download
  page that offers the visitor's system first. `openshell release manifest` produces the same for any web server.
- **Code signing**: Windows (certificate thumbprint or any signing command, RFC 3161 timestamps) and macOS (signing
  identity, hardened runtime, notarisation). Secrets stay in the environment or certificate store; certificates are
  the publisher's own.
- **Update checks**: `package.update_url`, `openshell update` and `GET /v1/update` compare the running version with
  the newest release and return the right download. Automatic installation of updates is planned.

## 13. Templates and material for AI harnesses

`openshell create` embeds eight templates – `vanilla-python` (default), `react-python`, `react-node`, `vue-python`,
`svelte-go`, `vanilla-java`, `vanilla-cpp` and `custom` – plus composable building blocks (frontend, Python and Node.js
backends, database, Python and Node.js functions). Every template is created, started headless, checked for healthy
services, loaded and called as an agent on Windows, macOS and Linux in CI (`scripts/e2e-templates.py`).

OpenShell is prepared for AI coding agents that build applications on it:

- every new project receives an `AGENTS.md` and a `CLAUDE.md` describing the contract and the verification commands,
- `openshell guide` prints the complete guide for building apps (`docs/ai/app-development.md`),
- `llms.txt` and `llms-full.txt` provide the documentation in LLM-friendly form,
- the JSON Schema and `openshell doctor` give agents precise feedback on configuration errors.

## 14. Security model

### 14.1 Threats considered

- Other websites in the user's browser attacking the loopback API (CSRF, DNS rebinding).
- An application's frontend page trying to escalate its privileges.
- Agents acting outside their remit, whether by mistake or through prompt injection.
- Path traversal through file tools.
- Unauthorised access from the network when remote access is enabled.
- Injection through configuration shipped in installers.

### 14.2 Controls

| Area | Control |
|---|---|
| Control API | Loopback only; bearer tokens; admin token file with mode 0600; `Host` and `Origin` checks; CORS allow-list |
| Frontend | Separate app token limited to `/v1/sdk/*` and the bridge with `agents.sdk_permissions`; frontends loaded from http(s) URLs get no Tauri IPC access; window permissions only for the app's own origin |
| Agents | Off by default; exactly one scope per tool; production defaults to `read`, `ui`, `actions`; approvals for critical scopes; append-only audit log; per-agent session tokens stored hashed |
| Files | Project-scoped: absolute paths, `..`, symlink escapes and OpenShell's state directory are rejected; `fs_write` also protects `.git` |
| Commands | No arbitrary shell commands for agents – only tasks declared in the config, under the `system` scope |
| Remote | Separate listener exposing only the app profile; tokens per device; allowlist; rate limit and lockout; TLS with pinning; browser requests rejected; audited |
| Resources | Per-service limits on memory, CPU and process count stop runaway services and fork loops |
| Supply chain | Bundled runtimes verified by SHA-256 and pinned in `openshell.lock`; release checksums in `SHA256SUMS.txt` |

### 14.3 Limits

The permission layer governs **cooperating agents**. A local process running as the same user can read
`runtime.json` and is out of scope: OpenShell is not a sandbox against local malware, and services run with the
user's rights. Exposed HTTP ports check the token on the first request of a connection; raw TCP ports rely on the
allowlist. Optional isolation levels (namespaces with Landlock/seccomp on Linux, AppContainer on Windows, sandbox
profiles on macOS) are on the roadmap. Vulnerabilities are reported privately through GitHub security advisories.

## 15. Performance

OpenShell aims to cost a few megabytes and a fraction of a percent of one core, not a virtualisation stack. The rule
in the project is *no optimisation without a number*: `scripts/bench.py` measures from the operating system's view,
and the CI job `bench` fails on regressions and absolute budgets on Windows, macOS and Linux.

Measured on Windows 11 with `examples/todo-app` (`openshell dev --headless`, Python backend), median of three runs:

| Metric | 0.2.1 | 0.3.0 |
|---|---|---|
| Start until all services are `running` | 472 ms | 461 ms |
| Shell memory (resident, without the app's services) | 16.0 MB | 15.3 MB |
| Idle CPU, nobody watching | 1.02 % of one core | **0.23 %** |
| Idle CPU, status polled every 2 s | 0.78 % | 0.55 % |
| Threads of the shell process | 32 | **14** |
| `openshell` binary | 33.4 MB | **28.7 MB** |

The gains in 0.3.0 come from the adaptive metrics sampler (section 5.5), at most four Tokio worker threads for the CLI
and the headless shell (`OPENSHELL_WORKER_THREADS` overrides it) and release builds with fat LTO and one codegen unit.

## 16. Comparison

| | Tauri | Electron | Docker Compose | **OpenShell** |
|---|---|---|---|---|
| Native window | ✅ | ✅ | – | ✅ (Tauri 2) |
| Backend in any language, supervised | – | – | ✅ | ✅ |
| Health checks, restarts, dependency order | – | – | ✅ | ✅ |
| Runs without daemon or VM | ✅ | ✅ | – | ✅ |
| End-user installers per OS | ✅ | ✅ | – | ✅ (no per-app compilation) |
| Ships interpreters with the app | – | Node.js only | via images | ✅ Python, Node.js, JRE, pinned |
| Isolation | – | – | ✅ | resource limits; isolation levels planned |
| Agent interface with permissions | – | – | – | ✅ (opt-in) |

Use Tauri directly when the app is a frontend plus Rust. Use Electron when every copy needs the same Chromium and
Node.js. Use containers to deploy server software on machines you control. OpenShell is for a web frontend plus a
backend in another language that should become one installable application – *like Compose, but native processes on
the user's machine, with a window and an installer*.

## 17. Status and roadmap

OpenShell is **alpha** (0.3.0). The configuration format and some APIs may change before 1.0.

| Area | State |
|---|---|
| Runtime, desktop shell, CLI, both MCP profiles, approvals, NSIS installers | Tested end to end on Windows 11 with services in Python, Node.js, Java and C++ |
| macOS and Linux | Build and run the test suite and every template in CI; little manual testing of real apps |
| Bundled runtimes, `openshell.lock`, resource limits, compose-style CLI, agent sessions, remote access, bundles, release workflow, signing | Released in 0.3.0, covered by tests; limited real-world use so far |
| Android app | Builds in CI; not yet verified on a device; not in the Play Store |
| Automatic update installation, deep links, screenshot fallback, runtimes inside the Android app, device mesh discovery | Planned |

Next on the roadmap: event-driven waiting instead of short polling loops, `cargo install` and npm distribution,
automatic updates, deep links, the Android app on real devices and CPU limits on Linux. Later: optional isolation
levels per service, signed bundle distribution (`openshell pull` / `push`), an optional container backend for
individual services, an extension system and a shared runtime cache. See the [roadmap](../ROADMAP.md).

## 18. Conclusion

OpenShell treats the work behind a window – starting, supervising, observing, limiting and shipping the processes
an application is made of – as infrastructure that should be built once rather than by every team. A single readable
configuration replaces launcher scripts, a generic Tauri shell replaces per-app native code, and a platform-neutral
core carries the same application from a laptop to an installer, a server or a phone.

The result is that a full-stack application becomes something an ordinary user can install and open without any
technical knowledge, while it stays something a person or their own AI harness can keep changing – without
recompiling a program. In a time when software is increasingly adapted by AI instead of shipped once and frozen,
that flexibility matters more than any single feature: apps that evolve with their users, built and changed wherever
those users are, including on the phone in their pocket.

On top of that runtime, OpenShell gives AI agents a structured, permissioned and audited way to use applications
through their own functions and to develop them through their runtime, files and interface. Because the agent layer is
opt-in and policy-bound, an application can benefit from agents without handing them the user's computer.

## Further reading

- [Getting started](getting-started.md) and the [tutorial](tutorial.md)
- [Building blocks](building-blocks.md) and [languages](languages.md)
- [Configuration reference](configuration.md), [CLI](cli.md), [frontend SDK](sdk.md), [control API](control-api.md)
- [Agent Interaction Layer](agents.md) and the [guide for AI coding agents](ai/app-development.md)
- [Installers and releases](installers.md), [platforms](platforms.md), [remote access](remote-access.md),
  [Android app](android-app.md)
- [Architecture](../ARCHITECTURE.md), [security policy](../SECURITY.md), [changelog](../CHANGELOG.md)
