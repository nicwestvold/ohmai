# ohmai CLI and session observation engine

## Why this exists

I often have five or more coding agents going at once, sometimes reviewing the same PR in the same repo. I want to know which session needs me and how to get back to it without cycling through terminals. This should be useful even if I never build a task manager or orchestrator.

The plan is a reusable Rust library with two consumers. A standalone `ohmai` CLI should work without the Mac app. The native Swift app should eventually be able to bundle the observer without requiring a separate installation. The [current Mac app](design.md) still uses Swift adapters.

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
App/, Packages/, LidHelper/     existing Swift app, Swift packages and root helper
Config/, project.yml, scripts/  existing Mac build and release tooling
```

Run Cargo from the repo root. The Rust binary goes under `target/`. The app stays in place and has no Rust build dependency. The CLI depends on `ohmai-core` and `ohmai-usage`. The two libraries have no dependency on one another.

```text
Claude status files ─┐
                     ├─► provider reports ─► snapshot ─► ohmai ls ─► terminal / JSON
Codex rollouts ──────┘          │
                               └─► live observer   ─► ohmai watch --json
                                                          │
                                                   Planned Swift child-process client
                                                     ├─► session display
                                                     └─► LeaseBook ─► Policy
```

The [model](../crates/ohmai-core/src/model.rs) groups sessions by provider so a failed scan remains visible even when another succeeds. Provider plus session ID identifies a conversation. A process is a separate observation and a PID alone cannot establish identity. Keep the time of the scan distinct from the last source evidence and the start of the reported activity. A new scan of an old rollout cannot establish fresh progress.

The CLI owns the public wire format. The future Mac client should launch a bundled executable by absolute path, without relying on a user's shell or a global install. Treat the observer as an unprivileged child separate from the lid helper. A disconnect invalidates the stream and ends lease renewals. Reconnect by replacing stale state with a fresh snapshot.

## Usage collection

The CLI starts one usage worker after flushing the initial live session output, including JSON readiness. It uses background QoS on macOS and a separate filesystem subscription. The session observer never waits for usage, acquires a ledger lock or queues usage work. Usage errors go to stderr and leave the watch protocol unchanged. Dropping the collector requests cancellation without waiting for disk I/O. No additional service runs after the CLI exits.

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

1. Use the existing `ohmai watch --json` stream. Validate readiness, sequence numbers, coverage, disconnect and heartbeat timeout before relying on observations.
2. Compare Rust and Swift against the same sanitized scenarios. Document intentional differences, especially a quiet session versus an exited process, and a completed turn versus an interruption. Cover pi before replacing the shipping adapters.
3. In a debug build, try a bundled child process for live observation. Test startup, disconnect, restart, and sleep/wake with fake power controls. Lost observations must never extend a power lease. Rebuild state from a fresh snapshot after reconnecting.
4. Measure accuracy, latency, idle wakeups, and memory use against the current app. Check packaging and signing before switching the default. Keep the Swift UI, power policy, lid helper, and usage ledger intact during the experiment.

Defer a shared daemon, native Rust bindings and persistent session history until a specific need justifies them.
