# Handoff: Complete the Native Parity Checklist (2026-12-05)

Use this brief to continue the native Rust + GPUI work in a new session. Read it before you change code.

## Inputs

- Parity checklist: `docs/superpowers/specs/2026-11-30-native-rust-gpui-parity-checklist.md` (66 done, 74 partly done, 2 not started).
- Review findings: `docs/superpowers/reviews/2026-12-02-codex-phase2-b1-b4.md` (open: #7, #12, #13, #14, #16, #18, #19, #20).
- Earlier notes: `docs/superpowers/plans/2026-12-02-native-wire-ui-resume.md` (history only; this brief replaces its "Current handoff").
- Project rules: `AGENTS.md` (`CLAUDE.md` is a symlink to it).

## Where the work is

- Folder: the main checkout. Do not make a worktree.
- Branch: `feat/native-wire-ui` at `52ddbbd`. It contains all the code of every other branch (checked on 2026-12-05).
- `native-gpui` is 15 commits behind. Merging into `native-gpui` needs the user's approval.
- Uncommitted files at the start:
  - `native/scripts/package-linux.sh` and `native/crates/ac-server/src/serve.rs`: B6 packaging work. Keep them. Commit them in phase 2.
  - `package.json` and `bun.lock`: a `@types/bun` bump from 1.4.4 to 1.4.5. Ask the user before you commit it.
  - `AGENTS.md`, `CLAUDE.md` symlink, the two 2026-12-02 plan documents and this brief: documentation.
  - `docs/agensi/`: not related. Do not commit it.
- A release binary exists: `native/target/release/agent-console-desktop` (2026-12-05 19:04). Rebuild it if the source changed after that time.
- The machine restarted at 19:35. The scripts `/tmp/ac-wire-verify-packages.sh`, `/tmp/ac-wire-perf.sh` and `/tmp/ac-wire-latency.py` are gone. Write them again under `native/scripts/` so that they stay.

## Batch mode: write in bulk, build and test in bulk

The user wants more code written and fewer builds. Builds and tests are the slow part. Do not build or test after each item.

1. Write the code and the test for each item of the phase, one after the other. Do not build or run tests between items.
2. Add one row for each item to the queue: `docs/superpowers/plans/2026-12-05-native-test-queue.md`. Write the files and the test that proves the item.
3. Do not run `cargo build`, `cargo check`, `cargo clippy`, `cargo test`, `bun test` or the release build while you write.
4. Run the bulk gate one time when the phase is written, or when the queue has 10 or more `queued` rows:
   - `cargo fmt --all` (this fixes the format; it is fast).
   - `cargo clippy --workspace --all-targets --locked -- -D warnings`
   - `cargo test --workspace --locked --no-fail-fast`
   - `bun test` and `bun run typecheck`, only if a queued row touches `src/` or `tests/`.
5. Record the result in the "Bulk gate log" of the queue. Set each row to `pass` or `fail`.
6. Fix all `fail` rows together. Then run the bulk gate one more time. Do not run it for each fix.
7. After the gate passes, make one commit for each module. Stage only the files of that module (`git add <files>`). Use the queue rows to find the files.
8. Update the checklist for the `pass` rows. Set rows that need an on-screen check to `gui`.

Exceptions:
- If a type or API is unclear before you write a large change, read the source. Do not compile to find out.
- If the same compile error blocks more than 3 rows after the gate, fix it first, then continue with the rest.
- The release build and the benchmark in phase 2 run one time only, after all phase 2 code is written.

## Work order

Work in phases. Inside a phase, write the items module by module in letter order. Start a phase only when the bulk gate of the previous phase passes and its commits are made.

### Phase 1: close the nearly done modules

- D7: tests for restart fresh and a successful resume-last.
- E5: fix review #16 (fractional `hookTimeoutSec`) and test it.
- E6: a test that covers each need kind. Note the short GUI check for phase 4.
- G3: fix review #10 rest (pulse event order and lag), if still open, and test it.
- Goal: modules D, E, G are all `[x]`.

### Phase 2: finish batch B6

- Write the package check, CPU benchmark and latency scripts again under `native/scripts/`.
- Run the Linux package checks on the release binary: package metadata, checksums, packaged help, display-free e2e, the AppImage launcher path, legacy MCP start.
- Run the benchmark on an isolated Xvfb display: idle and streaming PSS and CPU, six private tmux attachments, focus key-to-pixel latency. Record the exact numbers.
- Commit `package-linux.sh`, the `serve.rs` change and the scripts.
- Goal: B6 is closed. H1, H3, H4 and N8 are no longer blocked by "the app uses the Bun server".

### Phase 3: route tests and review fixes

- Add the missing tests in A, B and C: A2, A4, A11, B4, B6 (0.7.0 upgrade fixture), C5 (`GET /api/workers`), C6 (disconnect), C8, C9 (interrupt, stop, restart, remove, open-editor), C10 (full event matrix), C11, C15 (remaining error responses).
- Fix review #7, #12, #13, #14, #18, #19, #20 in the same batch.
- Run one full test run for the batch.
- Goal: A (except A13), B, C are all `[x]`.

### Phase 4: on-screen checks (stop before this phase)

- Stop and report to the user before phase 4. The user decides who does the GUI checks.
- Prepare one written check list in screen order: K, L, M, I, J, N, H. Put it in `docs/superpowers/plans/`.

Phases 5 (packages) and 6 (macOS and Windows) are not part of this handoff.

## Rules

- Keep the one-heavy-job rule. Check the load first: `ps -eo pid,etime,%cpu,args --sort=-%cpu | head`.
- Use `-j 4` for cargo when no other heavy job runs. Use `-j 2` when another job runs.
- Use `export CARGO_TARGET_DIR=$PWD/native/target`.
- Run the checks only as the bulk gate (see "Batch mode"). A commit is permitted only for rows that passed the latest bulk gate.
- Before `bun test`, unset `AC_ID`.
- Mark an item `[x]` only when a test or a recorded check proves it. Update the header counts.
- Commit message: `feat(native): …`, `fix(native): …` or `test(native): …` with the parity item IDs. Write the body in Simplified Technical English.
- Do not push, tag, merge, or change versions. Do not start the native app on the user's screen. Use an isolated display.
- If an item is larger than expected, write it down, skip it, and continue. Report it at the end of the phase.

## Report at the end of each phase

- The commits, with the checks and test counts.
- The number of bulk gate runs and the duration of each run (from the queue log).
- The new checklist counts per module.
- Skipped items and new findings.
