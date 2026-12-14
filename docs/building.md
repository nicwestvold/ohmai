# Building from source

## Rust CLI

Use stable Rust with edition 2024 support, rustfmt and Clippy. From the repo root, run `cargo run --locked -- --help` and `cargo test --workspace --locked`. See [the CLI guide](cli-start.md) for the full checks and implementation assignments. Xcode is unnecessary for the CLI.

## Mac app

The Mac app builds independently with Xcode 27 and [mise](https://mise.jdx.dev), which installs the pinned tools (XcodeGen, gh):

```sh
mise install          # once: pinned tools from mise.toml
mise run test         # package tests (fast, no Xcode project needed)
mise run build        # generates ohmai.xcodeproj and builds Debug
```

`mise tasks` lists the rest.

## Compare the Swift adapters and Rust observer

Ordinary Debug and Release builds require no Rust installation. With the Rust dependencies already cached, the following builds a separate Debug app and tests its bundled observer against synthetic inputs. The test never launches the menu bar UI or requests power assertions.

```sh
mise run build-observer
app="$PWD/build/observer/Build/Products/Debug/ohmai.app"
OHMAI_TEST_CLI="$app/Contents/MacOS/ohmai-observer" swift test --package-path Packages/OhmaiCore --filter OhmaiObserverTests
```

The comparison is off by default. To use it during development, quit other Debug copies first. For a disposable session, set up all three provider directories under a single temporary home and use a scratch ledger.

```sh
demo=$(mktemp -d)
mkdir -p "$demo/.claude/sessions" "$demo/.codex/sessions" "$demo/Library/Application Support/ohmai/pi"
OHMAI_CLAUDE_SESSIONS_DIR="$demo/.claude/sessions" \
OHMAI_CODEX_SESSIONS_DIR="$demo/.codex/sessions" \
OHMAI_PI_STATUS_DIR="$demo/Library/Application Support/ohmai/pi" \
OHMAI_USAGE_HOME="$demo" OHMAI_LEDGER_DB="$demo/ledger.sqlite" \
OHMAI_COMPARE_CLI=1 "$app/Contents/MacOS/ohmai"
```

In Console, filter on subsystem `com.westvold.ohmai.debug` and category `observer`. See [diagnostic counts and limitations](cli.md#evaluate-mac-integration). The client rejects mixed scratch roots. With no overrides, launching the comparison build with `OHMAI_COMPARE_CLI=1` selects normal live observation. Leave that variable unset to run Swift alone.

## Signing

To sign with your own Apple team, copy `Config/Local.xcconfig.example` to `Config/Local.xcconfig` and set `OHMAI_TEAM_ID`. The lid helper's caller check is built from that value.

## README images

`mise run readme-shots` regenerates the images in `docs/images/` from a Debug build. It renders the app against a made-up demo world (fake projects, sessions and usage, in a temp folder), so nothing from your own machine ends up in them. Needs `brew install librsvg`.

## Releases

`mise run release` archives, signs with Developer ID, notarizes and staples the app, then builds a signed, notarized and stapled disk image (see `scripts/release.sh` and [updates.md](updates.md)). `mise run publish` attaches it to a GitHub release.

## Docs

- [design.md](design.md): scope, architecture, power policy, lid-closed mode, performance budget
- [agent-integrations.md](agent-integrations.md): how each agent's state and usage are read, with verified findings
- [updates.md](updates.md): why there are no in-app updates, and how updating by hand works
