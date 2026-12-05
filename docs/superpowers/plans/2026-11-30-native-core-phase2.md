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

## Status (2026-12-02)

- B1 to B3: ported and committed, with their tests (`ac-core`: 517 tests at the B3 commit `f772b11`).
- B4: ported and committed: `pty`, `hookserver` and `mcp` (`ee94ffc`); server routes, `serve`, `cli`, `open` and `appwindow` (`7b75016`). The workspace check passes: 849 tests passed, 2 live tests ignored.
- Release `native-v0.3.0` ends B1 to B4 (one release for the four batches, after the review fixes).
- Whole-batch review of B1 to B4: done by Codex on 2026-12-02 (`docs/superpowers/reviews/2026-12-02-codex-phase2-b1-b4.md`). 7 findings are fixed. The concurrency findings (#2, #6, #8, #10, #11) are open before B6.
- Native UI views from the web UI are committed in `e9c50e5` (toolbar, lanes, flow, links, menus, dialogs, add_worker, files_view, hosts_ui, kpis, restore). This plan does not list them.

## Batches

- [x] **B1 (L1 pure):** version, shq, slug, guard, paths (config, dirs of the OS), store, steps, chatlist, docpath, digest, dirs, repos, branches, hosts.
  - [x] Port with tests: commit `b219055` (117 tests).
  - [x] Whole-batch review and native release (`native-v0.3.0`).
- [x] **B2 (L2 processes):** tmux, ssh, remotefs, hostcheck, external, agents (types, claude, codex, index), sessionfiles, viewer, hook (the CLI hook command).
  - [x] Port with tests: commits `bf510a9`, `ef2788d`, `ffbdbe7` (`ac-core`: 290 tests).
  - [x] The CLI `hook` command: `ac-core/src/hook.rs`, and the `hook` entry in `ac-cli/src/cli.rs` (`7b75016`).
  - [x] Whole-batch review and native release (`native-v0.3.0`).
- [x] **B3 (L3 registry):** hostpool, workers, advisor, tools, sendtohost, doctor.
  - [x] Port with tests: commits `fcbd402`, `f772b11` (`ac-core`: 517 tests).
  - [x] Whole-batch review and native release (`native-v0.3.0`).
- [x] **B4 (L4 server):** pty hub, hookserver, mcp, server routes, serve, cli, open, appwindow.
  - [x] pty hub, hookserver, mcp: commit `ee94ffc` (pty 5, hookserver 24, mcp 30 tests).
  - [x] Server routes (`ac-server/src/routes.rs`), `serve.rs`, `web_assets.rs`, `appwindow.rs`, `ac-server/tests/server.rs`: commit `7b75016` (server 84 tests).
  - [x] `ac-cli`: `cli.rs`, `lib.rs`, `open.rs`, `tests/appwindow.rs`: commit `7b75016`.
  - [x] Whole-batch review and native release (`native-v0.3.0`).
- [x] **B5 (contract):** run `tests/e2e.test.ts` and the native `ac-client` live tests against the Rust binary. The web UI works on the Rust server (manual check).
  - Verified 2026-12-05 against freshly built Bun and Rust binaries. Each passed the shared e2e test (21 assertions) and both live-client tests. A headless Chromium check on Rust loaded the live advisor, opened Flow and showed both KPI presentations, matched the embedded version, and opened Import Running Sessions. The fixtures used a fake agent and a private tmux socket.
  - Build with `bun run build` and, in `native/`, `cargo build --locked -p ac-cli -j 2`. In the repo root run `bun test tests/e2e.test.ts` for Bun, then repeat with `AC_TEST_SERVER_BIN` set to the absolute path of `native/target/debug/agent-console`. In `native/` run `AC_TEST_LIVE=1 cargo test -p ac-client --locked -j 2 --test live -- --ignored` with each binary selection.
  - The tests establish the milestone's shared contract and web smoke. Findings #12–14 and the broader error comparison remain open.
- [x] **B6 (switch):** the native app starts the Rust core in its own process (spec section 4). Measure phase 2 targets (120 MB, 15% CPU at 6 workers).
  - Pre-switch fixes landed in `f752584` and `29a05f7`; narrower follow-up parity and stress checks remain in the checklist.
  - On 2026-12-05 an isolated Xvfb run showed the desktop PID owning the fresh localhost listener and answering health. The same executable passed the headless `serve --no-open` e2e with both display variables removed (21 assertions).
  - Local typed state, terminal and request dispatch are wired. The desktop rendered the same fake advisor on Xvfb with no TCP connections to its own listener. In a separate run, it rendered the advisor from an already running Rust server and connected over loopback to that server's PID. The local dispatch regression test verifies that a direct move reaches the typed event stream and the HTTP snapshot.
  - 2026-12-05 package checks (`9e04384`, `4cc6ea5`): `native/scripts/verify-linux-packages.sh` on the release executable (sha256 `3f23844a…6c86`) passed 13 of 13 checks. The checks are deb metadata and files, `SHA256SUMS`, packaged help with no display, the shared e2e test (1 pass, 21 assertions), the AppImage help, the AppImage launcher path and the legacy stdio MCP start (deb and AppImage).
  - 2026-12-05 benchmark (`native/scripts/bench-linux.sh`, Xvfb 1920x1200, 6 sessions in view, 6 private tmux attachments). Evidence: `native/target/parity-evidence/2026-12-05/bench/`.

    | Measure | Result | Target |
    |---|---|---|
    | Idle PSS, app process | 194.0 MB (199.4 MB with the 6 tmux clients) | 120 MB: **missed** |
    | Idle CPU | 0.7 % | 15 %: met |
    | Streaming PSS (about 20 lines a second in each session) | 213.7 MB | 120 MB: **missed** |
    | Streaming CPU | 179.9 % to 191.7 % | 15 %: **missed** |
    | Focus key-to-pixel latency, 20 samples | min 24.0, median 33.7, p95 43.5, max 45.0 ms (grab step 8.5 ms) | none set |

  - Xvfb has no GPU, so the frames probably use a software path. The CPU and memory numbers can be higher than on a real display. A check on a real display is necessary before the targets are judged. B6 stays open for the two missed targets.
  - 2026-12-05 real display (`REAL=1 bench-linux.sh`, GNOME Wayland 1920x1080 with the GPU, same executable, 6 sessions, 6 attachments): idle PSS 131.9 MB (137.3 MB with the tmux clients), idle CPU 0.0 %; streaming PSS 141.4 MB, streaming CPU 26.0 %. Xvfb inflated both numbers. Both targets are still missed, by about 12 MB and 11 points. The streaming load (about 20 lines a second in each of six sessions) is heavy. Decide the target or reduce the redraw cost. Latency was not measured on the real display (XTest keys could reach another window).
  - 2026-12-05 after the shared box repaint (the canvas repaints the boxes with new output together, at most once in 100 ms; focus mode stays immediate): real display idle PSS 99.5 MB (104.9 MB with the tmux clients), idle CPU 0.0 %; streaming PSS 108.9 MB, streaming CPU 18.3 %. Memory now meets the 120 MB target. Streaming CPU is 3.3 points over the 15 % target at a heavy load (about 20 lines a second in each of six sessions). Evidence: `native/target/parity-evidence/2026-12-05/bench-real-2/` and the test queue row 19.
  - 2026-12-05 with the box repaint at most every 200 ms (the user chose this): real display idle PSS 99.5 MB (105.0 MB with the tmux clients), idle CPU 0.0 %; streaming PSS 108.3 MB, streaming CPU 13.7 %. All B6 targets are met (120 MB, 15 % at 6 workers). Evidence: `native/target/parity-evidence/2026-12-05/bench-real-3/`.
  - 2026-12-05 comparison with the Electrobun app 0.1.0 and the Bun server 0.7.3 (`ELECTROBUN=1 REAL=1 bench-linux.sh`, same display and load; the total includes the launcher, Bun, WebKit, the server and the tmux clients): idle 341.5 MB and 1.7 % CPU; streaming 422.0 MB and 79.8 % CPU (WebKit web process 70.9 %). The web page attached only the 4 boxes in view, so it streamed 4 sessions, not 6. The native totals at the same time: idle 104.9 MB and 0.2 %, streaming 114.3 MB and 18.0 % with 6 sessions. Evidence: `native/target/parity-evidence/2026-12-05/bench-real-electrobun/`.
  - Still open: local packaging verification and the six-worker performance targets.

Each batch ends with a whole-batch review and a native release (`native-vX.Y.0`).
