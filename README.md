# Signiff

A desktop app for reviewing what your coding agent changed. The agent publishes a review
(a diff with the task, its reasoning and per-hunk annotations) through an MCP server; the
review shows up as a tab in Signiff, where you read it, merge, revert or send comments back.

It runs on Windows, macOS and Linux (Tauri, Rust, Svelte).

## Using it

- **Reading a review:** the header shows the task, its source and state. *Full* shows every step
  one after another, *By steps* shows one step at a time (Alt+←/→ or **Next step**). The left
  list follows the agent's reading order or the directory tree, with one dot per hunk. Every
  hunk has its own **Comment** and **Viewed**.
- **Filters:** Significant / Refactor / Unexplained hide a kind of hunk; Alt+click shows only
  that kind.
- **More context:** under or above a hunk, *Show N more lines* reveals the unchanged lines around it (read from the reviewed commit); *Show whole file* in the file header shows the entire file, *Show only changes* goes back.
- **Delete:** in the list view a review can be deleted from the database for good (two clicks).
- **Actions:** *Send back to agent*, *Mark reviewed* and *Commit* / *Merge* are in the header;
  the rest (discard, revert, close, undo, history) are under **⋯**.
- **Keys:** `j`/`k` next/previous significant hunk, `n` next step, `t` next tab, `v` viewed, `f` shows the review (all its steps and blocks) on the whole window (`Esc` or Back returns),
  `r` mark reviewed, Alt+Tab / Alt+Shift+Tab (Ctrl+Tab on Windows) next / previous tab, `Ctrl+W` closes the tab (marks it reviewed), `Esc` closes Settings, the revision comparison and menusб `Ctrl+S` saves Settings. Hover a button
  to see its key.
- **Settings** (gear): theme (system, light, dark, high contrast), split or unified diffs, code
  font (name, size, ligatures; Ctrl +/−/0 or Ctrl+wheel change the size), notifications,
  autostart, retention and the feedback channels. **Hotkeys…** lists all keys (Esc goes back).
- **Window:** Signiff reopens where you left it: same position, size and maximized state.
- **About** (the *i* icon): project and support links.

## Install

Download a package from the [releases](https://github.com/Mansiper/Signiff/releases):

| Platform | Package |
| --- | --- |
| Windows | `.msi` or NSIS `.exe` (installs WebView2 if it is missing) |
| macOS | `.dmg` (universal: Apple silicon and Intel) |
| Linux | `.AppImage` or `.deb` |

Builds are signed only when the maintainer has signing certificates; otherwise Windows
SmartScreen and macOS Gatekeeper warn on first start. The app updates itself: it checks at
start and every 24 hours, downloads a newer version in the background and installs it when you
quit. A download arrow in the top bar shows that one is waiting; **Check for updates** (tray menu
and Settings) checks right away. The Windows `.exe` installs per user, so it needs no admin rights.

Then open Signiff; the first-run wizard connects your agent (Claude Code, Cursor, …) to
`signiff-mcp`, which is installed next to the app. An AppImage keeps a copy of `signiff-mcp`
in its data directory (`appimage/`), because the AppImage itself is only mounted while the app
runs.

`signiff-mcp` works without the app and without a desktop session: it stores the review, and
starts the app in the tray (or waits, per setting) so you can see it.

### Reviews from another computer (optional)

By default `signiff-mcp` is local (stdio, no authorization). To accept reviews from other
machines run `signiff-mcp --listen 0.0.0.0:7777` on the reviewer's computer and forward the port.
Every request needs `Authorization: Bearer <token>`: the token is in `remote-token` in the data
directory (created on first start) or set `SIGNIFF_REMOTE_TOKEN` (16+ characters). The traffic is
not encrypted, so put TLS (a reverse proxy or tunnel) in front of a public port. Remote agents can
only use `owner/name` of a repo you have already cloned and `pr` sources (push a branch and open a
pull request); paths, worktrees and local branches are refused, and `ack_feedback` and
`get_review_status` are local only (pass `feedback_ids` to `publish_review` instead). Point the agent's MCP client at
`http://<host>:7777/` with that header.

## Build from source

Needs Rust (stable), Node 22 and the [Tauri prerequisites](https://tauri.app/start/prerequisites/)
(on Linux: WebKitGTK 4.1, `libappindicator3`, `librsvg2`, `patchelf`).

```sh
cargo test --workspace                        # Rust
cd app && npm ci && npm test && npm run check # UI
npm run tauri build -- --debug --no-bundle    # app binary (a plain `cargo build` loads the Vite dev server)
```

Packages, as CI builds them:

```sh
cd app
node scripts/sidecar.mjs                      # builds signiff-mcp into src-tauri/binaries/
npm run tauri build -- --config src-tauri/tauri.sidecar.conf.json
node scripts/smoke.mjs ../target/release/signiff ../target/release/signiff-mcp
```

`smoke.mjs` publishes a review through the real `signiff-mcp`, starts the real app on the same
data directory and passes when the window has drawn that review (use `xvfb-run` on a Linux
machine without a display).

## Landing page

The landing page lives in `docs/` (static, no build step; open `docs/index.html`). Its main
screenshots are `docs/assets/img/main_light.png` and `main_dark.png`. GitHub Pages serves it at
`https://mansiper.github.io/Signiff/` (deployed by `pages.yml` when `docs/` changes on `master`).

## Releasing (maintainer)

1. Once: `npm run tauri signer generate -- -w ~/.tauri/signiff.key`. Put the **public** key into
   `app/src-tauri/tauri.updater.conf.json`; add the private key as the secrets
   `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
2. Optional signing secrets are listed at the top of `.github/workflows/release.yml`.
3. Set the same version in `Cargo.toml`, `app/package.json` and `tauri.conf.json`, then push a
   tag `vX.Y.Z`. The workflow creates a **draft** release with the installers and `latest.json`;
   publish it by hand. Publishing triggers `.github/workflows/pages.yml`, which deploys `docs/`
   with the release's `latest.json`, so the app finds it at
   `https://mansiper.github.io/Signiff/latest.json`.
   Once: set *Settings → Pages → Source* to *GitHub Actions*, and in *Settings → Environments →
   github-pages* allow tags `v*` to deploy (a release runs from its tag).

`latest.json` (made by the release workflow; the installers stay on the release, a copy of this
file is on Pages):

```json
{
  "version": "0.2.0",
  "notes": "What changed",
  "pub_date": "2026-12-20T12:00:00Z",
  "platforms": {
    "windows-x86_64": {
      "signature": "<contents of the .sig file>",
      "url": "https://github.com/Mansiper/Signiff/releases/download/v0.2.0/Signiff_0.2.0_x64-setup.exe"
    },
    "darwin-aarch64": { "signature": "…", "url": "…/Signiff_aarch64.app.tar.gz" },
    "darwin-x86_64": { "signature": "…", "url": "…/Signiff_x64.app.tar.gz" },
    "linux-x86_64": { "signature": "…", "url": "…/Signiff_0.2.0_amd64.AppImage" }
  }
}
```

`.github/workflows/ci.yml` runs tests, builds unsigned packages for the three platforms (kept as
workflow artifacts) and smoke-tests each. It does not start on its own: run it from *Actions → CI →
Run workflow*, or with `gh workflow run ci.yml --ref <branch>`.

## Support

Signiff is free. If it saves you time, you can [buy me a coffee](https://buymeacoffee.com/mansiper).
Bugs and ideas: [GitHub issues](https://github.com/Mansiper/Signiff/issues).

## License

MIT
