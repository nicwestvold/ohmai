"""Run three Debug menu bar configurations against the same synthetic workload on macOS."""
import argparse
import ctypes as ct
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import select
import shutil
import signal
import statistics
import subprocess
import tempfile
import time

APP = Path(__file__).resolve().parents[1] / "build/Build/Products/Debug/ohmai.app/Contents/MacOS"
LIB = ct.CDLL(None, use_errno=True)
TIMEBASE = (ct.c_uint32 * 2)()
if LIB.mach_timebase_info(TIMEBASE):
    raise RuntimeError("mach_timebase_info")
AGENTS = ["claude", "codex", "pi"]


def sample(pids):
    # Darwin rusage_info_v2, sys/resource.h. Process time is in Mach ticks.
    total = dict(cpu=0, idle_wakeups=0, interrupts=0, rss=0, footprint=0)
    for pid in pids:
        info = (ct.c_uint64 * 20)()
        if LIB.proc_pid_rusage(pid, 2, info):
            raise OSError(ct.get_errno(), "proc_pid_rusage")
        total["cpu"] += (info[2] + info[3]) * TIMEBASE[0] / TIMEBASE[1] / 1e9
        total["idle_wakeups"] += info[4]
        total["interrupts"] += info[5]
        total["rss"] += info[8] / 1048576
        total["footprint"] += info[9] / 1048576
    return total


def status(folder, pid, state, *, age=0, reused=False):
    ms = int(time.time() * 1000)
    payload = dict(v=1, pid=pid, sessionId="shared", cwd="/demo", status=state,
                   startedAt=ms - (86400000 if reused else 0), statusUpdatedAt=ms - age*1000)
    temp = folder / "new.tmp"
    temp.write_text(json.dumps(payload))
    temp.replace(folder / f"{pid}.json")


def record(kind):
    stamp = datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")
    if kind == "session_meta":
        payload = {"id": "demo", "cwd": "/demo"}
    else:
        payload = {"type": kind}
    return json.dumps(dict(timestamp=stamp, ordinal=0,
                           type="session_meta" if kind == "session_meta" else "event_msg",
                           payload=payload), separators=(",", ":")) + "\n"


class Trial:
    def __init__(self, root, mode):
        self.root, self.mode = root, mode
        self.sources = ["swift", "rust"] if mode == "both" else [mode]
        self.claude = root / ".claude/sessions"
        self.pi = root / "Library/Application Support/ohmai/pi"
        self.codex = root / ".codex/sessions"
        self.env = dict(HOME=str(root), PATH="/usr/bin:/bin", OHMAI_BENCH_OBSERVERS=mode,
                        OHMAI_COMPARE_CLI="1" if mode == "both" else "0",
                        OHMAI_CLAUDE_SESSIONS_DIR=str(self.claude), OHMAI_PI_STATUS_DIR=str(self.pi),
                        OHMAI_CODEX_SESSIONS_DIR=str(self.codex), OHMAI_USAGE_HOME=str(root),
                        OHMAI_LEDGER_DB=str(root / "usage.sqlite"))
        self.state = {}
        # The menu's rows per source: [needs you, working, quiet, done, unconfirmed, ended].
        self.registry = {}
        self.child = None
        self.app = None
        self.agents = []
        self.samples = []
        self.latencies = {s: [] for s in self.sources}
        self.failures = []
        self.lost = 0

    def read_event(self, timeout):
        if not select.select([self.app.stdout], [], [], max(0, timeout))[0]:
            return None
        line = self.app.stdout.readline()
        if not line:
            raise RuntimeError(f"Debug app exited early ({self.app.poll()})")
        return json.loads(line)

    def read(self, timeout):
        event = self.read_event(timeout)
        if event is None:
            return None
        source = event["source"]
        if "registry" in event:
            self.registry["rust" if source in ("fallback", "lost") else source] = event["registry"]
        if source == "lost" and "registry" in event and not event["registry"][4]:
            raise RuntimeError("Observer loss did not mark sessions unconfirmed")
        if source == "rust" and self.mode == "rust":
            self.fallback = event["swiftProviders"]
        if source in self.sources:
            self.state[source] = sum((event[k] for k in AGENTS), [])
            if source == "rust":
                self.child = event["child"]
        elif source == "fallback":
            self.child = None
            self.state["rust"] = sum((event[k] for k in AGENTS), [])
        elif source == "lost":
            if any(sum(event[k]) for k in AGENTS):
                raise RuntimeError("Retained claims after observer loss")
            self.state.pop("rust", None)
            self.child = None
            self.lost += 1
        return source

    def metrics(self):
        pids = [self.app.pid]
        if "rust" in self.sources:
            if self.child is None:
                raise RuntimeError("Missing observer during sample")
            pids.append(self.child)
        values = sample(pids)
        self.samples.append(values)
        return values

    def step(self, name, action, expected, *, timed=True, timeout=9):
        start = time.monotonic()
        action()
        arrivals = {}
        while time.monotonic() < start + timeout:
            source = self.read(start + timeout - time.monotonic())
            if source in self.sources and self.state[source] == expected:
                arrivals.setdefault(source, round(1000*(time.monotonic()-start), 1))
            if len(arrivals) == len(self.sources) and all(self.state.get(s) == expected for s in self.sources):
                break
        for source in self.sources:
            if source not in arrivals or self.state.get(source) != expected or (
                    name in ("Pi crash", "Claude exit") and arrivals[source] > 1000):
                self.failures.append(f"{source}/{name}")
            elif timed:
                self.latencies[source].append(arrivals[source])
        print(name, arrivals, "ms", {s: self.state.get(s) for s in self.sources if self.state.get(s) != expected},
              flush=True)
        self.metrics()

    def expect_rows(self, name, check, timeout=3):
        """Checks the menu's rows for every source that reports them."""
        deadline = time.monotonic() + timeout
        sources = [s for s in self.sources if s in self.registry]
        while time.monotonic() < deadline and not all(check(self.registry[s], s) for s in sources):
            self.read(deadline - time.monotonic())
        for source in sources:
            if not check(self.registry[source], source):
                self.failures.append(f"{source}/menu: {name}")
        print("menu:", name, {s: self.registry[s] for s in sources}, flush=True)

    def prepare_home(self):
        for directory in [self.claude, self.pi, self.codex, self.root / ".claude/projects",
                          self.root / ".pi/agent/sessions", self.root / "empty"]:
            directory.mkdir(parents=True)

    def check_failed_launches(self):
        """No child ever reaches ready. The second failure starts Swift, the third exhausts retries."""
        self.prepare_home()
        bundle = self.root / "ohmai.app"
        shutil.copytree(APP.parents[1], bundle, symlinks=True)
        binaries = bundle / "Contents/MacOS"
        observer = binaries / "ohmai-observer"
        observer.unlink()
        observer.symlink_to("/usr/bin/false")
        for state in ["idle", "waiting"]:
            self.agents.append(subprocess.Popen(["/bin/sleep", "60"], env=self.env))
            status(self.claude, self.agents[-1].pid, state)
        self.app = subprocess.Popen([binaries / "ohmai"], cwd=self.root, env=self.env,
                                    stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
        deadline = time.monotonic() + 30
        losses = 0
        while event := self.read_event(deadline - time.monotonic()):
            source = event["source"]
            if source == "lost":
                losses += 1
                if losses == 1:
                    continue
            elif source != "fallback":
                continue
            if event["registry"] != [1, 0, 0, 1, 0, 0] or event["claude"] != [0, 1]:
                raise RuntimeError(f"Failed launch discarded Swift observations: {event}")
            if source == "fallback" and losses == 2:
                print("Swift observations survived consecutive launch failures", flush=True)
                return
        raise TimeoutError("Expected two retries and permanent Swift fallback")

    def launch(self):
        self.prepare_home()
        self.rollout = self.codex / "rollout-test.jsonl"
        self.rollout.write_text(record("session_meta"))
        writer = self.root / "codex"
        shutil.copy(APP / "ohmai-observer", writer)
        # A synthetic process named codex holds the same writable inode throughout the turn.
        with self.rollout.open("a") as handle:
            self.agents.append(subprocess.Popen(
                [writer, "watch", "--claude-dir", self.root / "empty", "--json"],
                pass_fds=[handle.fileno()], env=self.env, stdout=subprocess.DEVNULL))
        for _ in range(2):
            self.agents.append(subprocess.Popen(["/bin/sleep", "90000"], env=self.env))
        self.a, self.b = self.agents[1:]
        start = time.monotonic()
        self.app = subprocess.Popen([APP / "ohmai"], cwd=self.root, env=self.env,
                                    stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
        startup = False
        while not startup or ("rust" in self.sources and self.child is None):
            if time.monotonic() > start + 15:
                raise TimeoutError("No ready signal")
            if self.read(1) == "startup":
                startup = True
        self.start_ms = round((time.monotonic() - start)*1000, 1)
        print(self.mode, "ready", self.start_ms, "ms", flush=True)

    def idle(self, seconds):
        time.sleep(2)
        before = self.metrics()
        start = time.monotonic()
        after = before
        deadline = start + seconds
        while time.monotonic() < deadline:
            time.sleep(min(60, max(0, deadline - time.monotonic())))
            after = self.metrics()
            if seconds > 60:
                print("Idle sample", round(time.monotonic() - start), round(after["footprint"], 2), "MiB", flush=True)
        dt = time.monotonic() - start
        self.summary = dict(mode=self.mode, ready_ms=self.start_ms, idle_seconds=round(dt, 1),
                            idle_cpu_pct=round((after["cpu"] - before["cpu"])*100/dt, 3),
                            idle_start_mib=round(before["footprint"], 2),
                            idle_footprint_mib=round(after["footprint"], 2),
                            idle_rss_mib=round(after["rss"], 2),
                            idle_wakeups=after["idle_wakeups"]-before["idle_wakeups"],
                            interrupt_wakeups=after["interrupts"]-before["interrupts"])
        print(self.summary, flush=True)

    def run(self, seconds):
        self.launch()
        self.idle(seconds)
        empty = [0]*6
        busy = [1, 0, 0, 0, 0, 0]
        waiting = [0, 1, 0, 0, 0, 0]
        self.step("Claude starts", lambda: status(self.claude, self.a.pid, "busy"), busy)
        if self.mode == "swift":
            file = self.claude / f"{self.a.pid}.json"
            self.step("malformed status", lambda: file.write_text("{"), empty)
            self.expect_rows("live process with unreadable status", lambda rows, s: rows[4:] == [1, 0])
        self.step("approval", lambda: status(self.claude, self.a.pid, "waiting"), waiting)
        self.step("resume", lambda: status(self.claude, self.a.pid, "busy"), busy)
        self.step("two processes one conversation", lambda: status(self.claude, self.b.pid, "busy"),
                  [2, 0, 0, 0, 0, 0])
        self.step("PID reuse", lambda: status(self.claude, self.b.pid, "busy", reused=True), busy)
        self.step("quiet session", lambda: status(self.claude, self.a.pid, "busy", age=7200), empty)
        if self.mode == "rust":
            self.step("long wait", lambda: status(self.claude, self.a.pid, "waiting", age=1200), waiting)
            if self.fallback:
                raise RuntimeError("Long wait started duplicate watchers")
            self.step("wait cap", lambda: status(self.claude, self.a.pid, "waiting", age=3700), empty)
            # No lease now, but the menu still shows the wait.
            self.expect_rows("wait past the cap", lambda rows, s: rows[0] == 1)
            project = self.root / ".claude/projects/demo"
            project.mkdir()
            (project / "shared.jsonl").touch()
            self.step("recent transcript", lambda: status(self.claude, self.a.pid, "busy", age=7200), busy)
            if self.fallback:
                raise RuntimeError("Busy transcript started duplicate watchers")
            bad = self.claude / f"{self.b.pid}.json"
            self.step("partial coverage", lambda: bad.write_text("{"), busy)
            if self.fallback != ["claude"]:
                raise RuntimeError("Unexpected fallback providers")
            self.step("full coverage", bad.unlink, busy)
            if self.fallback:
                raise RuntimeError("Swift watcher remained after coverage recovered")
            self.step("back to Rust", lambda: status(self.claude, self.a.pid, "idle"), empty)
        self.step("Pi waits", lambda: status(self.pi, self.b.pid, "waiting"), [0, 0, 0, 0, 0, 1])
        self.step("Pi resumes", lambda: status(self.pi, self.b.pid, "busy"), [0, 0, 0, 0, 1, 0])
        self.step("Pi crash", lambda: (self.b.kill(), self.b.wait()), empty, timed=False)
        # pi's extension deletes its file on shutdown while the process still runs.
        self.agents.append(subprocess.Popen(["/bin/sleep", "60"], env=self.env))
        pi = self.agents[-1].pid
        self.step("Pi waits again", lambda: status(self.pi, pi, "waiting"), [0, 0, 0, 0, 0, 1])
        before = {s: list(rows) for s, rows in self.registry.items()}
        self.step("Pi shutdown", lambda: (self.pi / f"{pi}.json").unlink(), empty)
        self.expect_rows("pi shutdown shows ended", lambda rows, s: rows[4] == before[s][4]
                         and rows[5] == before[s][5] + 1)
        self.step("Claude waits", lambda: status(self.claude, self.a.pid, "waiting"), waiting)
        # Stop the active CPU window before replacing the observer PID.
        self.summary["activity_cpu_ms"] = round((self.samples[-1]["cpu"]-self.samples[1]["cpu"])*1000, 1)
        self.step("wake", lambda: self.app.stdin.write(b"wake\n"), waiting, timed=False)
        if self.child:
            if self.lost != 1:
                raise RuntimeError("Expected a single invalidation on wake")
            pid = self.child
            parent = subprocess.check_output(["/bin/ps", "-p", str(pid), "-o", "ppid="])
            if int(parent) != self.app.pid:
                raise RuntimeError("Unexpected child")
            lost = self.lost
            os.kill(pid, 15)
            deadline = time.monotonic()+12
            while time.monotonic() < deadline and (self.child in (pid, None) or self.lost == lost):
                self.read(1)
            if self.lost != lost+1 or self.state.get("rust") != waiting or self.child in (None, pid):
                raise RuntimeError("Observer did not recover after disconnect")
            print("Recovered after observer exit", flush=True)
            if self.mode == "rust":
                pid = self.child
                parent = subprocess.check_output(["/bin/ps", "-p", str(pid), "-o", "ppid="])
                if int(parent) != self.app.pid:
                    raise RuntimeError("Unexpected observer")
                os.kill(pid, signal.SIGSTOP)
                try:
                    deadline = time.monotonic() + 33
                    while self.child in (None, pid) and time.monotonic() < deadline:
                        self.read(1)
                    if self.lost != lost+2 or self.state.get("rust") != waiting or self.child in (None, pid):
                        raise RuntimeError("Observer did not recover after a stall")
                finally:
                    old = subprocess.run(["/bin/ps", "-p", str(pid), "-o", "ppid="], capture_output=True)
                    if old.stdout.strip() == str(self.app.pid).encode():
                        os.kill(pid, signal.SIGCONT)
                        raise RuntimeError("Stalled observer remained alive after restart")
                print("Recovered after observer stall", flush=True)
        ended = {s: rows[5] for s, rows in self.registry.items()}
        self.step("Claude exit", lambda: (self.a.terminate(), self.a.wait()), empty, timed=False)
        self.expect_rows("exit shows ended", lambda rows, s: rows[0] == 0 and rows[5] > ended.get(s, 0))

        def append(event):
            with self.rollout.open("a") as handle:
                handle.write(record(event))

        opened = [0, 0, 1, 0, 0, 0]
        self.step("Codex starts", lambda: append("task_started"), opened)
        self.step("Codex interrupt", lambda: append("turn_aborted"), empty)
        self.step("Codex restarts", lambda: append("task_started"), opened)
        self.step("Codex completes", lambda: append("task_complete"), empty)
        self.step("Codex new turn", lambda: append("task_started"), opened)
        prior = {s: rows[4] for s, rows in self.registry.items()}
        self.step("truncate", lambda: self.rollout.write_text(record("session_meta")), empty)
        self.expect_rows("truncated turn is unconfirmed", lambda rows, s: rows[4] == prior[s] + 1)
        self.step("Codex after truncate", lambda: append("task_started"), opened)
        self.expect_rows("turn confirmed again", lambda rows, s: rows[4] == prior[s] and rows[1] == 1)

        def rotate():
            data = self.rollout.read_bytes().replace(b"task_started", b"turn_aborted")
            replacement = self.codex / "replacement.tmp"
            replacement.write_bytes(data)
            replacement.replace(self.rollout)

        self.step("same-size rotation", rotate, empty)
        if self.mode == "rust":
            self.agents.append(subprocess.Popen(["/bin/sleep", "60"], env=self.env))
            self.step("active before third failure", lambda: status(self.claude, self.agents[-1].pid, "busy"), busy)
            pid = self.child
            parent = subprocess.check_output(["/bin/ps", "-p", str(pid), "-o", "ppid="])
            if int(parent) != self.app.pid:
                raise RuntimeError("Unexpected observer")
            os.kill(pid, signal.SIGTERM)
            deadline = time.monotonic() + 5
            while self.child is not None and time.monotonic() < deadline:
                self.read(1)
            if self.child is not None or self.state.get("rust") != busy:
                raise RuntimeError("Swift fallback did not rescan live sessions")
            self.app.stdin.write(b"wake\n")
            deadline = time.monotonic() + 6
            while time.monotonic() < deadline:
                if self.read(1) in ("lost", "rust"):
                    raise RuntimeError("Exhausted observer restarted")
            print("Swift fallback survived wake", flush=True)
        if (self.root / ".local/share/ohmai/usage.sqlite").exists():
            raise RuntimeError("Duplicate usage ledger")
        self.summary.update(peak_footprint_mib=round(max(s["footprint"] for s in self.samples), 2),
                            median_ms={s: round(statistics.median(values), 1) if values else None
                                       for s, values in self.latencies.items()},
                            failures=self.failures)
        print(json.dumps(self.summary), flush=True)
        return self.summary

    def close(self):
        if self.app and self.app.poll() is None:
            self.app.stdin.close()
            try:
                self.app.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.app.terminate()
                self.app.wait(timeout=5)
        for agent in self.agents:
            if agent.poll() is None:
                agent.terminate()
                agent.wait(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--idle", type=int, default=60, choices=range(1, 86401), metavar="SECONDS")
    parser.add_argument("--modes", nargs="+", choices=("swift", "both", "rust"), default=["swift", "both", "rust"])
    args = parser.parse_args()
    results = []
    for mode in args.modes:
        with tempfile.TemporaryDirectory(prefix="ohmai-bench-") as tmp:
            trial = Trial(Path(tmp).resolve(), mode)
            try:
                results.append(trial.run(args.idle))
            finally:
                trial.close()
    if "rust" in args.modes:
        with tempfile.TemporaryDirectory(prefix="ohmai-bench-") as tmp:
            trial = Trial(Path(tmp).resolve(), "rust")
            try:
                trial.check_failed_launches()
            finally:
                trial.close()
    if any(row["failures"] for row in results):
        raise SystemExit("Session differences detected")
