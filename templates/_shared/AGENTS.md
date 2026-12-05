# AGENTS.md – {{app_name}}

This is an **OpenShell application**. OpenShell (desktop shell + runtime) runs the web frontend in a native window
and supervises the services listed in `openshell.json`. You edit the application; OpenShell starts, restarts and
reloads it. Full guide: run `openshell guide` (or read docs/ai/app-development.md in the OpenShell repository).

## Commands

```bash
openshell dev --headless      # run without window (start it in the background – it blocks); prints the frontend URL
openshell dev                 # run with the native window
openshell status              # all services must be "running"
openshell logs --errors       # stderr + runtime messages (compiler errors, crashes)
openshell logs <service> -n 50
openshell restart <service>   # usually not needed: watched files restart services automatically
openshell call <tool> '<json>'  # e.g. ui_snapshot, ui_click, cap_<capability>, capabilities_list
openshell doctor              # config + toolchain check
openshell add frontend | backend [--lang node] | database [name] | function <name>   # add a building block
openshell stop
openshell build && openshell package   # production build + native installer
openshell package --target bundle       # portable .osapp (Android app, Termux, servers)
```

## Rules for this app

1. Services read their port from `PORT` and bind to `127.0.0.1`; keep `"port": "auto"` in `openshell.json`.
2. HTTP services keep answering `GET /health` with 200.
3. Store data in the directory from `OPENSHELL_DATA_DIR` – never next to the code (watched folders restart services).
4. Log to stdout/stderr, unbuffered.
5. The frontend calls the backend with relative URLs (`/api/...`); OpenShell proxies them.
6. Every user-facing function should also be an agent capability: add it to `capabilities` in `openshell.json`
   (HTTP endpoint or task), import it via `"openapi"`, or register it in the frontend with
   `OpenShell.agent.registerAction`. Test with `openshell call cap_<name> '<json>'`.
7. Do not edit `.openshell/` (runtime state).
8. Use only the building blocks the task needs: a frontend can store data in the built-in database
   (`OpenShell.db`), agent functions can be plain scripts (`"run"`), no backend is required for either.
   Schema changes go into new files in the migrations folder.
9. The app may also run on Android or a server (`openshell call app_info` → `platform`). On Android only system
   tools and bundled programs start: prefer static frontends, the database and functions, and mark services that
   need a toolchain with `"platforms": ["desktop", "server"]`. In Termux (`toolchains: true`) every installed
   runtime works.
10. Services stay on `127.0.0.1`. To make one reachable from other devices, add it to `runtime.remote.expose`
    (token login, allowlist, TLS) instead of binding it to `0.0.0.0`.
11. The agent layer is opt-in: `"agents": { "enabled": true }` must stay in `openshell.json` for MCP, `openshell
    call` and the UI bridge to work (`openshell agents` shows what agents may do).
12. Pin runtime versions a service needs with `"requires": { "python": ">=3.10" }`; to ship Python, Node.js or a
    JRE with the app, use `openshell runtime add python|node|java` instead of asking users to install them, and
    commit `openshell.lock` (exact versions and checksums).
13. Limit heavy workers with `"limits": { "memory_mb": 512, "cpu_percent": 50, "processes": 8 }`; run one-off
    commands in a service's environment with `openshell exec <service> -- <command>`.
14. Services that run untrusted input or third-party code get `"isolation": "sandbox"` (writes only to the data
    directory and `sandbox.write`); software that needs a container gets `"container": { "image": … }` instead
    of a Docker setup outside the app.
15. Extend the shell with existing MCP servers as `plugins` rather than custom glue code; use
    `app.url_schemes` + `OpenShell.onDeepLink` for links into the app.

## Verify a change

1. `openshell status` – everything `running`; otherwise `openshell logs --errors`.
2. Call the endpoint or capability (`openshell call cap_<name> ...`).
3. Check the UI: `openshell call ui_snapshot`, then `ui_fill` / `ui_click` with the element refs (requires the window,
   or a browser tab for frontends served by OpenShell).

## Project layout

See `openshell.json` for the authoritative list of services, ports, health checks, watch paths and capabilities.
