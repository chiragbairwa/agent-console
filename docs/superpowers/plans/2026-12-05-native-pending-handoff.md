# Handoff: Pending Native Work (updated 2026-12-06)

Use this file to continue the native Rust + GPUI app. It records the verified parity milestone and the checks still open.

## Local branch and verification

- The isolated-input milestone was `native-gpui` at `9973daa`, eight local commits ahead of `origin/native-gpui` when the checks finished. The local remote-tracking ref advanced to the separate CI fix `04fe7e4` before this handoff commit. This handoff update is local.
- Work in the main checkout. Do not make a worktree.
- The native version remains `0.3.0` in `native/Cargo.toml`. The next version and release tag are pending.
- The [parity checklist](../specs/2026-11-30-native-rust-gpui-parity-checklist.md) records the latest counts and the remaining GNOME Wayland checks.
- The [test queue and bulk gate log](2026-12-05-native-test-queue.md) runs through row 34. For rows 33–34, the locked release build, formatting, and Clippy passed. The workspace gate recorded **927 passed, 0 failed, 2 ignored**.
- Phase 4 on-screen checks and their findings: `docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`.
- Benchmark record (B6 closed): `docs/superpowers/plans/2026-11-30-native-core-phase2.md`.
- Project rules: `AGENTS.md` (`CLAUDE.md` is a symlink to it). Native rules are in the section "Native app (Rust + GPUI)".
- Untracked and not related: `.archify/`, `docs/agensi/`. Do not commit them.

## Work that is done (do not repeat)

- Phases 1–3 of `2026-12-05-native-completion-handoff.md`: modules A (except A13), B, C, D, E, F, G are done.
- Phase 4 Xvfb checks covered H, I, J, K, L and M. L12 remains open for a real SSH host.
- K13 passed on X11 in the canvas terminal and in focus mode. The raw PTY received the exact shell-quoted path, including the escaped apostrophe and trailing space. GNOME Wayland delivered the file-drop event, but the scratch terminal did not record the expected quoted path. [Raw captures, XDND logs, fixture, and checksums](../evidence/2026-12-06-native-input/k13/README.md).
- L5 passed in the focus terminal. The X11 probe verified exact bracketed and plain paste bytes and updates to `lastUserInputAt`. The GNOME Wayland probe confirmed that the pasted marker arrived inside the bracketed paste sequence. [Raw captures, clipboard logs, and checksums](../evidence/2026-12-06-native-input/l5/README.md).
- K5 mouse reports and the phase 4 GUI fixes passed. P5 Retry recovered from an occupied port in the original process on Xvfb. P6 verified the Linux icon sizes in the Debian package and the macOS iconset.
- B6: the canvas repaints the boxes at most every 200 ms. Real display: 99.5 MB idle, 108.3 MB and 13.7 % CPU when six sessions stream. The Electrobun app took 341.5 MB idle, 422.0 MB and 79.8 % CPU (4 sessions).

## Pending work

### 1. User check of the window frame (first)

P7 frame unit tests and forced-frame button rendering passed on Xvfb. The app draws its Linux frame in `native/crates/ac-ui/src/frame.rs`. GNOME Wayland confirmed moves, maximize, minimize, close, and tray registration after close. Restore, edge and corner resizing, the cursor changes, and the appearance of the shadow and corners still need confirmation.

The five checks are:

1. A drag on the empty part of the top bar moves the window.
2. A double-click on the top bar maximizes and restores the window.
3. Minimize, maximize (restore) and close work. Close keeps the app in the tray.
4. Each edge and each corner resizes the window. The cursor changes on the edges.
5. The shadow and the rounded corners show. They go away when the window is maximized or tiled.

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

### 3. Desktop shell (part P)

| Item | Verified locally | Pending |
|---|---|---|
| P2 | All four tray actions passed with private D-Bus and Xvfb. Closing the window kept the process and server alive. Quit left the fake advisor's tmux session running. | macOS and Windows tray checks. |
| P3 | X11 and GNOME Wayland captured activation requests. After close, a second launch reopened the window in the original process. Electrobun shares the Unix socket name `desktop.sock`. | GNOME foreground focus and macOS activation. |

### 4. Packaging and release (part Q and A13)

| Item | Current status | Pending |
|---|---|---|
| Q1 | The native release workflow builds, verifies, and stages the Debian package and AppImage. Its Linux steps passed all 13 package checks locally. | GitHub-hosted Linux release job. |
| Q2 | The workflow defines an ad hoc signed arm64 DMG and arm64 and x64 Darwin CLI archives. Local checks covered bundle staging with stand-ins for Apple tools and archive extraction with a Linux fixture. | Hosted macOS jobs and validation of all three outputs, Finder launch, Gatekeeper, Developer ID signing, and notarization. |
| Q3 | The workflow defines an unsigned x64 MSI with WiX and a payload extraction smoke test. Linux `wixl` built a fixture MSI and `msiextract` recovered its payload byte for byte. | Hosted Windows WiX build and extraction, interactive install, Start menu launch, uninstall, and tmux and worker behavior on Windows. |
| Q4 | Complete. The native workflow generates and verifies one `SHA256SUMS` manifest. The exact step passed locally for the Debian package, AppImage, and combined Linux tarball. | Hosted execution with the staged release assets. |
| Q5 | The native workflow reads `native/release-notes/native-vX.Y.Z.md` and validates the tagged version. Top-level `release-notes/` belongs to the legacy release. | The deferred native version step, release notes, and annotated tag. |
| Q6 | Complete. The native release workflow uses Cargo, checked-in browser assets, and Python for the Linux package smoke test. The separate legacy `.github/workflows/release.yml` still builds the Bun and Electrobun app. | |
| A13 | Linux `--help` checks passed for the combined desktop executable and standalone CLI. | Hosted macOS and Windows builds and manual desktop checks. |

The branch CI workflow in `.github/workflows/native.yml` runs the Rust checks for `native-gpui`. The separate `.github/workflows/native-release.yml` runs on `native-v*` tags and creates a prerelease. Hosted Linux, macOS, and Windows verification of the current local work is still pending.

### 5. Native release step

The changes since `native-v0.3.0` include new features. The user approved the local `0.3.0` → `0.4.0` release after verification. The release uses `native/Cargo.toml`, `native/Cargo.lock`, the commit `chore(native): release native-v0.4.0`, the annotated tag `native-v0.4.0`, and `native/release-notes/native-v0.4.0.md`. Keep the tag local.

## Tools and scripts

- `native/scripts/gui-lab.sh start|app|quit|stop`: the app on an isolated Xvfb display with a private config, tmux socket, port, a fake `claude` and `codex`, and fakes for the browser and the editor. `source /tmp/opencode/gui-lab/lab.env` gives `DISPLAY`, the port and an `api` function.
- `native/scripts/xdo.py`: XTest clicks, drags, keys, wheel and screens (PNG). `mclick X Y shift` holds a modifier.
- `native/scripts/bench-linux.sh`: the benchmark. `REAL=1` uses the current display (opens a window on the user's screen; ask first). `ELECTROBUN=1` measures the Electrobun app.
- `native/scripts/verify-linux-packages.sh` and `package-linux.sh`: the Linux packages and their checks.
- `AC_DEBUG_RENDER=1` prints the renders per second. `AC_FORCE_CSD=1` shows the title bar buttons on Xvfb.
- Xvfb and appimagetool are not installed on this machine. The session of 2026-12-05 put them in `/tmp/opencode`, which a restart clears. To get them again:
  - Xvfb: `cd /tmp/opencode && mkdir -p xvfb && cd xvfb && apt-get download xvfb && dpkg-deb -x xvfb_*.deb root`, then use `XVFB=/tmp/opencode/xvfb/root/usr/bin/Xvfb`.
  - appimagetool: the commands below restore the x86-64 build used by the release workflow and check its SHA-256 before use.
- `perf` does not work here (`perf_event_paranoid` is 4). Use the render counter and the benchmark.

Run the lab from the repository root. Use a subshell for `lab.env` so the temporary home, tmux socket, and display settings stay within it. For click coordinates, capture the lab window first.

```bash
mkdir -p /tmp/opencode
export APPIMAGETOOL=/tmp/opencode/appimagetool-x86_64.AppImage
curl --fail --location --output "$APPIMAGETOOL" \
  https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
printf 'ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0  %s\n' \
  "$APPIMAGETOOL" | sha256sum --check --strict && chmod +x "$APPIMAGETOOL"
```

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
- The current handoff is local. Obtain the user's approval before pushing or merging.
- Log each finished task in WorkBrain (`log` skill).
