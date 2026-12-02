# Native UI: Idle CPU Rules from the Web Fix (2026-12-02)

Source: branch `fix/idle-cpu` (app `v0.7.2`) on `main`. That branch fixes the idle CPU load of the Electrobun desktop app. The diagnosis is in `docs/reports/2026-12-02-desktop-idle-cpu.md` on that branch.

This note lists the same rules for the native GPUI app on `native-gpui`. Use it when you change `native/crates/ac-ui`. No native code is changed by this note.

## What the web fix changes

| # | Web change | Commit on `fix/idle-cpu` |
|---|---|---|
| 1 | The "running" status dot is static (a ring). There is no endless CSS animation. A test blocks a new one. | `46d630d` |
| 2 | Nothing animates when the window is not in use. Fix 1 covers this: no endless animation remains. | `46d630d` |
| 3 | The focus terminal cursor blinks only while the terminal has the keyboard focus. | `265ff6c` |
| 4 | DOM writes with an unchanged value are skipped (`web/dom.ts`: `setText`, `setClass`, `setHTML`). | `256ceff` |
| 5 | Native Wayland for the Electrobun window was tested and is not used. See "Wayland" below. | none |

Measured on the old build (2026-12-02): the blink kept WebKit at about 60 frames each second. The load was about 125 % to 148 % of one core. With the animation off (reduced motion), the load was about 27 %.

## Status (2026-12-02)

- [x] Rule 1: no endless animation. `ac-ui` has no `with_animation`. The status dot is static.
- [ ] Rule 2: cursor blink only with focus. The native terminal has no blink now. Apply the rule when a blink is added.
- [x] Rule 3: notify only on a real change. `Console::apply` returns `Changed::None` for an event that changes nothing; the canvas then does not call `cx.notify()`.
- [x] Rule 4: measured for `native-v0.3.0`: 0.25 % steady, 4.1 % in the first minute (see the release notes).

## Rules for the native UI

### Rule 1: No endless animation (matches web fixes 1 and 2)

- Status now: `theme::status_color` (`native/crates/ac-ui/src/theme.rs:50`) gives a static fill. There is no `with_animation` in `ac-ui`. Keep it like this.
- Do not add a pulse, a spinner or a blink for the `Running` status. Show the state with colour or a ring.
- An animation must stop by itself. `start_anim` in `canvas.rs:368` does this correctly: the 16 ms loop ends when no pulse and no "talking" wire is left. Use the same pattern for each new animation.

### Rule 2: Cursor blink only with focus (matches web fix 3)

- When the native terminal draws a cursor, blink it only while the terminal view has the keyboard focus and the window is active.
- Stop the blink timer on focus out. Do not run a timer that only redraws the same frame.

### Rule 3: Notify only on a real change (matches web fix 4)

- Status now: `on_event_inner` in `native/crates/ac-ui/src/canvas.rs:333` calls `cx.notify()` for each state event (`_ => cx.notify()`). The full canvas then renders again.
- `Console::apply` in `native/crates/ac-client/src/model.rs:86` returns `Changed::Worker(id)` also when the new worker is equal to the stored one.
- To do: in `model.rs`, compare the new worker with the stored worker. Return `Changed::None` (new variant) when they are equal. In `canvas.rs`, do not call `cx.notify()` for `Changed::None`. Do the same for `Steps`, `Needs` and `Links` when the value did not change.
- Add a unit test in `ac-client` for "same worker twice gives `Changed::None`".

### Rule 4: Measure idle CPU before a native release

- Open the app with 3 running workers. Do not touch it for 60 s.
- Run `pidstat -u -p <ac-ui pid>,<gnome-shell pid> 5 12`.
- Target: below 5 % of one core for `ac-ui` when idle and visible.
- Write the result in the release notes `native/release-notes/native-vX.Y.Z.md`.

## Wayland

- GPUI draws through Wayland directly, so the native app does not have the Xwayland cost.
- The Electrobun app is forced to X11: `libNativeWrapper.so` calls `setenv("GDK_BACKEND", "x11", 1)` in `initializeGTK()`.
- An `LD_PRELOAD` test on 2026-12-02 changed this value to `wayland`. The window opened on native Wayland and looked normal. But the bun main thread then ran at about 50 % to 82 % of one core with the window maximised, and it did not sleep. The cause was not found (no `ptrace` or `perf` access). Thus the Electrobun app stays on X11.
