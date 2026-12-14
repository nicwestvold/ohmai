# ohmai CLI and session observation engine

## Why this exists

I often have five or more coding agents going at once, sometimes reviewing the same PR in the same repo. I want to know which session needs me and how to get back to it without cycling through terminals. This should be useful even if I never build a task manager or orchestrator.

The standalone `ohmai` CLI works without the Mac app. An optional Debug build of the [Mac app](design.md) bundles the CLI and compares session evidence with Swift. Swift still owns the UI, leases, power decisions and app usage ledger.

## Workspace and architecture

**Start with the [installation and beta evaluation guide](cli-start.md).** The CLI lists and watches local Claude Code sessions, recent Codex rollouts and Pi extension sessions. Explicit directories select isolated replay. The [Codex app-server experiment](codex-app-server.md) documents the optional signal for approval and input waits.

```text
Cargo.toml, Cargo.lock          Rust workspace and shared dependency resolution
crates/
  ohmai-core/                   Rust library, independent of Swift and the terminal
    src/lib.rs                  public exports
    src/model.rs                Snapshot, Report, Session and evidence types
    src/observer.rs             live and replay sources
    src/process.rs              PID identity checks
    src/scan.rs                 bounded directory discovery
    src/watch.rs                notification coalescing and reconciliation
    src/status.rs               shared status limits and PID checks
    src/pi.rs                   Pi extension reader
    src/claude.rs               Claude status reader
    src/codex.rs                Codex rollout reader
    src/codex/tail.rs           bounded cold reads and append validation
    src/codex/server.rs         optional local wait notifications
    src/codex/writers.rs        macOS writable rollout descriptor checks
    tests/                      reader tests
  ohmai-usage/                  local usage accounting
    src/lib.rs                  provider roots and query entry point
    src/watch.rs                low-priority worker and independent notifications
    src/ledger.rs               SQLite history, app import and file cursors
    src/parser.rs               provider-specific accounting fields
    src/report.rs               aggregation and bundled pricing
  ohmai-cli/                    builds the ohmai executable
    src/main.rs                 arguments, process I/O and exit status
    src/lib.rs                  terminal and JSON rendering
    src/usage.rs                usage arguments and report rendering
    tests/                      executable tests
App/Debug/CLIComparison.swift   opt-in Debug wiring and aggregate diagnostics
Packages/OhmaiCore/
  Sources/OhmaiObserver/        child lifecycle, v1 stream reader and comparison
  Tests/OhmaiObserverTests/     synthetic comparisons and failure cases
App/, Packages/, LidHelper/     Swift app, Swift packages and root helper
Config/, project.yml, scripts/  existing Mac build and release tooling
```

Run Cargo from the repo root. The Rust binary goes under `target/`. Only the optional comparison build requires Rust. The CLI depends on `ohmai-core` and `ohmai-usage`. The two libraries have no dependency on one another.

```text
Claude status files ─┐
Pi status files ─────┼─► provider reports ─► snapshot ─► ohmai ls ─► terminal / JSON
Codex rollouts ──────┘          │
                               └─► live observer   ─► ohmai watch --json
                                                          │
                                              Debug comparison ◄─ Swift adapter events
                                                          │
                                                   Aggregate counts
```

The [model](../crates/ohmai-core/src/model.rs) groups sessions by provider so a failed scan remains visible even when another succeeds. Provider plus session ID identifies a conversation. A process is a separate observation and a PID alone cannot establish identity. Keep the time of the scan distinct from the last source evidence and the start of the reported activity. A new scan of an old rollout cannot establish fresh progress.

The CLI owns the public wire format. The Debug client launches the bundled executable by absolute path as an unprivileged child. It has no connection to the lid helper. A disconnect invalidates the comparison. Only a fresh snapshot and readiness can restore it.

## Usage collection

Standalone live watch starts one usage worker after flushing the initial live session output, including JSON readiness. It uses background QoS on macOS and a separate filesystem subscription. The session observer never waits for usage, acquires a ledger lock or queues usage work. Usage errors go to stderr and leave the watch protocol unchanged. Dropping the collector requests cancellation without waiting for disk I/O. No additional service runs after the CLI exits.

The worker coalesces changes for 300 ms, with room for 64 pending paths. It checks roots about every five seconds and reconciles the archive every five minutes, or after 30 seconds if notifications fail or overflow. An explicit [usage report](cli-start.md#usage-and-estimated-cost) runs the same incremental import synchronously. The app continues to maintain its own ledger.

SQLite WAL transactions commit response IDs, accounting fields and parser state together with the file offset. Writers reread the cursor under the transaction lock. Each batch targets 16 MiB and finishes the current line. Incomplete lines retry from the previous newline. Complete lines over 4 MiB and malformed accounting candidates flag partial coverage. File metadata skips unchanged archives. Append validation hashes the file identity and first and last 256 bytes of the previous extent. A rewrite that preserves both windows and grows the file can evade detection. The ledger deduplicates replays by source and response key.

## Boundaries

- A session is a provider conversation. It can span processes and contain many turns. A turn is one interval of agent work. An execution is an attempt at an objective and may span sessions. An external tool can own executions.
- Track observations separately from interpretation. A process can be alive while a turn is idle. Silence alone cannot establish completion, failure, or a request for input. Distinguish observation time from the last actual activity.
- Keep power policy in Swift. For example, a live agent can still need input after its keep-awake lease expires. A fresh observation of that wait should remain visible regardless of the lease.
- Keep provider and OS-specific code behind adapters so the engine can run outside macOS. The CLI owns arguments, rendering, and serialization. The engine exposes snapshots and ongoing observations.
- Peers include ghcache for GitHub state and todo for intended outcomes. A user can have sessions with no associated task or execution. Avoid direct access to sibling databases.

## Verification

Use [agent integration notes](agent-integrations.md) and [sanitized Swift fixtures](../Packages/OhmaiCore/Tests/) to check provider behavior. The [CLI guide](cli-start.md) documents the stream contract, scan limits and repeatable release soak test. Keep test inputs synthetic or sanitized. Make no network requests and never retain or display message content.

## Evaluate Mac integration

The [optional comparison build](building.md#compare-the-swift-adapters-and-rust-observer) runs `watch --json` with `OHMAI_WATCH_USAGE=0` and the same home as Swift. This prevents a second importer, app-ledger seeding and CLI ledger writes. There is no extra service. Quitting the app stops the child. Wake triggers a fresh child after the Swift rescan.

The client decodes only provider, coverage and session identity and state. It accepts a v1 live snapshot at sequence zero followed by readiness. Updates replace all prior observations. Heartbeats only establish responsiveness. A gap, malformed frame, EOF, 15 seconds of silence, a line over 8 MiB or overflow of the four-frame queue invalidates the stream. Retry starts after five seconds. The ordinary comparison never feeds the lease book. No raw child output is logged.

Diagnostics compare Swift adapter events before lease expiry against the latest snapshot after a 500 ms settling period. Changes on the two sides can arrive at different times. A transient difference can resolve in the next comparison. Incomplete provider coverage skips the provider. Logs contain provider names and aggregate counts only.

- Claude and Pi match by agent, conversation and PID. Known activity contributes to `matched` or `different`. Inconclusive evidence counts as `unknown`. Swift can drop a quiet busy session while the CLI still sees the process.
- Codex matches by conversation because one writer can hold multiple rollouts. `openTurns` counts open turns independently of activity. A closed or interrupted turn still claimed by Swift counts as `different`. An open turn alone never means the process is working.
- `swiftOnly` and `cliOnly` count unmatched Swift states and unmatched comparable CLI rows respectively. Closed Codex history without a Swift claim is expected.

The [three-configuration benchmark](building.md#measure-the-three-observation-configurations) additionally exercises a Rust-driven Swift menu against synthetic inputs. Its Debug-only preview accepts complete coverage, a live PID and timestamped evidence. Codex also needs a live rollout writer for an open turn. A disconnect clears the preview. An unchanged timestamp never renews a claim. This is deliberately conservative. Swift can extend a busy session with transcript modification times and can track a long wait from repeated observations. The preview can expire earlier because status evidence alone may be old.

Before switching defaults, check longer waits, quiet but active agents, partial coverage and actual sleep/wake behavior. Keep policy and lease expiry in Swift. Reconcile usage independently before considering a single shared importer.

Defer a shared daemon, native Rust bindings and persistent session history until a specific need justifies them.

### First comparison on Apple silicon, 2026-12-14

One sequential run of `python3 scripts/check-observers.py --idle 60 --modes both swift rust` used the same Debug menu bar executable for all three configurations. The Rust child was built with release optimizations. Numbers include both processes where applicable. See [measurement definitions](building.md#measure-the-three-observation-configurations).

| Mode | Ready | Idle physical footprint | Sampled peak | Idle CPU | Package idle / interrupt wakeups | Median file update |
|---|---:|---:|---:|---:|---:|---:|
| Swift | 78 ms | 16.63 MiB | 17.49 MiB | 0.053% | 0 / 14 | 1,014 ms |
| Both | 197 ms | 19.50 MiB | 20.27 MiB | 0.191% | 0 / 24 | Swift 1,018 ms, Rust 217 ms |
| Rust with Swift menu | 127 ms | 19.56 MiB | 20.44 MiB | 0.073% | 2 / 26 | 219 ms |

All three completed 20 synthetic transitions. Both configurations with a child also recovered after a forced observer exit. The pilot exposed a Swift cursor error after an equal-length Codex replacement and almost five seconds of Rust exit detection lag. After the fixes, the Rust-driven preview cleared a Pi crash in 12 ms and a Claude exit in 9 ms. The Swift adapter re-read the replacement and released the old turn.

These measurements describe this workload. Consecutive writes exercise different coalescing intervals. The first app launch can have colder caches. Startup, memory and wakeups need repeated trials before drawing conclusions about small differences. The test simulated a wake callback, used fake power controls, and did not exercise real sleep or long-term renewal. The side-by-side mode is for diagnosis only. Keep the shipping default unchanged while testing sustained evidence and expiry.
