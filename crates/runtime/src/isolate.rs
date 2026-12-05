//! Isolation levels and operating-system resource limits for one run of a service.
//!
//! [`prepare`] turns the adapter's command into the command that actually runs:
//!
//! | | `process` | `sandbox` (adds to `process`) | limits |
//! |---|---|---|---|
//! | all | clean environment, private temp directory | writes only to the data dir, temp dir and `sandbox.write` | |
//! | Linux | `no_new_privs`, no core dumps | Landlock: file writes; TCP bind/connect ports (`network`) | cgroup v2 (`cpu.max`, `memory.max`, `pids.max`) – a delegated cgroup or `systemd-run --scope` |
//! | macOS | no core dumps | `sandbox-exec` profile: file writes, outgoing network | watchdog |
//! | Windows | job object: no clipboard, global atoms, desktop or system settings | low integrity level (no writes to the user's files or registry); network not restricted | job object: CPU rate, process count |
//!
//! A `sandbox` service does not start where the sandbox cannot be applied (fail closed).

use crate::platform::Enforcement;
use crate::process::LimitJob;
use openshell_config::{IsolationLevel, LimitsConfig, NetworkPolicy};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use tokio::process::{Child, Command};

/// Hidden first argument of the OpenShell binaries that turns them into the sandbox launcher
/// (Windows: start a program at low integrity level).
pub const HELPER_ARG: &str = "--openshell-sandbox-exec";

/// What this platform enforces per isolation feature (`platform.isolation` in `/v1/status`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsolationSupport {
    /// Clean environment, private temp dir and the platform's process hardening.
    pub process: bool,
    /// How file writes are restricted for `sandbox` (`landlock`, `sandbox-exec`,
    /// `low-integrity`), `null` if they cannot be.
    pub filesystem: Option<String>,
    /// How `sandbox.network` is enforced, `null` if it is not.
    pub network: Option<String>,
}

impl IsolationSupport {
    pub fn detect() -> Self {
        #[cfg(target_os = "linux")]
        {
            let abi = landlock::abi();
            Self {
                process: true,
                filesystem: (abi >= 1).then(|| format!("landlock (ABI {abi})")),
                network: (abi >= 4).then(|| "landlock".to_string()),
            }
        }
        #[cfg(target_os = "macos")]
        {
            let ok = Path::new(SANDBOX_EXEC).is_file();
            Self {
                process: true,
                filesystem: ok.then(|| "sandbox-exec".into()),
                network: ok.then(|| "sandbox-exec".into()),
            }
        }
        #[cfg(windows)]
        {
            Self { process: true, filesystem: Some("low-integrity".into()), network: None }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            Self { process: true, filesystem: None, network: None }
        }
    }
}

/// How resource limits are enforced natively on Linux (cgroup v2), if at all.
pub fn linux_limit_enforcement() -> Option<(Enforcement, Enforcement, Enforcement)> {
    #[cfg(target_os = "linux")]
    {
        match cgroup::backend() {
            cgroup::Backend::Direct(_) => Some((Enforcement::Hard, Enforcement::Hard, Enforcement::Hard)),
            cgroup::Backend::Systemd { cpu, .. } => Some((
                Enforcement::Hard,
                if *cpu { Enforcement::Hard } else { Enforcement::None },
                Enforcement::Hard,
            )),
            cgroup::Backend::None => None,
        }
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// Everything needed to start one service in isolation.
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) struct Request<'a> {
    pub name: &'a str,
    pub level: IsolationLevel,
    pub limits: Option<&'a LimitsConfig>,
    /// Directories the service may write to besides its data and temp directories.
    pub write: &'a [PathBuf],
    pub network: NetworkPolicy,
    /// The app's data directory (`OPENSHELL_DATA_DIR`).
    pub data_dir: Option<PathBuf>,
    /// The service's own port (may listen there).
    pub port: Option<u16>,
    /// Ports of the app's other services (`network: local`).
    pub app_ports: Vec<u16>,
}

/// Lives as long as the process runs: job objects, cgroups and rulesets are released on drop.
#[derive(Default)]
pub(crate) struct Guard {
    job: Option<LimitJob>,
    #[cfg(target_os = "linux")]
    cgroup: Option<PathBuf>,
    pub notes: Vec<String>,
}

impl Guard {
    /// Attach the spawned child (Windows job object). `false` if the OS refused.
    pub fn attach(&self, child: &Child) -> bool {
        match &self.job {
            Some(j) => j.assign(child),
            None => true,
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(dir) = self.cgroup.take() {
            // empty once the process tree is gone; harmless if it is not
            let _ = std::fs::remove_dir(&dir);
        }
    }
}

/// Environment variables a `process`/`sandbox` service keeps from the shell's environment.
const KEEP_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LANGUAGE",
    "TZ",
    "TERM",
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "PATHEXT",
    "OS",
    "PROCESSOR_ARCHITECTURE",
    "NUMBER_OF_PROCESSORS",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "PUBLIC",
    "USERNAME",
    "USERDOMAIN",
    "COMPUTERNAME",
    "XDG_RUNTIME_DIR",
    "XDG_DATA_DIRS",
    "XDG_CONFIG_DIRS",
    "JAVA_HOME",
    "PYTHONUNBUFFERED",
    "PREFIX",
    "ANDROID_ROOT",
    "ANDROID_DATA",
];

fn keep_env(key: &str) -> bool {
    KEEP_ENV.iter().any(|k| k.eq_ignore_ascii_case(key)) || key.starts_with("LC_")
}

/// The private temp directory of a service.
pub(crate) fn temp_dir(data_dir: Option<&Path>, name: &str) -> PathBuf {
    match data_dir {
        Some(d) => d.join("tmp").join(name),
        None => std::env::temp_dir().join(format!("openshell-{name}")),
    }
}

/// Turn the adapter's command into the isolated, limited command.
pub(crate) fn prepare(mut cmd: Command, req: &Request) -> Result<(Command, Guard), String> {
    let mut guard = Guard::default();
    let level = req.level;
    let isolated = level >= IsolationLevel::Process;
    let sandbox = level == IsolationLevel::Sandbox;
    let mut write: Vec<PathBuf> = Vec::new();

    if isolated {
        // clean environment: only what programs need to run, plus what the shell sets explicitly
        let explicit: Vec<(OsString, Option<OsString>)> =
            cmd.as_std().get_envs().map(|(k, v)| (k.to_os_string(), v.map(|v| v.to_os_string()))).collect();
        cmd.env_clear();
        for (k, v) in std::env::vars_os() {
            if k.to_str().is_some_and(keep_env) {
                cmd.env(k, v);
            }
        }
        for (k, v) in explicit {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            };
        }
        let tmp = temp_dir(req.data_dir.as_deref(), req.name);
        std::fs::create_dir_all(&tmp).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
        for k in ["TMP", "TEMP", "TMPDIR"] {
            cmd.env(k, &tmp);
        }
        write.push(tmp);
        if let Some(d) = &req.data_dir {
            write.push(d.clone());
        }
        write.extend(req.write.iter().cloned());
        for w in &write {
            let _ = std::fs::create_dir_all(w);
        }
    }

    // --- Windows: job object (limits, UI restrictions), low integrity for the sandbox ----------
    #[cfg(windows)]
    {
        let mut limits = req.limits.cloned().unwrap_or_default();
        if sandbox {
            // the helper process counts too
            limits.processes = limits.processes.map(|n| n + 1);
        }
        if limits.cpu_percent.is_some() || limits.processes.is_some() || isolated {
            match LimitJob::with_options(&limits, isolated) {
                Some(j) => guard.job = Some(j),
                None => return Err("could not create the job object for the limits and isolation".into()),
            }
        }
        if sandbox {
            for w in &write {
                windows::label_low(w)
                    .map_err(|e| format!("cannot make {} writable for the sandbox: {e}", w.display()))?;
            }
            cmd = windows::wrap(cmd, isolated)?;
        }
    }

    // --- Linux: cgroup v2, no_new_privs, Landlock ----------------------------------------------
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let mut procs_file: Option<CString> = None;
        if let Some(l) = req.limits.filter(|l| !l.is_empty()) {
            match cgroup::backend() {
                cgroup::Backend::Direct(base) => {
                    let dir = cgroup::create(base, req.name, l)?;
                    procs_file = Some(CString::new(dir.join("cgroup.procs").as_os_str().as_bytes()).unwrap());
                    guard.cgroup = Some(dir);
                }
                cgroup::Backend::Systemd { user, .. } => {
                    cmd = wrap_with(cmd, "systemd-run", cgroup::systemd_args(*user, req.name, l), isolated);
                }
                cgroup::Backend::None => {}
            }
        }
        let ruleset = if sandbox {
            let net = match req.network {
                NetworkPolicy::All => None,
                NetworkPolicy::Local => {
                    let mut connect = req.app_ports.clone();
                    connect.extend(req.port);
                    Some((req.port.into_iter().chain([0]).collect::<Vec<_>>(), connect))
                }
                NetworkPolicy::None => Some((req.port.into_iter().chain([0]).collect(), vec![])),
            };
            Some(landlock::build(&write, net)?)
        } else {
            None
        };
        let ruleset_fd = ruleset.as_ref().map(|r| r.raw());
        // keep the ruleset open until the child has been spawned
        let hold = std::sync::Arc::new(ruleset);
        if procs_file.is_some() || isolated || ruleset_fd.is_some() {
            unsafe {
                cmd.pre_exec(move || {
                    let _ = &hold;
                    // only async-signal-safe calls between fork and exec
                    if let Some(path) = &procs_file {
                        let fd = libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
                        if fd < 0 || libc::write(fd, b"0".as_ptr() as *const _, 1) != 1 {
                            return Err(std::io::Error::last_os_error());
                        }
                        libc::close(fd);
                    }
                    if isolated {
                        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                        libc::setrlimit(libc::RLIMIT_CORE, &zero);
                    }
                    if let Some(fd) = ruleset_fd {
                        landlock::restrict(fd)?;
                    }
                    Ok(())
                });
            }
        }
    }

    // --- macOS: sandbox-exec profile -------------------------------------------------------------
    #[cfg(target_os = "macos")]
    {
        if isolated {
            unsafe {
                cmd.pre_exec(|| {
                    let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                    libc::setrlimit(libc::RLIMIT_CORE, &zero);
                    Ok(())
                });
            }
        }
        if sandbox {
            if !Path::new(SANDBOX_EXEC).is_file() {
                return Err("`isolation: sandbox` needs /usr/bin/sandbox-exec".into());
            }
            let profile = macos_profile(&write, req.network, &req.app_ports, req.port);
            cmd = wrap_with(cmd, SANDBOX_EXEC, vec!["-p".into(), profile.into(), "--".into()], isolated);
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        if sandbox {
            return Err("`isolation: sandbox` is not available on this platform".into());
        }
    }

    let _ = (&write, &mut guard.notes);
    Ok((cmd, guard))
}

/// Replace `cmd` by `program prefix… original-program original-args…`, keeping the working
/// directory, environment, stdio setup and process group.
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
fn wrap_with(cmd: Command, program: &str, prefix: Vec<OsString>, cleared: bool) -> Command {
    let std = cmd.as_std();
    let mut w = Command::new(program);
    w.args(prefix).arg(std.get_program()).args(std.get_args());
    copy_setup(std, &mut w, cleared);
    w
}

/// Copy working directory, environment and stdio setup. `cleared`: the environment of `from`
/// was cleared (isolation), so its explicit variables are the complete environment.
#[cfg_attr(target_os = "android", allow(dead_code))]
fn copy_setup(from: &std::process::Command, to: &mut Command, cleared: bool) {
    if let Some(d) = from.get_current_dir() {
        to.current_dir(d);
    }
    let explicit: BTreeMap<OsString, Option<OsString>> =
        from.get_envs().map(|(k, v)| (k.to_os_string(), v.map(|v| v.to_os_string()))).collect();
    if cleared {
        to.env_clear();
    }
    for (k, v) in explicit {
        match v {
            Some(v) => to.env(k, v),
            None => to.env_remove(k),
        };
    }
    to.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    to.process_group(0);
    #[cfg(windows)]
    {
        to.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
}

#[cfg(target_os = "macos")]
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// SBPL profile: everything allowed except writes outside `write` and (optionally) network.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn macos_profile(
    write: &[PathBuf],
    network: NetworkPolicy,
    app_ports: &[u16],
    port: Option<u16>,
) -> String {
    let q = |p: &Path| {
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        format!("\"{}\"", p.display().to_string().replace('\\', "\\\\").replace('"', "\\\""))
    };
    let mut s = String::from("(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write*\n");
    for dev in ["/dev/null", "/dev/zero", "/dev/tty", "/dev/dtracehelper", "/dev/urandom", "/dev/random"] {
        s.push_str(&format!("  (literal \"{dev}\")\n"));
    }
    s.push_str("  (regex #\"^/dev/fd/\") (regex #\"^/dev/ttys\")\n");
    for w in write {
        s.push_str(&format!("  (subpath {})\n", q(w)));
    }
    s.push_str(")\n");
    match network {
        NetworkPolicy::All => {}
        NetworkPolicy::Local => {
            s.push_str("(deny network-outbound)\n(allow network-outbound (remote unix-socket))\n");
            for p in app_ports.iter().chain(port.iter()) {
                s.push_str(&format!("(allow network-outbound (remote ip \"localhost:{p}\"))\n"));
            }
        }
        NetworkPolicy::None => {
            s.push_str("(deny network-outbound)\n(allow network-outbound (remote unix-socket))\n");
        }
    }
    s
}

// ---------------------------------------------------------------------------------------------
// Linux: Landlock (raw system calls: only async-signal-safe work happens after fork)
// ---------------------------------------------------------------------------------------------

#[cfg(target_os = "linux")]
pub(crate) mod landlock {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::path::PathBuf;

    const CREATE_RULESET_VERSION: u32 = 1;
    const RULE_PATH_BENEATH: libc::c_int = 1;
    const RULE_NET_PORT: libc::c_int = 2;
    const WRITE_FILE: u64 = 1 << 1;
    const REMOVE_DIR: u64 = 1 << 4;
    const REMOVE_FILE: u64 = 1 << 5;
    const MAKE_CHAR: u64 = 1 << 6;
    const MAKE_DIR: u64 = 1 << 7;
    const MAKE_REG: u64 = 1 << 8;
    const MAKE_SOCK: u64 = 1 << 9;
    const MAKE_FIFO: u64 = 1 << 10;
    const MAKE_BLOCK: u64 = 1 << 11;
    const MAKE_SYM: u64 = 1 << 12;
    const REFER: u64 = 1 << 13;
    const TRUNCATE: u64 = 1 << 14;
    const BIND_TCP: u64 = 1 << 0;
    const CONNECT_TCP: u64 = 1 << 1;

    #[repr(C)]
    struct RulesetAttr {
        fs: u64,
        net: u64,
    }
    #[repr(C, packed)]
    struct PathBeneath {
        allowed: u64,
        parent_fd: i32,
    }
    #[repr(C)]
    struct NetPort {
        allowed: u64,
        port: u64,
    }

    /// Landlock ABI version of the running kernel (`< 1`: not available).
    pub fn abi() -> i32 {
        unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<RulesetAttr>(),
                0usize,
                CREATE_RULESET_VERSION,
            ) as i32
        }
    }

    pub struct Ruleset(OwnedFd);

    impl Ruleset {
        pub fn raw(&self) -> RawFd {
            self.0.as_raw_fd()
        }
    }

    /// Files that must stay writable for ordinary programs.
    const DEVICES: &[&str] =
        &["/dev/null", "/dev/zero", "/dev/full", "/dev/tty", "/dev/urandom", "/dev/random"];
    const DEVICE_DIRS: &[&str] = &["/dev/pts", "/dev/shm"];

    /// A ruleset that allows writes only below `write` and, with `net = (bind, connect)`, TCP only
    /// on those ports.
    pub fn build(write: &[PathBuf], net: Option<(Vec<u16>, Vec<u16>)>) -> Result<Ruleset, String> {
        let abi = abi();
        if abi < 1 {
            return Err(
                "`isolation: sandbox` needs Landlock (Linux 5.13 or newer with Landlock enabled)".into()
            );
        }
        let mut fs = WRITE_FILE
            | REMOVE_DIR
            | REMOVE_FILE
            | MAKE_CHAR
            | MAKE_DIR
            | MAKE_REG
            | MAKE_SOCK
            | MAKE_FIFO
            | MAKE_BLOCK
            | MAKE_SYM;
        if abi >= 2 {
            fs |= REFER;
        }
        if abi >= 3 {
            fs |= TRUNCATE;
        }
        let net_mask = match &net {
            Some(_) if abi < 4 => {
                return Err(
                    "`sandbox.network` needs Landlock ABI 4 (Linux 6.7 or newer); use `network: all`".into()
                )
            }
            Some(_) => BIND_TCP | CONNECT_TCP,
            None => 0,
        };
        let attr = RulesetAttr { fs, net: net_mask };
        let size = if abi >= 4 { std::mem::size_of::<RulesetAttr>() } else { 8 };
        let fd = unsafe {
            libc::syscall(libc::SYS_landlock_create_ruleset, &attr as *const RulesetAttr, size, 0u32)
        };
        if fd < 0 {
            return Err(format!("cannot create a Landlock ruleset: {}", std::io::Error::last_os_error()));
        }
        let ruleset = Ruleset(unsafe { OwnedFd::from_raw_fd(fd as RawFd) });
        let file_rights = fs & (WRITE_FILE | TRUNCATE);
        let mut paths: Vec<(PathBuf, bool)> = write.iter().map(|p| (p.clone(), true)).collect();
        paths.extend(DEVICES.iter().map(|d| (PathBuf::from(d), false)));
        paths.extend(DEVICE_DIRS.iter().map(|d| (PathBuf::from(d), true)));
        for (path, _) in paths {
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
            let pfd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
            if pfd < 0 {
                continue;
            }
            let pfd = unsafe { OwnedFd::from_raw_fd(pfd) };
            let rule = PathBeneath {
                allowed: if meta.is_dir() { fs } else { file_rights },
                parent_fd: pfd.as_raw_fd(),
            };
            let r = unsafe {
                libc::syscall(
                    libc::SYS_landlock_add_rule,
                    ruleset.raw(),
                    RULE_PATH_BENEATH,
                    &rule as *const PathBeneath,
                    0u32,
                )
            };
            if r != 0 {
                return Err(format!(
                    "cannot allow writes to {}: {}",
                    path.display(),
                    std::io::Error::last_os_error()
                ));
            }
        }
        if let Some((bind, connect)) = net {
            let rules = bind.iter().map(|p| (*p, BIND_TCP)).chain(connect.iter().map(|p| (*p, CONNECT_TCP)));
            for (port, allowed) in rules {
                let rule = NetPort { allowed, port: port as u64 };
                let r = unsafe {
                    libc::syscall(
                        libc::SYS_landlock_add_rule,
                        ruleset.raw(),
                        RULE_NET_PORT,
                        &rule as *const NetPort,
                        0u32,
                    )
                };
                if r != 0 {
                    return Err(format!("cannot allow TCP port {port}: {}", std::io::Error::last_os_error()));
                }
            }
        }
        Ok(ruleset)
    }

    /// Enforce the ruleset on the calling process (between fork and exec).
    ///
    /// # Safety
    /// Only system calls: safe to call after `fork`.
    pub unsafe fn restrict(fd: RawFd) -> std::io::Result<()> {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        if libc::syscall(libc::SYS_landlock_restrict_self, fd, 0u32) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Linux: cgroup v2
// ---------------------------------------------------------------------------------------------

#[cfg(target_os = "linux")]
pub(crate) mod cgroup {
    use openshell_config::LimitsConfig;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    pub enum Backend {
        /// A cgroup we may create children in, with cpu, memory and pids enabled.
        Direct(PathBuf),
        /// `systemd-run --scope` (user or system manager); `cpu`: the cpu controller is delegated.
        Systemd {
            user: bool,
            cpu: bool,
        },
        None,
    }

    const ROOT: &str = "/sys/fs/cgroup";
    const CONTROLLERS: [&str; 3] = ["cpu", "memory", "pids"];

    pub fn backend() -> &'static Backend {
        static B: OnceLock<Backend> = OnceLock::new();
        B.get_or_init(detect)
    }

    fn words(path: &Path) -> Vec<String> {
        std::fs::read_to_string(path).unwrap_or_default().split_whitespace().map(str::to_string).collect()
    }

    fn writable(p: &Path) -> bool {
        let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else { return false };
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }

    /// A directory we can create limited children in: writable, and cpu/memory/pids can be
    /// enabled for its children.
    fn usable(dir: &Path) -> bool {
        let control = dir.join("cgroup.subtree_control");
        if !writable(dir) || !writable(&control) {
            return false;
        }
        let available = words(&dir.join("cgroup.controllers"));
        for c in CONTROLLERS {
            if !available.iter().any(|a| a == c) {
                return false;
            }
            if !words(&control).iter().any(|a| a == c) && std::fs::write(&control, format!("+{c}")).is_err() {
                return false;
            }
        }
        true
    }

    fn own_cgroup() -> Option<String> {
        std::fs::read_to_string("/proc/self/cgroup")
            .ok()?
            .lines()
            .find_map(|l| l.strip_prefix("0::").map(str::to_string))
    }

    fn detect() -> Backend {
        if !Path::new(ROOT).join("cgroup.controllers").is_file() {
            return Backend::None; // cgroup v1 or no cgroups
        }
        if let Some(d) = std::env::var_os("OPENSHELL_CGROUP").map(PathBuf::from) {
            if usable(&d) {
                return Backend::Direct(d);
            }
        }
        // a delegated cgroup whose main process sits in a sub-group (systemd `DelegateSubgroup=`)
        if let Some(own) = own_cgroup() {
            let own = PathBuf::from(ROOT).join(own.trim_start_matches('/'));
            if let Some(parent) = own.parent().filter(|p| p.starts_with(ROOT) && *p != Path::new(ROOT)) {
                if usable(parent) {
                    return Backend::Direct(parent.to_path_buf());
                }
            }
        }
        if which::which("systemd-run").is_err() {
            return Backend::None;
        }
        let uid = unsafe { libc::geteuid() };
        if uid == 0 && Path::new("/run/systemd/system").is_dir() {
            return Backend::Systemd { user: false, cpu: true };
        }
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        if runtime.is_some_and(|r| r.join("systemd/private").exists()) {
            let user = PathBuf::from(ROOT).join(format!("user.slice/user-{uid}.slice/user@{uid}.service"));
            let delegated = words(&user.join("cgroup.controllers"));
            if delegated.iter().any(|c| c == "memory") && delegated.iter().any(|c| c == "pids") {
                return Backend::Systemd { user: true, cpu: delegated.iter().any(|c| c == "cpu") };
            }
        }
        Backend::None
    }

    fn cpu_max(pct: u32) -> String {
        // quota per 100 ms period; 100 % = one core
        format!("{} 100000", (pct as u64 * 1000).max(1000))
    }

    /// A child cgroup for one run of a service.
    pub fn create(base: &Path, name: &str, l: &LimitsConfig) -> Result<PathBuf, String> {
        let dir = base.join(format!("openshell-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir(&dir);
        std::fs::create_dir(&dir).map_err(|e| format!("cannot create cgroup {}: {e}", dir.display()))?;
        let set = |file: &str, value: String| {
            std::fs::write(dir.join(file), &value).map_err(|e| format!("cannot set {file} = {value}: {e}"))
        };
        if let Some(pct) = l.cpu_percent {
            set("cpu.max", cpu_max(pct))?;
        }
        if let Some(mb) = l.memory_mb {
            set("memory.max", (mb * 1024 * 1024).to_string())?;
            let _ = set("memory.swap.max", "0".into());
            let _ = set("memory.oom.group", "1".into());
        }
        if let Some(n) = l.processes {
            set("pids.max", n.to_string())?;
        }
        Ok(dir)
    }

    pub fn systemd_args(user: bool, name: &str, l: &LimitsConfig) -> Vec<OsString> {
        let mut a: Vec<OsString> = Vec::new();
        if user {
            a.push("--user".into());
        }
        for s in ["--scope", "--quiet", "--collect"] {
            a.push(s.into());
        }
        a.push(format!("--unit=openshell-{}-{name}", std::process::id()).into());
        if let Some(pct) = l.cpu_percent {
            a.extend(["-p".into(), format!("CPUQuota={pct}%").into()]);
        }
        if let Some(mb) = l.memory_mb {
            a.extend(["-p".into(), format!("MemoryMax={mb}M").into()]);
            a.extend(["-p".into(), "MemorySwapMax=0".into()]);
        }
        if let Some(n) = l.processes {
            a.extend(["-p".into(), format!("TasksMax={n}").into()]);
        }
        a.push("--".into());
        a
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn cpu_quota_per_period() {
            assert_eq!(super::cpu_max(50), "50000 100000");
            assert_eq!(super::cpu_max(250), "250000 100000");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Windows: low integrity level through the helper
// ---------------------------------------------------------------------------------------------

#[cfg(windows)]
mod windows {
    use super::HELPER_ARG;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use tokio::process::Command;

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    /// Quote one argument for a Windows command line (CommandLineToArgvW rules).
    pub fn quote(arg: &OsStr) -> String {
        let s = arg.to_string_lossy();
        if !s.is_empty() && !s.contains([' ', '\t', '\n', '\x0b', '"']) {
            return s.into_owned();
        }
        let mut out = String::from("\"");
        let mut backslashes = 0;
        for c in s.chars() {
            match c {
                '\\' => backslashes += 1,
                '"' => {
                    out.push_str(&"\\".repeat(backslashes * 2 + 1));
                    out.push('"');
                    backslashes = 0;
                }
                _ => {
                    out.push_str(&"\\".repeat(backslashes));
                    out.push(c);
                    backslashes = 0;
                }
            }
        }
        out.push_str(&"\\".repeat(backslashes * 2));
        out.push('"');
        out
    }

    /// The command line the adapter's command would run (`cmd` lines use raw arguments).
    pub fn command_line(c: &std::process::Command) -> String {
        let program = c.get_program();
        let args: Vec<&OsStr> = c.get_args().collect();
        let is_cmd = Path::new(program).file_stem().is_some_and(|s| s.eq_ignore_ascii_case("cmd"))
            && args.first().is_some_and(|a| a.to_string_lossy().starts_with("/D /S /C"));
        let mut line = quote(program);
        for a in args {
            line.push(' ');
            if is_cmd {
                line.push_str(&a.to_string_lossy());
            } else {
                line.push_str(&quote(a));
            }
        }
        line
    }

    /// Run the command through `<openshell> --openshell-sandbox-exec <command line>`.
    pub fn wrap(cmd: Command, cleared: bool) -> Result<Command, String> {
        let helper = super::helper_path().ok_or("the sandbox helper (the OpenShell binary) was not found")?;
        let std = cmd.as_std();
        let line = command_line(std);
        let mut w = Command::new(helper);
        w.arg(HELPER_ARG).arg(line);
        super::copy_setup(std, &mut w, cleared);
        Ok(w)
    }

    /// Give a directory the low mandatory label so low-integrity processes may write there.
    pub fn label_low(dir: &Path) -> Result<(), String> {
        use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS};
        use windows_sys::Win32::Security::Authorization::*;
        use windows_sys::Win32::Security::*;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        unsafe {
            let sddl = wide(OsStr::new("S:(ML;OICI;NW;;;LW)"));
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let mut present = 0;
            let mut defaulted = 0;
            let mut sacl: *mut ACL = std::ptr::null_mut();
            let ok = GetSecurityDescriptorSacl(sd, &mut present, &mut sacl, &mut defaulted);
            let path = wide(dir.as_os_str());
            let r = if ok != 0 {
                SetNamedSecurityInfoW(
                    path.as_ptr(),
                    SE_FILE_OBJECT,
                    LABEL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    sacl,
                )
            } else {
                std::io::Error::last_os_error().raw_os_error().unwrap_or(1) as u32
            };
            LocalFree(sd as _);
            if r != ERROR_SUCCESS {
                return Err(std::io::Error::from_raw_os_error(r as i32).to_string());
            }
        }
        Ok(())
    }

    /// The helper: start `line` with a low-integrity copy of our token, wait, return its code.
    pub fn exec_low(line: &OsStr) -> Result<u32, String> {
        use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
        use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
        use windows_sys::Win32::Security::*;
        use windows_sys::Win32::System::Console::{
            GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        };
        use windows_sys::Win32::System::Threading::*;
        let err = |what: &str| format!("{what}: {}", std::io::Error::last_os_error());
        unsafe {
            let mut own: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY,
                &mut own,
            ) == 0
            {
                return Err(err("OpenProcessToken"));
            }
            let mut token: HANDLE = std::ptr::null_mut();
            let ok = DuplicateTokenEx(
                own,
                TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY,
                std::ptr::null(),
                SecurityImpersonation,
                TokenPrimary,
                &mut token,
            );
            CloseHandle(own);
            if ok == 0 {
                return Err(err("DuplicateTokenEx"));
            }
            let low = wide(OsStr::new("S-1-16-4096"));
            let mut sid: PSID = std::ptr::null_mut();
            if ConvertStringSidToSidW(low.as_ptr(), &mut sid) == 0 {
                return Err(err("ConvertStringSidToSid"));
            }
            let label = TOKEN_MANDATORY_LABEL {
                Label: SID_AND_ATTRIBUTES { Sid: sid, Attributes: 0x20 /* SE_GROUP_INTEGRITY */ },
            };
            let size = std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 + GetLengthSid(sid);
            let ok = SetTokenInformation(token, TokenIntegrityLevel, &label as *const _ as *const _, size);
            LocalFree(sid as _);
            if ok == 0 {
                return Err(err("SetTokenInformation"));
            }
            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
            si.dwFlags = STARTF_USESTDHANDLES;
            si.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
            si.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
            si.hStdError = GetStdHandle(STD_ERROR_HANDLE);
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let mut cmdline = wide(line);
            let ok = CreateProcessAsUserW(
                token,
                std::ptr::null(),
                cmdline.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                CREATE_UNICODE_ENVIRONMENT,
                std::ptr::null(),
                std::ptr::null(),
                &si,
                &mut pi,
            );
            CloseHandle(token);
            if ok == 0 {
                return Err(err("CreateProcessAsUser"));
            }
            CloseHandle(pi.hThread);
            WaitForSingleObject(pi.hProcess, INFINITE);
            let mut code = 1u32;
            GetExitCodeProcess(pi.hProcess, &mut code);
            CloseHandle(pi.hProcess);
            Ok(code)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::quote;
        use std::ffi::OsStr;

        #[test]
        fn quoting_follows_windows_rules() {
            assert_eq!(quote(OsStr::new("plain")), "plain");
            assert_eq!(quote(OsStr::new("with space")), "\"with space\"");
            assert_eq!(quote(OsStr::new("a\"b")), "\"a\\\"b\"");
            assert_eq!(quote(OsStr::new("dir\\ x\\")), "\"dir\\ x\\\\\"");
            assert_eq!(quote(OsStr::new("")), "\"\"");
        }
    }
}

/// The binary that acts as the sandbox helper: `OPENSHELL_HELPER` or the running executable.
#[cfg_attr(not(windows), allow(dead_code))]
fn helper_path() -> Option<PathBuf> {
    std::env::var_os("OPENSHELL_HELPER").map(PathBuf::from).or_else(|| std::env::current_exe().ok())
}

/// Entry point for the helper role. Call first thing in `main`: returns the exit code if this
/// process was started as the sandbox helper.
pub fn helper_main() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(HELPER_ARG)) {
        return None;
    }
    let Some(line) = args.next() else {
        eprintln!("openshell: missing command for the sandbox");
        return Some(126);
    };
    #[cfg(windows)]
    {
        Some(match windows::exec_low(&line) {
            Ok(code) => code as i32,
            Err(e) => {
                eprintln!("openshell: cannot start the sandboxed process: {e}");
                126
            }
        })
    }
    #[cfg(not(windows))]
    {
        let _ = line;
        eprintln!("openshell: the sandbox helper is only used on Windows");
        Some(126)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_profile_restricts_writes_and_network() {
        let p = macos_profile(&[PathBuf::from("/tmp/x")], NetworkPolicy::Local, &[5000], Some(8000));
        assert!(p.contains("(deny file-write*)"));
        assert!(p.contains("(subpath \"/tmp/x\")") || p.contains("/private/tmp/x"));
        assert!(p.contains("localhost:5000") && p.contains("localhost:8000"));
        let all = macos_profile(&[], NetworkPolicy::All, &[], None);
        assert!(!all.contains("network-outbound"));
    }

    #[test]
    fn environment_allowlist() {
        assert!(keep_env("PATH") && keep_env("Path") && keep_env("LC_ALL") && keep_env("SystemRoot"));
        assert!(
            !keep_env("AWS_SECRET_ACCESS_KEY") && !keep_env("GITHUB_TOKEN") && !keep_env("OPENAI_API_KEY")
        );
    }
}
