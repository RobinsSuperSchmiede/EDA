#!/usr/bin/env python3
"""Performance benchmark of the OpenShell runtime.

Starts an app headless (`openshell dev --headless`) several times and measures

* **startup**: launch until every autostart service is `running` (health checks passed),
* **memory**: resident memory of the shell process (runtime, control API, agent layer –
  without the app's own services),
* **idle CPU, unobserved**: CPU time of the shell while nobody calls the control API,
* **idle CPU, observed**: the same while `GET /v1/status` is polled every 2 s (like the
  runtime panel or `openshell status` in a loop),
* **threads** where the OS reports them.

CPU time and memory are read from the operating system, not from the shell itself, so the
measurement does not disturb what it measures.

    python scripts/bench.py                                   # target/release/openshell, examples/todo-app
    python scripts/bench.py --openshell path/to/openshell --runs 5 --idle 30
    python scripts/bench.py --json out.json                   # machine-readable result
    python scripts/bench.py --compare before.json             # fail on > 20 % regressions
    python scripts/bench.py --budget                          # fail when over the absolute budgets (CI)

Standard library only.
"""
from __future__ import annotations

import argparse
import json
import os
import statistics
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# absolute budgets for --budget (generous: CI runners are slow and noisy)
BUDGETS = {
    "startup_ms": 8000,
    "memory_mb": 64,
    "idle_cpu_percent": 1.0,
    "observed_cpu_percent": 3.0,
}
# --compare: a metric regresses when it is worse by more than this factor *and* this amount
REGRESSION_FACTOR = 1.2
REGRESSION_SLACK = {"startup_ms": 150, "memory_mb": 2, "idle_cpu_percent": 0.2, "observed_cpu_percent": 0.3, "threads": 2}


# --- process metrics from the OS ------------------------------------------------------------

if os.name == "nt":
    import ctypes
    from ctypes import wintypes

    _k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    _psapi = ctypes.WinDLL("psapi", use_last_error=True)
    PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
    PROCESS_VM_READ = 0x0010

    class _FILETIME(ctypes.Structure):
        _fields_ = [("lo", wintypes.DWORD), ("hi", wintypes.DWORD)]

    class _PMC(ctypes.Structure):
        _fields_ = [
            ("cb", wintypes.DWORD),
            ("PageFaultCount", wintypes.DWORD),
            ("PeakWorkingSetSize", ctypes.c_size_t),
            ("WorkingSetSize", ctypes.c_size_t),
            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
            ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
            ("PagefileUsage", ctypes.c_size_t),
            ("PeakPagefileUsage", ctypes.c_size_t),
        ]

    class _PE32(ctypes.Structure):
        _fields_ = [
            ("dwSize", wintypes.DWORD),
            ("cntUsage", wintypes.DWORD),
            ("th32ProcessID", wintypes.DWORD),
            ("th32DefaultHeapID", ctypes.c_void_p),
            ("th32ModuleID", wintypes.DWORD),
            ("cntThreads", wintypes.DWORD),
            ("th32ParentProcessID", wintypes.DWORD),
            ("pcPriClassBase", ctypes.c_long),
            ("dwFlags", wintypes.DWORD),
            ("szExeFile", ctypes.c_wchar * 260),
        ]

    _k32.OpenProcess.restype = wintypes.HANDLE
    _k32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE

    def _open(pid: int):
        h = _k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, False, pid)
        if not h:
            raise OSError(f"cannot open process {pid}")
        return h

    def cpu_seconds(pid: int) -> float:
        h = _open(pid)
        try:
            c, e, k, u = _FILETIME(), _FILETIME(), _FILETIME(), _FILETIME()
            _k32.GetProcessTimes(h, ctypes.byref(c), ctypes.byref(e), ctypes.byref(k), ctypes.byref(u))
            ticks = (k.hi << 32 | k.lo) + (u.hi << 32 | u.lo)
            return ticks / 1e7
        finally:
            _k32.CloseHandle(h)

    def rss_bytes(pid: int) -> int:
        h = _open(pid)
        try:
            pmc = _PMC()
            pmc.cb = ctypes.sizeof(_PMC)
            _psapi.GetProcessMemoryInfo(h, ctypes.byref(pmc), pmc.cb)
            return int(pmc.WorkingSetSize)
        finally:
            _k32.CloseHandle(h)

    def threads(pid: int) -> int | None:
        snap = _k32.CreateToolhelp32Snapshot(0x2, 0)  # TH32CS_SNAPPROCESS
        try:
            e = _PE32()
            e.dwSize = ctypes.sizeof(_PE32)
            ok = _k32.Process32FirstW(snap, ctypes.byref(e))
            while ok:
                if e.th32ProcessID == pid:
                    return int(e.cntThreads)
                ok = _k32.Process32NextW(snap, ctypes.byref(e))
            return None
        finally:
            _k32.CloseHandle(snap)

elif sys.platform.startswith("linux"):
    _TICK = os.sysconf("SC_CLK_TCK")

    def cpu_seconds(pid: int) -> float:
        fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        return (int(fields[11]) + int(fields[12])) / _TICK  # utime + stime

    def _status(pid: int, key: str) -> str | None:
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith(key + ":"):
                return line.split(":", 1)[1].strip()
        return None

    def rss_bytes(pid: int) -> int:
        return int((_status(pid, "VmRSS") or "0 kB").split()[0]) * 1024

    def threads(pid: int) -> int | None:
        t = _status(pid, "Threads")
        return int(t) if t else None

else:  # macOS and other Unix

    def _ps(pid: int, field: str) -> str:
        return subprocess.run(["ps", "-o", f"{field}=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()

    def cpu_seconds(pid: int) -> float:
        total = 0.0
        text = _ps(pid, "time")  # [[dd-]hh:]mm:ss.cc
        days, _, rest = text.rpartition("-")
        parts = [float(p) for p in rest.split(":")]
        for p in parts:
            total = total * 60 + p
        return total + (float(days) * 86400 if days else 0)

    def rss_bytes(pid: int) -> int:
        return int(_ps(pid, "rss") or 0) * 1024

    def threads(pid: int) -> int | None:
        out = subprocess.run(["ps", "-M", "-p", str(pid)], capture_output=True, text=True).stdout
        lines = [l for l in out.splitlines()[1:] if l.strip()]
        return len(lines) or None


# --- control API -----------------------------------------------------------------------------


def api(info: dict, method: str, path: str) -> dict:
    req = urllib.request.Request(info["url"] + path, method=method)
    req.add_header("Authorization", f"Bearer {info['token']}")
    with urllib.request.urlopen(req, timeout=10) as r:
        body = r.read()
        return json.loads(body) if body else {}


def default_binary() -> str:
    exe = "openshell.exe" if os.name == "nt" else "openshell"
    for profile in ("release", "debug"):
        p = ROOT / "target" / profile / exe
        if p.exists():
            return str(p)
    return "openshell"


def one_run(openshell: str, project: Path, idle: float) -> dict:
    state_file = project / ".openshell" / "runtime.json"
    state_file.unlink(missing_ok=True)
    t0 = time.perf_counter()
    proc = subprocess.Popen(
        [openshell, "dev", "--headless", "--project", str(project)],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        info = None
        while time.perf_counter() - t0 < 60:
            if proc.poll() is not None:
                raise RuntimeError(f"openshell exited with code {proc.returncode} during startup")
            try:
                info = json.loads(state_file.read_text(encoding="utf-8"))
                break
            except (OSError, ValueError):
                time.sleep(0.01)
        if not info:
            raise RuntimeError("runtime.json did not appear within 60 s")
        startup_ms = None
        while time.perf_counter() - t0 < 60:
            st = api(info, "GET", "/v1/status")
            auto = [s for s in st["services"] if s.get("autostart", True)]
            bad = [s["name"] for s in auto if s["state"] in ("failed", "crashed")]
            if bad:
                raise RuntimeError(f"services failed: {', '.join(bad)}")
            if auto and all(s["state"] == "running" for s in auto):
                startup_ms = (time.perf_counter() - t0) * 1000
                break
            time.sleep(0.02)
        if startup_ms is None:
            raise RuntimeError("services did not become ready within 60 s")
        pid = int(info["pid"])

        # settle: first samples, caches, lazy initialisation
        time.sleep(3)
        # unobserved idle: no API calls at all (the observation window of the shell is 15 s)
        time.sleep(16)
        c0, w0 = cpu_seconds(pid), time.perf_counter()
        time.sleep(idle)
        c1, w1 = cpu_seconds(pid), time.perf_counter()
        idle_cpu = (c1 - c0) / (w1 - w0) * 100
        mem = rss_bytes(pid)
        thr = threads(pid)
        # observed idle: poll the status like the runtime panel does
        c0, w0 = cpu_seconds(pid), time.perf_counter()
        end = w0 + idle
        while time.perf_counter() < end:
            api(info, "GET", "/v1/status")
            time.sleep(2)
        c1, w1 = cpu_seconds(pid), time.perf_counter()
        observed_cpu = (c1 - c0) / (w1 - w0) * 100
        try:
            api(info, "POST", "/v1/shutdown")
        except Exception:
            pass
        proc.wait(timeout=30)
        return {
            "startup_ms": round(startup_ms),
            "memory_mb": round(mem / 1_048_576, 1),
            "idle_cpu_percent": round(idle_cpu, 2),
            "observed_cpu_percent": round(observed_cpu, 2),
            "threads": thr,
        }
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--openshell", default=default_binary(), help="openshell binary (default: target/release)")
    ap.add_argument("--project", default=str(ROOT / "examples" / "todo-app"), help="app to run")
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--idle", type=float, default=20, help="seconds per idle measurement")
    ap.add_argument("--json", help="write the result to this file")
    ap.add_argument("--compare", help="earlier --json result; fail on regressions")
    ap.add_argument("--budget", action="store_true", help="fail when over the absolute budgets")
    a = ap.parse_args()

    project = Path(a.project).resolve()
    print(f"openshell: {a.openshell}\nproject:   {project}\nruns:      {a.runs} x ({a.idle:.0f} s unobserved + {a.idle:.0f} s observed idle)\n")
    runs = []
    for i in range(a.runs):
        r = one_run(a.openshell, project, a.idle)
        runs.append(r)
        print(f"  run {i + 1}: " + "  ".join(f"{k}={v}" for k, v in r.items()), flush=True)
    keys = ["startup_ms", "memory_mb", "idle_cpu_percent", "observed_cpu_percent", "threads"]
    median = {k: (statistics.median([r[k] for r in runs if r[k] is not None]) if any(r[k] is not None for r in runs) else None) for k in keys}
    labels = {
        "startup_ms": "start until all services are running (ms)",
        "memory_mb": "shell memory, resident (MB)",
        "idle_cpu_percent": "idle CPU, nobody watching (% of one core)",
        "observed_cpu_percent": "idle CPU, status polled every 2 s (% of one core)",
        "threads": "threads of the shell process",
    }
    print("\nmedian")
    for k in keys:
        print(f"  {labels[k]:<52} {median[k]}")
    result = {
        "openshell": a.openshell,
        "platform": sys.platform,
        "project": project.name,
        "runs": runs,
        "median": median,
        "time": time.strftime("%Y-%m-%dT%H:%M:%S"),
    }
    if a.json:
        Path(a.json).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")

    failures = []
    if a.budget:
        for k, limit in BUDGETS.items():
            if median[k] is not None and median[k] > limit:
                failures.append(f"{k} = {median[k]} is over the budget of {limit}")
    if a.compare:
        before = json.loads(Path(a.compare).read_text(encoding="utf-8"))["median"]
        print("\ncompared with", a.compare)
        for k in keys:
            old, new = before.get(k), median[k]
            if old is None or new is None:
                continue
            change = (new - old) / old * 100 if old else 0.0
            print(f"  {k:<22} {old:>8} -> {new:<8} ({change:+.0f} %)")
            if new > old * REGRESSION_FACTOR and new - old > REGRESSION_SLACK[k]:
                failures.append(f"{k} regressed: {old} -> {new}")
    for f in failures:
        print("FAIL:", f)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
