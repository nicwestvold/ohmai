# Session listing and next steps

**Implemented on `feat/cli-sessions`** — `ohmai ls` reads explicit local directories. It shows recorded evidence. It does not discover live sessions or check processes yet. See [the architecture](cli.md) and [shared types](../crates/ohmai-core/src/model.rs).

## Try the first milestone

Use stable Rust with edition 2024 support. Run from the repository root.

```sh
fixtures=Packages/OhmaiCore/Tests
claude_dir="$fixtures/OhmaiClaudeAdapterTests/Fixtures/claude-2.1.325/sessions"
codex_dir="$fixtures/OhmaiCodexAdapterTests/Fixtures/codex-0.169.0"
sample=$(mktemp -d)
cp "$claude_dir/waiting.json" "$codex_dir/open-turn.jsonl" "$sample/"
cargo run --locked -- ls --claude-dir "$sample" --codex-dir "$sample"
cargo run --locked -- ls --claude-dir "$sample" --codex-dir "$sample" --json
```

Expect a waiting Claude session and an open Codex turn with unknown activity. Both point at the same project. Only the Claude record supplies a PID. Each provider's three fixtures are alternative states of one conversation, so select one file per provider. The [Claude](../Packages/OhmaiCore/Tests/OhmaiClaudeAdapterTests/Fixtures/claude-2.1.325/README.md) and [Codex](../Packages/OhmaiCore/Tests/OhmaiCodexAdapterTests/Fixtures/codex-0.169.0/README.md) fixture notes explain which cases were constructed.

## Contract

- Supply at least one of `--claude-dir` and `--codex-dir`. Scans read regular files directly in each directory with the matching extension. Each valid file produces one row. Symlink entries and subdirectories are skipped.
- Claude status files are capped at 64 KiB. Codex records are bounded at 4 MiB per line. A malformed or oversized record discards that file because it could hide a transition. Other files remain visible.
- Exit 0 indicates complete coverage, including an empty directory. Exit 1 indicates incomplete coverage with results still on stdout. Check each report for `partial` or `unavailable`. Exit 2 indicates a usage error with empty stdout. Diagnostics go to stderr.
- Coverage refers to the files scanned. Codex rollouts cannot reliably identify approval waits. A completed turn does not establish task success. Liveness is always unknown in replay.
- JSON v1 uses Unix milliseconds, full provider IDs and null for missing values. Reports and rows sort by provider, session ID and PID. Example with one provider follows.

```json
{
  "version": 1,
  "observed_at_ms": 1794702400000,
  "reports": [{
    "provider": "claude",
    "coverage": "complete",
    "sessions": [{
      "id": "demo-1", "pid": 4242, "cwd": "/demo",
      "activity": "waiting", "liveness": "unknown", "turn": "unknown",
      "activity_since_ms": 1794702374093, "last_evidence_at_ms": 1794702374093
    }]
  }]
}
```

## Next milestone — bare `ohmai ls`

### Coordinator prompt

> Read AGENTS.md, docs/cli.md and this guide. Start from the feature branch with the explicit-directory listing. Deliver bounded live discovery for bare ohmai ls while preserving the deterministic replay path. Define injectable process and clock interfaces first. Keep tests on synthetic directories, sanitized fixtures and fake process data. Keep the Swift app unchanged. Own shared types, dependencies, manifests and final integration.

Independent assignments after the coordinator establishes the interfaces:

1. **Claude discovery.** Discover numeric per-process status files, check process start time for PID reuse and handle resumed sessions. Preserve waiting observations independently of power timeouts. Compare with the [Swift scanner](../Packages/OhmaiCore/Sources/OhmaiAdapterSupport/StatusRecord.swift).
2. **Codex discovery.** Find nested rollout files with bounded work. Measure scan cost on a synthetic tree. Report incomplete coverage explicitly when limits are reached. Distinguish missing process evidence, stale open turns and explicit endings. Compare with the [Swift rule](../Packages/OhmaiCore/Sources/OhmaiCodexAdapter/CodexActivity.swift).
3. **CLI integration.** Distinguish live and recorded evidence, stale signals, unavailable providers and empty scans in the table and JSON. Use synthetic snapshots. Preserve the rule that supplying any explicit directory disables all default discovery.

Check the five-session case, missing roots, process exit and PID reuse before starting [watch and Mac integration](cli.md#evaluate-mac-integration).

```sh
cargo fmt --all --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```
