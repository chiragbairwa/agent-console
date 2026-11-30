# Agent Console native v0.1.0 (preview)

The first build of the native Agent Console app in Rust and GPUI. This is a preview. The current app (v0.7.0) does not change.

## What it does

- `agent-console-desktop --worker <id>` opens one live terminal of a worker from the running console.
- Keys go to the worker. The terminal follows the window size.
- The app reconnects when the console server restarts.

## What it needs

- A running Agent Console server (`agent-console serve`). The app reads the port and the token from `~/.config/agent-console`.
- Linux: Vulkan drivers.

## Measured on Linux

- Idle: about 80 MB of memory.
- One terminal with fast output: about 82 MB and 17% of one CPU core.
