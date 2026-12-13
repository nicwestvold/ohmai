# Observing Codex through a shared app server

**Decision — keep rollouts as the default.** An optional local client is feasible for CLI sessions sharing a Codex server. Hold off on making it the primary source. The tests below found two gaps in coverage and a privacy cost to restoring state after reconnect. Ohmai itself stays a foreground command.

## Which sessions can we see?

On macOS, the probe launches the actual Codex 0.177.3 terminal UI in a pseudo-terminal, with an empty temporary home, a trusted synthetic workspace and a mock provider. It verifies each rollout ID against `thread/loaded/list`.

| Launch | Result |
|---|---|
| First ordinary `codex` | Codex started a background server and exposed the new thread. |
| Second ordinary `codex` in the same home | The observer saw the new ID and a status broadcast. No wrapper was needed. |
| OpenAI CLI with its own `--no-daemon` option | The rollout existed, but its thread was absent from the shared server. |
| Desktop | Unverified. The desktop client was unavailable during the test. A shared binary or rollout directory alone cannot prove that the desktop publishes its live threads to the same server. |

The control socket on this build was `$CODEX_HOME/app-server-control/app-server-control.sock`. Treat the location as version-dependent. Check the configured home, socket type and owner first. Never probe arbitrary sockets or launch a server to discover sessions. For a desktop follow-up, use a separate test profile and match a synthetic desktop rollout ID against the server's loaded list and subsequent status notifications. No user server was queried during this experiment.

## Can we recover a wait privately?

A new connection during either wait received IDs from `thread/loaded/list` with no current wait flag or replayed status at that point. Only the additional `thread/read` in the experiment recovered the flag, and it also delivered synthetic prompt text. The new connection received the next status change. Until there is a verified status-only snapshot, clear waits on disconnect and use unknown activity until the next notification. Keep the file watcher available throughout.

## What worked

Tested with Codex CLI 0.177.3 on macOS. The [probe](../scripts/probe-codex.py) starts a disposable [app server](https://developers.openai.com/codex/app-server/) over a Unix socket. A fake Responses endpoint on loopback supplies synthetic tool calls. A test owner starts each turn, receives the corresponding request and interrupts the turn without answering it. The observers leave experimental capabilities disabled.

| Observation | Approval | Question in Plan mode |
|---|---|---|
| Owner receives | `item/commandExecution/requestApproval` | `item/tool/requestUserInput` |
| Passive observer receives `thread/status/changed` | `active` with `waitingOnApproval` | `active` with `waitingOnUserInput` |
| Observer joining mid-wait | Same flag on read | Same flag on read |
| File reader on macOS | Open turn, live writer, unknown activity | Open turn, live writer, unknown activity |

The passive observer only initializes. It opts out of `thread/started`, receives status changes keyed by thread ID and sees no item or turn requests. Both observers see idle after the interrupt, sometimes with an intervening active status with empty flags. Neither observer resumes a thread.

A late observer can find the ID via `thread/loaded/list`. A subsequent `thread/read` with `includeTurns: false` returned the current flag **and the synthetic prompt in the preview**. Turning off history still exposes message content. The probe checks this with a synthetic marker and prints only the presence of the marker.

## CLI implementation

Use `ohmai watch --codex-server` to opt in. The observer initializes a WebSocket over the Unix control socket and sends only the initialization handshake. It checks the owner of the control directory, link and resolved socket. The control directory must exclude group and other writers. On macOS the peer UID must also match. The client accepts Codex's own symlink at the socket path.

One reader thread handles notifications for this foreground command. Incoming frames and assembled messages are limited to 256 KiB each. The reader retains at most 64 waiting thread IDs. It discards other message fields, clears waits on failure and retries on a five-second health tick. Repeated notifications coalesce through the bounded filesystem wake queue. A wait that arrives before the rollout can trigger discovery and one delayed retry. No notification creates a session by itself.

The CLI uses only approval and user-input flags as positive activity evidence. It never infers work from an empty flag list. It skips initial thread reads because of the preview exposure above. The opt-in mode does not change sleep policy, one-shot listings or explicit replay.

## Reproduce

Use a local Codex binary and uv with the pinned websockets dependency cached. The probe supplies an isolated home, config and local mock. It stops the test daemon and checks for helpers running from the disposable installation before deleting the home. A busy test daemon may require forced cleanup of those helpers. It uses no real sessions, model credentials or production endpoint. The macOS cross-check also requires the release CLI.

```sh
cargo build --release --locked
# Exercise live waits and reconnection with a disposable server
uv run --offline scripts/probe-codex.py --server-only
# Also test independent TUI launches
uv run --offline scripts/probe-codex.py
```
