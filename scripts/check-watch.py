"""macOS smoke/soak check for the release binary. Uses a synthetic home only."""
import argparse
import json
import os
from pathlib import Path
import select
import shutil
import sqlite3
import statistics
import subprocess
import tempfile
import time

BINARY = Path(__file__).resolve().parents[1] / "target/release/ohmai"


def sample(pid, label):
    usage = subprocess.check_output(
        ["/bin/ps", "-p", str(pid), "-o", "rss=,time="], text=True
    ).split()
    fds = subprocess.check_output(
        ["/usr/sbin/lsof", "-nP", "-p", str(pid), "-Ff"], text=True
    )
    count = sum(s.startswith("f") and s[1:].isdigit() for s in fds.splitlines())
    print(f"{label}: {usage[0]} KiB RSS, {usage[1]} CPU time, {count} descriptors", flush=True)
    minutes, seconds = usage[1].split(":")
    return int(usage[0]), count, int(minutes) * 60 + float(seconds)


def exercise(root, batches, leaks, soak_seconds):
    env = dict(os.environ, HOME=str(root), CLAUDE_CONFIG_DIR=str(root / ".claude"),
               CODEX_HOME=str(root / ".codex"), PI_CODING_AGENT_DIR=str(root / ".pi/agent"))
    claude = root / ".claude/sessions"
    codex = root / ".codex/sessions/2026/12/12"
    claude.mkdir(parents=True)
    codex.mkdir(parents=True)
    source = codex / "rollout-demo.jsonl"
    # Over the entire scan budget. Construct a valid file without a large allocation.
    header = '{"type":"session_meta","payload":{"id":"demo"}}\n'
    with source.open("w") as f:
        f.write(header)
        block = '{"type":"response_item","payload":"' + 'x' * 65536 + '"}\n'
        for _ in range(1280):
            f.write(block)
        f.write('{"type":"event_msg","payload":{"type":"task_started","turn_id":"big"}}\n')

    def listing(expected_exit):
        result = subprocess.run([BINARY, "ls", "--json"], env=env, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, timeout=12)
        assert result.returncode == expected_exit, result.returncode
        return json.loads(result.stdout)["reports"][1]

    timings = []
    for _ in range(5):
        start = time.monotonic()
        report = listing(1)
        timings.append(1000 * (time.monotonic() - start))
        assert report["coverage"] == "partial" and report["sessions"][0]["turn"] == "open"
    print(f"80 MiB listing, first {timings[0]:.1f} ms, median {statistics.median(timings):.1f} ms",
          flush=True)
    child = subprocess.Popen([BINARY, "watch", "--json"], env=env, stdout=subprocess.PIPE, bufsize=0)
    seq = 0

    def read():
        nonlocal seq
        if not select.select([child.stdout], [], [], 12)[0]:
            raise TimeoutError("watch stopped responding")
        event = json.loads(child.stdout.readline())
        assert event["seq"] == seq, event
        seq += 1
        return event

    def until(predicate):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            event = read()
            if event["event"] == "update" and predicate(event["snapshot"]["reports"]):
                return
        raise TimeoutError("expected update did not arrive")

    try:
        initial = read()
        assert initial["event"] == "snapshot"
        assert initial["snapshot"]["reports"][1]["sessions"][0]["turn"] == "open"
        ready = read()
        print("Monitor:", ready["monitor"], flush=True)
        assert ready["event"] == "ready"
        sample(child.pid, "Start")
        # Separate the one-time archive import from steady-state idle CPU.
        db = root / ".local/share/ohmai/usage.sqlite"
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            if db.exists():
                try:
                    with sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True) as reader:
                        offset = reader.execute("SELECT max(offset) FROM files").fetchone()[0]
                    if offset == source.stat().st_size:
                        break
                except sqlite3.OperationalError:
                    pass  # schema initialization
            time.sleep(0.05)
        else:
            raise TimeoutError("Initial usage import did not finish")
        reader.close()
        _, _, cpu_start = sample(child.pid, "After 80 MiB import")
        started = time.monotonic()
        # ps reports hundredths of a second. Average across a full reconciliation.
        for _ in range(12):
            assert read()["event"] == "heartbeat"
        _, _, cpu_idle = sample(child.pid, "Idle")
        elapsed = time.monotonic() - started
        print(f"Idle CPU over {elapsed:.1f}s: {(cpu_idle - cpu_start)*100 / elapsed:.3f}%", flush=True)
        with source.open("a") as f:
            f.write('{"type":"event_msg","payload":{"type":"task_complete","turn_id":"big"}}\n')
        until(lambda r: r[1]["sessions"][0]["turn"] == "completed")
        replacement = source.with_suffix(".new")
        replacement.write_text(header)
        replacement.replace(source)
        until(lambda r: r[1]["coverage"] == "complete" and r[1]["sessions"][0]["turn"] == "unknown")
        # Keep the stale file after the synthetic process exits.
        with subprocess.Popen(["/bin/sleep", "30"]) as agent:
            status = claude / f"{agent.pid}.json"
            try:
                status.write_text(json.dumps(dict(sessionId="test", pid=agent.pid,
                                                 status="waiting", startedAt=int(time.time()*1000))))
                until(lambda r: r[0]["sessions"] and r[0]["sessions"][0]["liveness"] == "alive")
            finally:
                agent.terminate()
        until(lambda r: not r[0]["sessions"] and r[0]["coverage"] == "complete")
        status.unlink()
        # Force a notification between two parts of a single lifecycle record.
        with source.open("a") as f:
            f.write('{"type":"event_msg","payload":{"type":"task_st')
        until(lambda r: r[1]["coverage"] == "partial" and r[1]["sessions"][0]["turn"] == "unknown")
        with source.open("a") as f:
            f.write('arted","turn_id":"split"}}\n')
            f.write('{"type":"event_msg","payload":{"type":"task_complete","turn_id":"split"}}\n')
        until(lambda r: r[1]["coverage"] == "complete" and r[1]["sessions"][0]["turn"] == "completed")
        # A synthetic process named codex holds an append handle, then exits
        # without writing a terminal event. The next health check must clear its PID.
        writer = root / "codex"
        shutil.copy(BINARY, writer)
        command = [writer, "watch", "--claude-dir", claude, "--json"]
        with source.open("a") as output, subprocess.Popen(
            command, pass_fds=[output.fileno()], env=env, stdout=subprocess.DEVNULL
        ) as agent:
            try:
                output.write('{"type":"event_msg","payload":{"type":"task_started","turn_id":"held"}}\n')
                output.flush()
                until(lambda r: r[1]["sessions"][0]["pid"] == agent.pid)
                old = time.time() - 48 * 3600
                os.utime(source, (old, old))
                assert listing(0)["sessions"][0]["pid"] == agent.pid
                os.utime(source, None)
                print("48-hour-old live writer discovered", flush=True)
            finally:
                agent.terminate()
        until(lambda r: r[1]["sessions"][0]["turn"] == "open"
              and r[1]["sessions"][0]["liveness"] == "unknown"
              and r[1]["sessions"][0]["pid"] is None)
        with source.open("a") as f:
            f.write('{"type":"event_msg","payload":{"type":"turn_aborted","turn_id":"held"}}\n')
        until(lambda r: r[1]["sessions"][0]["turn"] == "interrupted")
        print("Writer exit detected without a rollout write", flush=True)
        latency = []
        for i in range(batches):
            started = time.monotonic()
            kind, expected = ("task_complete", "completed") if i % 2 else ("task_started", "open")
            with source.open("a") as f:
                for _ in range(100):
                    f.write('{"type":"response_item","payload":{}}\n')
                payload = {"type": kind, "turn_id": str(i // 2)}
                f.write(json.dumps({"type": "event_msg", "payload": payload}) + "\n")
            until(lambda r: r[1]["sessions"] and r[1]["sessions"][0]["turn"] == expected)
            latency.append((time.monotonic() - started) * 1000)
            if (i + 1) % 10 == 0:
                sample(child.pid, f"Batch {i + 1}")
        if latency:
            print(f"Batch latency, median {statistics.median(latency):.1f} ms, "
                  f"maximum {max(latency):.1f} ms", flush=True)
        if soak_seconds:
            # One continuing process, mostly idle with periodic writes and minute reconciliations.
            baseline, descriptors, _ = sample(child.pid, "Soak baseline")
            peak = baseline
            started = time.monotonic()
            deadline = started + soak_seconds
            cycle = 0
            while time.monotonic() < deadline:
                target = min(deadline, time.monotonic() + 30)
                while time.monotonic() < target:
                    read()
                elapsed = int(time.monotonic() - started)
                kind, expected = ("task_complete", "completed") if cycle % 2 else ("task_started", "open")
                with source.open("a") as f:
                    payload = {"type": kind, "turn_id": f"soak-{cycle // 2}"}
                    f.write(json.dumps({"type": "event_msg", "payload": payload}) + "\n")
                until(lambda r: r[1]["sessions"][0]["turn"] == expected)
                cycle += 1
                if cycle == 1 or cycle % 10 == 0 or time.monotonic() >= deadline:
                    rss, count, _ = sample(child.pid, f"Soak {elapsed}s")
                    peak = max(peak, rss)
                    if count > descriptors + 2:
                        raise RuntimeError("Descriptor growth during soak")
            print(f"Soak completed, sampled peak growth {peak - baseline} KiB", flush=True)
        source.unlink()
        until(lambda r: not r[1]["sessions"] and r[1]["coverage"] == "complete")
        sample(child.pid, "After deletion")
        if leaks:
            subprocess.run(["/usr/bin/leaks", "-quiet", str(child.pid)], check=True)
        child.stdout.close()
        assert child.wait(timeout=12) == 0
        print("Clean shutdown after pipe closed")
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--batches", type=int, default=60)
    parser.add_argument("--soak-seconds", type=int, default=0,
                        help="additional time for heartbeat checks and periodic writes")
    parser.add_argument("--leaks", action="store_true")
    args = parser.parse_args()
    if args.soak_seconds and args.batches % 2:
        parser.error("Use an even number of warmup batches so the last turn is closed")
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp).resolve(), args.batches, args.leaks, args.soak_seconds)
