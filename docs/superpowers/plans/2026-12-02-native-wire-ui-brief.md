# Task: wire the unused native UI screens into the native app

You are a worker. Chirag (the user) asked for this. Claude (the session that sent this brief) coordinates and reviews.

## Where

> Update 2026-12-02: the user wants no worktree. Work in the main checkout `/home/netzwelt/Desktop/Chirag/learning/agent-console-public` on branch `feat/native-wire-ui`. The worktree path below is out of date.

- Worktree: `/home/netzwelt/Desktop/Chirag/learning/agent-console-public/.worktrees/native-wire-ui`
- Branch: `feat/native-wire-ui`, from `native-gpui` at `f1ef4ec`. Commit only on this branch.
- Do not push. Do not tag. Do not change versions. Do not touch the main checkout or other worktrees.
- Read first: `CLAUDE.md` (section "Native app"), `docs/superpowers/specs/2026-11-30-native-rust-gpui-parity-checklist.md` (the header status block and parts K, L, M, N, J, P), and `docs/superpowers/specs/2026-11-26-native-rust-gpui-design.md`.

## The problem

The `ac-ui` crate (`native/crates/ac-ui/src/`) has screen modules with their own tests, but the app does not use them. Only `links` and `menus` are used by `canvas.rs`. Not wired: `toolbar`, `add_worker`, `files_view`, `hosts_ui`, `dialogs` (SendToHostDialog, ImportDialog, SeatPicker, Tip), `lanes`, `flow`, `kpis`, `restore`. Today the app opens the browser for these screens.

Check this yourself with: `rg -n 'toolbar::|add_worker::|files_view::|hosts_ui::|dialogs::|lanes::|flow::|kpis::|restore::' native/crates/ac-ui/src/canvas.rs native/crates/ac-ui/src/main.rs`

## What to do, in this order (one commit for each step)

1. **Toolbar**: show `toolbar` in the app (top bar in `render_top` of `canvas.rs`). Its buttons open the screens below. Where a screen is not wired yet, the button keeps the current "Open in Browser" behaviour.
2. **Add Worker** (`add_worker.rs`): open it from the toolbar as a native dialog, and send the spawn request through `ac-client` (`Command::Request`, already present).
3. **Files** (`files_view.rs`): open it from the focus header and the toolbar. Doc links in the terminal (`doc_links`) open it.
4. **Hosts** (`hosts_ui.rs`): the hosts dialog and the host editor.
5. **Dialogs** (`dialogs.rs`): Send to Host, Import (external sessions), the seat picker.
6. **Map/Flow switch** (`flow.rs`, `kpis.rs`) and **lanes** (`lanes.rs`, "Group by Host").
7. **Restore** (`restore.rs`).

The behaviour must match the web UI of `0.7.3` (`web/*.ts`, `web/index.html`). Read the web file for each screen before you wire it.

## Rules

- Idle CPU rules: `docs/superpowers/plans/2026-12-02-native-idle-cpu-parity.md`. No endless animation. Call `cx.notify()` only on a real change.
- Write a test first where the logic can be tested without a window (state, request bodies, key handling). GPUI rendering itself may stay without a test.
- One heavy job at a time on this machine. Always use `-j 2` and the shared target folder, so cargo's lock serializes builds:
  `export CARGO_TARGET_DIR=/home/netzwelt/Desktop/Chirag/learning/agent-console-public/native/target`
- Before each commit, in `native/`: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -j 2 -- -D warnings`, `cargo test --workspace --locked --no-fail-fast -j 2`.
- Commit message: `feat(native): <what> (parity <ids>)`. Body in Simplified Technical English (short sentences, active voice). Last line: `Co-Authored-By: <your model> <noreply@...>`.
- **Truth rule:** in each commit, update the parity checklist items you touched. Mark `[x]` only when a test or a recorded manual check proves the item. Wired GUI behaviour with no test stays `[~]`, with a status line that says "wired; no test". Before you write that the app has a screen, check with `rg` that `canvas.rs` or `main.rs` uses it.
- Do not start the native app on the user's screen. If you need a manual check, list it in your report for Chirag.
- Do not mark the Electrobun app, the Bun server or `src/` as changed: this task changes `native/` and the checklist only.

## Report

When a step is done, send a short message to the Advisor (or the session named Claude that sent this): the commit, the tests, the parity items changed. When all steps are done, or when you are blocked, send a final report: commits, test counts, parity counts (done / partly / not started), manual checks for Chirag, and anything not done.
