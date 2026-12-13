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
  ohmai-cli/                    builds the ohmai executable
    src/main.rs                 arguments, process I/O and exit status
    src/lib.rs                  terminal and JSON rendering
    tests/cli.rs                executable tests
App/, Packages/, LidHelper/     existing Swift app, Swift packages and root helper
Config/, project.yml, scripts/  existing Mac build and release tooling
```

Run Cargo from the repo root. The Rust binary goes under `target/`. The app stays in place and has no Rust build dependency. Keep one-way dependencies from `ohmai-cli` to `ohmai-core`. A separate crate should have a concrete consumer or build requirement.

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

Defer a shared daemon, native Rust bindings, persistent history, and changes to usage accounting until a specific need justifies them.
