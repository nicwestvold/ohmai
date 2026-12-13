# ohmai CLI and session observation engine

## Why this exists

I often have five or more coding agents going at once, sometimes reviewing the same PR in the same repo. I want to know which session needs me and how to get back to it without cycling through terminals. This should be useful even if I never build a task manager or orchestrator.

The plan is a reusable Rust library with two consumers. A standalone `ohmai` CLI should work without the Mac app. The native Swift app should eventually be able to bundle the observer without requiring a separate installation. The [current Mac app](design.md) still uses Swift adapters.

## Workspace and architecture

**Start with the [first milestone and agent assignments](cli-start.md).** The workspace contains the shared types, module boundaries and a CLI shell. Session readers, listing and streaming are planned.

```text
Cargo.toml, Cargo.lock          Rust workspace and shared dependency resolution
crates/
  ohmai-core/                   Rust library, independent of Swift and the terminal
    src/lib.rs                  public exports
    src/model.rs                Snapshot, Report, Session and evidence types
    src/claude.rs               Claude status reader (next)
    src/codex.rs                Codex rollout reader (next)
    tests/                      reader tests (next)
  ohmai-cli/                    builds the ohmai executable
    src/main.rs                 arguments, process I/O and exit status
    src/lib.rs                  terminal and JSON rendering (next)
    tests/cli.rs                executable tests
App/, Packages/, LidHelper/     existing Swift app, Swift packages and root helper
Config/, project.yml, scripts/  existing Mac build and release tooling
```

Run Cargo from the repo root. The Rust binary goes under `target/`. The app stays in place and has no Rust build dependency. Keep one-way dependencies from `ohmai-cli` to `ohmai-core`. Add modules for platform probes and watch support when those capabilities arrive. A separate crate should have a concrete consumer or build requirement.

```text
Claude status files ─┐
                     ├─► provider reports ─► snapshot ─► ohmai ls ─► terminal / JSON
Codex rollouts ──────┘          │
                               └─► future observer ─► ohmai watch --json
                                                          │
                                                   Swift child-process client
                                                     ├─► session display
                                                     └─► LeaseBook ─► Policy
```

The [model](../crates/ohmai-core/src/model.rs) groups sessions by provider so a failed scan remains visible even when another succeeds. Provider plus session ID identifies a conversation. A process is a separate observation and a PID alone cannot establish identity. Keep the time of the scan distinct from the last source evidence and the start of the reported activity. A new scan of an old rollout cannot establish fresh progress.

The CLI owns the public wire format. The future Mac client should launch a bundled executable by absolute path, without relying on a user's shell or a global install. Treat the observer as an unprivileged child separate from the lid helper. A disconnect invalidates the stream and ends lease renewals. Reconnect by replacing stale state with a fresh snapshot.

## Design exercise

> Walk through a day with five concurrent Claude Code and Codex sessions. Two share a working directory, one needs approval, one stopped writing logs, and one finished while I was at lunch. Sketch what a terminal listing could truthfully show. For each field, identify the signal, its limits, and how to test it. Challenge whether an existing tool already solves this. Propose the smallest useful experiment before committing to a daemon or database.

## Boundaries

- A session is a provider conversation. It can span processes and contain many turns. A turn is one interval of agent work. An execution is an attempt at an objective and may span sessions. An external tool can own executions.
- Track observations separately from interpretation. A process can be alive while a turn is idle. Silence alone cannot establish completion, failure, or a request for input. Distinguish observation time from the last actual activity.
- Keep power policy in Swift. For example, a live agent can still need input after its keep-awake lease expires. A fresh observation of that wait should remain visible regardless of the lease.
- Keep provider and OS-specific code behind adapters so the engine can run outside macOS. The CLI owns arguments, rendering, and serialization. The engine exposes snapshots and ongoing observations.
- Peers include ghcache for GitHub state and todo for intended outcomes. A user can have sessions with no associated task or execution. Avoid direct access to sibling databases.

## First experiment

Try a local, read-only `ohmai ls` with human and `--json` output. Start with one provider, then test the model against the other. Show enough identity to distinguish sessions in the same repo. Make no network requests. Extract only session metadata and usage numbers. Keep prompts, responses, and source code out of storage, logs, fixtures, and output.

Use [agent integration notes](agent-integrations.md) and [sanitized Swift fixtures](../Packages/OhmaiCore/Tests/) as research leads. Verify the signals independently. A snapshot can miss a short turn entirely, so describe what happened while I was away only when the provider records it or the observer witnessed it.

Check stale files, PID reuse, missing timestamps, resumed sessions, and explicit completion versus interruption. The existing ohmai Codex adapter cannot reliably detect approval waits from rollout data. Surface coverage gaps so an empty waiting list is interpretable.

Success means I can identify the right session faster and understand where the answer is uncertain.

## Evaluate Mac integration

1. Add a foreground `ohmai watch --json`. Emit versioned newline-delimited JSON on stdout and diagnostics on stderr. Start with a snapshot and an explicit readiness signal, then stream ordered updates. Report observation failures and define how a client detects a stale observer. Shut down when the client disconnects.
2. Compare Rust and Swift against the same sanitized scenarios. Document intentional differences, especially a quiet session versus an exited process, and a completed turn versus an interruption. Cover pi before replacing the shipping adapters.
3. In a debug build, try a bundled child process for live observation. Test startup, disconnect, restart, and sleep/wake with fake power controls. Lost observations must never extend a power lease. Rebuild state from a fresh snapshot after reconnecting.
4. Measure accuracy, latency, idle wakeups, and memory use against the current app. Check packaging and signing before switching the default. Keep the Swift UI, power policy, lid helper, and usage ledger intact during the experiment.

Defer a shared daemon, native Rust bindings, persistent history, and changes to usage accounting until a specific need justifies them.
