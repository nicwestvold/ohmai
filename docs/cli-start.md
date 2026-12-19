# Using the ohmai CLI

The CLI beta runs independently of the Mac app. Install or update from the repository root using stable Rust (edition 2024) and system SQLite 3 development libraries (included with the macOS SDK). Make sure `~/.local/bin` is on your shell's PATH.

```sh
cargo install --path crates/ohmai-cli --locked --root "$HOME/.local"
ohmai --version
ohmai ls
ohmai usage --today
ohmai watch --codex-server
```

Run `ohmai watch` for files only. Add `--json` to any command for machine output. Stop watch with Ctrl-C. To remove this installation, use `cargo uninstall --root "$HOME/.local" ohmai-cli`. Installing the CLI never adds a background service or changes any agent settings.

To try the build without installing it, run the following from the repository root.

```sh
cargo build --release --locked
target/release/ohmai ls
target/release/ohmai ls --json
target/release/ohmai watch
target/release/ohmai watch --json
target/release/ohmai watch --codex-server --json
```

## Usage and estimated cost

Live `ohmai watch` collects usage while it runs. The experimental Mac client sets `OHMAI_WATCH_USAGE=0` on its own child to leave accounting to Swift. Only the exact value `0` disables collection for that watch process. `ohmai usage` catches up on available history before printing totals. Both work without the Mac app. There is no daemon. The first import reads the available archives and can take time. Later runs skip unchanged files and resume appends. `ls` and explicit directory replay never open the ledger.

```sh
ohmai usage                            # month to date, grouped by agent
ohmai usage --today --by model
ohmai usage --since 2026-01-01 --agent codex --json
ohmai usage --project .
ohmai usage --session "$session_id"
```

Choose one of `--today`, `--month` (default) or `--since YYYY-MM-DD` for an inclusive local midnight through now. `--agent` limits import and reporting to `claude`, `codex` or `pi`. Combine it with an exact session ID or project working directory. Records with no project metadata are excluded by a project filter. Use `--by agent` or `--by model`.

| Agent | Transcript directory | Accounting evidence |
|---|---|---|
| Claude | `~/.claude/projects` or `$CLAUDE_CONFIG_DIR/projects` | Assistant usage once per message ID, with request ID as fallback |
| Codex | `~/.codex/sessions` or `$CODEX_HOME/sessions` | Per-response `token_usage_record` in rollouts. Cumulative counters are ignored. |
| Pi | `~/.pi/agent/sessions` or `$PI_CODING_AGENT_DIR/sessions` | Saved assistant and standalone usage entries, keyed by session and entry ID |

Tokens include uncached input, output, cache reads and cache writes. Reasoning is already included in output. Pi's recorded cost takes precedence, including an explicit zero. Otherwise the CLI estimates API-equivalent USD from the [bundled price table](../Packages/OhmaiCore/Sources/OhmaiUsage/Resources/prices.json). Rates apply at report time. Actual subscription charges can differ. OpenAI models use the Standard tier, including the higher long-context rate for a request over 272K input tokens. Models missing from the table show unpriced tokens, and a `+` marks a subtotal with missing rates. `codex-auto-review` has no published OpenAI price, so it counts as $0 and the table says how many tokens that covers.

`usage --json` returns one version 1 object with `since`, `through_ms`, `prices_as_of`, `partial`, `group_by`, `groups` and `total`. Each group and total includes response and token counts, token categories, `known_cost_usd`, `unpriced_tokens`, `no_published_price_tokens` (counted as $0) and `cost_usd`. The last field is null when any tokens are unpriced. Missing prices alone do not indicate a failed import. Incomplete imports report `partial: true`, warn on stderr and exit 1. A ledger failure can exit 1 without a report. Invalid flags exit 2.

The CLI keeps local usage history in `~/.local/share/ohmai/usage.sqlite` including source paths, cursors, identifiers, project, model, timestamps, counts and recorded costs. It never stores message text. Each configured root has separate history. On first finding the shipping Mac app's v1 ledger for a default root, the CLI reads that provider's records once, including records whose transcripts are gone. It never writes to the app ledger. Only matching transcripts can supply missing project paths.

Committed records survive transcript removal and CLI upgrades. The CLI does not automatically expire history. Collection is asynchronous. Files deleted before import, missing per-response records, unsupported formats and unsaved sessions can leave gaps even in a successful report. After stopping watch, run `ohmai usage` before cleaning out transcripts and check the exit status.

## Reading a live listing

- **Claude Code** uses numeric status files in `~/.claude/sessions` or `$CLAUDE_CONFIG_DIR/sessions`. The filename and recorded PID must agree. macOS uses the kernel process start time. Other platforms try `/bin/ps` in UTC. The observer excludes exited processes, zombies and detected PID reuse. It allows five seconds of clock skew against `procStart`, falling back to a check that the process could have existed at `startedAt`. Missing identity evidence leaves liveness unknown. A failed process lookup marks coverage partial. A resumed conversation can have multiple distinct live processes.
- **Codex** uses `rollout-*.jsonl` files modified in the last 24 hours under `~/.codex/sessions` or `$CODEX_HOME/sessions`. The latest evidence per session ID wins. The most recent turn can be open, completed, interrupted or unknown. On macOS the observer also lists older rollouts held open by a writer, including on cold start, whatever their turn state: Codex keeps a loaded conversation's rollout open. A single observed process named `codex` holding the same device and inode open for writing yields its PID and `alive`. This identifies a writer, which may serve many sessions (the `codex app-server` serves every terminal client). A held rollout whose last turn completed or was interrupted reports `idle` and `alive`. When a complete writer sample, one that inspected every `codex` process, finds no holder, liveness is `exited`. `activity_since` is when the first open turn started, or when the last turn ended. Rollouts with a `parent_thread_id` (auto-review and other threads run for another one) are skipped. A spawned thread's rollout repeats its parent's `session_meta` after its own; the first one wins. A sampled rollout makes coverage partial only when its tail leaves the turn state unknown. The file reader otherwise leaves activity unknown. Live watch can also listen for waits through the opt-in local socket. Missing, conflicting or inconclusive writer evidence leaves the PID unset and liveness unknown. Replay skips process checks. A completed turn says nothing about whether the user's task succeeded.
- **Pi** reads the existing [ohmai Pi extension](../Packages/OhmaiCore/Sources/OhmaiPiAdapter/Resources/ohmai.ts) status files under `~/Library/Application Support/ohmai/pi`. Enable the extension in the Mac app or copy the linked file to `~/.pi/agent/extensions/ohmai.ts` and reload Pi. The CLI never installs it automatically. Live mode validates the PID filename and process start. Unsaved sessions use `pid-<pid>`. A missing directory is absent. Replay with `--pi-dir DIR` uses version 1 JSON files without process checks. The reader ignores transcript paths and message content.
- **Evidence age** comes from provider timestamps. Evidence at least an hour old is stale. Missing and future timestamps yield unknown. This is separate from the process check and the Mac app's sleep policy. A live Claude process may still be waiting even if its status has not changed in hours.
- **Coverage** applies to the scan within this scope. A missing default provider directory is absent. An empty readable directory is complete. An inaccessible root is unavailable. A bad file, skipped history or exceeded scan limit produces partial results. A large rollout can still provide useful rows with partial coverage. For `ls`, exit 0 covers complete or absent sources, 1 covers partial or unavailable results and 2 is a usage error. Diagnostics go to stderr.

## Optional Codex waits

On Unix, `ohmai watch --codex-server` adds wait notifications to the file watcher. It uses only the configured Codex home's existing Unix control socket. It never launches or manages a server, requests a thread preview or handles requests. The file watcher runs throughout. An absent or inaccessible server is retried at health checks. Desktop coverage is unverified.

A new approval or input wait can set a matching open or unknown turn to `activity: "waiting"`. The observer clears that signal on a subsequent non-wait status, thread close or disconnect. A wait already in progress at connection time can be missed. Connection time never replaces the provider's evidence timestamps. See the [experiment and privacy limits](codex-app-server.md).

## Watch protocol

The foreground command prints the current table and replacements when state changes. Stop with Ctrl-C. With `--json`, stdout is newline-delimited JSON. When using `--codex-server`, each envelope also has `codex_server` (`connected` or `unavailable` until initialization succeeds or after disconnect). Each record has `version: 1`, a zero-based increasing `seq`, the event name, Unix time `at_ms` and `monitor` (native or rescan).

| Event | Consumer action |
|---|---|
| `snapshot` | Read the initial `snapshot` field, shaped like `ohmai ls --json`. |
| `ready` | Initial discovery finished. Check coverage before interpreting empty results. |
| `update` | Replace the entire snapshot. Missing rows have dropped out of observation. |
| `heartbeat` | The observer is responsive. Do not refresh individual activity timestamps. |

Expect an idle heartbeat about every five seconds. Treat EOF, a sequence gap, unsupported protocol version or 15 seconds without a record as loss of observation. On restart discard prior state and wait for a new snapshot and readiness. The JSON producer exits on a broken pipe at the next write. Changes can coalesce, so a short-lived transition may be missed. This is a current-state stream, not a durable event log.

## Replay without touching live data

Any of `--claude-dir`, `--codex-dir` or `--pi-dir` switches both commands to replay. Use separate directories for Claude and Pi JSON files. Only supplied paths are read, with no process checks or home-directory fallback. Direct regular files with the matching extension each produce a row. Missing explicit roots are unavailable. Symlink entries are skipped.

```sh
fixtures=Packages/OhmaiCore/Tests
sample=$(mktemp -d)
cp "$fixtures/OhmaiClaudeAdapterTests/Fixtures/claude-2.1.325/sessions/waiting.json" "$sample/"
cp "$fixtures/OhmaiCodexAdapterTests/Fixtures/codex-0.169.0/open-turn.jsonl" "$sample/"
target/release/ohmai ls --claude-dir "$sample" --codex-dir "$sample" --json
target/release/ohmai watch --claude-dir "$sample" --codex-dir "$sample" --json
```

Expect a waiting Claude session and an open Codex turn with unknown activity. The [Claude](../Packages/OhmaiCore/Tests/OhmaiClaudeAdapterTests/Fixtures/claude-2.1.325/README.md) and [Codex](../Packages/OhmaiCore/Tests/OhmaiCodexAdapterTests/Fixtures/codex-0.169.0/README.md) fixture sets each represent alternate states of one conversation.

## Session JSON v1 contract

Use stdout for machine data and stderr for diagnostics. The human table is for interactive use. Consumers should ignore additional fields and providers, and reject unsupported versions. Removing a field or changing its meaning requires a new wire version. The CLI software version is independent of this contract.

Reports sort by provider name, then sessions by full ID and numeric PID within a report, with missing PIDs first. Ties have no defined order. Identify a conversation by provider and ID. The same conversation may have multiple processes and a PID alone is never a durable identity.

| Session field | Interpretation |
|---|---|
| `id`, `cwd`, `pid` | Provider session ID, optional project path and optional process ID |
| `background` | True for a session with no terminal of its own, run by the agent's background daemon (Claude's `claude --bg`, `"kind": "bg"`). False otherwise, including when unknown. Added within v1. |
| `activity` | `working`, `waiting`, `idle` or `unknown` |
| `turn` | `open`, `completed`, `interrupted` or `unknown` |
| `liveness` | `alive`, `unknown` or `exited`. Live discovery omits confirmed exited status-file processes. |
| `freshness` | `recent`, `stale` or `unknown`, based on provider evidence |
| `activity_since_ms`, `last_evidence_at_ms` | Optional provider activity start and most recent recorded evidence. A live wait can have no timestamp. |

For `ls` and `watch`, invalid arguments return 2 and execution errors return 1. A partial or unavailable report causes `ls` to return 1 after emitting the snapshot. Watch continues and exposes coverage in the stream. An orderly close of the output pipe returns 0.

JSON v1 carries `mode` (live or replay), `observed_at_ms` and a list of provider reports. Session IDs are full, times are Unix milliseconds, and unavailable optional values are null. An example with one replay source follows.

```json
{
  "version": 1,
  "mode": "replay",
  "observed_at_ms": 1794702400000,
  "reports": [{
    "provider": "claude",
    "coverage": "complete",
    "sessions": [{
      "id": "demo-1", "pid": 4242, "cwd": "/demo", "background": false,
      "activity": "waiting", "liveness": "unknown", "turn": "unknown",
      "freshness": "recent", "activity_since_ms": 1794702374093,
      "last_evidence_at_ms": 1794702374093
    }]
  }]
}
```

## Resource limits and checks

- Live scans examine at most 16,384 directory entries per provider, 512 candidates each for Claude and Pi, and 64 Codex files within four levels of subdirectories. Discovery visits newer date folders first and retains only the top 64 candidate paths as it walks. It prioritizes macOS writers, then modification time. Dropping a candidate makes coverage partial, unless a complete writer sample found it unheld (closed). Older folders beyond the entry limit can be missed. The Codex read budget is 64 MiB per scan. Files beyond the budget can be omitted. Replay is flat, capped at 16,384 entries and 512 rows per provider.
- Live Codex reads parse up to 1 MiB in full on cold start. For larger files they read the first session metadata line and the last 512 KiB, skipping the leading fragment of a split line. When that tail shows no turn starting or ending (one turn wrote more than 512 KiB), they read the last 2 MiB, then 8 MiB, before giving up; later reads only parse what was appended. This preserves rows even for files larger than the 64 MiB scan budget. A tail that still leaves the turn unknown yields `partial` coverage (and exit 1 from `ls`). Only visible lifecycle evidence is available. An unseen start or outer turn can leave the turn unknown or make a nested terminal event ambiguous. Replay reads the whole file.
- Claude files are capped at 64 KiB and Codex lines at 4 MiB. Malformed complete records and oversized lines encountered during parsing exclude that file. A final JSON value cut off mid-write keeps the last complete evidence with partial coverage. The next append retries from that line without retaining its bytes. IDs and working directories are limited to 256 and 4,096 bytes. The live Codex cache retains metadata, up to 32 concurrent turn IDs per rollout and offsets. Named starts are idempotent and terminal events match by turn ID. Legacy events without IDs use a separate nesting counter. On Unix, appends to the same file on a complete newline boundary can resume from the previous offset. A change of file identity, shrink or same-size rewrite triggers a fresh parse. To catch truncate-and-regrow between scans, the observer also verifies a process-keyed fingerprint of the first and last 128 bytes of the old extent. It retains no source bytes. Rewrites preserving both windows can escape this check. Appends over 4 MiB use the same bounded sampling strategy as cold starts.
- Native notifications coalesce over 200 ms with a bounded queue of 32 pending paths. Overflow triggers reconciliation. On macOS, live watch also registers process exits with a single blocking kqueue. An exit wakes discovery immediately. The normal PID and start-time checks still apply. If registration is unavailable, health checks continue. The observer checks active Claude and Pi processes, open Codex rollout writers, cached rollout metadata and root availability about every five seconds and reconciles directories every minute. Known Codex appends stay incremental even when the archive exceeds a scan limit. Discovery gaps retry on reconciliation or changes outside the known file set. The metadata check catches delayed notifications for files held open across writes. If native registration fails, watch uses five-second scans. Explicit replay may reread entire files on a change.
- The macOS writer check samples at most 8,192 current-user PIDs, 2,048 descriptors per Codex process and 8,192 descriptors total. Full discovery checks for old live writers. Only identities matching selected files survive discovery. The observer reuses one sample across ordinary append notifications between health checks and skips closed turns during those checks. A budget limit discards the sample. The observer reads neither process arguments nor the paths of unrelated descriptors.
- Use synthetic inputs for testing. On macOS the optional [soak check](../scripts/check-watch.py) creates a temporary home and a short-lived test process. It measures cold listing, resident memory, cumulative CPU time and file descriptors through 100 batches of 101 writes each. It checks an 80 MiB rollout, atomic rotation, split writes, a 48-hour-old writer, Claude and Codex process exit, file removal and closing the NDJSON reader. The optional extended run keeps one watch process running through mostly idle intervals, checks stream sequence numbers and makes a synthetic write about every 30 seconds. It never requests a power assertion. Inspect the samples for growth after warm-up. A restricted `leaks` run has limited visibility.

```sh
cargo fmt --all --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --release --locked
python3 scripts/check-watch.py --batches 100 --leaks
# Optionally add --baseline /path/to/previous/ohmai for a comparison
python3 scripts/check-usage.py
# Exercise the bundled Pi extension with synthetic events using Node 24
python3 scripts/check-pi.py
# Test both wait flags and server reconnection using a disposable Codex server
uv run --offline scripts/probe-codex.py --server-only
# Optional eight-hour run
python3 -u scripts/check-watch.py --batches 100 --soak-seconds 28800 --leaks
```

## Beta evaluation

For typical local workloads, aim for steady RSS below 15 MiB, idle CPU below 0.1%, median listing below 100 ms and typical native updates within 500 ms. The five-second tick targets missed writes to cached files. New files can require a full reconciliation. These are measurement targets, not timing guarantees. The soak measures the CLI process alone and uses synthetic data. For a 24-hour run pass `--soak-seconds 86400`. Check the final samples, leak checker visibility and clean shutdown before drawing conclusions.

During daily use, compare agent state with the table, especially after a resume, an approval, sleep and wake, or an agent crash. Record the CLI and agent versions, transitions and timing. Avoid collecting raw transcripts, prompt text, or unredacted project paths. Desktop Codex wait coverage, sustained resource use and everyday accuracy still need validation. Keep the Swift app independently buildable during [integration evaluation](cli.md#evaluate-mac-integration).
