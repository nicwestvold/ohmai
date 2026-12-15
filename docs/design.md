# ohmai: design

ohmai ("oh my ai") is a macOS menu bar app that:
1. **Shows your AI coding agents at a glance**: which Claude Code, Codex and pi sessions are working or waiting on you.
2. **Tracks token usage and estimated cost**, this month against last month (plan-limit position later).
3. **Optionally prevents idle sleep while an agent works** (Settings → Advanced), within a power policy you control, plus an opt-in lid-closed mode.

**Positioning (decided 2026-11-14):** the product is the dashboard. Idle-sleep prevention and lid-closed mode are real, documented and safe, but secondary: they live under Settings → Advanced with factual wording, and the dropdown never talks about power. Public descriptions don't mention keeping the Mac awake.

For each agent's hooks and data formats, see [agent-integrations.md](agent-integrations.md).

The bundled [Rust observer](cli.md#evaluate-mac-integration) supplies session metadata. Swift owns app state, power leases and usage totals. Debug builds can compare both observers.

## v1 scope

**In:**
- automatic keep-awake
- opt-in lid-closed mode
- Claude Code, Codex and pi
- monthly usage vs. last month
- the Ω face icon
- launch at login

**Later:**
- plan-limit bars and the Dizzy expression
- metrics window
- notifications, e.g. "agent waiting on you". The agents already notify, so revisit if needed.

## Platform and principles

- **macOS 26+**, built with Xcode 27 / Swift 6 / SwiftUI. Current macOS is 27; supporting one major version back covers everything this app needs.
- **Launch at login:** on by default, via `SMAppService.mainApp`, with a toggle in Settings.
- **Privacy:**
  - ohmai reads agent transcripts, which contain your code and prompts. It extracts **only usage numbers and session metadata** (agent, model, project path, timestamps, token counts) and stores nothing else.
  - It makes **no network calls at all** in v1. Updates are manual (below).
  - Promise this in the README, and keep it true in the code: Swift usage parsing stays in `OhmaiTranscripts`. Session observation exposes only session metadata.
- **Pricing:** a per-model price table bundled with the app and updated with releases. Nothing is fetched.
- **Updates:** no in-app updates, by design. Notarized disk images (`.dmg`) are attached to the repo's GitHub releases and installed by hand. This keeps the privacy promise absolute: **"ohmai makes no network requests."** Details in [updates.md](updates.md).
- **Testing:**
  - The `Policy` and lease logic get pure unit tests.
  - Each adapter is tested against fixture files built from real session files, with message content replaced. When an agent update changes its format, it should show up as a failing test, not as wrong numbers.

## Menu bar UI

The **menu bar icon** must answer "is an agent running?" at a glance, without opening the dropdown. Idle and working must differ in *shape*, not just fill or a subtle tint, and be legible at 16px on light and dark menu bars. Concepts: https://claude.ai/artifact/BoCobNp2RZPWWWiUc8gfnN.

**Chosen: the Ω face.** The ohm sign as a little character, because the app should have personality. Two levels of detail:
- **Menu bar (16px):** four simple states: Asleep (outline, eyes shut), Working (solid, eyes open), Waiting (Working + dot badge), Shades (lid-closed mode).
- **Dropdown header and app icon:** the full set of expressions: Asleep, Focused, Oh! (waiting), Shades (lid-closed), Drowsy (low battery, letting the Mac sleep), Dizzy (rate limit hit), Happy (all agents just finished, shown briefly).

The generic state list below still applies:
- outline: no agents running
- filled: agent(s) busy
- dot badge: an agent is waiting on you (from the session registry, so it stays after the waiting cap releases the lease)
- distinct icon: ohmai is holding the Mac awake (lid-closed mode gets its own variant)

The **dropdown** (built, 2026-11-15) is about agents and usage; it never mentions power:

```
 [Ω]  2 agents working                       ← headline: working / needs you / all quiet
      Claude Code · Codex                    ← which agents
   ● gwt            Codex            needs you · 2m   (amber, hourglass)
   ● ohmai          Claude Code      working · 8m
   ○ notes          Claude Code      done · 20m       (ring: nothing going on)
 ───────────────────────────────────────────────
 November so far
 $6,061 est.               ▂▅▇▅▃▁ · · · ·    ← daily columns over a soft area for last month
 ↑ 23% vs the same days in October
 ● Claude Code              $6,061  2.1× Oct
 ███████████████████████████████████          ← bullet bar: this month (solid) vs last month (light), shared scale
 ● Codex                    208K tokens  new
 ───────────────────────────────────────────────
 ⚙ Settings…                              ⌘,
 ⏻ Quit ohmai                             ⌘Q
```

- **Session rows** (2026-12-14) come from the `SessionRegistry`: what was observed, not what holds a lease. So a wait past the waiting cap stays listed and keeps its badge, and an exit doesn't vanish silently. Rows read "needs you · 2h", "working · 9m", "quiet · 1h" (busy with no sign of work past the quiet limit), "done · 4m" (turn finished), "unconfirmed" (the source was lost or only partly checked) and "exited · 3m" or "ended · 3m". Order: needs you, working, quiet, done, unconfirmed, ended. The agent's dot is solid for an active session and a ring for a done, unconfirmed or ended one (2026-12-15; dimming the row made it hard to read). A session with no terminal of its own (Claude's `claude --bg`) reads "Claude Code · background" on its second line. Ended and unconfirmed rows stay 15 minutes; a done session that ends just leaves. Three or more settled sessions (done, unconfirmed or ended) fold into one row under the active ones (2026-12-15), titled by count ("11 done", "9 done · 2 ended") over their projects, most frequent then most recent first ("grafana ×6, dotfiles, triage, +3"); clicking it lists them as one-line rows, about eight tall before it scrolls, each still clickable. Fewer stay as ordinary rows. At most 10 active rows, then "and N more". Durations past a day read in days ("11d"). In memory only.
- **Registry limits** apply once per snapshot or Swift adapter scan. The registry keeps up to 512 rows, including at most 32 ended sessions. At capacity, it drops temporarily held rows first and prioritizes waits and active work over idle sessions.
- **Clicking a session** (2026-12-14) brings its terminal app forward and closes the menu: the app only, not the tab or pane. ohmai walks up from the session's process to the first ancestor that's a regular app. A session inside tmux runs under the tmux server: ohmai asks that server (the default socket, with the server's own `tmux` binary, or an installed one when an upgrade deleted it) for the pane, switches the most recently used attached client to it with `switch-client -t <pane>` (session, window and pane, un-zoomed), then activates the app that client runs in. With no client attached, the click just beeps. A server on another socket gets the app only. ohmai asks tmux for pids, pane ids and client terminals, never pane contents or titles, and gives each command a second before ending it. Rex runs its shells under a background "Rex Server", which stands for the Rex app. With Rex's Remote Control on (Rex Settings → General), ohmai also finds the block whose terminal started the session (`rex block call process`, its `child` pid) and has the app go to it (`session.select` on the app's client, then `rex focus`). With it off, Rex refuses and just comes forward. ohmai runs the server's own `rex` binary with `--autostart=false`, reads only ids and pids from its replies, and refuses ids that could read as options. Each `rex` call is a process, about 75 ms, so a click checks the block it last found that session in with one call, and otherwise lists and checks every block in parallel (at most 128); the app's client is looked up alongside. Measured on 4 blocks: about 290 ms the first time, 95 ms after (it was 690 ms), plus about 150 ms to switch. Nothing runs until a click, the remembered blocks (at most 64) are only guesses that are always checked, and they're gone when ohmai quits. Codex rows (2026-12-15) record no terminal process: the app-server writes every rollout, and it reports no clients. So a click looks for the terminal `codex` process (yours, with a controlling terminal) showing the thread: one started as `codex resume <id>` with the row's id, or else the only one whose current folder is the row's project. Two or more in that folder, or none, is a beep, never a guess. Then the same tmux and Rex steps apply. Measured: about 1 ms. Ended and background rows aren't clickable. It reads only process ids, parents, short command names and owners; for terminal `codex` processes also their current folder and up to 16 arguments, of which it keeps only a UUID that follows `resume`. The rest of the command line and the environment are never kept, logged or shown. Selecting the exact Ghostty tab (its AppleScript `focus`) isn't done.
- **Sessions** lead with the project; the agent is the second line. Each agent has a fixed categorical color (Claude blue, Codex orange, pi aqua), validated for color-vision deficiency in light and dark, always next to its name. Amber is reserved for "needs you".
- **Month comparison:** the hero figure is month-to-date; the change is against the same days of last month, which is fairer than against the whole month. It's hidden while history is partial. Bars put both months on one scale, so they stay informative past 100%. Hover a bar or a sparkline column for the numbers; hover "est." for the explanation.
- **Settings** is a sidebar window (General · Agents · Advanced) that's freed when closed. General: the app, launch at login, footprint, uninstall. Agents: what's watched, and the pi extension. Advanced: idle sleep, session timeouts, lid closed.

## Keep-awake mode

**Automatic only** (default on, toggled in Settings → Advanced as "Prevent idle sleep while an agent is working"): ohmai holds an idle-sleep assertion while any agent session holds a lease, and releases it once none do. There is deliberately no manual "keep awake now" override; `caffeinate` already does that.

## Domain terms

| Term | Meaning |
|---|---|
| **Agent** | A supported tool: `claude`, `codex`, `pi` |
| **Session** | One running agent instance, identified by agent, session id and pid |
| **Activity** | A session's state: `busy`, `waiting` (on the user), `idle`, `gone` |
| **Lease** | A time-boxed claim to stay awake, renewed by signals from a busy or waiting session. It expires if the signals stop. |
| **Session registry** | What each session was last seen doing, for display: working, waiting, done, quiet, unconfirmed or ended. Bounded, in memory, and never decides power. |
| **Policy** | A pure function from (leases, power state, prefs) to a decision |
| **Assertion** | The OS-level effect: an IOKit power assertion, or lid-closed mode |
| **Ledger** | Local SQLite store of usage records and limit snapshots |
| **Adapter** | Per-agent code that turns hooks and files into Activity events and Ledger records |

## Architecture

```
 Claude status files ─┐
 Codex rollout files ─┼─► Adapters ─┬─► SessionRegistry ─► Session display
 pi status files ─────┘             └─► LeaseBook ─► Policy ─┬─► AssertionManager
                                                             └─► LidSession (XPC)
 Transcripts ─► UsageImporter ─► Ledger (SQLite) ─► Usage display
```

**Parts:**
- **App:** SwiftUI `MenuBarExtra`, `LSUIElement` (menu bar only, no Dock icon), macOS 26+.
- **Ingest:** Claude and pi use per-process status files. Codex uses rollout events. The app uses a bundled [Rust observer](cli.md#evaluate-mac-integration) for session discovery. Swift maps validated snapshots into `LeaseBook` and owns all policy, assertion and usage decisions. Swift adapters can independently take over individual providers.
- **Watchers:** FSEvents over the transcript and rollout directories. Imports are incremental: store a byte offset per file and never re-read from the start.
- **Distribution:** built for personal use first, possibly open-sourced later. It can't use the App Store sandbox, because it reads `~/.claude`, `~/.codex` and `~/.pi`.
  - **Signing:** the user's existing paid Developer ID account. Register app IDs for the app and the lid helper, and sign with Developer ID Application + notarization from day one, so builds behave like release builds (helper approval, Gatekeeper).
  - **Releases:** a signed and notarized DMG on GitHub Releases. A Homebrew cask can point at the same artifacts.
  - **If open-sourced:** People building from source sign with their own team ID, so the helper's code-signing requirement must take the team ID from build settings, not hard-code it.

## Activity and leases

- Swift keeps source evidence separate from full process rechecks. Only partial or unavailable reports trigger independent Swift observation for that provider. Expired signals release the lease. Three unexpected child failures in two minutes select Swift for the rest of this launch. Missing sessions release immediately. A failed stream clears existing claims before retrying.
- `busy` and `waiting` grant or renew a lease. `idle` and `gone` release it. A `gone` event can say why (exited, quiet, finished, unrecognized status). Leases ignore the reason. The menu shows “unconfirmed” when a running process's status file exists but can't be read (a removed file is a shutdown: pi deletes its file just before exiting) or a Codex rollout loses its turn history. Codex needs a completion or interruption event to show “done”. Codex keeps a loaded conversation's rollout open for writing, so a finished turn whose rollout a `codex` process still holds is a session waiting for its next prompt: it shows as done for as long as it stays open, however old. When a complete writer check finds no holder, the session was closed: it leaves the menu (or shows as ended if it closed mid-turn). Without a complete check, a finished turn shows only for a session this run saw working, until the quiet limit. Threads Codex runs for another thread (auto-review, marked by `parent_thread_id`) are never sessions. When a Claude or pi process starts another conversation (`/clear`, `/resume`, `/new`), its old row is replaced rather than shown as exited; see [session identity](agent-integrations.md#session-identity-across-resume-clear-and-fork-2026-12-14). A status record must name the pid its file is named for, or it's ignored, as the Rust observer does. If the status directory can't be listed, every session is released and shown unconfirmed, never exited.
- **A lease expires** if any of these happen:
  - no signal for N minutes (default 10)
  - the pid is dead
  - the pid's start time no longer matches (pid reused)
- Expiry covers crashes, `kill -9` and Claude's missing Esc hook.
- **Quiet limit (busy):** a busy status alone isn't trusted forever. If a busy session writes nothing (no transcript or subagent transcript, no status change) for 1 hour (configurable), its adapter releases it, which covers an agent stuck on `busy`. It comes back when anything is written again. Only modification times are read. Hooks wouldn't help: a single long tool call is silent to hooks too.
- **Waiting is not the same as busy.** A session waiting on you (an approval or question) holds a *capped* lease: it keeps the Mac awake for up to 1 hour (configurable) after waiting starts, then releases even if the session is still alive. Busy leases have no cap, only signal-based expiry. A waiting lease never keeps a closed lid awake.

## Power policy

```swift
func decide(leases: [Lease], power: PowerState, prefs: Prefs, now: Date) -> Decision
// Decision: .allowSleep(reason) | .stayAwake(reason) | .stayAwakeLidClosed(reason)
```

**Inputs:**
- `IOPSCopyPowerSourcesInfo` for AC vs. battery and charge percentage. `IOPSNotificationCreateRunLoopSource` notifies on changes.
- `ProcessInfo.isLowPowerModeEnabled`, `thermalState`
- Whether the lid is closed and whether an external display is attached

**Rules, in order** (all thresholds configurable):

| # | Condition | Decision |
|---|---|---|
| 1 | No active leases, or keep-awake turned off | Allow sleep |
| 2 | Thermal state `.serious` or worse | Allow sleep + notify |
| 3 | On battery and (< battery floor (default 50%) or Low Power Mode) | Allow sleep + notify "agent still running" |
| 4 | Lid-closed mode enabled and its own conditions met (below) | Stay awake, lid closed |
| 5 | Otherwise | Stay awake (idle-sleep assertion) |

The policy is pure and fully unit-tested. `now` is an input, not a clock read, so lease expiry (signal timeout, waiting cap) is decided inside the policy and a caller can't forget to drop expired leases.

**Edge cases:**
- Battery floors are "below" in the strict sense: exactly at the floor counts as OK, for both the general floor and the lid-closed floor.
- An unreadable charge, or an unknown power source, counts as below the floor. When in doubt, release.
- A thermal state macOS adds in the future is treated as `.critical`.

The menu bar always shows the current decision and its reason, e.g. "Awake: 2 agents · on AC".

**Idle-sleep assertion:** `IOPMAssertionCreateWithName(kIOPMAssertionTypePreventUserIdleSystemSleep, …)` with the reason `"ohmai: <n> agent session(s) active"`. Optionally, `PreventUserIdleDisplaySleep` keeps the screen on too.

## Lid-closed mode (v1, opt-in)

Power assertions don't stop the sleep that happens when you close the lid (unless the Mac is in clamshell mode: on AC with an external display). Lid-closed mode uses `pmset -a disablesleep 1`, which needs root, so it requires a **privileged helper**.

### Opt-in UX

- Off by default. You enable it in Settings, behind an explanation of the risks (heat, battery).
- Enabling it registers the helper with `SMAppService.daemon(plistName:)`. macOS then asks you to approve it in System Settings → Login Items. ohmai shows the helper's status and links to that pane.
- The menu bar shows a distinct icon while lid-closed mode is engaged.
- Disabling it unregisters the helper.

### Helper (`ohmai-lidhelper`, root, launchd daemon)

**Keep it minimal.** It is root code, so its job is deliberately small. The XPC interface:

```swift
@objc protocol LidHelperProtocol {
    func engage(leaseSeconds: Int, batteryFloorPercent: Int, reply: @escaping (Bool, String?) -> Void)  // disablesleep 1
    func renew(leaseSeconds: Int, batteryFloorPercent: Int, reply: @escaping (Bool) -> Void)
    func release(reply: @escaping (Bool) -> Void)                                                       // disablesleep 0
    func status(reply: @escaping (_ engaged: Bool, _ expiresAt: Date?) -> Void)
    func version(reply: @escaping (String) -> Void)  // CFBundleVersion, to spot a stale helper after an update
}
```

- **The helper clamps its inputs:** leases to 1–300s, and the battery floor to 10–100%. A buggy app can't ask for a day-long lease or a 0% floor.
- Engaging while engaged renews. `renew` never engages.
- The app passes the lid-closed floor from Settings, so the helper and the policy agree on it.

**Caller check:** the helper accepts connections only from ohmai, matched by code-signing requirement (team ID + bundle ID), using `NSXPCConnection.setCodeSigningRequirement`. The app checks the helper the same way.
- The team ID comes from the helper's embedded Info.plist (`OHMAI_TEAM_ID`). If it's missing or malformed, the helper resets sleep and exits: it fails closed.
- **After an update**, the binary on disk is a newer build than the running helper. The helper notices on the next request, resets sleep and exits so launchd starts the new one. It checks on requests, not on connect, because XPC only delivers requests from callers that passed the signature check, so no other process can make it restart.

**It only ever runs** `pmset -a disablesleep 0|1`. It takes no arbitrary commands.

### Safety: dead-man switch

The helper, not the app, guarantees the setting is turned back off:

- **Lease:** the app renews every 30s with a 90s lease. If the lease expires (app crashed, hung or quit), the helper sets `disablesleep 0` itself.
- **Startup reset:** on launch the helper always sets `disablesleep 0`, in case a crash or reboot left it on.
  - The launchd plist has `RunAtLoad` (so the reset runs at boot even if ohmai never opens) and `KeepAlive` on unsuccessful exit (so a crash respawns it, and the reset runs again).
- **Signals:** on `SIGTERM` (unregister, shutdown, logout) the helper sets `disablesleep 0` before exiting.
- **Failed reset:** if `pmset` fails while turning sleep back on, the helper retries every 5s until it succeeds.
- **Battery and thermal:** the helper checks these itself and releases if:
  - it's on battery below the lid-closed floor (default 30%), or
  - thermal state is `.serious` or worse.
- **Lid-closed sessions pause idle sleep only while agents are busy.** When the last lease ends, release happens immediately, so a closed laptop goes to sleep as normal.
- **Ticking:** the helper checks expiry and guards every 5s, only while engaged (or while a reset is pending). When idle it runs no timers.
- The menu bar shows Shades only once the helper has actually engaged, not merely when the policy wants it to.

### Testing lid-closed mode by hand

Unit tests fake `pmset` and never change real power state. To try the real helper:

1. Before you start, check the state, and keep the restore command ready:
   ```sh
   pmset -g | grep -i sleepdisabled      # expect absent or 0
   sudo pmset -a disablesleep 0          # restore, if anything goes wrong
   ```
2. Build, and launch ohmai from `build/Build/Products/Debug`. Enable lid-closed mode in Settings and approve the helper in System Settings → Login Items.
3. Check the helper: `sudo launchctl print system/com.westvold.ohmai.lidhelper`, and its log: `/usr/bin/log show --last 10m --predicate 'subsystem == "com.westvold.ohmai.lidhelper"'`. Use the full path: in zsh, plain `log` is a shell builtin. Each engage and release is logged, with the reason for the release.
4. Dead-man check: with it engaged, `kill -9` the ohmai app (`pkill -9 -x ohmai`). `SleepDisabled` must return to 0 within about 95s of the app's last renewal (90s lease, plus up to one 5s tick).

**Verified 2026-11-14** (Debug build, Apple Development signing): helper approved, startup reset logged, engaged with a busy Claude session on AC, and after `kill -9` of the app the helper released on its own.

### Lid-closed conditions (policy rule 4)

All of the following must hold:
- Lid-closed mode is enabled and the helper is approved
- At least one `busy` lease. A lease that is only `waiting` never keeps a closed lid awake.
- On AC, or on battery at or above the lid-closed floor
- Thermal state is nominal or fair

## Usage and metrics

- **Ledger tables:**
  - `usage_records`: agent, session, model, provider, timestamp, input / output / cache-read / cache-write / reasoning tokens, cost (estimated or real)
  - `limit_snapshots`: agent, window (5h / 7d), used %, resets_at, observed_at
- **Sources:**
  - Claude: transcripts + statusline tee
  - Codex: rollout `token_count`
  - pi: session `usage`, plus forwarded headers if that turns out to work
- **Headline number:** tokens this month per agent, compared with the same days of last month (see Menu bar UI).
  - **All token types count**, cache reads included: they're real usage, just billed at a different rate. Raw token totals are dominated by cache reads, though, so the month-over-month comparison uses **estimated API-equivalent cost**, which weights each token type by its price. Each row shows tokens and estimated $; the ▲/▼ is computed on cost.
  - **Pricing table:** a bundled, versioned per-model price list (input, output, cache write, cache read). pi already records `cost` per message; use it directly. For Claude and Codex subscriptions this is "what it would have cost on the API", not a bill, and the UI labels it as an estimate.
- **History:** Claude Code deletes transcripts after 30 days by default (`cleanupPeriodDays`). The Ledger must keep its own copy so last month's numbers survive. On first run, import everything still on disk; for the first month the comparison may be partial, and the UI says so.
- **Plan-limit bars** (5h / weekly) are captured in the Ledger, but they appear in the dropdown only as a later option.
- **Dropdown (built, step 5):** one row per agent plus a total: `this month / last month total` and a ▲/▼ change against the **same days** of last month. A bar under each row fills with this month so far, ends at last month's total, and a tick marks the same day last month. Hovering shows tokens, the same-days figures and the estimate note. The change is hidden (shown as "—") while history is partial.
- **OpenAI prices** (2026-12-14) come from OpenAI's Standard tier: cached input is the cache-read rate, and every cache-write rate is listed explicitly instead of Anthropic's 1.25×/2× defaults. A `longContext` tier prices a whole request at higher rates once its input (uncached, cached and cache writes) exceeds 272K tokens, so the tier is decided per response, never on a sum: the CLI prices each response, and the app's ledger groups responses over and under their model's threshold apart before summing. Dated snapshots (`-2026-12-11`) map to the base model.
- **Unpriced models** (no entry in `prices.json`) never count as $0: that agent's row compares on tokens, and the total stays on cost but shows `+` as a lower bound. Prices are added only from a real source.
- **No published price** (`noPublishedPrice` in `prices.json`, e.g. Codex's `codex-auto-review`, which OpenAI doesn't list) is a deliberate exception: it counts as $0, so the Codex row stays in dollars, and its tokens are called out in the agent's hover and in `ohmai usage`. Use it only for a model whose provider publishes no price at all, never to fill in a price nobody has looked up.
- **Claude Code writes 1-hour cache entries** (`cache_creation.ephemeral_1h_input_tokens`), billed at 2× input, not 1.25×. The parser keeps the split.
- **Import performance (measured 2026-11-14, 3.5 GB / 1,189 files):** first import 27 s at background priority, 72 MB peak footprint; incremental imports ~0.1 s; ledger 20 MB. Reads drain an autorelease pool per 4 MB chunk (without it the peak was 4.9 GB). After each import, SQLite's page cache and the malloc zones are released: the running app holds ~29 MB, within budget, while live imports run every 10 s during active sessions. Re-run with `OHMAI_BENCH_DB=… swift test -c release --filter RealImportBenchmark`.
- **Metrics window (later):**
  - tokens per day per agent
  - input / output / cache split
  - top projects
  - per-model breakdown (especially for pi, which spans several providers)

## Installing the integrations

ohmai's Settings → Integrations page installs and checks each one:

| Agent | Installs | Notes |
|---|---|---|
| Claude Code | Nothing required (watches `~/.claude/sessions/`). No hooks plugin in v1: the sessions file, pid liveness and the quiet limit cover what hooks would. Statusline wrapper (later, for limits) that chains the existing command | Never overwrite the user's statusline; wrap it |
| Codex | Nothing required (watches rollouts). Optional `~/.codex/hooks.json` for approval-waiting | Hooks must be approved once in Codex; unapproved hooks fail silently, so Settings shows whether hook events have actually arrived |
| pi | `~/.pi/agent/extensions/ohmai.ts`, written only when you click Install in Settings → Agents. Update and Remove are there too; ohmai never overwrites or removes a file that isn't its own. | pi loads it on next start or `/reload` |

## Performance budget

ohmai runs all day in the background, so it must cost nothing when idle and stay small when busy. The energy cost of *keeping the Mac awake* is the point of the app, and the power policy bounds it. This budget covers ohmai's own overhead.

| | Budget |
|---|---|
| Idle (no leases) | Target near-zero CPU. Build 13 adds a 15-second stream watchdog and the observer’s five-second health checks and minute reconciliation. No lease timer while idle. Measure both processes together. |
| Leases held | One lease timer for the earliest expiry with 2s tolerance, in addition to stream health checks. |
| Agent sessions active | Full process rechecks use the existing minute reconciliation. Kqueue reports process exit. A fallback Swift adapter may run one 30-second renewal timer while tracking active sessions. |
| Memory | Physical footprint under 30 MB at steady state (step 1 measured 17 MB). |
| Dropdown | Live-updating views (e.g. "busy 4m") only update while the dropdown is open. Usage totals are cached, not queried on each render. |

**Rules for later steps:**
- **File watching:** FSEvents with a few seconds of latency to coalesce bursts. Agents append to transcripts many times a second during a busy session; handle a batch, not every write. The session observer periodically reconciles missed events.
- **Imports:** incremental from a stored byte offset, streaming line by line, never reading a whole file into memory. Decode only the usage fields. Run at `.utility` QoS, or `.background` for the first-run import of history, off the main actor.
- **First-run import:** resumable (offsets are committed as it goes), so quitting or crashing midway doesn't start over.
- **Pid liveness checks** use process exit notifications backed by observer health checks.
- **Lid helper renewals** (every 30s) run only while lid-closed mode is engaged.
- **Ledger:** aggregates are recomputed after an import batch and cached for the UI.
- **Check it:** `top -pid <pid> -stats pid,cpu,mem,idlew,power` over a few minutes, idle and with an agent busy. A regression against this table is a bug.

## Build order

1. Menu bar shell, `PowerMonitor`, `AssertionManager`, `Policy` (with tests)
2. Lid-closed mode: helper, XPC, dead-man switch, opt-in UX in Settings
3. Claude adapter (sessions file + liveness + quiet limit), so keep-awake works end to end. No hooks plugin in v1: hooks are blind during a long tool call, the same as transcripts, and a plugin plus a localhost listener adds setup and a local attack surface for no extra coverage.
4. Codex adapter (rollout watcher), pi adapter (extension)
5. Ledger + incremental import, month-to-date vs. last month in the dropdown
6. Launch at login, release pipeline (sign, notarize, publish to GitHub Releases). Done 2026-11-14.
7. Later: statusline tee for limits + Dizzy, metrics window, notifications
