//! Runtime integration tests using portable shell commands.

use super::*;
use openshell_config::parse_json;
use std::time::Duration;

fn project(json: &str) -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let config = parse_json(json).unwrap();
    let issues = openshell_config::validate(&config);
    assert!(issues.iter().all(|i| !i.is_error()), "{issues:?}");
    let project = Project {
        root: dir.path().to_path_buf(),
        config_path: dir.path().join("openshell.json"),
        config,
        state_dir_override: None,
    };
    (dir, project)
}

fn sleep_cmd() -> &'static str {
    if cfg!(windows) {
        "ping -n 60 127.0.0.1 > NUL"
    } else {
        "sleep 60"
    }
}

async fn wait_state(rt: &Runtime, name: &str, state: ServiceState, secs: u64) -> ServiceStatus {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let st = rt.service_status(name).unwrap();
        if st.state == state {
            return st;
        }
        if Instant::now() > deadline {
            panic!("{name} did not reach {state}, is {:?}", st);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn runs_process_and_captures_output() {
    let (_d, p) = project(
        r#"{"app":{"name":"t"},"services":[{"name":"hello","command":"echo hello-openshell","restart":false}]}"#,
    );
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    let st = wait_state(&rt, "hello", ServiceState::Exited, 10).await;
    assert_eq!(st.exit_code, Some(0));
    let lines = rt.logs().query(&LogQuery { service: Some("hello".into()), ..Default::default() });
    assert!(
        lines.iter().any(|l| l.text.contains("hello-openshell") && l.stream == LogStream::Stdout),
        "{lines:?}"
    );
}

#[tokio::test]
async fn output_is_complete_when_short_lived_processes_exit() {
    // several services start at once, print a line and exit right away
    let services: Vec<String> = (0..6)
        .map(|i| {
            let tail = if i % 2 == 0 { "" } else { " && exit 1" };
            format!(r#"{{"name":"s{i}","command":"echo line-{i}{tail}","restart":false}}"#)
        })
        .collect();
    let (_d, p) = project(&format!(r#"{{"app":{{"name":"t"}},"services":[{}]}}"#, services.join(",")));
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    for i in 0..6 {
        let name = format!("s{i}");
        let end = if i % 2 == 0 { ServiceState::Exited } else { ServiceState::Crashed };
        wait_state(&rt, &name, end, 10).await;
        // checked right away: the line must already be there, before `process exited`
        let lines = rt.logs().query(&LogQuery { service: Some(name), ..Default::default() });
        let printed =
            lines.iter().position(|l| l.stream == LogStream::Stdout && l.text.contains(&format!("line-{i}")));
        let exited = lines.iter().position(|l| l.text.starts_with("process exited"));
        assert!(matches!((printed, exited), (Some(a), Some(b)) if a < b), "{lines:?}");
    }
}

#[tokio::test]
async fn crash_loop_is_limited() {
    let (_d, p) = project(
        r#"{"app":{"name":"t"},"services":[{"name":"crash","command":"echo boom && exit 3","restart":"on-failure","max_restarts":2}]}"#,
    );
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start("crash").unwrap();
    let st = wait_state(&rt, "crash", ServiceState::Failed, 20).await;
    assert_eq!(st.restarts, 2);
    assert_eq!(st.exit_code, Some(3));
    assert!(st.last_error.unwrap().contains("giving up"));
}

#[tokio::test]
async fn crash_without_restart_is_reported() {
    let (_d, p) =
        project(r#"{"app":{"name":"t"},"services":[{"name":"crash","command":"exit 2","restart":false}]}"#);
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start("crash").unwrap();
    let st = wait_state(&rt, "crash", ServiceState::Crashed, 10).await;
    assert_eq!(st.exit_code, Some(2));
}

#[tokio::test]
async fn stop_and_restart_long_running_process() {
    let json =
        format!(r#"{{"app":{{"name":"t"}},"services":[{{"name":"svc","command":"{}"}}]}}"#, sleep_cmd());
    let (_d, p) = project(&json);
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    let st = rt.wait_ready("svc", Duration::from_secs(10)).await.unwrap();
    assert!(st.pid.is_some());

    rt.restart("svc").unwrap();
    // wait for the restart to be picked up
    let deadline = Instant::now() + Duration::from_secs(10);
    while rt.service_status("svc").unwrap().restarts == 0 {
        assert!(Instant::now() < deadline, "restart not observed");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    rt.wait_ready("svc", Duration::from_secs(10)).await.unwrap();

    rt.stop("svc").unwrap();
    rt.wait_stopped("svc", Duration::from_secs(15)).await.unwrap();
    let st = rt.service_status("svc").unwrap();
    assert_eq!(st.state, ServiceState::Stopped);
    assert_eq!(st.pid, None);
}

#[tokio::test]
async fn dependencies_wait_for_health() {
    let port = process::free_port().unwrap();
    let json = format!(
        r#"{{"app":{{"name":"t"}},"services":[
            {{"name":"api","command":"{}","depends_on":["db"]}},
            {{"name":"db","external":true,"healthcheck":{{"tcp":"127.0.0.1:{port}","interval_ms":200}}}}
        ]}}"#,
        sleep_cmd()
    );
    let (_d, p) = project(&json);
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    assert_eq!(rt.service_names(), vec!["db", "api"]);
    rt.start_all();
    wait_state(&rt, "api", ServiceState::Pending, 5).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(rt.service_status("api").unwrap().state, ServiceState::Pending);

    let _listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    rt.wait_ready("db", Duration::from_secs(10)).await.unwrap();
    rt.wait_ready("api", Duration::from_secs(10)).await.unwrap();
    rt.shutdown().await;
    assert!(rt.status().iter().all(|s| s.state.is_terminal()));
}

#[tokio::test]
async fn auto_ports_and_variables() {
    let json = format!(
        r#"{{"app":{{"name":"t"}},"services":[
            {{"name":"a","command":"{}","port":"auto","healthcheck":{{"tcp":"127.0.0.1:1","ready_timeout_ms":100}}}},
            {{"name":"b","command":"echo ${{services.a.url}} $PORT","port":"auto","restart":false,"healthcheck":{{"tcp":"127.0.0.1:1"}}}}
        ]}}"#,
        sleep_cmd()
    );
    let (_d, p) = project(&json);
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    let a = rt.service_status("a").unwrap();
    let port = a.port.unwrap();
    assert_eq!(a.url.as_deref(), Some(format!("http://127.0.0.1:{port}").as_str()));
    let b = rt.service_status("b").unwrap();
    assert!(b.command.unwrap().contains(&format!("http://127.0.0.1:{port}")));
}

#[tokio::test]
async fn setup_runs_once() {
    let (dir, p) = project(
        r#"{"app":{"name":"t"},"services":[{"name":"s","command":"echo started","restart":false,
            "setup":{"command":"echo prepared > marker.txt","creates":"marker.txt"}}]}"#,
    );
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start("s").unwrap();
    wait_state(&rt, "s", ServiceState::Exited, 10).await;
    assert!(dir.path().join("marker.txt").exists());
    let setup_runs = |rt: &Runtime| {
        rt.logs().query(&LogQuery { contains: Some("running setup".into()), ..Default::default() }).len()
    };
    assert_eq!(setup_runs(&rt), 1);
    rt.start("s").unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    wait_state(&rt, "s", ServiceState::Exited, 10).await;
    assert_eq!(setup_runs(&rt), 1);
}

#[tokio::test]
async fn serves_static_frontend_with_injection() {
    let (dir, p) = project(r#"{"app":{"name":"t"},"frontend":{"dist":"web"}}"#);
    std::fs::create_dir_all(dir.path().join("web/assets")).unwrap();
    std::fs::write(
        dir.path().join("web/index.html"),
        "<html><head><title>T</title></head><body>app</body></html>",
    )
    .unwrap();
    std::fs::write(dir.path().join("web/assets/app.js"), "console.log(1)").unwrap();
    let rt = Runtime::new(&p, Mode::Production).unwrap();
    rt.set_html_injection(Some("<script>/*bridge*/</script>".into()));
    rt.start_all();
    rt.wait_ready("frontend", Duration::from_secs(5)).await.unwrap();
    let url = rt.frontend_url().unwrap();
    let html = reqwest::get(&url).await.unwrap().text().await.unwrap();
    assert!(html.contains("<head><script>/*bridge*/</script><title>"), "{html}");
    let spa = reqwest::get(format!("{url}some/client/route")).await.unwrap();
    assert_eq!(spa.status(), 200);
    let js = reqwest::get(format!("{url}assets/app.js")).await.unwrap();
    assert!(js.headers()["content-type"].to_str().unwrap().contains("javascript"));
    let missing = reqwest::get(format!("{url}missing.png")).await.unwrap();
    assert_eq!(missing.status(), 404);
    rt.shutdown().await;
}

#[tokio::test]
async fn events_are_emitted() {
    let (_d, p) =
        project(r#"{"app":{"name":"t"},"services":[{"name":"e","command":"echo hi","restart":false}]}"#);
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    let mut rx = rt.subscribe();
    rt.start_all();
    let mut seen = vec![];
    let deadline = Instant::now() + Duration::from_secs(10);
    while !seen.contains(&ServiceState::Exited) && Instant::now() < deadline {
        if let Ok(Ok(RuntimeEvent::ServiceState { state, .. })) =
            tokio::time::timeout(Duration::from_secs(1), rx.recv()).await
        {
            seen.push(state);
        }
    }
    assert!(seen.contains(&ServiceState::Starting), "{seen:?}");
    assert!(seen.contains(&ServiceState::Exited), "{seen:?}");
}

#[tokio::test]
async fn start_while_stopping_is_not_lost() {
    let json =
        format!(r#"{{"app":{{"name":"t"}},"services":[{{"name":"svc","command":"{}"}}]}}"#, sleep_cmd());
    let (_d, p) = project(&json);
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    rt.wait_ready("svc", Duration::from_secs(10)).await.unwrap();
    rt.stop("svc").unwrap();
    // start again immediately, while the process is still being terminated
    tokio::time::sleep(Duration::from_millis(20)).await;
    rt.start("svc").unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    rt.wait_ready("svc", Duration::from_secs(15)).await.unwrap();
    rt.shutdown().await;
}

#[tokio::test]
async fn restart_starts_stopped_dependencies() {
    let json = format!(
        r#"{{"app":{{"name":"t"}},"services":[
            {{"name":"db","command":"{0}"}},
            {{"name":"api","command":"{0}","depends_on":["db"]}}
        ]}}"#,
        sleep_cmd()
    );
    let (_d, p) = project(&json);
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    rt.wait_ready("api", Duration::from_secs(10)).await.unwrap();
    rt.stop("db").unwrap();
    rt.wait_stopped("db", Duration::from_secs(15)).await.unwrap();
    rt.restart("api").unwrap();
    rt.wait_ready("db", Duration::from_secs(10)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let api = rt.wait_ready("api", Duration::from_secs(10)).await.unwrap();
    assert!(api.last_error.is_none());
    rt.shutdown().await;
}

#[tokio::test]
async fn build_step_runs_before_start_in_development_only() {
    let json = r#"{"app":{"name":"t"},"services":[{"name":"svc","command":"echo running","restart":false,
        "build":"echo compiled > built.txt"}]}"#;
    let (dir, p) = project(json);
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start("svc").unwrap();
    wait_state(&rt, "svc", ServiceState::Exited, 15).await;
    assert!(dir.path().join("built.txt").exists());
    let logs = rt.logs().query(&LogQuery { service: Some("svc".into()), ..Default::default() });
    assert!(logs.iter().any(|l| l.text.starts_with("build finished")), "{logs:?}");

    let (dir2, p2) = project(json);
    let rt2 = Runtime::new(&p2, Mode::Production).unwrap();
    rt2.start("svc").unwrap();
    wait_state(&rt2, "svc", ServiceState::Exited, 15).await;
    assert!(!dir2.path().join("built.txt").exists());
}

#[tokio::test]
async fn failed_build_is_reported() {
    let (_d, p) = project(
        r#"{"app":{"name":"t"},"services":[{"name":"svc","command":"echo never","build":"echo error: missing semicolon && exit 1"}]}"#,
    );
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start("svc").unwrap();
    let st = wait_state(&rt, "svc", ServiceState::Failed, 15).await;
    assert!(st.last_error.unwrap().starts_with("build failed"));
    let errs =
        rt.logs().query(&LogQuery { contains: Some("missing semicolon".into()), ..Default::default() });
    assert_eq!(errs.iter().filter(|l| l.stream == LogStream::Stdout).count(), 1);
}

#[tokio::test]
async fn metrics_are_sampled() {
    let json =
        format!(r#"{{"app":{{"name":"t"}},"services":[{{"name":"svc","command":"{}"}}]}}"#, sleep_cmd());
    let (_d, p) = project(&json);
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    rt.wait_ready("svc", Duration::from_secs(10)).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let m = loop {
        if let Some(m) = rt.service_status("svc").unwrap().metrics {
            break m;
        }
        assert!(Instant::now() < deadline, "no metrics");
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert!(m.memory_bytes > 0);
    assert!(m.processes >= 1);
    rt.shutdown().await;
    assert!(rt.service_status("svc").unwrap().metrics.is_none());
}

#[tokio::test]
async fn services_are_filtered_by_platform() {
    let json = format!(
        r#"{{"app":{{"name":"t"}},"services":[
            {{"name":"everywhere","command":"{0}"}},
            {{"name":"toolchain","command":"{0}","platforms":["desktop","server"]}},
            {{"name":"phone","command":"{0}","platforms":["android"],"depends_on":["toolchain"]}}
        ]}}"#,
        sleep_cmd()
    );
    let (_d, p) = project(&json);
    let desktop = Runtime::new(&p, Mode::Development).unwrap();
    assert_eq!(desktop.platform(), Platform::Desktop);
    assert_eq!(desktop.service_names(), vec!["everywhere", "toolchain"]);

    let android = Runtime::with_adapter(&p, Mode::Development, Arc::new(AndroidAdapter::new())).unwrap();
    assert_eq!(android.platform(), Platform::Android);
    assert_eq!(android.service_names(), vec!["everywhere", "phone"]);
    // the dependency on a service that does not exist on this platform is dropped
    assert!(android.service_status("phone").unwrap().depends_on.is_empty());
    assert_eq!(android.capabilities().processes, ProcessSupport::Restricted);
}

#[tokio::test]
async fn android_rejects_programs_that_are_not_bundled() {
    let (_d, p) = project(
        r#"{"app":{"name":"t"},"services":[{"name":"api","command":["cargo","run"],"restart":false}]}"#,
    );
    let adapter = AndroidAdapter::new().with_program("node", "/apk/lib/libnode.so");
    let rt = Runtime::with_adapter(&p, Mode::Development, Arc::new(adapter)).unwrap();
    rt.start("api").unwrap();
    let st = wait_state(&rt, "api", ServiceState::Failed, 10).await;
    let err = st.last_error.unwrap_or_default();
    assert!(err.contains("cannot run on Android") && err.contains("bundled: node"), "{err}");
}

#[tokio::test]
async fn background_pauses_and_foreground_resumes() {
    let json = format!(
        r#"{{"app":{{"name":"t"}},"services":[
            {{"name":"sync","command":"{0}","background":"pause"}},
            {{"name":"api","command":"{0}"}}
        ]}}"#,
        sleep_cmd()
    );
    let (_d, p) = project(&json);
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    rt.wait_ready("sync", Duration::from_secs(10)).await.unwrap();
    rt.wait_ready("api", Duration::from_secs(10)).await.unwrap();
    // only services with the default policy (`keep`) need a foreground service on Android
    assert_eq!(rt.keep_alive(), vec!["api"]);

    let mut events = rt.subscribe();
    assert_eq!(rt.lifecycle(LifecycleEvent::Background), vec!["sync"]);
    assert!(rt.in_background());
    rt.wait_stopped("sync", Duration::from_secs(10)).await.unwrap();
    assert_eq!(rt.service_status("api").unwrap().state, ServiceState::Running);
    let lifecycle_event = loop {
        match tokio::time::timeout(Duration::from_secs(5), events.recv()).await.unwrap().unwrap() {
            RuntimeEvent::Lifecycle { event, services } => break (event, services),
            _ => continue,
        }
    };
    assert_eq!(lifecycle_event, (LifecycleEvent::Background, vec!["sync".to_string()]));

    // a second background event does not pause anything new
    assert!(rt.lifecycle(LifecycleEvent::LowMemory).is_empty());
    assert_eq!(rt.lifecycle(LifecycleEvent::Foreground), vec!["sync"]);
    assert!(!rt.in_background());
    rt.wait_ready("sync", Duration::from_secs(10)).await.unwrap();
    rt.shutdown().await;
}

#[tokio::test]
async fn limit_violation_stops_and_restarts_the_service() {
    let (_d, p) = project(&format!(
        r#"{{"app":{{"name":"t"}},"services":[
            {{"name":"w","command":"{}","restart":"on-failure","limits":{{"memory_mb":64}}}},
            {{"name":"once","command":"{}","restart":false,"limits":{{"processes":50}}}}]}}"#,
        sleep_cmd(),
        sleep_cmd()
    ));
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    wait_state(&rt, "w", ServiceState::Running, 10).await;
    wait_state(&rt, "once", ServiceState::Running, 10).await;

    // what the watchdog does when a tree is over its limit
    let kill = |name: &str, reason: &str| {
        let slot = rt.inner.slot(name).unwrap();
        *slot.kill_reason.lock().unwrap() = Some(reason.to_string());
        slot.kill.notify_one();
    };
    kill("w", "memory limit exceeded (80 MB > 64 MB)");
    let deadline = Instant::now() + Duration::from_secs(15);
    while rt.service_status("w").unwrap().restarts < 1 {
        assert!(Instant::now() < deadline, "not restarted: {:?}", rt.service_status("w"));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    wait_state(&rt, "w", ServiceState::Running, 15).await;
    let lines = rt.logs().query(&LogQuery { service: Some("w".into()), ..Default::default() });
    assert!(lines.iter().any(|l| l.text.contains("memory limit exceeded")), "{lines:?}");

    // without restart the service ends as crashed, with the reason as error
    kill("once", "process limit exceeded (51 > 50)");
    let st = wait_state(&rt, "once", ServiceState::Crashed, 15).await;
    assert_eq!(st.last_error.as_deref(), Some("process limit exceeded (51 > 50)"));

    // a wake-up without a reason (left over from an earlier run) does nothing
    rt.inner.slot("w").unwrap().kill.notify_one();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rt.service_status("w").unwrap().state, ServiceState::Running);
    rt.shutdown().await;
}

#[test]
fn watchdog_checks_only_watchdog_limits() {
    use crate::platform::{Enforcement, LimitSupport};
    let limits =
        openshell_config::LimitsConfig { memory_mb: Some(100), cpu_percent: Some(50), processes: Some(3) };
    let m = Metrics { cpu_percent: 400.0, memory_bytes: 200 * 1024 * 1024, processes: 2 };
    let w = LimitSupport::watchdog();
    assert_eq!(
        metrics::violation(&limits, &m, &w).as_deref(),
        Some("memory limit exceeded (200 MB > 100 MB)")
    );
    let small = Metrics { memory_bytes: 10 * 1024 * 1024, processes: 5, ..m };
    assert_eq!(metrics::violation(&limits, &small, &w).as_deref(), Some("process limit exceeded (5 > 3)"));
    let ok = Metrics { memory_bytes: 10 * 1024 * 1024, ..m };
    assert_eq!(metrics::violation(&limits, &ok, &w), None, "CPU is never a watchdog limit");
    // hard limits are the OS's job
    let hard =
        LimitSupport { memory: Enforcement::Hard, cpu: Enforcement::Hard, processes: Enforcement::Hard };
    assert_eq!(metrics::violation(&limits, &small, &hard), None);
    let warnings = metrics::unsupported_limits(&limits, &w);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("cpu_percent"));
}

#[test]
fn cpu_rate_is_relative_to_all_processors() {
    assert_eq!(process::cpu_rate(100, 4), 2500); // one of four cores = 25 %
    assert_eq!(process::cpu_rate(50, 1), 5000);
    assert_eq!(process::cpu_rate(800, 4), 10_000); // capped at 100 %
    assert_eq!(process::cpu_rate(1, 64), 1); // at least 0.01 %
}

#[cfg(windows)]
#[tokio::test]
async fn windows_job_limits_process_count() {
    // cmd.exe is the only process allowed: it cannot start `ping`
    let (_d, p) = project(
        r#"{"app":{"name":"t"},"services":[{"name":"one","command":"ping -n 2 127.0.0.1 > NUL","restart":false,"limits":{"processes":1}}]}"#,
    );
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start("one").unwrap();
    let st = wait_state(&rt, "one", ServiceState::Crashed, 15).await;
    assert_ne!(st.exit_code, Some(0));
}

#[tokio::test]
async fn shell_metrics_and_service_env() {
    let (_d, p) = project(&format!(
        r#"{{"app":{{"name":"t"}},"services":[{{"name":"s","command":"{}","port":"auto","env":{{"GREETING":"hi ${{port}}"}}}}]}}"#,
        sleep_cmd()
    ));
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    // nothing listens on the port: the service stays `starting`, which is enough here
    wait_state(&rt, "s", ServiceState::Starting, 10).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    let shell = loop {
        rt.mark_observed();
        if let Some(m) = rt.shell_metrics() {
            break m;
        }
        assert!(Instant::now() < deadline, "no shell metrics");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(shell.pid, std::process::id());
    assert!(shell.memory_bytes > 0);
    assert_eq!(shell.sample_interval_s, 2, "observed: fast sampling");

    let (cwd, env) = rt.service_env("s").unwrap();
    assert_eq!(cwd, p.root);
    let port = rt.service_status("s").unwrap().port.unwrap();
    assert_eq!(env["GREETING"], format!("hi {port}"));
    assert_eq!(env["OPENSHELL_SERVICE"], "s");
    assert!(rt.service_env("nope").is_err());
    rt.shutdown().await;
}

#[tokio::test]
async fn process_isolation_cleans_the_environment() {
    // a variable only the shell has (stands in for API keys and tokens)
    std::env::set_var("OPENSHELL_TEST_SECRET_7F3A", "leaked");
    let show = if cfg!(windows) {
        "echo [%OPENSHELL_TEST_SECRET_7F3A%] [%TMP%] [%KEEP%] & ping -n 3 127.0.0.1 >nul"
    } else {
        "echo [$OPENSHELL_TEST_SECRET_7F3A] [$TMPDIR] [$KEEP]; sleep 2"
    };
    let (_d, p) = project(&format!(
        r#"{{"app":{{"name":"t"}},"services":[
            {{"name":"iso","command":"{show}","restart":false,"isolation":"process","env":{{"KEEP":"kept"}}}},
            {{"name":"open","command":"{show}","restart":false}},
            {{"name":"lim","command":"{show}","restart":false,"limits":{{"processes":50}},"env":{{"KEEP":"kept"}}}}]}}"#
    ));
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    wait_state(&rt, "iso", ServiceState::Exited, 15).await;
    wait_state(&rt, "open", ServiceState::Exited, 15).await;
    let text = |name: &str| {
        rt.logs()
            .query(&LogQuery { service: Some(name.into()), ..Default::default() })
            .iter()
            .map(|l| l.text.clone())
            .collect::<Vec<_>>()
            .join("\n")
    };
    // the output is piped asynchronously: wait until both lines arrived
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(text("iso").contains("[kept]") && text("open").contains("leaked")) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let iso = text("iso");
    let lim = text("lim");
    assert!(lim.contains("[kept]"), "LIM {lim}");
    assert!(!iso.contains("leaked"), "{iso}");
    assert!(iso.contains("[kept]"), "explicit variables stay: {iso}");
    assert!(iso.contains(&format!("tmp{}iso", std::path::MAIN_SEPARATOR)), "private temp directory: {iso}");
    let open = text("open");
    assert!(open.contains("leaked"), "without isolation the environment is inherited: {open}");
    rt.shutdown().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_sandbox_restricts_writes() {
    if crate::isolate::landlock::abi() < 1 {
        assert!(std::env::var_os("OPENSHELL_REQUIRE_LINUX_ISOLATION").is_none(), "Landlock is not available");
        eprintln!("Landlock not available: skipped");
        return;
    }
    let (d, p) = project(
        r#"{"app":{"name":"t"},"services":[
            {"name":"sb","command":"touch inside/ok && (touch denied || echo WRITE-DENIED)","restart":false,
             "isolation":"sandbox","sandbox":{"write":["inside"]}}]}"#,
    );
    std::fs::create_dir_all(d.path().join("inside")).unwrap();
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    wait_state(&rt, "sb", ServiceState::Exited, 15).await;
    let lines = rt.logs().query(&LogQuery { service: Some("sb".into()), ..Default::default() });
    assert!(lines.iter().any(|l| l.text.contains("WRITE-DENIED")), "{lines:?}");
    assert!(d.path().join("inside/ok").is_file());
    assert!(!d.path().join("denied").exists());
    rt.shutdown().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_cgroup_limits_when_available() {
    use crate::platform::Enforcement;
    let support = crate::platform::LimitSupport::native();
    if support.cpu != Enforcement::Hard {
        assert!(std::env::var_os("OPENSHELL_REQUIRE_LINUX_ISOLATION").is_none(), "no cgroup v2 backend");
        eprintln!("no writable cgroup v2 / systemd scope: skipped");
        return;
    }
    let (_d, p) = project(
        r#"{"app":{"name":"t"},"services":[
            {"name":"c","command":"cat /proc/self/cgroup; sleep 30","restart":false,
             "limits":{"cpu_percent":25,"memory_mb":64,"processes":20}}]}"#,
    );
    let rt = Runtime::new(&p, Mode::Development).unwrap();
    rt.start_all();
    wait_state(&rt, "c", ServiceState::Running, 15).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let lines = rt.logs().query(&LogQuery { service: Some("c".into()), ..Default::default() });
    let cg = lines
        .iter()
        .find_map(|l| l.text.trim().strip_prefix("0::").map(str::to_string))
        .expect("cgroup line");
    assert!(cg.contains("openshell-"), "{cg}");
    let dir = std::path::Path::new("/sys/fs/cgroup").join(cg.trim().trim_start_matches('/'));
    if dir.join("cpu.max").is_file() {
        assert_eq!(std::fs::read_to_string(dir.join("cpu.max")).unwrap().trim(), "25000 100000");
        assert_eq!(
            std::fs::read_to_string(dir.join("memory.max")).unwrap().trim(),
            (64 * 1024 * 1024).to_string()
        );
        assert_eq!(std::fs::read_to_string(dir.join("pids.max")).unwrap().trim(), "20");
    }
    rt.shutdown().await;
}
