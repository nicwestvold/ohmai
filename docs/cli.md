# ohmai CLI and session observation engine

## Why this exists

I often have five or more coding agents going at once, sometimes reviewing the same PR in the same repo. I want to know which session needs me and how to get back to it without cycling through terminals. This should be useful even if I never build a task manager or orchestrator.

The standalone `ohmai` CLI works without the Mac app. The [Mac app](design.md) release candidate runs a private copy of the same executable for session observation. Swift still owns the UI, leases, power decisions and app usage ledger.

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
  Sources/OhmaiObserver/        child lifecycle, v1 stream reader, lease and registry projection, Debug comparison
  Tests/OhmaiObserverTests/     synthetic comparisons and failure cases
App/, Packages/, LidHelper/     Swift app, Swift packages and root helper
Config/, project.yml, scripts/  existing Mac build and release tooling
```

Run Cargo from the repo root. The Rust binary goes under `target/`. The release script and optional comparison build require Rust. Plain Xcode builds use Swift alone. The CLI depends on `ohmai-core` and `ohmai-usage`. The two libraries have no dependency on one another.

```text
Claude status files ─┐
Pi status files ─────┼─► provider reports ─► snapshot ─► ohmai ls ─► terminal / JSON
Codex rollouts ──────┘          │
                               └─► live observer   ─► ohmai watch --json
                                                          │
                                                     WatchClient
                                                          │
                                              Swift session projection
                                                    │           │
                                              LeaseBook    SessionRegistry
                                                    │           │
                                                 Policy      menu rows
```

The [model](../crates/ohmai-core/src/model.rs) groups sessions by provider so a failed scan remains visible even when another succeeds. Provider plus session ID identifies a conversation. A process is a separate observation and a PID alone cannot establish identity. Keep the time of the scan distinct from the last source evidence and the start of the reported activity. A new scan of an old rollout cannot establish fresh progress.

The CLI owns the public wire format. The app launches the bundled executable by absolute path as an unprivileged child. The child has no connection to the lid helper.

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

The release script embeds a signed, universal `ohmai-observer` in `Contents/MacOS`. The app launches it directly with `watch --json --codex-server`, the standard home, `OHMAI_APP_OBSERVER=1` and `OHMAI_WATCH_USAGE=0`. The app keeps its existing Swift importer and ledger. There is no PATH lookup, external CLI installation or daemon. The only socket is the Codex app-server's own control socket (`~/.codex/app-server-control/app-server-control.sock`), when Codex is running one: the observer connects as a client for approval and question waits (2026-12-15), never starts a server, and reads only thread ids and status flags. Over a minute against a real Codex 0.177.4 it used the same CPU as without (0.17 s) and about 0.3 MB more memory. A plain Xcode build without the binary uses the Swift adapters.

`OhmaiObserver.WatchClient` decodes v1 live snapshots off the main actor. A sequence-zero snapshot followed by readiness establishes the initial state. Updates replace the entire state. Metadata includes the working directory for the menu. Heartbeats establish responsiveness only. A sequence gap, malformed frame, EOF, 15 seconds of silence, a line over 8 MiB or overflow of the four-frame queue invalidates the stream. No raw child output is logged.

The app clears leases on disconnect or wake. Wake starts a fresh child immediately. The first two unexpected losses in two minutes retry after five and ten seconds. A second consecutive loss without a ready snapshot activates Swift while retrying. Three losses within two minutes, even across ready snapshots, switch to Swift until relaunch. Deliberate wake restarts do not count as failures. A [startup preference](install.md#troubleshooting-session-detection) disables the child entirely. Quitting stops the child.

For complete reports Swift requires a live process, timestamped evidence and a known activity. Codex needs an open turn with a live writer for a lease. For display, a held rollout with a finished turn is an idle session, and `exited` ends it. Conversation identity survives subsequent appends. Only partial or unavailable coverage starts an independent Swift watcher for that provider. A complete report takes ownership back and releases the fallback watcher.

The menu's rows come from a separate projection into `SessionRegistry`, which never affects power. It takes every row of a complete report, including finished turns. A Claude or pi session missing from a complete report has exited. A failed process check, an unknown status or turn, incomplete coverage or a lost stream marks rows unconfirmed and never ended. A finished Codex turn appears only for a session this app run saw working, and only within the quiet limit, because Codex keeps a day of rollouts. If the completion timestamp is missing or in the future, the quiet limit starts when the app first observes the finish. Replaying a snapshot cannot extend it.

The app-owned stream includes `checked_at_ms`, the timestamp of the last full discovery with fresh PID and writer checks. The existing minute reconciliation emits a replacement snapshot for live active sessions even when their status is unchanged. Standalone watch output is unchanged. Heartbeats and unrelated file changes cannot advance this timestamp.

The signal timeout counts from the later of the source evidence and the process check. A busy lease also expires at the quiet limit measured from actual activity. A waiting lease remains capped from the original status change. For live busy Claude and pi sessions, the Swift pipe reader checks transcript modification times off the main actor, at most once per session per full check. This uses the existing metadata readers without starting Swift directory watchers or opening transcript contents.

### Debug diagnostics

The [optional comparison build](building.md#compare-the-swift-adapters-and-rust-observer) can run both engines together. Only Swift adapter events drive leases in comparison mode.

Diagnostics compare Swift adapter events before lease expiry against the latest snapshot after a 500 ms settling period. Changes on the two sides can arrive at different times. A transient difference can resolve in the next comparison. Incomplete provider coverage skips the provider. Logs contain provider names and aggregate counts only.

- Claude and Pi match by agent, conversation and PID. Known activity contributes to `matched` or `different`. Inconclusive evidence counts as `unknown`. Swift can drop a quiet busy session while the CLI still sees the process.
- Codex matches by conversation because one writer can hold multiple rollouts. `openTurns` counts open turns independently of activity. A closed or interrupted turn still claimed by Swift counts as `different`. An open turn alone never means the process is working.
- `swiftOnly` and `cliOnly` count unmatched Swift states and unmatched comparable CLI rows respectively. Closed Codex history without a Swift claim is expected.

The [three-configuration benchmark](building.md#measure-the-three-observation-configurations) also exercises the release session path with a synthetic home and fake power controls. Before public distribution, check sustained resource use and real sleep/wake on a daily-use Mac.

Defer a shared daemon, native Rust bindings and persistent session history until a specific need justifies them.

### First comparison on Apple silicon, 2026-12-14

One sequential run of `python3 scripts/check-observers.py --idle 60 --modes both swift rust` used the same Debug menu bar executable for all three configurations. The Rust child was built with release optimizations. Numbers include both processes where applicable. See [measurement definitions](building.md#measure-the-three-observation-configurations).

| Mode | Ready | Idle physical footprint | Sampled peak | Idle CPU | Package idle / interrupt wakeups | Median file update |
|---|---:|---:|---:|---:|---:|---:|
| Swift | 78 ms | 16.63 MiB | 17.49 MiB | 0.053% | 0 / 14 | 1,014 ms |
| Both | 197 ms | 19.50 MiB | 20.27 MiB | 0.191% | 0 / 24 | Swift 1,018 ms, Rust 217 ms |
| Rust with Swift menu | 127 ms | 19.56 MiB | 20.44 MiB | 0.073% | 2 / 26 | 219 ms |

All three completed 20 synthetic transitions. Both configurations with a child also recovered after a forced observer exit. The pilot exposed a Swift cursor error after an equal-length Codex replacement and almost five seconds of Rust exit detection lag. After the fixes, the Rust-driven preview cleared a Pi crash in 12 ms and a Claude exit in 9 ms. The Swift adapter re-read the replacement and released the old turn.

These measurements describe this workload. Consecutive writes exercise different coalescing intervals. The first app launch can have colder caches. Startup, memory and wakeups need repeated trials before drawing conclusions about small differences. The test simulated a wake callback, used fake power controls, and did not exercise real sleep or long-term renewal. The side-by-side mode is for diagnosis only.

### Build 13 validation on Apple silicon, 2026-12-14

The integrated Debug run with `--idle 15 --modes rust` passed the synthetic transitions and recovered from both termination and suspension. It measured 19.72 MiB idle and 20.52 MiB peak physical footprint across the app and observer, with a median update latency of 218 ms. These short runs cannot establish a long-term memory trend. The Swift suite also exercised the signed universal observer extracted from the release archive. Intel execution, real sleep/wake and a full workday remain unverified.

### Build 14 validation on Apple silicon, 2026-12-14

The signed candidate was archived from `6251b47`. Developer ID checks passed for the app, lid helper and observer. All three contain arm64 and x86_64 slices. The signed observer passed the synthetic Swift suite (228 passed, real import benchmark skipped). All 44 Rust tests passed.

The integrated Debug harness found that an older replacement file could leave the preceding lease active. After the fix, `python3 scripts/check-observers.py --idle 65 --modes rust` passed all transitions. A 20-minute wait and a busy session with a recent transcript write stayed on Rust. Only Claude switched to Swift during a partial Claude report. The third forced failure switched the app to Swift through simulated wake. In a separate native watch run, a full check renewed process evidence after 60 seconds while the original wait timestamp survived eleven heartbeats.

The app and observer together measured 19.78 MiB at the start of the idle interval, 19.88 MiB at the end, 0.185% of one core during idle and 20.77 MiB peak sampled footprint. Median transition latency was 218 ms. These are short synthetic measurements. The Intel slice could not execute on this host. Intel hardware, extended idle and workday measurements, and real sleep/wake remain open before public release.

### Release candidate checks on Apple silicon, 2026-12-14

Back-to-back runs of `python3 scripts/check-observers.py --idle 60` measured idle CPU at 0.047% for Swift alone and 0.063% to 0.073% for the app and observer together. The earlier 0.185% came from a single run with a different idle period. All transitions passed after a fix: within one process check, the transcript lookup cache could reuse a status timestamp after the status file was rewritten with older evidence.

The observer alone, in app mode with a synthetic home, used about 0.02% of one core with no sessions, 0.05% with 40 recent rollouts and three idle Claude sessions, and 0.1% with an open Codex turn and a live writer on a Mac running about 1,400 processes. The open-turn cost comes from sampling writable descriptors every health check. A slower sample would delay new Codex sessions, so it stays at five seconds.

Release builds verify that `ohmai-observer` satisfies `anchor apple generic`, the identifier `<bundle id>.observer` and the app's team before every launch, including retries and wake restarts. A refusal switches to Swift until relaunch. The check accepted the signed build 14 observer in about 30 ms and rejected a different team. Intel hardware, extended idle and workday use, and real sleep/wake remain open.
