# Signiff

A desktop inbox for reviewing the work of AI coding agents.

An agent finishes a task and publishes a review through MCP: the diff, the task and the reason
behind each change. You read it in Signiff, then merge it, revert it or send it back with comments.
Signiff is made for developers who let agents write the code and still want to read it. The code is
read-only here: you comment and decide, the agent edits.

Free, open source, for Windows, macOS and Linux.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/img/main_dark.png">
  <img alt="A review in Signiff: the task, the reading order and an explained diff" src="docs/assets/img/main_light.png">
</picture>

## Features

- **One inbox** for every agent that supports MCP, with a tray icon and notifications.
- **Explained changes:** each change shows what was done and why, in a suggested reading order.
  Changes without an explanation are marked as unexplained.
- **Checked refactoring:** format-only changes, renames and moves are tested against the syntax
  tree (Rust, TypeScript, JavaScript, Python, Go, Java). A claim that does not hold up is flagged.
- **Feedback to the agent:** comment on any change and send the review back.
- **Git actions:** commit, merge, rebase, discard and revert from the same window, with undo.
- **Many sources:** local branches, worktrees, commit ranges, uncommitted changes and GitHub pull
  requests.
- **Local by default:** reviews are stored on your computer, and Signiff sends your code to no AI.

## Install

Download a package from the [latest release](https://github.com/Mansiper/Signiff/releases/latest):

| Platform | Package |
| --- | --- |
| Windows | `.exe` (installs for your user, no admin rights) or `.msi` |
| macOS | `.dmg` (Apple silicon and Intel) |
| Linux | `.AppImage`, `.deb` or `.rpm` |

The packages have no Apple or Windows certificate, so the first start is blocked:

- **Windows:** in the SmartScreen box, choose *More info → Run anyway*.
- **macOS:** if it says the app is damaged, run
  `xattr -dr com.apple.quarantine /Applications/Signiff.app`.

Signiff checks for updates at start and once a day, downloads them in the background and installs
them when you quit. **Check for updates** in Settings or the tray menu checks right away.

## Getting started

1. Open Signiff. The setup wizard connects your agent (Claude Code, Codex CLI, Cursor or any other
   MCP client) to `signiff-mcp`, which is installed with the app.
2. Let the wizard add a short note to the agent's instruction file, so that it publishes its work.
   You see the change before it is written.
3. Optional: connect GitHub to review pull requests (`gh auth login`, or a personal access token).

The agent does not need the app to be running: `signiff-mcp` stores the review and starts Signiff
in the tray (or waits, per setting).

## Using it

- **Reading a review:** *Full* shows every step one after another, *By steps* one step at a time.
  The left list follows the agent's reading order or the directory tree. Every hunk has its own
  **Comment** and **Viewed**.
- **Filters:** Significant, Refactor and Unexplained hide a kind of change; Alt+click shows only
  that kind.
- **More context:** *Show N more lines* reveals the unchanged lines around a change, and *Show whole
  file* shows the entire file.
- **Actions:** *Send back to agent*, *Mark reviewed* and *Commit* / *Merge* are in the header; the
  rest are under **⋯**.
- **Archive:** finished reviews can be searched, and deleted for good.
- **Settings:** theme, split or unified diffs, code font, notifications, autostart, how long reviews
  are kept and how your comments reach the agent.

### Hotkeys

| Keys | Action |
| --- | --- |
| `j` / `k` | Next / previous significant change |
| `n`, `Alt+←` / `Alt+→` | Next step, previous / next step |
| `v` | Mark as viewed |
| `r` | Mark the review reviewed |
| `f` | Full screen |
| `t`, `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next tab, next / previous tab |
| `Ctrl+W` | Close the tab (marks it reviewed) |
| `Ctrl` `+` / `−` / `0` | Code font size |
| `Ctrl+S` | Save settings |
| `Esc` | Close the current view or menu |

## Reviews from another computer

By default `signiff-mcp` only talks to agents on the same machine. To accept reviews from other
machines, run this on your computer and forward the port:

```sh
signiff-mcp --listen 0.0.0.0:7777
```

Point the agent's MCP client at `http://<host>:7777/` with the header
`Authorization: Bearer <token>`. The token is in the `remote-token` file in the data directory, or
set your own in `SIGNIFF_REMOTE_TOKEN` (at least 16 characters).

The traffic is **not encrypted**: put a TLS reverse proxy or tunnel in front of a public port.
Remote agents can only publish pull requests of repositories you have already cloned, named as
`owner/name`.

## Build from source

You need Rust (stable), Node 22 and the
[Tauri prerequisites](https://tauri.app/start/prerequisites/).

```sh
cargo test --workspace
cd app
npm ci
npm test && npm run check
npm run tauri build -- --debug --no-bundle
```

## Support

Bugs and ideas: [GitHub issues](https://github.com/Mansiper/Signiff/issues).
If Signiff saves you time, you can [buy me a coffee](https://buymeacoffee.com/mansiper).

## License

[MIT](LICENSE)
