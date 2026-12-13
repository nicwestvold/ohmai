"""macOS smoke/soak check for the release binary. Uses a synthetic home only."""
import argparse
import json
import os
from pathlib import Path
import select
import shutil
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


def exercise(root, batches, leaks):
    env = dict(os.environ, HOME=str(root), CLAUDE_CONFIG_DIR=str(root / ".claude"),
               CODEX_HOME=str(root / ".codex"))
    claude = root / ".claude/sessions"
    codex = root / ".codex/sessions/2026/12/12"
    claude.mkdir(parents=True)
    codex.mkdir(parents=True)
    source = codex / "rollout-demo.jsonl"
    # A long rollout with a single live session. The reader should consume only
    # appended bytes after the first scan.
    with source.open("w") as f:
        f.write('{"type":"session_meta","payload":{"id":"demo"}}\n')
        f.write(('{"type":"response_item","payload":"' + 'x' * 2000 + '"}\n') * 4096)
    start = time.monotonic()
    subprocess.run([BINARY, "ls", "--json"], env=env, check=True, stdout=subprocess.DEVNULL)
    print(f"Cold process listing: {(time.monotonic() - start) * 1000:.1f} ms", flush=True)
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
        assert read()["event"] == "snapshot"
        ready = read()
        print("Monitor:", ready["monitor"], flush=True)
        assert ready["event"] == "ready"
        sample(child.pid, "Start")
        assert read()["event"] == "heartbeat"
        sample(child.pid, "Idle")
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
            finally:
                agent.terminate()
        until(lambda r: r[1]["sessions"][0]["turn"] == "open"
              and r[1]["sessions"][0]["liveness"] == "unknown"
              and r[1]["sessions"][0]["pid"] is None)
        with source.open("a") as f:
            f.write('{"type":"event_msg","payload":{"type":"turn_aborted","turn_id":"held"}}\n')
        until(lambda r: r[1]["sessions"][0]["turn"] == "interrupted")
        print("Writer exit detected without a rollout write", flush=True)
        for i in range(batches):
            kind, expected = ("task_complete", "completed") if i % 2 else ("task_started", "open")
            with source.open("a") as f:
                for _ in range(100):
                    f.write('{"type":"response_item","payload":{}}\n')
                payload = {"type": kind, "turn_id": str(i // 2)}
                f.write(json.dumps({"type": "event_msg", "payload": payload}) + "\n")
            until(lambda r: r[1]["sessions"] and r[1]["sessions"][0]["turn"] == expected)
            if (i + 1) % 10 == 0:
                sample(child.pid, f"Batch {i + 1}")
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
    parser.add_argument("--leaks", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp).resolve(), args.batches, args.leaks)
