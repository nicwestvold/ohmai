# Observing Codex through a shared app server

Keep local rollout observation as the default for `ohmai ls` and `ohmai watch`. A passive app-server client is worth pursuing as an optional source of **waiting** states for sessions on a known shared server. Starting another app server gives it its own set of loaded threads. This experiment establishes no coverage for unrelated TUI processes, desktop sessions or other servers.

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

## If we add a client

- Require an explicitly selected, already running local endpoint. Keep discovery and recovery through rollouts. Never start a server, resume threads or handle user requests in the observer.
- Prefer status notifications only. On reconnect, discard old flags and treat activity as unknown until a new status arrives. Before adding an initial read, decide whether receiving a preview is acceptable. Bound frames, ignore unrelated fields and never retain, print or log raw events or errors.
- Match by thread ID. Keep turn state, process evidence and activity independent. A wait flag is direct evidence of waiting. An active status without a wait flag alone cannot establish progress. Invalidate server-derived activity on disconnect or unload.
- Test endpoint availability for the actual CLI and desktop workflows, multi-client behavior, reconnects, event volume and idle cost before enabling an integration. Keep Swift power decisions independent.

## Reproduce

Use a local Codex binary and uv with the pinned websockets dependency cached. The probe supplies an isolated home, config and local mock. It uses no real sessions, model credentials or production endpoint. The macOS cross-check also requires the release CLI.

```sh
cargo build --release --locked
uv run --offline scripts/probe-codex.py
```
