# First milestone for the ohmai CLI

**Goal:** Given two local directories of sanitized provider files, identify a waiting session among several sessions in the same project. Prove what each row means before reading live data.

Read [the architecture](cli.md) and [the shared Rust types](../crates/ohmai-core/src/model.rs). The workspace builds today. Only help and version work. The examples below are acceptance criteria for new work.

## Start here

From the repository root, use stable Rust with the 2024 edition, rustfmt and Clippy. The Mac app build remains separate.

```sh
cargo run --locked -- --help
cargo fmt --all --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

### Coordinator prompt

> Read AGENTS.md and docs/cli-start.md. Deliver the fixture-driven listing described here. Use separate worktrees for A, B, and C if working in parallel. Start all three from the same commit. Own the shared types, dependency choices, manifests, lockfile, and final wiring. Agree on JSON and timestamp parsing dependencies before splitting work. Run the acceptance checks below after integration. Report what remains unobservable. Leave the Mac app and real agent data untouched.

For a single agent, do A, then C with one provider, then B and the combined checks. In parallel, C can use synthetic snapshots until both readers land. Each assignment below is a standalone prompt. Keep commits local.

## Contract for the first pass

- Both readers expose `pub fn scan(root: &std::path::Path) -> crate::Report` in their existing modules. The coordinator calls each requested reader once and assembles a `Snapshot` with a single observation time. The CLI presents it. Keep provider JSON parsing inside the reader.
- Scan only the supplied directory. For the fixture milestone, accept regular files directly inside it with the provider's extension. Skip symlinks. A readable empty directory is complete. A missing or unreadable root is unavailable. Preserve good rows and mark partial on malformed or unreadable matching files. Coverage describes the scan, not the provider's ability to report waits.
- Preserve the provider's session ID and optional PID separately. Never combine rows solely by working directory. Leave unavailable times unset and liveness unknown during fixture replay. No system process lookups, network, power changes, or user-home fallback.
- Use the checked-in fixtures in place. Their READMEs distinguish observed records from constructed cases. Use temporary directories or synthetic bytes for edge cases. Do not log input lines, unknown field values, or raw parser errors containing user data.

### A · Claude Code reader

> Read AGENTS.md and the contract in docs/cli-start.md. Implement claude::scan in crates/ohmai-core/src/claude.rs and tests in crates/ohmai-core/tests/claude.rs. Use the three Claude status fixtures. Decode only the session ID, PID, working directory, status and relevant timestamps. Map busy, waiting and idle. An unfamiliar status becomes unknown. Preserve the reported activity start time without inventing a turn outcome. Test missing fields, malformed files, and a sentinel in the name field that must never escape. Leave shared files to the coordinator.

[Claude fixtures](../Packages/OhmaiCore/Tests/OhmaiClaudeAdapterTests/Fixtures/claude-2.1.325/README.md) · [Swift reader](../Packages/OhmaiCore/Sources/OhmaiClaudeAdapter/ClaudeSessionFile.swift)

### B · Codex reader

> Read AGENTS.md and the contract in docs/cli-start.md. Implement codex::scan in crates/ohmai-core/src/codex.rs and tests in crates/ohmai-core/tests/codex.rs. Stream bounded records and extract only metadata and lifecycle fields. Test open, completed and interrupted turns independently. An open turn leaves activity unknown without a stronger signal. An explicit end describes a turn only. Test a truncated last line, an oversized record, and a message containing a fake completion marker. Never infer approval waits. Leave shared files to the coordinator.

[Codex fixtures](../Packages/OhmaiCore/Tests/OhmaiCodexAdapterTests/Fixtures/codex-0.169.0/README.md) · [Swift rollout parser](../Packages/OhmaiCore/Sources/OhmaiCodexAdapter/CodexRollout.swift)

### C · Terminal and JSON output

> Read AGENTS.md and the contract in docs/cli-start.md. In crates/ohmai-cli/src/lib.rs implement pub fn render(snapshot: &ohmai_core::Snapshot, json: bool) -> Result<String, String> with inline tests against synthetic snapshots. Work against the shared model, independent of the readers. Show provider, distinguishable ID, project, provider activity and turn state. Handle ID prefix collisions, escape terminal control characters and make partial coverage visible. Test JSON parsing and deterministic output. Leave main.rs and process tests to the coordinator.

Use the following v1 shape. Times are Unix milliseconds. Use lowercase enum names, null for absent optional fields, and stable provider / session ID / PID order. Keep full IDs in JSON.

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

## Integration and acceptance

The coordinator wires `ls` in [main.rs](../crates/ohmai-cli/src/main.rs) and adds end-to-end tests in [cli.rs](../crates/ohmai-cli/tests/cli.rs). For this first pass require at least one explicit directory. Diagnostics go to stderr. Exit 0 on complete results, 1 on partial or unavailable input with the report still on stdout, 2 for usage errors with empty stdout.

```sh
fixtures=Packages/OhmaiCore/Tests
claude_dir="$fixtures/OhmaiClaudeAdapterTests/Fixtures/claude-2.1.325/sessions"
codex_dir="$fixtures/OhmaiCodexAdapterTests/Fixtures/codex-0.169.0"
sample=$(mktemp -d)
cp "$claude_dir/waiting.json" "$codex_dir/open-turn.jsonl" "$sample/"
cargo run --locked -- ls --claude-dir "$sample" --codex-dir "$sample" --json
```

The three files per provider are **alternate snapshots of the same session**. Test each in isolation. The command above selects one of each. Expect a waiting Claude row and a Codex row with an open turn and unknown activity, both with unknown process liveness. Add a separate five-session synthetic test with distinct IDs, two sharing a directory, one waiting, one open with old evidence, and one completed. Repeat without `--json`, with a missing root, and with an empty directory. Run the four checks at the top.

**Next milestone:** make bare `ohmai ls` useful. Discover actual provider paths, validate process identity and PID reuse, handle resumes and duplicate observations, bound rollout discovery and measure scan cost. Revisit how to present unknown and stale activity before starting [watch and Mac integration](cli.md#evaluate-mac-integration).
