# Native Core (Phase 2) Plan

> Execute with superpowers:subagent-driven-development. One subagent for each module group. Steps use checkbox (`- [ ]`) syntax.

**Goal:** Replace the Bun server (`src/`) with Rust. The Rust core keeps the contract of the design spec section 5 exactly: the same CLI, files, HTTP routes, WebSocket messages, hook events, MCP tools and error texts. The web UI (`web/`) and the native app work with it unchanged.

**Spec:** `docs/superpowers/specs/2026-11-26-native-rust-gpui-design.md`, parity list `docs/superpowers/specs/2026-11-30-native-rust-gpui-parity-checklist.md` (parts A to G, I, J, N).

**Method (parity by tests):** each TypeScript module is ported together with its test file. Each `test(...)` in `tests/<module>.test.ts` becomes one Rust test with the same name in snake case and the same inputs and expected values. A test that depends on a Bun-only detail gets a ledger ruling.

## Crates

| Crate | Holds | Source |
|---|---|---|
| `ac-core` | Logic, no HTTP: config, paths, store, slug, shq, guard, steps, chatlist, docpath, digest, dirs, repos, branches, hosts, tmux, ssh, remotefs, hostcheck, external, agents, sessionfiles, viewer (file list), hostpool, workers (registry), advisor, tools, sendtohost, doctor | `src/*.ts` |
| `ac-server` | HTTP (axum), WebSockets, PTY hub, hook server, MCP over HTTP (JSON-RPC by hand), the web page | `src/server.ts`, `pty.ts`, `hookserver.ts`, `mcp.ts`, `serve.ts` |
| `ac-cli` | Binary `agent-console`: serve, open, doctor, hook, mcp, rotate-token, install-launcher, help | `src/cli.ts`, `open.ts`, `appwindow.ts`, `hook.ts` |

## Global constraints

- Same files and formats: `~/.config/agent-console/{config.json,state.json,token,sessions/<id>/}`. A `0.7.0` user upgrades with no data loss.
- Same tmux socket (`agent-console`, or `AC_TMUX_SOCKET`) and session names (`ac-<id>`).
- Same env: `AC_CONFIG_DIR`, `AC_PORT`, `AC_TMUX_SOCKET`, and the env that sessions get (`AC_URL`, `AC_TOKEN`, `AC_ID`, `AC_ROLE`, `OTEL_RESOURCE_ATTRIBUTES`).
- Async: tokio. Processes: `tokio::process`. Tests must not touch the real tmux socket or `~/.config`.
- Checks before each commit, in `native/`: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`. Builds use `-j 2`: other programs run on this machine.
- Prose: Simplified Technical English.

## Batches

- [ ] **B1 (L1 pure):** version, shq, slug, guard, paths (config, dirs of the OS), store, steps, chatlist, docpath, digest, dirs, repos, branches, hosts.
- [ ] **B2 (L2 processes):** tmux, ssh, remotefs, hostcheck, external, agents (types, claude, codex, index), sessionfiles, viewer, hook (the CLI hook command).
- [ ] **B3 (L3 registry):** hostpool, workers, advisor, tools, sendtohost, doctor.
- [ ] **B4 (L4 server):** pty hub, hookserver, mcp, server routes, serve, cli, open, appwindow.
- [ ] **B5 (contract):** run `tests/e2e.test.ts` and the native `ac-client` live tests against the Rust binary. The web UI works on the Rust server (manual check).
- [ ] **B6 (switch):** the native app starts the Rust core in its own process (spec section 4). Measure phase 2 targets (120 MB, 15% CPU at 6 workers).

Each batch ends with a whole-batch review and a native release (`native-vX.Y.0`).
