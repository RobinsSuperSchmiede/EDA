//! Resource monitoring: CPU and memory of each service's process tree and of the shell itself,
//! plus the watchdog that enforces `services[].limits`.
//!
//! Cost matters here because the sampler runs for the whole life of the app. Querying every
//! process of the system (handles, memory and CPU counters for a few hundred processes) every
//! two seconds was the largest part of the shell's idle CPU. So the sampler
//!
//! * rediscovers the process trees (parent links only, cheap) every few ticks or when a service
//!   (re)started, and in between refreshes only the processes it already knows,
//! * samples slowly while nobody looks at the services and no limit has to be watched.

use crate::platform::{Enforcement, LimitSupport};
use crate::{DefKind, Inner};
use openshell_config::LimitsConfig;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Weak;
use std::time::Duration;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    /// CPU usage of the whole process tree in percent of one core (can exceed 100 on multi-core).
    pub cpu_percent: f32,
    /// Resident memory of the whole process tree in bytes.
    pub memory_bytes: u64,
    /// Number of processes in the tree (e.g. `cmd` -> `npm` -> `node`).
    pub processes: u32,
}

/// Footprint of the shell process (runtime, control API, agent layer; without services).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShellMetrics {
    pub pid: u32,
    /// CPU usage since the previous sample in percent of one core.
    pub cpu_percent: f32,
    /// CPU time used since the shell started, in milliseconds.
    pub cpu_time_ms: u64,
    /// Resident memory in bytes.
    pub memory_bytes: u64,
    /// Seconds between two samples right now (2 while observed or limits apply, 10 otherwise).
    pub sample_interval_s: u64,
}

/// Interval while someone looks at the services or a limit is watched.
const FAST: Duration = Duration::from_secs(2);
/// Interval while nobody looks (and in the background on mobile platforms).
const SLOW: Duration = Duration::from_secs(10);
/// How long a read of the service list counts as "someone is looking".
const OBSERVED_FOR: Duration = Duration::from_secs(15);
/// Rediscover child processes at least every n-th tick.
const RESCAN_EVERY: u32 = 5;

fn interval(rt: &Inner) -> Duration {
    let watched = rt.slots.iter().any(|s| s.def.limits.is_some() && s.status.lock().unwrap().pid.is_some());
    let observed_ms = rt.observed_ms.load(Ordering::Relaxed);
    let now_ms = rt.created.elapsed().as_millis() as u64;
    let observed = observed_ms > 0 && now_ms.saturating_sub(observed_ms) < OBSERVED_FOR.as_millis() as u64;
    let background = rt.in_background.load(Ordering::Relaxed);
    if watched || (observed && !background) {
        FAST
    } else {
        SLOW
    }
}

/// One service root to sample: slot index, root PID, limits.
struct Root {
    slot: usize,
    pid: Pid,
    limits: Option<LimitsConfig>,
}

/// Periodically sample all service process trees until the runtime is dropped.
pub(crate) async fn sample(inner: Weak<Inner>) {
    let mut sys = System::new();
    let own = Pid::from_u32(std::process::id());
    let kind = ProcessRefreshKind::nothing().with_cpu().with_memory();
    // slot index -> (root pid, members of the tree incl. the root)
    let mut trees: HashMap<usize, (Pid, Vec<Pid>)> = HashMap::new();
    let mut tick: u32 = 0;
    // the first sample comes quickly so `openshell status` shows numbers soon after start
    let mut wait = Duration::from_millis(500);
    loop {
        tokio::time::sleep(wait).await;
        let (roots, support, every) = {
            let Some(rt) = inner.upgrade() else { return };
            let roots: Vec<Root> = rt
                .slots
                .iter()
                .enumerate()
                .filter(|(_, s)| matches!(s.def.kind, DefKind::Process { .. }))
                .filter_map(|(i, s)| {
                    s.status.lock().unwrap().pid.map(|p| Root {
                        slot: i,
                        pid: Pid::from_u32(p),
                        limits: s.def.limits.clone(),
                    })
                })
                .collect();
            wait = interval(&rt);
            (roots, rt.adapter.capabilities().limits, wait)
        };
        // limits need every child counted right away
        let rescan = tick.is_multiple_of(RESCAN_EVERY)
            || roots.iter().any(|r| r.limits.is_some())
            || roots.len() != trees.len()
            || roots.iter().any(|r| trees.get(&r.slot).map(|(p, _)| *p) != Some(r.pid));
        tick = tick.wrapping_add(1);
        let prev_trees = std::mem::take(&mut trees);
        let job = tokio::task::spawn_blocking(move || {
            let trees = if rescan { discover(&mut sys, &roots) } else { prev_trees };
            let mut pids: Vec<Pid> = trees.values().flat_map(|(_, m)| m.iter().copied()).collect();
            pids.push(own);
            sys.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), true, kind);
            let shell = sys.process(own).map(|p| ShellMetrics {
                pid: own.as_u32(),
                cpu_percent: (p.cpu_usage() * 10.0).round() / 10.0,
                cpu_time_ms: p.accumulated_cpu_time(),
                memory_bytes: p.memory(),
                sample_interval_s: every.as_secs(),
            });
            let result: Vec<(usize, Option<Metrics>, Option<String>)> = roots
                .iter()
                .map(|r| {
                    let Some((_, members)) = trees.get(&r.slot) else { return (r.slot, None, None) };
                    if sys.process(r.pid).is_none() {
                        return (r.slot, None, None);
                    }
                    let mut m = Metrics { cpu_percent: 0.0, memory_bytes: 0, processes: 0 };
                    for pid in members {
                        if let Some(p) = sys.process(*pid) {
                            m.cpu_percent += p.cpu_usage();
                            m.memory_bytes += p.memory();
                            m.processes += 1;
                        }
                    }
                    m.cpu_percent = (m.cpu_percent * 10.0).round() / 10.0;
                    let violation = r.limits.as_ref().and_then(|l| violation(l, &m, &support));
                    (r.slot, Some(m), violation)
                })
                .collect();
            (sys, trees, shell, result)
        })
        .await;
        let Ok((s, t, shell, result)) = job else {
            sys = System::new();
            continue;
        };
        sys = s;
        trees = t;
        let Some(rt) = inner.upgrade() else { return };
        *rt.shell_metrics.lock().unwrap() = shell;
        for (i, m, violation) in result {
            let Some(slot) = rt.slots.get(i) else { continue };
            {
                let mut st = slot.status.lock().unwrap();
                if st.pid.is_some() {
                    st.metrics = m;
                }
            }
            if let Some(reason) = violation {
                *slot.kill_reason.lock().unwrap() = Some(reason);
                slot.kill.notify_one();
            }
        }
    }
}

/// Rebuild the process trees of all roots from the parent links of every process.
fn discover(sys: &mut System, roots: &[Root]) -> HashMap<usize, (Pid, Vec<Pid>)> {
    // parent links only: no handles, memory or CPU counters for foreign processes
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
    for (pid, p) in sys.processes() {
        if let Some(parent) = p.parent() {
            children.entry(parent).or_default().push(*pid);
        }
    }
    roots
        .iter()
        .map(|r| {
            let mut members = Vec::new();
            let mut stack = vec![r.pid];
            let mut seen = HashSet::new();
            while let Some(pid) = stack.pop() {
                if !seen.insert(pid) {
                    continue;
                }
                members.push(pid);
                if let Some(c) = children.get(&pid) {
                    stack.extend(c.iter().copied());
                }
            }
            (r.slot, (r.pid, members))
        })
        .collect()
}

/// The reason to stop a service whose tree is over a watchdog-enforced limit.
pub(crate) fn violation(limits: &LimitsConfig, m: &Metrics, support: &LimitSupport) -> Option<String> {
    if support.memory == Enforcement::Watchdog {
        if let Some(mb) = limits.memory_mb {
            let used = m.memory_bytes / (1024 * 1024);
            if used > mb {
                return Some(format!("memory limit exceeded ({used} MB > {mb} MB)"));
            }
        }
    }
    if support.processes == Enforcement::Watchdog {
        if let Some(n) = limits.processes {
            if m.processes > n {
                return Some(format!("process limit exceeded ({} > {n})", m.processes));
            }
        }
    }
    None
}

/// Warnings for limits this platform cannot enforce.
pub(crate) fn unsupported_limits(limits: &LimitsConfig, support: &LimitSupport) -> Vec<String> {
    let mut out = Vec::new();
    let mut check = |set: bool, e: Enforcement, what: &str| {
        if set && e == Enforcement::None {
            out.push(format!("limits.{what} is not supported on this platform and is ignored"));
        }
    };
    check(limits.memory_mb.is_some(), support.memory, "memory_mb");
    check(limits.cpu_percent.is_some(), support.cpu, "cpu_percent");
    check(limits.processes.is_some(), support.processes, "processes");
    out
}
