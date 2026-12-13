# ohmai CLI and session observation engine

## Why this exists

I often have five or more coding agents going at once, sometimes reviewing the same PR in the same repo. I want to know which session needs me and how to get back to it without cycling through terminals. This should be useful even if I never build a task manager or orchestrator.

The plan is a reusable Rust library with two consumers. A standalone `ohmai` CLI should work without the Mac app. The native Swift app should eventually be able to bundle the observer without requiring a separate installation. The [current Mac app](design.md) still uses Swift adapters.

## Starting prompt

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
