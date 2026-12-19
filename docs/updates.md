# Updates

ohmai has no in-app updates and makes **no network requests at all**. That is a deliberate, settled choice: an updater would mean a network call, a third-party dependency next to a root helper, and a signing key to guard forever.

Releases are notarized disk images (`.dmg`) attached to the repo's GitHub releases (`mise run release`, then `mise run publish`), installed by hand. A Homebrew cask pointing at the same disk images would add updates via `brew` without any network code in ohmai.

## Replacing the app by hand

Verified 2026-11-14, builds 5 → 6 → 7:

- The lid helper's approval **survives** an in-place update (same path, same team and bundle id). So do launch at login and settings.
- The *running* helper process doesn't change by itself: launchd keeps the old binary running. From build 6 on, the helper compares the build number embedded in its file on disk with its own; if the file is newer, it turns sleep back on and exits cleanly, and launchd starts the new binary on ohmai's next request (verified: old helper released 21:58:46, new one started 21:59:09 and engaged 21:59:41). The check runs on requests, which XPC only delivers from callers that passed the code-signing check.
- Builds 1–5 lack that check, so moving off them needs the old helper stopped once (`sudo kill <pid>` or a reboot).
- Pitfall found on the way: two apps with the same bundle id (a Debug build and the installed release) make macOS's background-item record flip between them, so approvals don't stick. Debug builds use `com.westvold.ohmai.debug`, and the release script keeps no loose app copies.

## Version numbers

- `CFBundleShortVersionString` = marketing version (`MARKETING_VERSION`, currently `0.4.1`). While it's 0.x: raise the minor version (0.2.0 → 0.3.0) for a release that adds something a person would notice, and the patch version (0.2.0 → 0.2.1) for a release that only fixes things. Decide it when the release is cut, from what changed since the last one. 0.1.0 covered builds 1–19; 0.2.0 is build 20; 0.3.0 is build 21; 0.4.0 is build 22; 0.4.1 is build 23. The Rust workspace (`ohmai` CLI and observer) carries the same version.
- `CFBundleVersion` = a monotonically increasing build number (`CURRENT_PROJECT_VERSION`). Never reuse or decrease it: the helper's stale-binary check and the release script both rely on it going up.

## Release script

`scripts/release.sh` (`mise run release`; `mise run release-check` stops before uploading to Apple):

1. audit the Rust dependencies (`cargo deny check`, see `deny.toml`): a known vulnerability, a license outside the allow list or a crate from anywhere but crates.io stops the release. Unmaintained and yanked crates only warn. It fetches the RustSec advisory database, so it needs the network, like notarization.
2. build the bundled session observer for Intel and Apple silicon, then archive the app
3. Developer ID sign (app, observer and helper, hardened runtime), verified: team, runtime flag, no `get-task-allow`, helper plist present
4. notarize (`notarytool --keychain-profile ohmai-notary`) + staple + Gatekeeper check. First accepted build: 0.1.0 (1), 2026-11-14.
5. disk image (`.dmg` with an Applications shortcut), itself signed, notarized and stapled (+ SHA-256). Releases were zips up to build 11.

It refuses a dirty tree and a build number not above the latest `build-*` tag. Private candidates can be signed on a feature branch. Before public distribution, verify the app on Intel and Apple silicon, record idle and full-workday resource use, and check real sleep and wake. Merge the reviewed changes into `main` before building and tagging the public release. Always tag the exact commit used for the released image.
