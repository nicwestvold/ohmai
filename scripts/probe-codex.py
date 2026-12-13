# /// script
# requires-python = ">=3.11"
# dependencies = ["websockets==16.1.1"]
# ///
"""Probe only a disposable Codex app server. Never connect to a user daemon."""
import argparse
import json
import os
import pty
import select
import signal
import termios
import shutil
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread

from websockets.sync.client import unix_connect


class Client:
    def __init__(self, stack, path, name, *, owner=False):
        self.socket = stack.enter_context(unix_connect(str(path), open_timeout=5, close_timeout=1))
        self.seq = 0
        self.methods = set()
        self.statuses = {}
        self.call("initialize", {
            "clientInfo": {"name": name, "version": "0.1"},
            "capabilities": {
                "experimentalApi": owner,
                "optOutNotificationMethods": [] if owner else ["thread/started"],
            },
        })
        self.socket.send(json.dumps({"method": "initialized"}))

    def receive(self, timeout):
        message = json.loads(self.socket.recv(timeout=timeout))
        method = message.get("method")
        if method:
            self.methods.add(method)
        if method == "thread/status/changed":
            params = message["params"]
            self.statuses.setdefault(params["threadId"], []).append(params["status"])
        return message

    def call(self, method, params):
        self.seq += 1
        self.socket.send(json.dumps({"id": self.seq, "method": method, "params": params}))
        deadline = time.monotonic() + 10
        while True:
            message = self.receive(deadline - time.monotonic())
            if "method" not in message and message.get("id") == self.seq:
                if "error" in message:
                    raise RuntimeError(method, message["error"]["message"])
                return message["result"]

    def until(self, ready):
        deadline = time.monotonic() + 10
        while not ready():
            self.receive(deadline - time.monotonic())


class MockResponses(BaseHTTPRequestHandler):
    """Request approval or user input using a canned Responses stream."""

    def log_message(self, *args):
        pass

    def do_POST(self):
        if not self.path.endswith("/responses"):
            self.send_error(404)
            return
        self.rfile.read(int(self.headers["Content-Length"]))
        if self.server.sent:
            self.send_error(400, "Expected one model call per turn")
            return
        self.server.sent = True
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        call = {"type": "function_call", "name": "exec_command", "call_id": "test",
                "arguments": json.dumps({"cmd": "printf ohmai", "sandbox_permissions":
                                         "require_escalated", "justification": "Synthetic probe"})}
        if self.server.question:
            question = {"header": "Sample", "id": "example", "question": "Pick one?",
                        "options": [{"label": v, "description": v} for v in ("A", "B")]}
            call.update(namespace="message_user", name="request_user_input",
                        arguments=json.dumps({"questions": [question]}))
        for event in [{"type": "response.created", "response": {"id": "r1"}},
                      {"type": "response.output_item.done", "item": call},
                      {"type": "response.completed", "response": {"id": "r1", "output": [call]}}]:
            self.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())


def verify_rollout(env, thread_id, pid):
    """Cross-check the live reader against the test server's synthetic rollout."""
    binary = Path(__file__).resolve().parents[1] / "target/release/ohmai"
    deadline = time.monotonic() + 5
    while True:
        snapshot = json.loads(subprocess.check_output([binary, "ls", "--json"], env=env))
        codex = next(r for r in snapshot["reports"] if r["provider"] == "codex")
        row = next((s for s in codex["sessions"] if s["id"] == thread_id), None)
        if row and row["turn"] == "open":
            assert row["activity"] == "unknown"
            assert row["pid"] == pid and row["liveness"] == "alive", row
            print("Rollout writer matched, activity unknown")
            return
        if time.monotonic() > deadline:
            raise TimeoutError("Expected an open synthetic rollout")
        time.sleep(0.1)


def tui(root, env, binary, mock, flags, observer=None):
    """Run a real terminal client with no account or external model."""
    master, slave = pty.openpty()
    termios.tcsetwinsize(slave, (40, 120))
    mock.sent = mock.question = False
    args = [binary, *flags, "synthetic"]
    old = set(root.rglob("rollout-*.jsonl"))
    with ExitStack() as stack:
        stack.callback(os.close, master)
        stack.callback(os.close, slave)
        child = subprocess.Popen(args, cwd=root, env=dict(env, TERM="xterm-256color"),
                                 stdin=slave, stdout=slave, stderr=slave)
        stack.enter_context(child)
        stack.callback(child.kill)
        deadline = time.monotonic() + 7
        while time.monotonic() < deadline and child.poll() is None:
            if select.select([master], [], [], 0.1)[0]:
                if b"\x1b[6n" in os.read(master, 16384):
                    os.write(master, b"\x1b[1;1R")
            new = set(root.rglob("rollout-*.jsonl")) - old
            if mock.sent and new:
                break
        else:
            raise TimeoutError("Synthetic TUI did not reach the mock provider")
        # Only the synthetic rollout header is used to correlate the client.
        ids = set()
        for file in new:
            with file.open() as f:
                ids.add(json.loads(f.readline())["payload"]["id"])
        if observer is None:
            observer = Client(stack, root / CONTROL, "test_discovery")
        loaded = set(observer.call("thread/loaded/list", {})["data"])
        shared = ids & loaded
        print("TUI", flags or ["default"], "rollout on shared server:", bool(shared))
        if not flags:
            assert shared
        else:
            assert not shared
        # Interrupt the synthetic turn before closing its terminal.
        os.write(master, b"\x1b")
        time.sleep(0.3)
        os.write(master, b"\x03")
        time.sleep(0.3)
        os.write(master, b"\x03")
        time.sleep(0.3)
        return shared


CONTROL = "app-server-control/app-server-control.sock"


def test_helpers(root):
    """Only processes running a copied executable inside this unique scratch home."""
    releases = root.resolve() / "packages/app-server-daemon/releases"
    rows = subprocess.check_output(["/bin/ps", "-axo", "pid=,comm="], text=True)
    for row in rows.splitlines():
        fields = row.split(None, 1)
        if len(fields) == 2 and Path(fields[1]).match(str(releases / "*/bin/codex")):
            yield int(fields[0])


def independent_clients(root, env, binary, mock):
    """The normal terminal can start its own daemon. Stop only that isolated one."""
    assert Path(env["CODEX_HOME"]) == root and not (root / CONTROL).exists()
    try:
        tui(root, env, binary, mock, [])
        with ExitStack() as stack:
            observer = Client(stack, root / CONTROL, "test_discovery")
            shared = tui(root, env, binary, mock, [], observer)
            assert any(t in observer.statuses for t in shared)
            print("Second default TUI broadcast thread status")
            tui(root, env, binary, mock, ["--no-daemon"], observer)
    finally:
        if (root / CONTROL).is_socket():
            try:
                subprocess.run([binary, "app-server", "daemon", "stop"], cwd=root, env=env,
                               check=True, timeout=8, stdout=subprocess.DEVNULL)
            except subprocess.TimeoutExpired:
                print("Test server busy during shutdown")
        for pid in test_helpers(root):
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        time.sleep(0.3)
        assert not list(test_helpers(root))


def watch_event(watch, predicate):
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        if not select.select([watch.stdout], [], [], 12)[0]:
            break
        line = watch.stdout.readline()
        assert line and b"synthetic" not in line
        event = json.loads(line)
        if predicate(event):
            return
    raise TimeoutError("Expected ohmai watch transition")


def observed_activity(event, thread_id, activity):
    for report in event.get("snapshot", {}).get("reports", []):
        if report["provider"] == "codex":
            return any(s["id"] == thread_id and s["activity"] == activity
                       for s in report["sessions"])
    return False


def probe(root, mock, server_only):
    path = root / CONTROL
    env = dict(PATH=os.environ["PATH"], HOME=str(root), CODEX_HOME=str(root),
               HTTP_PROXY="http://127.0.0.1:1", HTTPS_PROXY="http://127.0.0.1:1",
               NO_PROXY="127.0.0.1,localhost")
    (root / "config.toml").write_text('''
check_for_update_on_startup = false
model_provider = "local_test"
model = "gpt-5"
[model_providers.local_test]
name = "Local test"
base_url = "http://127.0.0.1:PORT/v1"
wire_api = "responses"
[analytics]
enabled = false
[projects."WORKSPACE"]
trust_level = "trusted"
'''.replace('PORT', str(mock.server_port)).replace('WORKSPACE', str(root.resolve())))
    binary = shutil.which("codex")
    if not binary:
        raise RuntimeError("Codex CLI is required for the isolated app-server test")
    if not server_only:
        independent_clients(root, env, binary, mock)
    path.parent.mkdir(exist_ok=True, mode=0o700)
    if path.is_socket():
        path.unlink()
    cmd = [binary, "app-server", "--listen", f"unix://{path}"]
    with (root / "log").open("w") as log:
        server = subprocess.Popen(cmd, cwd=root, env=env, stdin=subprocess.DEVNULL,
                                  stdout=subprocess.DEVNULL, stderr=log)
        try:
            for _ in range(100):
                if path.is_socket():
                    break
                if server.poll() is not None:
                    raise RuntimeError((root / "log").read_text()[-600:])
                time.sleep(0.05)
            print("Control socket is symlink:", path.is_symlink())
            with ExitStack() as stack:
                owner = Client(stack, path, "test_owner", owner=True)
                observer = Client(stack, path, "test_observer")
                ohmai = Path(__file__).resolve().parents[1] / "target/release/ohmai"
                watch = stack.enter_context(subprocess.Popen(
                    [ohmai, "watch", "--json", "--codex-server"], env=env,
                    stdout=subprocess.PIPE, bufsize=0))
                stack.callback(watch.terminate)
                watch_event(watch, lambda e: e["codex_server"] == "connected")
                for flag in ("waitingOnApproval", "waitingOnUserInput", "disconnect"):
                    cut = flag == "disconnect"
                    if cut:
                        flag = "waitingOnApproval"
                    mock.question = flag == "waitingOnUserInput"
                    mock.sent = False
                    owner.methods.clear()
                    thread = owner.call("thread/start", {
                        "cwd": str(root), "approvalPolicy": "on-request", "sandbox": "read-only"
                    })["thread"]
                    params = {"threadId": thread["id"]}
                    request = dict(params, input=[{"type": "text", "text": "synthetic"}])
                    if mock.question:
                        request["collaborationMode"] = {"mode": "plan", "settings": {"model": "gpt-5"}}
                    turn = owner.call("turn/start", request)["turn"]
                    expected = ("item/tool/requestUserInput" if mock.question
                                else "item/commandExecution/requestApproval")
                    owner.until(lambda: expected in owner.methods)
                    statuses = observer.statuses.setdefault(thread["id"], [])
                    observer.until(lambda: any(flag in s.get("activeFlags", []) for s in statuses))
                    assert statuses[0]["type"] == "active"
                    if sys.platform == "darwin":
                        verify_rollout(env, thread["id"], server.pid)
                    watch_event(watch, lambda e: observed_activity(e, thread["id"], "waiting"))
                    print("ohmai watch detected", flag)
                    if cut:
                        # Kill only this disposable owner during a wait. Keep ohmai running.
                        server.kill()
                        server.wait(timeout=5)
                        watch_event(watch, lambda e: e["codex_server"] == "unavailable"
                                    and observed_activity(e, thread["id"], "unknown"))
                        path.unlink(missing_ok=True)
                        server = subprocess.Popen(cmd, cwd=root, env=env, stdin=subprocess.DEVNULL,
                                                  stdout=subprocess.DEVNULL, stderr=log)
                        watch_event(watch, lambda e: e["codex_server"] == "connected"
                                    and observed_activity(e, thread["id"], "unknown"))
                        print("Disconnected, cleared wait, reconnected without restoring stale status")
                        break
                    with ExitStack() as late_stack:
                        late = Client(late_stack, path, "late_observer")
                        assert thread["id"] in late.call("thread/loaded/list", {})["data"]
                        assert not late.statuses.get(thread["id"])
                        state = late.call("thread/read", dict(params, includeTurns=False))["thread"]
                        assert flag in state["status"]["activeFlags"]
                        exposed = "synthetic" in state.get("preview", "")
                        print(flag, "late read contains synthetic input:", exposed)
                        owner.call("turn/interrupt", dict(params, turnId=turn["id"]))
                        updates = late.statuses.setdefault(thread["id"], [])
                        late.until(lambda: updates and updates[-1]["type"] == "idle")
                    observer.until(lambda: statuses[-1]["type"] == "idle")
                    assert "thread/started" not in observer.methods
                    assert not any(m.startswith(("item/", "turn/")) for m in observer.methods)
                    watch_event(watch, lambda e: observed_activity(e, thread["id"], "unknown"))
                    print("Passive observer:", statuses)
        finally:
            server.terminate()
            try:
                server.wait(timeout=3)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server-only", action="store_true", help="skip independent TUI launches")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="ohmai-") as temp:
        with ThreadingHTTPServer(("127.0.0.1", 0), MockResponses) as mock:
            Thread(target=mock.serve_forever, daemon=True).start()
            try:
                probe(Path(temp), mock, args.server_only)
            finally:
                mock.shutdown()
