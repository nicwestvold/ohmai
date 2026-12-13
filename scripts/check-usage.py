"""Compare session delivery during usage backfill and a locked CLI database on macOS."""
import argparse
import json
import os
from pathlib import Path
import select
import sqlite3
import statistics
import subprocess
import tempfile
import time

BINARY = Path(__file__).resolve().parents[1] / "target/release/ohmai"


def watch(binary, env, path, label, batches, after=None, concurrent=False):
    elapsed = []
    rss = []
    started = time.monotonic()
    child = subprocess.Popen([binary, "watch", "--json"], env=env,
                             stdout=subprocess.PIPE, bufsize=0)
    report = None

    def read():
        if not select.select([child.stdout], [], [], 8)[0]:
            raise TimeoutError("No session output")
        return json.loads(child.stdout.readline())

    try:
        assert read()["event"] == "snapshot"
        ready = read()
        assert ready["event"] == "ready" and ready["monitor"] == "native"
        startup = (time.monotonic() - started) * 1000
        if concurrent:
            report = subprocess.Popen(
                [binary, "usage", "--since", "2025-01-01", "--json"], env=env, stdout=subprocess.PIPE)
        for i in range(batches):
            start = time.monotonic()
            kind, turn = ("task_complete", "completed") if i % 2 else ("task_started", "open")
            with path.open("a") as f:
                f.write(json.dumps({"type": "event_msg", "payload": {"type": kind}}) + "\n")
            while time.monotonic() - start < 8:
                e = read()
                if e["event"] == "update" and e["snapshot"]["reports"][1]["sessions"][0]["turn"] == turn:
                    break
            else:
                raise TimeoutError(turn)
            elapsed.append((time.monotonic() - start) * 1000)
            rss.append(int(subprocess.check_output(["/bin/ps", "-o", "rss=", "-p", str(child.pid)])))
        print(f"{label}: ready {startup:.1f} ms, median {statistics.median(elapsed):.1f} ms, "
              f"max {max(elapsed):.1f} ms, peak sampled RSS {max(rss)} KiB", flush=True)
        assert startup < 1000 and statistics.median(elapsed) < 500
        assert max(rss) < 15 * 1024
        if report:
            data = json.loads(report.communicate(timeout=12)[0])
            assert report.returncode == 0 and data["total"]["responses"] == 16385
        if after:
            after()
    finally:
        if report and report.poll() is None:
            report.kill()
            report.wait()
        child.terminate()
        child.wait(timeout=5)


def exercise(root, baseline):
    env = dict(HOME=root, PATH=os.environ["PATH"])
    history = root / ".claude/projects/demo/history.jsonl"
    history.parent.mkdir(parents=True)
    path = root / ".codex/sessions/rollout-watch.jsonl"
    path.parent.mkdir(parents=True)
    path.write_text('{"type":"session_meta","payload":{"id":"demo"}}\n')
    response = {"type": "assistant", "timestamp": "2025-01-02T00:00:00Z", "sessionId": "a",
                "message": {"model": "claude-opus-5-5", "usage": {"input_tokens": 3}}}
    block = '{"type":"user","message":"' + "x" * 32768 + '"}\n'
    with history.open("w") as f:
        for i in range(16384):
            f.write(block)
            response["message"]["id"] = str(i)
            f.write(json.dumps(response) + "\n")
    if baseline:
        watch(baseline, env, path, "Baseline", 12)
    db = root / ".local/share/ohmai/usage.sqlite"

    def append_live():
        with sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True) as reader:
            def wait_count(expected):
                deadline = time.monotonic() + 10
                while time.monotonic() < deadline:
                    if reader.execute("SELECT count(*) FROM records").fetchone()[0] == expected:
                        return
                    time.sleep(0.05)
                raise TimeoutError(f"Expected {expected} committed records while watching")

            wait_count(16384)
            response["message"]["id"] = "live"
            with history.open("a") as f:
                f.write(json.dumps(response) + "\n")
            wait_count(16385)

    watch(BINARY, env, path, "512 MiB backfill", 18, append_live)
    # Force both readers to catch up on the same large archive. Replays must
    # converge on one set of response IDs, even with a new file path.
    duplicate = history.with_name("replay.jsonl")
    history.rename(duplicate)
    watch(BINARY, env, path, "Concurrent usage + watch", 12, concurrent=True)
    with sqlite3.connect(db) as connection:
        connection.execute("BEGIN IMMEDIATE")
        watch(BINARY, env, path, "Locked ledger", 26)
        connection.rollback()
    duplicate.unlink()
    data = json.loads(subprocess.check_output(
        [BINARY, "usage", "--since", "2025-01-01", "--json"], env=env))
    assert data["total"]["tokens"] == 49155
    print("All 16,385 responses (including a live append) survived source deletion")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp).resolve(), args.baseline)
