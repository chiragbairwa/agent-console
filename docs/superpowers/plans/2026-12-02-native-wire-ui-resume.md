# Resume: Wire the Unused Native UI Screens (2026-12-02)

The user stopped this task on 2026-12-02. Use this file to continue it.

## Where the work is

- Folder: the main checkout `/home/netzwelt/Desktop/Chirag/learning/agent-console-public`. Do not use a worktree (user rule, 2026-12-02).
- Branch: `feat/native-wire-ui`, from `native-gpui` at `f1ef4ec`. The main checkout has this branch checked out.
- The work started in the worktree `.worktrees/native-wire-ui`. On 2026-12-02 it moved to the main checkout and the worktree was removed.
- The task brief: `docs/superpowers/plans/2026-12-02-native-wire-ui-brief.md` (a copy of the coordinator brief). Read it first.
- Do not push. Do not tag. Do not change versions.
- Report each finished step to the coordinator session (`console-cpu-profile`). It reviews and merges the commits.

## Current handoff (2026-12-05)

Paused at the user's request. The original optimized build was still running with two active rustc jobs at the pause (cargo PID 100277, unified session 65090, `/tmp/ac-wire-release.log`). The build can finish in the background. No package or benchmark process was started. When resumed, check the same handle and exit status, then run `/tmp/ac-wire-verify-packages.sh` against the optimized binary before the benchmark. It verifies both artifacts, display-free e2e, persistent AppImage launcher path and legacy MCP initialization/tool listing. Then run the Xvfb benchmark and retain the exact numbers. The package script and AppImage self-path change are uncommitted.

- Checkout: `feat/native-wire-ui` in the repository root. Keep the unrelated listing documentation out of local parity commits.
- `8e33da9` toolbar, zoom and minimap: fmt and Clippy passed, 860 Rust tests passed, two ignored.
- `0d44d43` shared e2e setup: 1 passed and 7 assertions each on the existing Bun and Rust binaries. TypeScript typecheck passed. The test denies the guarded command and uses a fake advisor and private tmux socket.
- `a68361f` Add Worker side panel and folder chooser: fmt and Clippy passed, 860 Rust tests passed, two ignored.
- `8d51686` Files viewer, toolbar and focus buttons, and terminal paths: fmt and Clippy passed, 861 Rust tests passed, two ignored. HTML and Mermaid previews use the browser. GUI interaction is unverified.
- `bf831ab` Hosts manager, editor and side-panel cards: fmt and Clippy passed, 861 Rust tests passed, two ignored. Verify overlay keyboard focus in the GUI.
- `e31449d` Send to Host, Import Sessions and advisor/reviewer seat dialogs: fmt and Clippy passed, 861 Rust tests passed, two ignored.
- `8d82d61` Flow, KPIs and host lanes: fmt and Clippy passed, 861 Rust tests passed, two ignored. Native GUI interaction remains unverified.
- `3e7fe0a` restore pan/zoom, selection and focus: fmt and Clippy passed, 861 tests passed, two ignored. GUI interaction remains unverified.
- `75c4c86` B5 shared contract: each binary passed e2e (21 assertions) and both live-client tests. Playwright confirmed the Rust web UI's live advisor, Flow KPIs, matching version, and Import dialog. Logs: `/tmp/ac-wire-b5-retry.log`, `/tmp/ac-wire-web.log` and `/tmp/ac-wire-contract-test.log`. Review findings #12–14 remain open and C15 covers seven error responses so far.
- `f752584` fixed review #2, #8, #11 and #21. The tests reproduced duplicate worker IDs and a missing late-viewer close. Fmt and Clippy passed, 864 Rust tests passed, two ignored. Full Bun suite passed 667 tests and typecheck passed after unsetting inherited `AC_ID`. The first run reported two external-session failures because those tests use the managed test runner's PID.
- The isolated Xvfb smoke at `f752584` used the separately running Rust backend and a fake advisor. Inspected the live advisor terminal with fixture output, Add Worker side panel, Flow selection and both KPI presentations, the Hosts manager, Escape dismissal, and the empty Import Sessions dialog. Raw `.xwd` files, PNGs and raw checksums are under `native/target/parity-evidence/2026-12-05/`. This run covers rendering and opening those controls. It does not prove real worker creation, host connections, session import, or local in-process transport.
- `29a05f7` fixed #6 disk/config/pool ordering and #10 registry snapshot boundary, stale worker events and reconnect on lag. Fmt and Clippy passed, 866 tests passed, two ignored. Regression tests cover concurrent host saves and the snapshot boundary. Do not infer the entire event matrix or all SSH races from these tests.
- `9d69019` staged B6 lifecycle: both executables share startup and shutdown. The desktop PID owned a fresh loopback listener on Xvfb. The same desktop executable passed `serve --no-open` e2e without display variables (21 assertions). Rust workspace gate 866/0/2.
- `6e7d554` wires direct Rust state, PTY bytes and request dispatch for the desktop-owned service. The same Xvfb terminal content rendered with zero TCP connections in local mode and desktop TCP connections to the pre-existing PID in network mode. The direct dispatch regression test checks the same worker update through local events and HTTP state. Workspace gate 867/0/2. Raw screenshots and hashes are in `native/target/parity-evidence/2026-12-05/`; log: `/tmp/ac-wire-typed-smoke.log`.
- `7cadbd7` removes the idle redraw timer and suspends hidden terminal streams. Workspace gate 868/0/2. `52ddbbd` adds linked transcripts and file drops. Workspace gate 869/0/2; live linked-card and drag gesture checks remain.
- B6 release build is running with `-j 2` (session 65090, `/tmp/ac-wire-release.log`). The uncommitted Linux packaging script is `native/scripts/package-linux.sh`; the uncommitted `serve.rs` change keeps hook commands pointed at an AppImage after its mount disappears. The scripts `/tmp/ac-wire-perf.sh` and `/tmp/ac-wire-latency.py` await the release binary. Verify idle and streaming PSS/CPU, six private tmux attachments and focus key-to-pixel latency with the Xvfb fixture. Run `/tmp/ac-wire-verify-packages.sh` for Linux package metadata, checksums, packaged help and display-free e2e. The package script already generated and checked both container formats with a small fixture executable. Keep B6 open until those checks and targets are resolved.
- Counts last reconciled at 66 verified, 74 partial, two unstarted. Send each commit and the fresh evidence to Advisor. Keep builds at `-j 2`, one heavy job at a time. Use an isolated display for any authorized GUI check. No push, tag, deployment, pipelines, or approval of guarded actions.

## Historical notes (before the December 5 continuation)

## Step 1: what is changed (uncommitted)

- `native/crates/ac-ui/src/toolbar.rs`:
  - New `layout_requests(workers, has_advisor)`: the move request of each box for Auto Layout.
  - New `ZOOM_STEP = 1.15`.
  - New `is_native(action)`: false for `ViewFlow`, `Advisor`, `Hosts`, `ImportSessions`, `GroupByHost`. These open the browser. Remove each action from this list when its screen is wired, and update the test.
- `native/crates/ac-ui/tests/toolbar.rs`: tests `layout_requests_move_each_box` and `native_screens_and_browser_fallback`.
- `native/crates/ac-ui/src/term_view.rs`: new getter `TermView::fit()`.
- `native/crates/ac-ui/src/canvas.rs`:
  - `render_top` uses `toolbar::toolbar`, with "Open in Browser" at the end.
  - New `on_toolbar`: Fit All, Auto Layout (fit after 300 ms), Select All, Clear Selection, zoom in and out, Theme (Auto, Light, Dark, saved with `restore::save_theme` in `ui-state.json`).
  - New `render_overlays`: the minimap (bottom left, click to move) and the zoom control (bottom right).
  - The theme follows `window.appearance()` in Auto mode.
  - New field `area`: the measured place and size of the main area. `canvas_pt`, the viewport and `focus_fit` use it, because the top bar can wrap. The measure notifies only when the value changes.

## Next actions

1. Check the load: `ps -eo pid,etime,%cpu,args --sort=-%cpu | head`.
2. In `native/`, with `export CARGO_TARGET_DIR=/home/netzwelt/Desktop/Chirag/learning/agent-console-public/native/target`:
   - `cargo fmt --all --check`
   - `cargo clippy --workspace --all-targets --locked -j 2 -- -D warnings`
   - `cargo test --workspace --locked --no-fail-fast -j 2`
3. Update the parity checklist (`docs/superpowers/specs/2026-11-30-native-rust-gpui-parity-checklist.md`): K1 (Auto Layout, zoom buttons wired), K11 (Clear Selection button), M8 (theme toggle), M9 (version label). GUI behaviour with no test stays `[~]` with "wired; no test". Update the header counts.
4. Commit: `feat(native): wire the top bar, zoom control and minimap (parity K1 K11 M8 M9)`. Body in Simplified Technical English. End with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
5. Send the step 1 report to `console-cpu-profile`.
6. Continue with step 2.

## Notes for the next steps

- Add Worker is a side-panel form in the web UI (`web/index.html`, `<aside>`), not a toolbar dialog. `AddWorker` in `add_worker.rs` is also a panel. Put it in the side panel to match the web UI, and tell the coordinator about this change from the brief.
- `AddWorker::dialog()` gives the folder chooser. Show it over the canvas in a parent with `.relative()`.
- The sub-views (`AddWorker`, `HostsDialog`, and others) use `theme::dark()` internally. Give them the current theme when you wire them.
- The advisor button label needs `dialogs::advisor_button_label`. `ToolbarState` has no field for it yet. Add one in step 5.
- Known idle-CPU issue (not in scope): `ConsoleApp::new` runs a 1 s timer that calls `cx.notify()` each second. Tell the coordinator; do not fix it in this task without approval.
- Do not start the native app on the user's screen. List manual checks for Chirag in the report.
