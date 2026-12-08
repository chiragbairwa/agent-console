# Ayojak native v1.0.0

Agent Console is now **Ayojak** (Hindi: planner, organiser). This is the first 1.0 release of the Rust app. It also holds the native work that was planned as v0.4.0, which was not released.

## The rename

- The app, the window, the tray and the app-menu entry show the name **Ayojak**.
- The command is `ayojak`. The desktop executable is `ayojak-desktop`.
- The Debian package is `ayojak`. It declares `Provides`, `Conflicts` and `Replaces: agent-console`, so `sudo apt install ./ayojak_1.0.0_amd64.deb` removes the old package in the same step.
- The MCP server is named `ayojak`. The tools are `mcp__ayojak__*`. A running session gets the new name at its next start or resume.
- The release files are `ayojak_<version>_<arch>.deb`, `Ayojak-<version>-<arch>.AppImage`, `Ayojak-<version>-darwin-arm64.dmg` and `Ayojak-<version>-windows-x64.msi`.

## Your workers, sessions and settings stay

- The first `ayojak serve` moves `~/.config/agent-console` to `~/.config/ayojak` and puts a link at the old path. It moves the folder only when the port is free, so no other console uses it. When `AC_CONFIG_DIR` is set, nothing moves.
- The running Claude sessions, the ssh control sockets of remote hosts and an older binary use the old path. The link keeps them working.
- The sessions stay on the tmux socket `agent-console`. After a restart the new server finds the running workers on the laptop and on remote hosts.
- The `agent-console` command is a link to `ayojak` in the package and in `bun run install-bin`.
- `AYOJAK_BIN` and `AYOJAK_DESKTOP` replace `AGENT_CONSOLE_BIN` and `AGENT_CONSOLE_DESKTOP`. The old names still work.
- These names do not change: the `AC_*` variables, the `x-ac-*` headers, port 7878, the `ac-<id>` tmux sessions, the macOS bundle ID and the Windows upgrade code.
- `ayojak install-launcher` writes `ayojak.desktop` and removes the old `agent-console.desktop`. A dock pin of the old entry must be made again.

## Roll back

1. Install the old package: `sudo apt install ./agent-console_<old version>_amd64.deb`. apt removes `ayojak`.
2. The old binary reads `~/.config/agent-console`. The link points it to `~/.config/ayojak`, so the settings, the token, the hosts and the sessions are there.
3. To undo the folder move fully: stop the console, delete the link `~/.config/agent-console`, then rename `~/.config/ayojak` to `~/.config/agent-console`.

## Fixes and additions

- **Stop All.** A new toolbar button stops all the AI sessions and tmux terminals on the canvas. It asks first. Linked sessions in your own terminal tabs keep running. The server route is `POST /api/stop-all`.
- **Advisor on a new install.** Claude Code asks if you trust the folder on the first start. The console sent the first message into that dialog, and its Enter selected "No, exit". Now the console holds the messages, shows a "Needs You" item, and sends the messages when you answer the dialog.
- **Activity list.** The Activity list has a fixed height and its own scroll. A long list no longer pushes "Needs You" out of view.
- **Rounded corners.** The window corners, the segmented switches and the host card strip are now correctly rounded.
- **Text selection in a terminal.** Each style run of a terminal row now sits at its grid column. A selection or an italic word no longer moves the text after it.

## Desktop (from the planned v0.4.0)

- The Rust console service runs in the desktop process when no compatible server runs. The bundled binary also gives the CLI. The service includes the embedded browser interface (`ayojak open --browser`).
- The native canvas has its toolbar, zoom and minimap, session and host dialogs, the Files viewer, linked transcripts, and saved canvas and terminal focus.
- Linux has a custom window frame, window controls, and three desktop icon sizes. Startup errors show an in-window Retry button. The tray can reopen the console, open its browser interface, retry the start, and quit while the tmux sessions continue.
- Canvas terminals batch stream redraws to five times per second. Focused terminals continue to update immediately.

## Packages

The native workflow builds a Linux Debian package and AppImage, an arm64 macOS disk image and Darwin CLI archives, and a Windows x64 MSI. It verifies the package checksums and attaches the results as a prerelease. The macOS app has an ad hoc signature. The Windows installer has no signature.

## Open checks

- GNOME Wayland frame visuals and terminal file drop, real SSH host scenarios, and interactive macOS and Windows package checks are still open.
- The Windows local worker backend still needs a WSL adapter. Windows remote workers also need a live check.
- The upgrade from an installed `agent-console` package on a clean Ubuntu 24.04 machine is not tested yet.
