<p align="center">
  <img src="docs/images/icon.png" width="128" height="128" alt="ohmai icon">
</p>

<h1 align="center">ohmai</h1>

<p align="center">
  Your AI coding agents and what they cost, at a glance, from the menu bar.<br>
  For Claude Code, Codex and pi.
</p>

<p align="center">
  <a href="https://github.com/nicwestvold/ohmai/releases/latest"><b>Download</b></a> ·
  <a href="docs/install.md">Install guide</a> ·
  macOS 26+
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/menu-dark.png">
    <img src="docs/images/menu-light.png" width="388" alt="The ohmai dropdown: three agents working, one waiting on you, one finished, and this month's estimated cost against last month">
  </picture>
</p>

- **See every agent.** Which sessions are working, which need you, and for how long.
- **Know what you're spending.** Tokens and estimated cost per agent this month, against the same days last month.
- **Nothing leaves your Mac.** ohmai and its bundled session observer make no network requests. They extract usage numbers and session metadata locally. They never store, log or display message content. [How detection works](docs/install.md#privacy)

<p align="center">
  <img src="docs/images/faces.svg" alt="The menu bar face: eyes shut when idle, awake while an agent works, with a dot when one needs you">
</p>

<p align="center"><sub>The name is "oh my ai", with a nod to the ohm (Ω), which is also its face.</sub></p>

## Get started

Download the disk image from [Releases](https://github.com/nicwestvold/ohmai/releases/latest), drag ohmai to Applications, and open it. Claude Code and Codex work with no setup; for pi, install the extension from Settings → Agents.

## CLI beta

[Install the standalone CLI from source](docs/cli-start.md) to list local sessions with `ohmai ls`, follow them with `ohmai watch` and review tokens and estimated cost with [`ohmai usage`](docs/cli-start.md#usage-and-estimated-cost). All three commands support JSON output. The CLI runs in the foreground, independently of the menu bar app.

## Learn more

- [Install, update and uninstall](docs/install.md), plus privacy details and how each agent is read
- [Keeping the Mac awake](docs/keep-awake.md) while agents work (optional, off by default)
- [Building from source](docs/building.md)

## License

MIT. See [LICENSE](LICENSE).
