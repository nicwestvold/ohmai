# Install, update and uninstall

## Install

ohmai needs macOS 26 or later.

1. Download the disk image (`.dmg`) from the [latest release](https://github.com/nicwestvold/ohmai/releases/latest). It's signed and notarized.
2. Open it and drag ohmai to Applications.
3. Open ohmai. It lives in the menu bar (there's no Dock icon) and opens at login by default (Settings → General).

## Agents

| Agent | Setup | How ohmai knows what it's doing |
|---|---|---|
| Claude Code | Nothing | `~/.claude/sessions/` status files, process checks, transcript timestamps |
| Codex | Nothing | Turn start/end markers in `~/.codex/sessions/` rollout files |
| pi | Settings → Agents → **Install Extension** | A small extension that writes pi's state to a status file |

Claude's and Codex's files are undocumented formats, so an agent update can change them. ohmai parses them defensively: anything it doesn't recognize is ignored, never treated as "busy". The details are in [agent-integrations.md](agent-integrations.md).

## Privacy

- **ohmai makes no network requests.** None: no analytics, no crash reporting, no update checks, no price lookups.
- It reads agent transcripts **only for usage numbers and session metadata** (agent, model, project path, timestamps, token counts). It never stores, logs or displays what you or the agents wrote. Swift imports usage into the app’s local ledger. The bundled Rust session observer reads Codex rollouts for turn events and session metadata. It runs as `ohmai-observer` in Activity Monitor and stops when the app quits. It runs without a usage importer or Codex socket connection.
- Before launching the observer, the app checks that its signature comes from the same developer team as the app. Otherwise it uses its built-in Swift adapters.
- For liveness checks the observer looks up process names and start times. It checks writable file descriptors of your own `codex` processes against rollout file identities. It does not read unrelated file contents or process arguments.
- The app keeps usage history in `~/Library/Application Support/ohmai/`.
- Costs are estimates at API list prices, from a price table bundled with the app, not a bill. Models without a known price are counted in tokens, never as $0.

## Troubleshooting session detection

To switch to the built-in Swift adapters, quit ohmai, run `defaults write com.westvold.ohmai disableRustObserver -bool true`, then reopen it. To restore the bundled observer, quit, run `defaults delete com.westvold.ohmai disableRustObserver` and reopen. This setting leaves the signed app intact.

## Update

ohmai doesn't update itself (that would take a network request). To update: quit ohmai, replace `ohmai.app` in `/Applications` with the new one, and open it. Your settings, history and approvals carry over, and the lid helper switches to the new version on its own. More in [updates.md](updates.md).

## Uninstall

**Settings → General → Uninstall…** turns sleep back on, removes the lid helper, the login item and the pi extension, optionally deletes your usage history, and moves ohmai to the Trash.

By hand, if needed:

1. Settings → Advanced → turn off **Keep working with the lid closed** (removes the helper), or turn ohmai's items off in System Settings → General → Login Items & Extensions.
2. `pmset -g | grep -i sleepdisabled` should show 0; if not, `sudo pmset -a disablesleep 0`.
3. Delete `~/Library/Application Support/ohmai`, `~/.pi/agent/extensions/ohmai.ts` (if you installed it) and run `defaults delete com.westvold.ohmai`.
4. Move `ohmai.app` to the Trash.
