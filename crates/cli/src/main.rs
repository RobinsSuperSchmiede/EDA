//! `openshell` – command line interface of OpenShell.

mod commands;
mod languages;
mod output;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "openshell",
    version,
    about = "OpenShell – run any web app as a native desktop app, managed by a runtime that humans and AI agents can control.",
    after_help = "Quick start:\n  openshell create my-app && cd my-app && openshell dev\n  openshell init        # in an existing project\n\nDocs: https://github.com/RobinsSuperSchmiede/EDA"
)]
struct Cli {
    /// Project directory (default: current directory or the nearest parent with an openshell.json)
    #[arg(short, long, global = true)]
    project: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create openshell.json for an existing project (detects frontend and backend)
    Init {
        /// Overwrite an existing configuration
        #[arg(long)]
        force: bool,
        /// Application name (default: directory name)
        #[arg(long)]
        name: Option<String>,
        /// Write openshell.toml instead of openshell.json
        #[arg(long)]
        toml: bool,
    },
    /// Create a new project from a template
    ///
    /// Either from a template (`--template react-python`) or composed from building blocks
    /// (`--with frontend,database,functions`). Without both, the terminal asks which blocks you want.
    Create {
        /// Directory / name of the new project
        #[arg(required_unless_present = "list")]
        name: Option<String>,
        /// Template to use (see --list)
        #[arg(short, long, conflicts_with = "with")]
        template: Option<String>,
        /// Compose the app from building blocks: frontend, backend, database, functions (comma-separated)
        #[arg(short, long, value_delimiter = ',')]
        with: Vec<String>,
        /// Language of the backend and functions when using --with
        #[arg(long, value_enum, default_value = "python")]
        lang: commands::Lang,
        /// List available templates
        #[arg(long)]
        list: bool,
    },
    /// Add a building block to the app: frontend, backend, database or function
    Add {
        #[command(subcommand)]
        block: AddBlock,
    },
    /// Run the app in development mode (hot reload, file watching, broad agent access)
    Dev {
        /// Do not open a window; serve the frontend for the browser instead
        #[arg(long)]
        headless: bool,
    },
    /// Run the app in production mode (alias: `up`)
    #[command(visible_alias = "up")]
    Start {
        /// Do not open a window (background services, browser access)
        #[arg(long)]
        headless: bool,
        /// Return immediately instead of following the logs
        #[arg(short, long)]
        detach: bool,
    },
    /// Stop a service, or the whole shell when no service is given (alias: `down`)
    #[command(visible_alias = "down")]
    Stop { service: Option<String> },
    /// Restart a service
    Restart { service: String },
    /// Start a stopped service
    Run { service: String },
    /// Show the status of the shell and all services (alias: `ps`)
    #[command(visible_alias = "ps")]
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Run a command in a service's environment: its working directory, variables
    /// (`OPENSHELL_*`, `services[].env`, ports) and bundled runtimes in PATH.
    /// Example: `openshell exec backend -- python -m pip list`
    Exec {
        /// The service, e.g. `backend`
        service: String,
        /// Command and arguments (after `--`)
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Show service logs
    Logs {
        /// Only this service
        service: Option<String>,
        /// Keep following new lines
        #[arg(short, long)]
        follow: bool,
        /// Number of lines
        #[arg(short = 'n', long, default_value_t = 100)]
        lines: usize,
        /// Only stderr and runtime messages
        #[arg(long)]
        errors: bool,
        /// Filter (case-insensitive)
        #[arg(long)]
        grep: Option<String>,
    },
    /// Check configuration, toolchain and environment
    Doctor,
    /// Build for production: frontend (`frontend.build`) and compiled services (`services[].build`)
    Build,
    /// Build a native installer (NSIS/MSI, DMG, DEB/AppImage) or the portable app bundle (.osapp)
    Package {
        /// Format(s): nsis, msi, app, dmg, deb, rpm, appimage, bundle (portable .osapp for every host)
        #[arg(short, long)]
        target: Vec<String>,
        /// Copy the installers into this directory
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Do not run `openshell build` first
        #[arg(long)]
        skip_build: bool,
    },
    /// MCP server on stdin/stdout for AI agents (proxies to the running shell)
    Mcp {
        /// Only expose the application's own functions (for agents that use the app, not develop it)
        #[arg(long)]
        app: bool,
        /// Start the app in the background if it is not running
        #[arg(long)]
        start: bool,
        /// Agent session token (`openshell agents token`) instead of the admin token; also read
        /// from OPENSHELL_AGENT_TOKEN
        #[arg(long, env = "OPENSHELL_AGENT_TOKEN", hide_env_values = true)]
        token: Option<String>,
    },
    /// AI agents: the agent layer on/off, effective permissions, session tokens with own scopes
    Agents {
        #[command(subcommand)]
        action: Option<AgentsAction>,
    },
    /// Language runtimes shipped inside the app: list, add (download), install, remove
    Runtime {
        #[command(subcommand)]
        action: Option<RuntimeAction>,
    },
    /// Backend languages: support level, runtime they need, templates
    Languages,
    /// List agent tools and whether agents may use them
    Tools {
        #[arg(long)]
        json: bool,
    },
    /// Call an agent tool, e.g. `openshell call ui_snapshot` or `openshell call service_restart '{"name":"backend"}'`
    Call {
        tool: String,
        /// JSON arguments
        args: Option<String>,
    },
    /// List pending approval requests of agents
    Approvals,
    /// Approve a pending agent action
    Approve { id: String },
    /// Deny a pending agent action
    Deny { id: String },
    /// Show recent agent actions from the audit log
    Audit {
        #[arg(short = 'n', long, default_value_t = 30)]
        lines: usize,
    },
    /// Remote gateway: how other devices reach the app; pair, list and revoke devices
    Remote {
        #[command(subcommand)]
        action: Option<RemoteAction>,
    },
    /// Simulate an app lifecycle event: foreground, background, low-memory (tests mobile behaviour)
    Lifecycle {
        #[arg(value_parser = ["foreground", "background", "low-memory"])]
        event: String,
    },
    /// Release the app for every system: CI workflow, downloads.json and download page
    Release {
        #[command(subcommand)]
        action: ReleaseAction,
    },
    /// Install an app bundle (.osapp) on this device (desktop, server, Termux)
    Install {
        /// The .osapp file
        file: PathBuf,
        /// Start it right away (headless)
        #[arg(long)]
        start: bool,
    },
    /// List installed app bundles
    Apps,
    /// Check whether a newer release exists (`package.update_url`)
    Update {
        /// Download and verify a newer signed bundle and install it (at the next start if the
        /// app is running)
        #[arg(long)]
        install: bool,
    },
    /// Download, verify and install a signed app bundle: a .osapp URL or path, or a feed
    /// (`…/downloads.json`)
    Pull {
        source: String,
        /// Also trust this public key (`osk1:…`) for this pull
        #[arg(long)]
        trust: Vec<String>,
        /// Install even without a signature (only for bundles you built yourself)
        #[arg(long)]
        allow_unsigned: bool,
        /// Start it right away (headless)
        #[arg(long)]
        start: bool,
    },
    /// Publish this app's bundle (built and signed now, or --bundle) into a feed: a directory or
    /// an HTTP(S) URL that accepts PUT; the feed's downloads.json works as `package.update_url`
    Push {
        destination: String,
        /// An existing .osapp instead of building one
        #[arg(long)]
        bundle: Option<PathBuf>,
        /// Extra HTTP header for uploads, e.g. `Authorization: Bearer …`
        #[arg(long = "header")]
        headers: Vec<String>,
    },
    /// Open a deep link (`myapp://…`) in the running app, as if the system had opened it
    Open { url: String },
    /// Sign an app bundle: writes `<file>.sig` (ML-DSA-65 + Ed25519)
    Sign {
        file: PathBuf,
        /// Signing key file (default: OPENSHELL_SIGNING_KEY or ~/.openshell/keys/signing.key)
        #[arg(long)]
        key: Option<PathBuf>,
    },
    /// Signing keys for app bundles and updates (post-quantum)
    Keys {
        #[command(subcommand)]
        action: KeysAction,
    },
    /// Public keys whose signed bundles `openshell pull` accepts
    Trust {
        #[command(subcommand)]
        action: TrustAction,
    },
    /// Print the JSON Schema of openshell.json
    Schema,
    /// Print the guide for AI coding agents that build apps on OpenShell
    Guide,
}

#[derive(Subcommand)]
enum KeysAction {
    /// Create a signing key (default: ~/.openshell/keys/signing.key) and print its public key
    Generate {
        #[arg(long)]
        out: Option<PathBuf>,
        /// Replace an existing key
        #[arg(long)]
        force: bool,
    },
    /// Print the public key to put into `package.trusted_keys` and to give to users
    Show {
        #[arg(long)]
        key: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum TrustAction {
    /// Trust a publisher's public key (`osk1:…`)
    Add {
        key: String,
        /// A name for it, e.g. the publisher
        #[arg(long)]
        name: Option<String>,
    },
    /// List trusted keys
    List,
    /// Remove a key by name or id
    Remove { what: String },
}

#[derive(Subcommand)]
enum ReleaseAction {
    /// Write a GitHub Actions workflow that builds every platform on a tag push
    Workflow {
        /// Overwrite an existing workflow
        #[arg(long)]
        force: bool,
    },
    /// Write downloads.json and a download page (index.html) for the release files in a directory
    Manifest {
        /// Directory with installers and .osapp bundles
        #[arg(default_value = "dist")]
        dir: PathBuf,
        /// Where the files will be downloaded from, e.g. https://github.com/me/app/releases/download/v1.0.0
        #[arg(long)]
        base_url: Option<String>,
    },
}

#[derive(Subcommand)]
enum RemoteAction {
    /// Pair a device: creates its own token (shown once) and a QR code with everything it needs
    Pair {
        /// Device name, e.g. `laptop` or `phone`
        device: String,
        /// Do not print a QR code
        #[arg(long)]
        no_qr: bool,
        /// What the device may do, e.g. `read,actions` (default: everything the app grants agents)
        #[arg(long, value_delimiter = ',')]
        scopes: Vec<String>,
    },
    /// List paired devices
    Devices,
    /// Revoke a device's token
    Revoke { device: String },
    /// Lift the block of an address after too many failed logins
    Unblock { address: String },
    /// Use a remote app from this device: MCP over stdio for agents (post-quantum TLS, the token
    /// never leaves this device)
    Connect {
        /// Pairing URI from `openshell remote pair`, or `@file` containing it
        #[arg(long, env = "OPENSHELL_REMOTE", hide_env_values = true)]
        pairing: String,
        /// Accept gateways in `security: compatible` (classical key exchange, bearer tokens)
        #[arg(long)]
        compatible: bool,
    },
    /// Forward a local port to a service the remote app exposes as `tunnel`
    Tunnel {
        /// Service name on the remote app
        service: String,
        /// Pairing URI from `openshell remote pair`, or `@file` containing it
        #[arg(long, env = "OPENSHELL_REMOTE", hide_env_values = true)]
        pairing: String,
        /// Local port (default: any free port)
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Local address to listen on
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
        /// Accept gateways in `security: compatible`
        #[arg(long)]
        compatible: bool,
    },
    /// Check a connection to a remote app: key exchange, cipher, authentication of both sides
    Check {
        /// Pairing URI from `openshell remote pair`, or `@file` containing it
        #[arg(long, env = "OPENSHELL_REMOTE", hide_env_values = true)]
        pairing: String,
        /// Accept gateways in `security: compatible`
        #[arg(long)]
        compatible: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum AgentsAction {
    /// Effective permissions per mode, agent sessions and paired devices (default)
    Show,
    /// Let AI agents connect (`agents.enabled: true`)
    Enable,
    /// Close the agent layer: MCP, tools API, UI bridge and the gateway's MCP endpoint
    Disable,
    /// Create an agent session with its own token (shown once) and scopes
    Token {
        /// Session name, e.g. `claude` or `ci`
        name: String,
        /// Scopes, e.g. `read,actions` (default: everything the app grants agents)
        #[arg(long, value_delimiter = ',')]
        scopes: Vec<String>,
        /// Developer profile: all tools (`/mcp`), not only the app's functions (`/mcp/app`)
        #[arg(long)]
        full: bool,
    },
    /// List agent sessions
    Tokens,
    /// Revoke an agent session's token
    Revoke { name: String },
}

#[derive(Subcommand)]
enum RuntimeAction {
    /// Declared runtimes, installed versions and `requires` checks (default)
    List,
    /// Declare a runtime in openshell.json and download it into the project
    Add {
        /// python, node or java
        name: String,
        /// Version: major (`22`), major.minor (`3.12`) or exact
        version: Option<String>,
        /// Folder inside the project (default: runtimes/<name>)
        #[arg(long)]
        path: Option<String>,
        /// Only declare it; download later with `openshell runtime install`
        #[arg(long)]
        no_install: bool,
    },
    /// Download the declared runtimes for this system (skips installed ones)
    Install {
        /// Only this runtime
        name: Option<String>,
        /// Download again even if installed
        #[arg(long)]
        force: bool,
        /// Only install what openshell.lock pins for this system; fail instead of resolving (CI)
        #[arg(long, conflicts_with = "update")]
        locked: bool,
        /// Ignore the pins: take the newest version matching `runtimes`, then update openshell.lock
        #[arg(long)]
        update: bool,
    },
    /// Remove a runtime from openshell.json and delete its folder
    Remove {
        name: String,
        /// Keep the folder
        #[arg(long)]
        keep_files: bool,
    },
}

#[derive(Subcommand)]
enum AddBlock {
    /// A web UI in web/ (static HTML/JS, served by OpenShell)
    Frontend,
    /// An HTTP service in backend/ (port, health check, restart on change)
    Backend {
        #[arg(long, value_enum, default_value = "python")]
        lang: commands::Lang,
    },
    /// A built-in SQLite database with migrations (agents and the frontend can use it)
    Database {
        /// Database name
        #[arg(default_value = "main")]
        name: String,
    },
    /// A function for AI agents (MCP tool) implemented as a script – no server needed
    #[command(alias = "tool")]
    Function {
        /// Function name (lowercase, digits, `_`)
        name: String,
        #[arg(long, value_enum, default_value = "python")]
        lang: commands::Lang,
    },
}

fn main() {
    // sandbox launcher role (Windows: start a service at low integrity level)
    if let Some(code) = openshell_core::runtime::isolate::helper_main() {
        std::process::exit(code);
    }
    let cli = Cli::parse();
    let filter = std::env::var("OPENSHELL_LOG").unwrap_or_else(|_| "warn".into());
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_target(false)
        .init();
    output::enable_ansi();

    // The headless shell is mostly idle I/O: a few worker threads are plenty and keep the
    // footprint small on many-core machines (override with OPENSHELL_WORKER_THREADS).
    let workers = std::env::var("OPENSHELL_WORKER_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).min(4));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let result = rt.block_on(commands::run(cli.project, cli.command));
    if let Err(e) = result {
        output::error(&format!("{e:#}"));
        std::process::exit(1);
    }
    // don't wait for background tasks (stdin readers etc.)
    rt.shutdown_timeout(std::time::Duration::from_millis(200));
}

pub(crate) use AgentsAction as AgentsCmd;
pub(crate) use Command as Cmd;
pub(crate) use KeysAction as KeysCmd;
pub(crate) use ReleaseAction as ReleaseCmd;
pub(crate) use RemoteAction as RemoteCmd;
pub(crate) use RuntimeAction as RuntimeCmd;
pub(crate) use TrustAction as TrustCmd;
