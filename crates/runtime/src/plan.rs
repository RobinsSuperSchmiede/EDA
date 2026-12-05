//! Turns the declarative configuration into concrete, fully resolved service
//! definitions: ports are allocated, variables interpolated, probes derived.

use crate::health::{Probe, ProbeConfig};
use crate::process::free_port;
use anyhow::{anyhow, bail, Result};
use openshell_config::{
    interpolate, startup_order, BackgroundPolicy, BuildWhen, CommandSpec, FrontendPlan, HealthCheckSpec,
    Mode, Platform, PortSpec, Project, RestartPolicy, FRONTEND_SERVICE,
};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum DefKind {
    /// A local process managed by the runtime.
    Process { command: CommandSpec, args: Vec<String> },
    /// Running elsewhere; only monitored.
    External,
    /// Static files served by the built-in web server.
    Static { dist: PathBuf, proxy: Vec<(String, String)> },
}

#[derive(Debug, Clone)]
pub struct SetupDef {
    pub command: CommandSpec,
    pub creates: Option<PathBuf>,
    pub cwd: PathBuf,
}

/// Build step of a compiled service.
#[derive(Debug, Clone)]
pub struct BuildDef {
    pub command: CommandSpec,
    pub cwd: PathBuf,
    /// Run automatically before each start (depends on mode and `on_start`).
    pub on_start: bool,
}

#[derive(Debug, Clone)]
pub struct ServiceDef {
    pub name: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub kind: DefKind,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    pub port: Option<u16>,
    pub url: Option<String>,
    pub probe: ProbeConfig,
    pub restart: RestartPolicy,
    pub max_restarts: u32,
    pub depends_on: Vec<String>,
    pub autostart: bool,
    pub setup: Option<SetupDef>,
    pub build: Option<BuildDef>,
    pub watch: Vec<PathBuf>,
    pub stop_timeout: Duration,
    pub is_frontend: bool,
    /// Behaviour while the app is in the background (mobile platforms).
    pub background: BackgroundPolicy,
    /// Resource limits for the process tree (`None` or empty: unlimited).
    pub limits: Option<openshell_config::LimitsConfig>,
    /// `services[].isolation` (`none` for containers, the frontend and external services).
    pub isolation: openshell_config::IsolationLevel,
    /// Extra writable directories for `isolation: sandbox` (absolute).
    pub sandbox_write: Vec<PathBuf>,
    pub network: openshell_config::NetworkPolicy,
    /// Set when the service runs in a container: how to stop and remove it.
    pub container: Option<ContainerDef>,
}

/// A service started as `<engine> run … <image>`.
#[derive(Debug, Clone)]
pub struct ContainerDef {
    /// Resolved `podman` / `docker` program.
    pub engine: PathBuf,
    /// Container name (`openshell-<app>-<service>`), used to stop and remove it.
    pub name: String,
}

impl ServiceDef {
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            DefKind::Process { .. } => "process",
            DefKind::External => "external",
            DefKind::Static { .. } => "static",
        }
    }

    pub fn command_display(&self) -> Option<String> {
        match &self.kind {
            DefKind::Process { command, args } => {
                let mut s = command.display();
                for a in args {
                    s.push(' ');
                    s.push_str(a);
                }
                Some(s)
            }
            DefKind::Static { dist, .. } => Some(format!("static {}", dist.display())),
            DefKind::External => None,
        }
    }
}

/// Resolved plan for a project in a mode on the desktop, in startup order (frontend last).
/// The container engine to use: the configured one, else Podman if installed, else Docker.
pub fn container_engine(pref: openshell_config::ContainerEngine) -> PathBuf {
    use openshell_config::ContainerEngine as E;
    let find = |n: &str| which::which(n).ok();
    match pref {
        E::Podman => find("podman").unwrap_or_else(|| "podman".into()),
        E::Docker => find("docker").unwrap_or_else(|| "docker".into()),
        E::Auto => find("podman").or_else(|| find("docker")).unwrap_or_else(|| "docker".into()),
    }
}

/// `openshell-<app>-<service>` with only `[a-z0-9-]`.
pub fn container_name(app: &str, service: &str) -> String {
    let slug: String = app
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    format!("openshell-{}-{service}", if slug.is_empty() { "app" } else { &slug })
}

/// `<engine> run …` up to and including the image.
#[allow(clippy::too_many_arguments)]
fn container_command(
    app: &str,
    service: &str,
    c: &openshell_config::ContainerConfig,
    own: Option<u16>,
    env: &BTreeMap<String, String>,
    limits: Option<&openshell_config::LimitsConfig>,
    root: &std::path::Path,
    resolve: impl Fn(&str) -> Result<String>,
) -> Result<(ContainerDef, Vec<String>)> {
    let engine = container_engine(c.engine);
    let name = container_name(app, service);
    let mut a: Vec<String> = vec![
        engine.display().to_string(),
        "run".into(),
        "--rm".into(),
        "--init".into(),
        "--name".into(),
        name.clone(),
        "--label".into(),
        format!("openshell.app={app}"),
        "--label".into(),
        format!("openshell.service={service}"),
        format!("--pull={}", c.pull.as_str()),
        "--add-host=host.docker.internal:host-gateway".into(),
    ];
    if let (Some(cp), Some(hp)) = (c.port, own) {
        a.extend(["-p".into(), format!("127.0.0.1:{hp}:{cp}")]);
    }
    // values come from the engine client's environment (set by the supervisor), so secrets do
    // not appear in the process list
    for k in env.keys() {
        a.extend(["-e".into(), k.clone()]);
    }
    for v in &c.volumes {
        let v = resolve(v)?;
        // host part ends at the `:` before the container path (`/…`); keep drive letters
        let split = v.match_indices(":/").map(|(i, _)| i).find(|i| *i > 1).unwrap_or(0);
        let (host, rest) = if split > 0 {
            (v[..split].to_string(), v[split..].to_string())
        } else {
            (v.clone(), String::new())
        };
        let named = !host.contains(['/', '\\']) && !host.starts_with('.');
        let host = if named || std::path::Path::new(&host).is_absolute() {
            host
        } else {
            root.join(&host).display().to_string()
        };
        a.extend(["-v".into(), format!("{host}{rest}")]);
    }
    if let Some(l) = limits {
        if let Some(mb) = l.memory_mb {
            a.push(format!("--memory={mb}m"));
            a.push(format!("--memory-swap={mb}m"));
        }
        if let Some(pct) = l.cpu_percent {
            a.push(format!("--cpus={:.2}", pct as f64 / 100.0));
        }
        if let Some(n) = l.processes {
            a.push(format!("--pids-limit={n}"));
        }
    }
    for x in &c.args {
        a.push(resolve(x)?);
    }
    a.push(resolve(&c.image)?);
    Ok((ContainerDef { engine, name }, a))
}

pub fn build_plan(project: &Project, mode: Mode) -> Result<Vec<ServiceDef>> {
    build_plan_for(project, mode, Platform::Desktop)
}

/// Resolved plan for a project in a mode on a platform. Services limited to other platforms
/// (`platforms`) are left out, like services limited to other modes.
pub fn build_plan_for(project: &Project, mode: Mode, platform: Platform) -> Result<Vec<ServiceDef>> {
    let cfg = &project.config;
    let root = project.root.clone();
    let shutdown = Duration::from_millis(cfg.runtime.shutdown_timeout_ms);

    let enabled: Vec<_> =
        cfg.services.iter().filter(|s| s.enabled_in(mode) && s.runs_on(platform)).cloned().collect();
    let enabled_names: Vec<String> = enabled.iter().map(|s| s.name.clone()).collect();

    // 1. ports
    let mut ports: HashMap<String, u16> = HashMap::new();
    let alloc = |spec: &Option<PortSpec>| -> Result<Option<u16>> {
        match spec {
            None => Ok(None),
            Some(p) if p.is_auto() => Ok(Some(free_port()?)),
            Some(p) => Ok(p.fixed()),
        }
    };
    for s in &enabled {
        if let Some(p) = alloc(&s.port)? {
            ports.insert(s.name.clone(), p);
        }
    }
    let fe_plan = cfg.frontend.as_ref().and_then(|f| f.plan(mode));
    if let (Some(fe), Some(plan)) = (&cfg.frontend, &fe_plan) {
        let port = match plan {
            FrontendPlan::Static { .. } => Some(alloc(&fe.port)?.unwrap_or(free_port()?)),
            FrontendPlan::Process { .. } => alloc(&fe.port)?,
            FrontendPlan::External { .. } => None,
        };
        if let Some(p) = port {
            ports.insert(FRONTEND_SERVICE.into(), p);
        }
    }

    // 2. URLs (may reference each other -> fixpoint)
    let root_str = root.display().to_string();
    let base_lookup = |own: Option<u16>, urls: &HashMap<String, String>, key: &str| -> Option<String> {
        let parts: Vec<&str> = key.split('.').collect();
        match parts.as_slice() {
            ["port"] => own.map(|p| p.to_string()),
            ["mode"] => Some(mode.to_string()),
            ["project", "root"] => Some(root_str.clone()),
            ["env", name] => std::env::var(name).ok().or(Some(String::new())),
            ["services", name, "port"] => ports.get(*name).map(|p| p.to_string()),
            ["services", name, "url"] => urls.get(*name).cloned(),
            ["frontend", "url"] => urls.get(FRONTEND_SERVICE).cloned(),
            _ => None,
        }
    };

    let mut url_templates: Vec<(String, Option<String>)> =
        enabled.iter().map(|s| (s.name.clone(), s.url.clone())).collect();
    if let Some(plan) = &fe_plan {
        let t = match plan {
            FrontendPlan::Process { url, .. } | FrontendPlan::External { url } => Some(url.clone()),
            FrontendPlan::Static { .. } => None,
        };
        url_templates.push((FRONTEND_SERVICE.into(), t));
    }
    let mut urls: HashMap<String, String> = HashMap::new();
    for (name, template) in &url_templates {
        if template.is_none() {
            if let Some(p) = ports.get(name) {
                let suffix = if name == FRONTEND_SERVICE { "/" } else { "" };
                urls.insert(name.clone(), format!("http://127.0.0.1:{p}{suffix}"));
            }
        }
    }
    loop {
        let mut progress = false;
        for (name, template) in &url_templates {
            if urls.contains_key(name) {
                continue;
            }
            if let Some(t) = template {
                let own = ports.get(name).copied();
                if let Ok(v) = interpolate(t, |k| base_lookup(own, &urls, k)) {
                    urls.insert(name.clone(), v);
                    progress = true;
                }
            }
        }
        if !progress {
            break;
        }
    }
    for (name, template) in &url_templates {
        if let (Some(t), false) = (template, urls.contains_key(name)) {
            let own = ports.get(name).copied();
            let err = interpolate(t, |k| base_lookup(own, &urls, k)).unwrap_err();
            bail!("cannot resolve url of `{name}`: {err}");
        }
    }

    let resolve = |own: Option<u16>, text: &str, what: &str| -> Result<String> {
        interpolate(text, |k| base_lookup(own, &urls, k)).map_err(|e| anyhow!("{what}: {e}"))
    };
    let resolve_cmd = |own: Option<u16>, c: &CommandSpec, what: &str| -> Result<CommandSpec> {
        Ok(match c {
            CommandSpec::Shell(s) => CommandSpec::Shell(resolve(own, s, what)?),
            CommandSpec::Argv(v) => {
                CommandSpec::Argv(v.iter().map(|a| resolve(own, a, what)).collect::<Result<_>>()?)
            }
        })
    };
    let resolve_path = |p: &Option<String>| -> PathBuf {
        match p {
            Some(p) => {
                let pb = PathBuf::from(p);
                if pb.is_absolute() {
                    pb
                } else {
                    root.join(pb)
                }
            }
            None => root.clone(),
        }
    };
    let probe_from = |own: Option<u16>,
                      hc: &Option<HealthCheckSpec>,
                      fallback: Probe,
                      what: &str|
     -> Result<ProbeConfig> {
        match hc {
            Some(spec) => {
                let h = spec.normalized();
                let probe = if let Some(u) = &h.http {
                    Probe::Http { url: resolve(own, u, what)?, accept_any: false }
                } else if let Some(t) = &h.tcp {
                    Probe::Tcp { addr: resolve(own, t, what)? }
                } else {
                    fallback
                };
                Ok(ProbeConfig {
                    probe,
                    interval: Duration::from_millis(h.interval_ms),
                    timeout: Duration::from_millis(h.timeout_ms),
                    failure_threshold: h.failure_threshold.max(1),
                    ready_timeout: Duration::from_millis(h.ready_timeout_ms),
                })
            }
            None => Ok(ProbeConfig { probe: fallback, ..ProbeConfig::none() }),
        }
    };

    // 3. service definitions
    let mut defs = Vec::new();
    for name in startup_order(&enabled) {
        let s = enabled.iter().find(|s| s.name == name).expect("service");
        let own = ports.get(&s.name).copied();
        let what = |f: &str| format!("services.{}.{f}", s.name);
        let mut env = BTreeMap::new();
        for (k, v) in &s.env {
            env.insert(k.clone(), resolve(own, v, &what(&format!("env.{k}")))?);
        }
        if let Some(p) = own {
            env.entry("PORT".into()).or_insert_with(|| p.to_string());
        }
        let url = urls.get(&s.name).cloned();
        let mut container = None;
        if s.container.is_some() {
            // inside the container, the program listens on the container port and reaches the
            // host's services through the engine's host alias
            for v in env.values_mut() {
                *v = v
                    .replace("://127.0.0.1:", "://host.docker.internal:")
                    .replace("://localhost:", "://host.docker.internal:");
            }
            if let Some(cp) = s.container.as_ref().and_then(|c| c.port) {
                env.insert("PORT".into(), cp.to_string());
            }
        }
        let mut limits = s.limits.clone().filter(|l| !l.is_empty() && !s.external);
        let kind = if s.external {
            DefKind::External
        } else if let Some(c) = &s.container {
            let (def, argv) =
                container_command(&cfg.app.name, &s.name, c, own, &env, limits.as_ref(), &root, |text| {
                    resolve(own, text, &what("container"))
                })?;
            let mut argv = argv;
            if let Some(cmd) = &s.command {
                match resolve_cmd(own, cmd, &what("command"))? {
                    CommandSpec::Shell(line) => argv.extend(["sh".into(), "-c".into(), line]),
                    CommandSpec::Argv(v) => argv.extend(v),
                }
            }
            for a in &s.args {
                argv.push(resolve(own, a, &what("args"))?);
            }
            container = Some(def);
            // the engine enforces the limits inside the container
            limits = None;
            DefKind::Process { command: CommandSpec::Argv(argv), args: vec![] }
        } else {
            DefKind::Process {
                command: resolve_cmd(own, s.command.as_ref().expect("validated"), &what("command"))?,
                args: s.args.iter().map(|a| resolve(own, a, &what("args"))).collect::<Result<_>>()?,
            }
        };
        let fallback = match (own, &url, s.external) {
            (Some(p), _, false) => Probe::Tcp { addr: format!("127.0.0.1:{p}") },
            (_, Some(u), true) => Probe::Http { url: u.clone(), accept_any: true },
            (Some(p), None, true) => Probe::Tcp { addr: format!("127.0.0.1:{p}") },
            _ => Probe::None,
        };
        let cwd = resolve_path(&s.cwd);
        let build = match (&s.build, s.external) {
            (Some(b), false) => {
                let b = b.normalized();
                Some(BuildDef {
                    command: resolve_cmd(own, &b.command, &what("build"))?,
                    cwd: b.cwd.as_ref().map(|c| root.join(c)).unwrap_or_else(|| cwd.clone()),
                    on_start: match b.on_start {
                        BuildWhen::Always => true,
                        BuildWhen::Development => mode == Mode::Development,
                        BuildWhen::Never => false,
                    },
                })
            }
            _ => None,
        };
        defs.push(ServiceDef {
            build,
            name: s.name.clone(),
            description: s.description.clone(),
            category: s.kind.clone(),
            kind,
            env,
            port: own,
            url,
            probe: probe_from(own, &s.healthcheck, fallback, &what("healthcheck"))?,
            restart: s.restart_policy(),
            max_restarts: s.max_restarts,
            depends_on: s.depends_on.iter().filter(|d| enabled_names.contains(d)).cloned().collect(),
            autostart: s.autostart,
            setup: s.setup.as_ref().map(|st| SetupDef {
                command: st.command.clone(),
                creates: st.creates.as_ref().map(|c| root.join(c)),
                cwd: st.cwd.as_ref().map(|c| root.join(c)).unwrap_or_else(|| cwd.clone()),
            }),
            watch: s.watch.iter().map(|w| root.join(w)).collect(),
            stop_timeout: s.stop_timeout_ms.map(Duration::from_millis).unwrap_or(shutdown),
            cwd,
            is_frontend: false,
            background: s.background.unwrap_or_default(),
            limits,
            isolation: if s.external || container.is_some() {
                Default::default()
            } else {
                s.isolation.unwrap_or_default()
            },
            sandbox_write: s
                .sandbox
                .as_ref()
                .map(|sb| sb.write.iter().map(|w| root.join(w)).collect())
                .unwrap_or_default(),
            network: s.sandbox.as_ref().map(|sb| sb.network).unwrap_or_default(),
            container,
        });
    }

    // 4. frontend
    if let (Some(fe), Some(plan)) = (&cfg.frontend, fe_plan) {
        let own = ports.get(FRONTEND_SERVICE).copied();
        let url = urls.get(FRONTEND_SERVICE).cloned();
        let mut env = BTreeMap::new();
        for (k, v) in &fe.env {
            env.insert(k.clone(), resolve(own, v, &format!("frontend.env.{k}"))?);
        }
        if let Some(p) = own {
            env.entry("PORT".into()).or_insert_with(|| p.to_string());
        }
        // dev servers like Vite / CRA should not open a browser tab
        env.entry("BROWSER".into()).or_insert_with(|| "none".into());
        let cwd = resolve_path(&fe.cwd);
        let (kind, fallback) = match plan {
            FrontendPlan::Process { command, .. } => (
                DefKind::Process { command: resolve_cmd(own, &command, "frontend.command")?, args: vec![] },
                Probe::Http { url: url.clone().unwrap_or_default(), accept_any: true },
            ),
            FrontendPlan::Static { dist } => (
                DefKind::Static {
                    dist: root.join(dist),
                    proxy: fe
                        .proxy
                        .iter()
                        .map(|(k, v)| Ok((k.clone(), resolve(own, v, &format!("frontend.proxy.{k}"))?)))
                        .collect::<Result<_>>()?,
                },
                Probe::None,
            ),
            FrontendPlan::External { .. } => {
                (DefKind::External, Probe::Http { url: url.clone().unwrap_or_default(), accept_any: true })
            }
        };
        defs.push(ServiceDef {
            name: FRONTEND_SERVICE.into(),
            description: Some("Web frontend".into()),
            category: Some("frontend".into()),
            kind,
            env,
            port: own,
            url,
            probe: probe_from(own, &fe.healthcheck, fallback, "frontend.healthcheck")?,
            restart: RestartPolicy::OnFailure,
            max_restarts: 5,
            depends_on: fe.depends_on.iter().filter(|d| enabled_names.contains(d)).cloned().collect(),
            autostart: true,
            setup: fe.setup.as_ref().map(|st| SetupDef {
                command: st.command.clone(),
                creates: st.creates.as_ref().map(|c| root.join(c)),
                cwd: st.cwd.as_ref().map(|c| root.join(c)).unwrap_or_else(|| cwd.clone()),
            }),
            build: None,
            watch: fe.watch.iter().map(|w| root.join(w)).collect(),
            stop_timeout: shutdown,
            cwd,
            is_frontend: true,
            background: BackgroundPolicy::Keep,
            limits: None,
            isolation: Default::default(),
            sandbox_write: vec![],
            network: Default::default(),
            container: None,
        });
    }
    Ok(defs)
}
