# Building from source

## Rust CLI

Use stable Rust with edition 2024 support, rustfmt and Clippy. From the repo root, run `cargo run --locked -- --help` and `cargo test --workspace --locked`. See [the CLI guide](cli-start.md) for the full checks and implementation assignments. Xcode is unnecessary for the CLI.

## Mac app

Use Xcode 27 and [mise](https://mise.jdx.dev) for the Mac app. The standard Debug build also needs stable Rust.

```sh
mise install          # once: pinned tools from mise.toml
mise run test         # package tests (fast, no Xcode project needed)
cargo fetch --locked  # cache Rust dependencies once for offline builds
mise run build        # Debug with the bundled observer
mise run build-swift  # alternative without Rust
```

`mise tasks` lists the rest.

## Compare the Swift adapters and Rust observer

Plain Xcode builds use Swift alone. The standard Debug task and release script bundle the observer. The following tests the bundled observer against synthetic inputs. The test never launches the menu bar UI or requests power assertions.

```sh
mise run build
app="$PWD/build/Build/Products/Debug/ohmai.app"
OHMAI_TEST_CLI="$app/Contents/MacOS/ohmai-observer" swift test --package-path Packages/OhmaiCore --filter OhmaiObserverTests
```

The bundled Debug app runs the same observer path as Release by default. For Swift alone use `defaults write com.westvold.ohmai.debug disableRustObserver -bool true` and relaunch. Delete that key to restore the observer. The comparison is off by default. To use it during development, quit other Debug copies first. For a disposable session, set up all three provider directories under a single temporary home and use a scratch ledger.

```sh
demo=$(mktemp -d)
mkdir -p "$demo/.claude/sessions" "$demo/.codex/sessions" "$demo/Library/Application Support/ohmai/pi"
OHMAI_CLAUDE_SESSIONS_DIR="$demo/.claude/sessions" \
OHMAI_CODEX_SESSIONS_DIR="$demo/.codex/sessions" \
OHMAI_PI_STATUS_DIR="$demo/Library/Application Support/ohmai/pi" \
OHMAI_USAGE_HOME="$demo" OHMAI_LEDGER_DB="$demo/ledger.sqlite" \
OHMAI_COMPARE_CLI=1 "$app/Contents/MacOS/ohmai"
```

In Console, filter on subsystem `com.westvold.ohmai.debug` and category `observer`. See [diagnostic counts and limitations](cli.md#evaluate-mac-integration). The client rejects mixed scratch roots. With no overrides, launching the comparison build with `OHMAI_COMPARE_CLI=1` selects normal live observation. Leave that variable unset for the integrated path.

## Measure the three observation configurations

Build the comparison app with `mise run build`, quit any other Debug copy, then run the following on macOS.

```sh
python3 scripts/check-observers.py
```

This launches the same Debug menu bar app three times, sequentially. Each trial has a fresh temporary home, synthetic status files and rollouts, isolated preferences, a scratch Swift usage ledger and fake power and lid interfaces. No real sleep or power setting changes are needed. The CLI importer stays disabled. Use `--modes swift both rust` to select the order or a subset and `--idle 5` for a quick smoke test. Each default trial waits two seconds for startup to settle and samples one minute of idle time. For a day of synthetic idle sampling, use `--idle 86400 --modes rust`. It reports combined footprint every minute and does not change system sleep settings.

- `swift` starts the Swift adapters alone.
- `both` runs Swift and the bundled CLI in parallel. Swift drives the menu.
- `rust` uses the release observation path, including per-provider fallback. It also tests long waits, transcript activity, incomplete reports and recovery from a suspended child. A separate temporary Debug copy runs with an observer that immediately exits. The harness checks that Swift's confirmed rows and leases survive the last failed launch.

The harness verifies Claude and Pi state transitions, the menu's rows (a wait past the cap stays listed, an exit shows as ended, observer loss marks rows unconfirmed), two processes sharing a session and project, an old start timestamp simulating PID reuse, quiet status, clean exit, crash, Codex completion and interruption, truncation and same-size replacement. It invokes the wake handler directly, terminates the observer, and requires a fresh child and restored state. It fails on missed transitions and status process exits taking over one second. The benchmark uses aggregate counts, with exact identity checks covered in the Swift suite.

Each trial prints JSON. Startup measures process launch to observation readiness, before first menu interaction. Latencies cover file write through receipt of the corresponding aggregate state, before the comparison log settling delay. The median excludes exits and simulated wake. Darwin process counters cover the app plus its current observer child and exclude synthetic agents. CPU percent uses one core. Active CPU milliseconds cover the Claude and Pi steps before wake replaces the child. Physical footprint and RSS are reported separately because RSS can double count shared pages. Peak footprint is sampled at step boundaries. Wakeup counts distinguish package idle wakeups from interrupt wakeups. Repeat trials before interpreting small differences.

## Signing

To sign with your own Apple team, copy `Config/Local.xcconfig.example` to `Config/Local.xcconfig` and set `OHMAI_TEAM_ID`. The lid helper's caller check is built from that value. So is the app's check of the bundled session observer: a Release build launches `ohmai-observer` only if it carries a valid Apple-issued signature from that team with the identifier `<bundle id>.observer`. An unsigned, ad-hoc signed or mismatched observer is refused and the app uses its Swift adapters.

## README images

`mise run readme-shots` regenerates the images in `docs/images/` from a Debug build. It renders the app against a made-up demo world (fake projects, sessions and usage, in a temp folder), so nothing from your own machine ends up in them. Needs `brew install librsvg`.

## Releases

For universal releases install both Mac targets once with `rustup target add aarch64-apple-darwin x86_64-apple-darwin` and populate the Cargo cache with `cargo fetch --locked`. The release script builds both slices offline. `mise run release-check` signs and verifies the app, observer and lid helper locally. End users need only the app bundle.

`mise run release` archives, signs with Developer ID, notarizes and staples the app, then builds a signed, notarized and stapled disk image (see `scripts/release.sh` and [updates.md](updates.md)). `mise run publish` attaches it to a GitHub release.

## Docs

- [design.md](design.md): scope, architecture, power policy, lid-closed mode, performance budget
- [agent-integrations.md](agent-integrations.md): how each agent's state and usage are read, with verified findings
- [updates.md](updates.md): why there are no in-app updates, and how updating by hand works
