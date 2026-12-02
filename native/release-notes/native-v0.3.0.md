# Agent Console native v0.3.0 (preview)

The Rust core (phase 2) is ported, but the app does not use it yet. The code for the main web UI screens is added and tested, but the app does not show most of them yet. This is a preview. The current app (v0.7.3) does not change.

## New in the app

- **Links and menus:** the link lines between boxes and the box menus are in the app.
- **Code for more screens, not in the app yet:** toolbar, lanes, Flow, KPIs, dialogs, Add Worker, Files (with Markdown), Hosts and restore. Each has its own tests. The app opens the browser for these screens, as in v0.2.0.
- **Less CPU when idle:** an update that changes nothing does not draw the canvas again.

## New: the Rust core (phase 2, batches B1 to B4)

- The console server is ported to Rust: config, state and token files, tmux and ssh, the worker registry, hosts, the advisor tools, the PTY hub, the hook server, MCP, the HTTP and WebSocket routes, and the `agent-console` CLI.
- The core uses the same files, environment variables, routes and messages as the Bun server. The app does not start it yet. That comes in batch B6.

## Fixes from the code review

An independent review (Codex) found 21 points. These 7 are fixed:

- No Bash fail-safe hook in the Claude settings (the same fix as v0.7.1).
- The token file is mode 0600 from the start. Processes that start together get the same token. A failed rotation is an error.
- The config folder uses the same home folder rule as Node (Windows: `USERPROFILE`).
- A worker with a `null` position no longer makes the console start with no workers.
- HTTP request bodies are limited to 4 MiB.
- The editor and browser launchers do not stay as zombie processes.
- The embedded web page and the server report the same version.

The concurrency points of the review are open. They are fixed before batch B6. See `docs/superpowers/reviews/2026-12-02-codex-phase2-b1-b4.md`.

## Measured on Linux (idle CPU, rule 4)

- Setup: the native app on the running console (v0.7.3), 7 boxes on screen (1 running, 2 waiting, 1 idle, 3 done). No input for 60 s. `pidstat -u 5 12`.
- Steady state: **0.25 %** of one CPU core. Target: below 5 %.
- The first 25 s after the start: up to 19 % while the terminals load. The mean of that first minute is 4.1 %.
- Memory: about 115 MB (PSS).
- `gnome-shell`: 13 % to 14 %, the same as with no native app open.

## Known limits

- When the current desktop app (Electrobun) runs, the native app does not open: both use `~/.config/agent-console/desktop.sock` for "one running copy". The native app then shows the other window and exits with no message.
- macOS and Windows are not checked by hand. CI builds and tests them.
