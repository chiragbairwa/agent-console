# Handoff: Pending Native Work (2026-12-05)

Use this file to continue the native Rust + GPUI app in a new agent session. It lists all the work that is still open after the session of 2026-12-05. Read it before you change code.

## State at the start

- Branch: `feat/native-wire-ui` at `274bd4b`. `native-gpui` has the same commit. Both are on `origin`.
- Work in the main checkout. Do not make a worktree.
- Native version: `0.3.0` (`native/Cargo.toml`). No version step and no tag were made for the work of 2026-12-05.
- Parity checklist: `docs/superpowers/specs/2026-11-30-native-rust-gpui-parity-checklist.md`, **124 done, 17 partly done, 1 not started** (142 items).
- Test queue and bulk gate log: `docs/superpowers/plans/2026-12-05-native-test-queue.md` (rows 1–21, last gate 927 passed, 0 failed, 2 ignored).
- Phase 4 on-screen checks and their findings: `docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`.
- Benchmark record (B6 closed): `docs/superpowers/plans/2026-11-30-native-core-phase2.md`.
- Project rules: `AGENTS.md` (`CLAUDE.md` is a symlink to it). Native rules are in the section "Native app (Rust + GPUI)".
- Untracked and not related: `.archify/`, `docs/agensi/`. Do not commit them.

## Work that is done (do not repeat)

- Phases 1–3 of `2026-12-05-native-completion-handoff.md`: modules A (except A13), B, C, D, E, F, G are done.
- Phase 4 Xvfb checks: modules H, I, J, M are done. K and L are done except the items below.
- K5 mouse reports, the phase 4 GUI fixes, the window frame on Linux.
- B6: the canvas repaints the boxes at most every 200 ms. Real display: 99.5 MB idle, 108.3 MB and 13.7 % CPU when six sessions stream. The Electrobun app took 341.5 MB idle, 422.0 MB and 79.8 % CPU (4 sessions).

## Pending work

### 1. User check of the window frame (first)

The app draws its own frame on Linux (`ad451fc`, `native/crates/ac-ui/src/frame.rs`). Xvfb cannot show it, because GPUI keeps the desktop frame when no compositor runs. Ask the user to start `native/target/release/agent-console-desktop` on GNOME Wayland and check:

1. A drag on the empty part of the top bar moves the window.
2. A double-click on the top bar maximizes and restores the window.
3. Minimize, maximize (restore) and close work. Close keeps the app in the tray.
4. Each edge and each corner resizes the window. The cursor changes on the edges.
5. The shadow and the rounded corners show. They go away when the window is maximized or tiled.

Fix what the user reports. Parity item P7 now lists these checks and stays open until the GNOME results are recorded.

### 2. Checks that need a real SSH host

These items work in tests or on Xvfb, but they need a host that is up. Ask the user for a host that you may use.

Status 2026-12-06: the user deferred the real-host checks.

| Item | What to check |
|---|---|
| L12 | Files for a remote worker: the list comes from the host. |
| N1 | Open Shell on an up host (the rest of N1 passed). |
| N5 | Host state events, latency, auto reconnect, "Host offline", dead master detection, no orphan master after a crash. |
| N6 | Remote spawn, stop, remove and restart. Remote dirs, branches and repos. |
| N8 | Send to Host: preflight, git bundle, patch, brief, Extra folder by `rsync`, new host branch, step results. |

### 3. Checks that need a real desktop session

| Item | What to check |
|---|---|
| K13 | Drop a file on a terminal: the quoted path is typed. Xvfb has no drag source. |
| L5 | Paste (Ctrl+Shift+V) is bracketed when the app asks for it, and it sends the typing signal. Xvfb has no clipboard owner. |

### 4. Desktop shell (part P)

| Item | Status | Work |
|---|---|---|
| P2 | Tray menu untested. | Test Open Agent Console, Open in Browser, Retry, Quit (Sessions Keep Running). Closing the window keeps the tray. |
| P3 | Untested. Unix only. | A second start brings the first window to the front (`desktop.sock`). Note: the Electrobun app uses the same socket name. |
| P5 | No error page. Retry is only in the tray. | Show an error page with Retry when the server does not start. |
| P6 | No 256 and 512 px icons, no macOS iconset. | Add the icons and the iconset. |

### 5. Packaging and release (part Q, and A13)

| Item | Status | Work |
|---|---|---|
| Q1 | `native/scripts/package-linux.sh` builds the deb and the AppImage. `verify-linux-packages.sh` passed 13 of 13 locally. | Build and check both in the release workflow. |
| Q2 | Not started. | macOS `.dmg` (arm64) and CLI archives for darwin-arm64 and darwin-x64. |
| Q3 | No `.msi`. | Windows `.msi`. Workers through WSL or a remote host. |
| Q4 | `package-linux.sh` writes `SHA256SUMS`. | Use it in the release workflow. |
| Q5 | Notes are `native-vX.Y.Z.md`. | Release notes in `release-notes/vX.Y.Z.md`. |
| Q6 | `release.yml` still uses Bun; `build-web.sh` needs Bun. | Remove Bun and Electrobun from the release workflow. |
| A13 | Linux done. | One executable for macOS and for Windows; manual check on each OS. |

### 6. Native release step (needs the user's approval)

The work since `native-v0.3.0` has new behaviour (feat). The native rules in `AGENTS.md` ask for a MINOR step: `0.3.0` → `0.4.0` in `native/Cargo.toml`, the commit `chore(native): release native-v0.4.0`, the tag `native-v0.4.0`, and `native/release-notes/native-v0.4.0.md`. The user said "do not change versions" for this work, so ask before you do it.

## Tools and scripts

- `native/scripts/gui-lab.sh start|app|quit|stop`: the app on an isolated Xvfb display with a private config, tmux socket, port, a fake `claude` and `codex`, and fakes for the browser and the editor. `source /tmp/opencode/gui-lab/lab.env` gives `DISPLAY`, the port and an `api` function.
- `native/scripts/xdo.py`: XTest clicks, drags, keys, wheel and screens (PNG). `mclick X Y shift` holds a modifier.
- `native/scripts/bench-linux.sh`: the benchmark. `REAL=1` uses the current display (opens a window on the user's screen; ask first). `ELECTROBUN=1` measures the Electrobun app.
- `native/scripts/verify-linux-packages.sh` and `package-linux.sh`: the Linux packages and their checks.
- `AC_DEBUG_RENDER=1` prints the renders per second. `AC_FORCE_CSD=1` shows the title bar buttons on Xvfb.
- Xvfb and appimagetool are not installed on this machine. The session of 2026-12-05 put them in `/tmp/opencode`, which a restart clears. To get them again:
  - Xvfb: `cd /tmp/opencode && mkdir -p xvfb && cd xvfb && apt-get download xvfb && dpkg-deb -x xvfb_*.deb root`, then use `XVFB=/tmp/opencode/xvfb/root/usr/bin/Xvfb`.
  - appimagetool: download `appimagetool-x86_64.AppImage` from the `continuous` release of `AppImage/appimagetool` and check its SHA-256 against the release asset digest.
- `perf` does not work here (`perf_event_paranoid` is 4). Use the render counter and the benchmark.

Run the lab from the repository root. Use a subshell for `lab.env` so the temporary home, tmux socket, and display settings stay within it. For click coordinates, capture the lab window first.

```bash
export XVFB=/tmp/opencode/xvfb/root/usr/bin/Xvfb
export LAB=/tmp/opencode/gui-lab
native/scripts/gui-lab.sh start native/target/release/agent-console-desktop
(
  source "$LAB/lab.env"
  api /api/state
  python3 native/scripts/xdo.py --display "$DISPLAY" shot "$LAB/canvas.png"
  # Replace 400 300 with the target coordinates on canvas.png.
  python3 native/scripts/xdo.py --display "$DISPLAY" click 400 300
)
native/scripts/gui-lab.sh stop
native/scripts/bench-linux.sh native/target/release/agent-console-desktop \
  native/target/parity-evidence/local/bench
```

The isolated benchmark reports idle and streaming PSS and CPU and runs the key-to-pixel probe. `WORKERS`, `SETTLE`, and `SAMPLES` set the worker count, settle time, and latency sample count. `REAL=1` skips the latency probe and opens a window on the current desktop. Use it only with approval for the desktop run.

## Rules for the next session

- Batch mode: write the code and the test for each item of a group, then run one bulk gate: `cargo fmt --all`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked --no-fail-fast`. Run `bun test` and `bun run typecheck` only when `src/` or `tests/` change (unset `AC_ID` first).
- Use `export CARGO_TARGET_DIR=$PWD/native/target` and `-j 4` when the machine is free (`-j 2` when not). One heavy job at a time.
- Write a failing test first, and see it fail, for each behaviour change.
- Use an isolated display for GUI checks. Open a window on the user's screen only when the user agrees.
- Add one row for each item to the test queue. Mark a checklist item `[x]` only with a test or a recorded check, and update the header counts.
- Commit one module at a time. Use `feat(native)`, `fix(native)`, `perf(native)`, `test(native)` or `docs(native)` with the parity item IDs, and write the body in Simplified Technical English.
- Push and merge into `native-gpui` only with the user's approval (for this work the user approved pushes to `feat/native-wire-ui` and `native-gpui`).
- Log each finished task in WorkBrain (`log` skill).
