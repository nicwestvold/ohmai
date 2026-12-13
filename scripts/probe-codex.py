# /// script
# requires-python = ">=3.11"
# dependencies = ["websockets==16.1.1"]
# ///
"""Probe only a disposable Codex app server. Never connect to a user daemon."""
import json
import os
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


def probe(root, mock):
    path = root / "test.sock"
    env = dict(PATH=os.environ["PATH"], HOME=str(root), CODEX_HOME=str(root),
               HTTP_PROXY="http://127.0.0.1:1", HTTPS_PROXY="http://127.0.0.1:1",
               NO_PROXY="127.0.0.1,localhost")
    (root / "config.toml").write_text('''
model_provider = "local_test"
model = "gpt-5"
[model_providers.local_test]
name = "Local test"
base_url = "http://127.0.0.1:PORT/v1"
wire_api = "responses"
[analytics]
enabled = false
'''.replace('PORT', str(mock.server_port)))
    binary = shutil.which("codex")
    if not binary:
        raise RuntimeError("Codex CLI is required for the isolated app-server test")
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
            with ExitStack() as stack:
                owner = Client(stack, path, "test_owner", owner=True)
                observer = Client(stack, path, "test_observer")
                for flag in ("waitingOnApproval", "waitingOnUserInput"):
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
                    with ExitStack() as late_stack:
                        late = Client(late_stack, path, "late_observer")
                        assert thread["id"] in late.call("thread/loaded/list", {})["data"]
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
                    print("Passive observer:", statuses)
        finally:
            server.terminate()
            try:
                server.wait(timeout=3)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="ohmai-") as temp:
        with ThreadingHTTPServer(("127.0.0.1", 0), MockResponses) as mock:
            Thread(target=mock.serve_forever, daemon=True).start()
            try:
                probe(Path(temp), mock)
            finally:
                mock.shutdown()
