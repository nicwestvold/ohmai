"""Drive the bundled Pi extension with synthetic lifecycle events, no agent or model."""
import json
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time

REPO = Path(__file__).resolve().parents[1]
EXTENSION = REPO / "Packages/OhmaiCore/Sources/OhmaiPiAdapter/Resources/ohmai.ts"
HARNESS = """
import { createInterface } from 'node:readline';
const { default: extension } = await import(process.argv[1]);
const handlers = new Map();
extension({on: (name, fn) => handlers.set(name, fn)});
const ctx = { sessionManager: {getSessionId: () => 'pi-test'}, cwd: '/test' };
for await (const event of createInterface({input: process.stdin})) {
    handlers.get(event)({}, ctx);
}
"""


def check(root):
    env = dict(PATH=os.environ["PATH"], HOME=root, CLAUDE_CONFIG_DIR=root / ".claude",
               CODEX_HOME=root / ".codex")
    (root / "Library/Application Support/ohmai/pi").mkdir(parents=True)
    with subprocess.Popen(["node", "--input-type=module", "-e", HARNESS, EXTENSION.as_uri()],
                          stdin=subprocess.PIPE, env=env) as agent, subprocess.Popen(
        [REPO / "target/release/ohmai", "watch", "--json"], stdout=subprocess.PIPE,
        bufsize=0, env=env
    ) as watch:
        try:
            def read():
                if not select.select([watch.stdout], [], [], 12)[0]:
                    raise TimeoutError("Missing Pi watch update")
                return json.loads(watch.stdout.readline())

            assert read()["event"] == "snapshot"
            assert read()["event"] == "ready"
            for event, expected in [("session_start", "idle"), ("agent_start", "working"),
                                    ("ui_prompt_start", "waiting"), ("ui_prompt_end", "working"),
                                    ("agent_settled", "idle"), ("session_shutdown", None)]:
                start = time.monotonic()
                agent.stdin.write((event + "\n").encode())
                agent.stdin.flush()
                while time.monotonic() - start < 12:
                    record = read()
                    if record["event"] != "update":
                        continue
                    report = next(r for r in record["snapshot"]["reports"] if r["provider"] == "pi")
                    rows = report["sessions"]
                    if expected is None and not rows:
                        break
                    if rows and rows[0]["activity"] == expected:
                        assert rows[0]["id"] == "pi-test"
                        assert rows[0]["pid"] == agent.pid and rows[0]["liveness"] == "alive"
                        break
                else:
                    raise TimeoutError(event)
                print(f"{event} -> {expected or 'removed'} in {(time.monotonic()-start)*1000:.0f} ms")
        finally:
            watch.terminate()
            agent.terminate()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        check(Path(temp).resolve())
