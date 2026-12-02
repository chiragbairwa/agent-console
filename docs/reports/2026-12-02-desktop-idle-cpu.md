# Desktop App Idle CPU: Diagnosis (2026-12-02)

Scope: the installed Electrobun desktop app (`~/.local/share/dev.agentconsole.desktop/stable`, Electrobun 2.0.7, native wrapper 1.0.2, WebKitGTK 2.52.6, Mesa 26.3.1, Iris Xe). Read-only diagnosis. No code change. No app restart by Claude.

## Result

The app uses about 1.2 to 1.5 CPU cores when the user does nothing. The main cause is the infinite CSS blink on the "running" status dot. This animation makes WebKit paint a new frame on each display refresh (about 60 frames each second). Each frame then goes through four processes: WebKitWebProcess, bun (GTK UI process), Xwayland, and gnome-shell. The app uses Xwayland because Electrobun forces `GDK_BACKEND=x11`.

Stop the infinite animation and the idle load goes down from about 145 % to about 27 % of one core (measured).

## Measurements

All numbers are `pidstat` averages over 5 s samples. 100 % is one core.

| Condition | Xwayland | bun | WebKitWebProcess | gnome-shell | Total |
|---|---|---|---|---|---|
| Window visible, 60 s (13:40) | 54 % | 26 % | 23 % | 22 % | ~125 % |
| Window hidden, 60 s (13:45) | 0 % | 1.4 % | 0.4 % | 6 % | ~9 % |
| Visible, GNOME animations on (13:56) | 56 % | 30 % | 25 % | 37 % | ~148 % |
| Visible, GNOME animations off (13:57) | 9 % | 7 % | 4 % | 7 % | ~27 % |
| Visible, GNOME animations on again (13:58) | 56 % | 30 % | 19 % | 35 % | ~140 % |

- The console server (`agent-console serve`) uses about 1 %. The server polling (tmux, status pushes) is not the cause.
- GNOME "animations off" sets `prefers-reduced-motion: reduce` in WebKit. `web/styles.css:164` then removes the blink. The A/B test ran two times with the same result.
- Thread wakeups (from `/proc/<pid>/task/*/status`, 10 s): WebKit `ThreadedCompositor` 113/s, bun `VBlankMonitor` 47/s + 11/s, bun main thread 385/s, Xwayland 280/s. This agrees with a frame on each vsync.
- At the time of the test, 3 workers had the status `running`. Each one shows at least one blinking dot.
- `strace` and `perf` were not available: `kernel.yama.ptrace_scope=1` and `perf_event_paranoid=4`. The wakeup counts replace them.

## Causes, ranked

### 1. Infinite CSS blink on "running" dots (measured, about 80 % of the load)

- `web/styles.css:72`: `.s-running{...;animation:blink 1.2s infinite}`.
- The class is set in `web/app.ts:130` (canvas node), `web/app.ts:582` (focus header), `web/app.ts:592` (focus thumbs), `web/flow.ts:214` (flow list), and `web/hosts.ts:50` (a host in the `connecting` state).
- A worker is `running` for most of the day. Thus the animation almost never stops.
- An opacity animation is cheap inside WebKit, but WebKit still sends a full frame to the UI process on each vsync. On this window path, the frame cost is high (see cause 2).

### 2. Electrobun forces X11, so each frame goes through Xwayland (measured)

- `libNativeWrapper.so`, function `initializeGTK()` at offset `0x11c91c`: `setenv("GDK_BACKEND", "x11", 1)` before `gtk_init`. The overwrite flag is 1, so a user value such as `GDK_BACKEND=wayland` has no effect.
- The wrapper also uses Xlib directly (`XSetErrorHandler`, X11 window creation, `_NET_WM_ICON`, `_MOTIF_WM_HINTS`).
- Evidence: `xprop` shows the window "Agent Console" with `_NET_WM_PID=4816` on Xwayland. The WebKitWebProcess environment has `GDK_BACKEND=x11`. The bun start environment does not have it.
- Effect: each frame is copied from the X11 window into a Wayland buffer by Xwayland, and gnome-shell composites it again. Xwayland alone uses about 55 % of a core at 60 frames each second.

### 3. Other visible-idle repaints (inferred, about 18 % of a core)

- With the blink off, the visible window uses about 27 %. The hidden window uses about 9 %. The difference comes from other repaints.
- Possible sources: state pushes on `/ws/state` that call `markNode` and redraw cards; the 2 s xterm cursor blink in the focus terminal (`web/term.ts:106`, `cursorBlink: true`); `refreshLinked()` every 5 s (`web/app.ts:114`).
- Not measured one by one.

### Not a cause

- Mesa 26.3 and the GPU path: Xwayland, bun and WebKitWebProcess all use the Iris Xe render node (`/dev/dri/renderD128`) with `libgallium-26.3.1`. There is no software (llvmpipe) fallback. The load follows the frame count, not the driver. There is no baseline from before the upgrade, so a small change in the cost of each frame cannot be excluded.
- WebKit or Skia environment settings: the app processes have no `WEBKIT_*` or Skia variables. The daily note of 11:15 says that no WebKit change was made (WebKitGTK 2.52.6, Skia is the default).
- Desktop main process timers: only `saveFrame` every 3 s (`desktop/src/bun/index.ts:97`). It writes the file only when the frame changes. The cost is negligible.
- Hidden window: WebKit already stops painting, and the page already pauses terminals on `visibilitychange` (`web/app.ts:973`).

## Proposed fixes

| # | Fix | Where | Expected saving | Evidence |
|---|---|---|---|---|
| 1 | Replace the infinite CSS blink with a static "running" style (for example a ring or a solid colour), or toggle a class from one shared JS timer every 1.2 s | `web/styles.css:72`, one timer in `web/app.ts` | ~1.1 to 1.2 cores (145 % → ~27 %) | Measured with the reduced-motion A/B test |
| 2 | Stop all status animation when the window does not have focus (`blur`/`focus` events set a class on `<body>`) | `web/app.ts`, `web/styles.css` | Same as fix 1 when the window is visible but not in use | Inferred from fix 1 |
| 3 | Set `cursorBlink` only while the focus terminal has keyboard focus | `web/term.ts:106` | A few % while the focus view is open | Inferred |
| 4 | Do not redraw cards when a state push has no change for that card | `web/app.ts` (`markNode`) | Part of the remaining ~18 % | Inferred, measure first |
| 5 | Native Wayland window: patch Electrobun to keep `GDK_BACKEND` when the user sets it, and to not require X11 | Electrobun upstream (`initializeGTK`) | Removes the Xwayland hop: lower cost for each frame, not fewer frames | Not possible now: the wrapper uses Xlib calls |

Not recommended:

- `WEBKIT_DISABLE_COMPOSITING_MODE=1`: the animation still makes a frame on each vsync. The setting moves work to the CPU and does not remove the cause.
- A test with `animation: blink 1.2s steps(2) infinite` is possible, but WebKit can still tick each vsync for a stepped animation. Measure before you use it.

## Method notes

- 13:53:51: the bun log shows a new window. The WebKitWebProcess PID changed from 5386 to 31523. This is a new window from the tray, not a crash.
- The GNOME setting `org.gnome.desktop.interface enable-animations` was set to `false` for about 60 s two times, and then set back to `true`. The final value is `true`.
- Raw files are in the session scratchpad: `pidstat-visible.txt`, `pidstat-min.txt`, `pidstat-reduced.txt`, `nw.dis`.

## Follow-up: fixes made (branch `fix/idle-cpu`, v0.7.2)

The user approved fixes 1 to 5 on 2026-12-02.

| # | Fix | Commit | Status |
|---|---|---|---|
| 1 | The running dot is static (a ring in `--run` colour). The blink and its reduced-motion rule are removed. `tests/web-idle.test.ts` blocks an endless animation in `styles.css`. | `46d630d` | Done, tests pass |
| 2 | Pause on blur: fix 1 covers it, because no endless animation remains. | `46d630d` | Done by fix 1 |
| 3 | The focus terminal starts with `cursorBlink: false`. The xterm input turns the blink on with `focus` and off with `blur`. | `265ff6c` | Done, unit test for the helper |
| 4 | `web/dom.ts` (`setText`, `setClass`, `setHTML`) skips unchanged writes in `renderNode`, `renderFocus`, canvas wires, minimap and the KPI strip. | `256ceff` | Done, unit tests |
| 5 | Native Wayland test with an `LD_PRELOAD` shim (see below). | none | Tested, not used |

The real saving is not measured yet. It needs `bun run install-bin`, a restart of the console server, and a rebuild of the desktop app. The user decides when.

### Fix 5: Wayland test result

- A small `LD_PRELOAD` library replaced the `setenv("GDK_BACKEND", "x11", 1)` value with `AC_GDK_BACKEND=wayland`.
- A second app copy ran with its own config folder (own socket, same server). The user's window was not touched.
- Result: the window opened on native Wayland (the WebKitWebProcess had `GDK_BACKEND=wayland`, and the X11 client list did not show it). The user confirmed that the page looked normal.
- Problem: with the window maximised, the bun main thread used about 50 % to 82 % of one core. Most context switches were non-voluntary, so the thread did not sleep. On X11, the same thread used about 26 %. The cause was not found, because `ptrace`, `/proc/<pid>/syscall` and `perf` are blocked.
- Decision: keep X11. After fix 1, the idle frame rate is close to zero, so the cost of each frame matters less.
- After the test copy was stopped, its WebKitWebProcess aborted (apport report). This is expected when the parent process is killed.

### Test run

- `bun test`: 662 pass, 1 skip, 2 fail. The 2 failures are in `tests/server.test.ts` (`/api/external`). They fail the same way on `main` without these changes.
- `bun run typecheck`: pass.

### Measured saving (v0.7.2 installed, 2026-12-02)

| Condition | Xwayland | bun | WebKitWebProcess | gnome-shell | Server | Total |
|---|---|---|---|---|---|---|
| Before (v0.7.1), visible, idle | 54 % | 26 % | 23 % | 22 % | 1 % | ~125 % to 148 % |
| v0.7.2, visible, this session running | 18 % | 10 % | 16 % | 13 % | 1 % | ~58 % |
| v0.7.2, visible, maximised, no input | 1.3 % | 2.7 % | 1.5 % | 1.0 % | 0.5 % | ~7 % |

- The second row is not idle: a running Claude session redraws its terminal (spinner, timer, output) while it works.
- The third row is the idle load after the fix: about 7 % of one core, a saving of about 1.2 to 1.4 cores.

### v0.7.3: readable faint text (branch `fix/term-contrast`)

- Claude Code draws some text (for example the question of a choice dialog) in a faint dark colour. It was almost unreadable on the dark terminal.
- Both terminals now set the xterm option `minimumContrastRatio: 4.5` (`web/termopts.ts`).
