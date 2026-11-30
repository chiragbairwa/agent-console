# Native Agent Console in Rust and GPUI — Design

Date: 2026-11-26. Status: approved direction, phases 0 and 1 planned.

## 1. Decisions

These decisions come from the user on 2026-11-26.

| # | Decision |
|---|---|
| D1 | The desktop app is native on each OS: Linux, macOS and Windows. It uses Rust and GPUI. |
| D2 | The web UI (`web/`) stays. The console serves it only when the user asks for it with `agent-console serve` or `agent-console open --browser`. |
| D3 | `agent-console` with no command opens the native app. |
| D4 | GPUI comes from the Zed git repository, pinned to one commit (`rev`). The crates.io release `0.2.2` (2025-10-22) is too old. |
| D5 | The terminal engine is `alacritty_terminal`. `libghostty-vt` is the second choice. |

## 2. Why

Measured on Linux on 2026-11-26 with 6 workers (`ps`, `smaps_rollup`, `top`):

| Process | PSS | CPU |
|---|---|---|
| WebKitWebProcess | 402 MB | 23% of one core |
| Bun main | 94 MB | 23.5% |
| WebKitNetworkProcess | 17 MB | 1.5% |
| App total | 513 MB | about 48% |

Each worker tile runs one xterm.js terminal in WebKit. The cost grows by about 45 MB for each worker (estimate).

## 3. Targets

Measure with `native/scripts/measure.sh` (phase 0, task 4) at 6 streaming workers on the same Linux machine.

| Metric | Today | Phase 1 target (native UI + Bun core) | Phase 2 target (all Rust) |
|---|---|---|---|
| App PSS | 513 MB | 200 MB or less | 120 MB or less |
| App CPU | 48% of one core | 30% or less | 15% or less |
| Key-to-screen latency, focus terminal | not measured | 16 ms or less | 16 ms or less |

## 4. End state

```
agent-console (one Rust binary)
├── ac-core     workers, tmux, ssh hosts, store, guard, hooks, needs, steps
├── ac-term     PTY + alacritty_terminal grid
├── ac-server   HTTP + WebSocket contract (axum), MCP (rmcp), embedded web/ build
├── ac-ui       GPUI views: canvas, tiles, focus terminal, needs, tray
└── ac-cli      commands: (none) | open | serve | doctor | hook | mcp | rotate-token
```

- The native app runs the core in its own process. The UI reads the core directly, with no WebSocket and no JSON.
- The core always serves HTTP on `127.0.0.1:<port>`. Claude hooks, MCP and the web UI need it.
- `agent-console serve` runs the same core with no window and opens the browser page.
- When a console already runs on the port, a new `agent-console` opens a window as a client of it, over the HTTP and WebSocket contract.

## 5. The contract

The Bun server defines the contract today (`src/server.ts`, `src/types.ts`). The native UI in phase 1 and the Rust core in phase 2 must keep it exactly. The web UI then needs no change.

| Path | Kind | Notes |
|---|---|---|
| `/` `?token=` | GET | Sets cookie `ac_token`, redirects to `/app`. |
| `/app` | GET | The web UI. |
| `/api/*` | GET, POST | Routes in `src/server.ts` lines 86–282. Auth: `x-ac-token` header, `token` query or `ac_token` cookie. |
| `/ws/state` | WebSocket | First message: snapshot JSON. Then `StateEvent` JSON (`src/types.ts`). |
| `/ws/term/<id>` | WebSocket | Server to client: raw terminal bytes. Client to server: input bytes, `{"resize":[cols,rows]}`, `{"typing":1}`. |
| `/hook/<Event>` | POST | Claude hooks. `PreToolUse` waits with no time limit. |
| `/mcp` | POST | MCP over streamable HTTP. Header `x-ac-id`. |

Host check: the `Host` header must be `127.0.0.1:<port>`, `localhost:<port>` or a tunnel port.

## 6. Phases

Each phase ends with a gate. The next phase starts only after the user accepts the gate.

| Phase | Result | Gate |
|---|---|---|
| 0 Spike | GPUI window shows one live worker terminal from the Bun server. Builds on Linux, macOS and Windows. | Measured RAM and CPU. Keys and resize work. User says go or stop. |
| 1 Native shell | The native app replaces the Electrobun app. It is a client of the Bun server. Canvas, tiles, focus terminal, needs (Allow, Deny, Answer), send box, tray. Other screens open in the browser. | Phase 1 targets met. Electrobun app removed after user OK. |
| 2 Rust core | Rust replaces Bun: same contract, same CLI. Contract tests run against both servers. | All contract tests pass on the Rust core. Web UI works unchanged. |
| 3 Parity | Native views for Flow, lanes, Hosts, Add Worker, Send to Host, advisor and reviewer seats. | No screen needs the browser. |
| 4 Release | Packages: AppImage and `.deb`, signed `.dmg`, `.msi`. Bun and Electrobun removed from the release workflow. | Release workflow builds all three OSes. |

Phases 2 to 4 get their own plans after the phase 1 gate.

## 7. Windows

tmux has no native Windows build. Workers on Windows run in WSL tmux or on a remote host (SSH). The native app itself runs on Windows. Phase 0 checks that GPUI renders and takes keys there. A Windows worker without WSL is out of scope.

## 8. Risks

| Risk | Action |
|---|---|
| GPUI API changes between Zed commits. | Pin `rev`. Move it on purpose, one time each month. Keep GPUI code inside `ac-ui` only. |
| GPUI on Windows is the newest backend. | Build and run the spike on Windows in phase 0. |
| No GPUI docs. | Read the Zed `crates/terminal_view` source as the reference for a terminal view. |
| The contract drifts while two servers exist (phase 2). | One contract test suite, run against both servers in CI. |
| Rust is not on the build machine. | Phase 0 task 1 installs `rustup` after user OK. |

## Phase 0 result

Date: 2026-11-30. Branch `native-gpui`. GPUI and `alacritty_terminal` from Zed commit `cd585371e8`, Rust 1.100.0.

| Check | Result |
|---|---|
| Build on Linux (Ubuntu, GNOME Wayland, Intel Vulkan) | Pass. Release binary 44 MB. |
| Live terminal of a worker from the Bun server | Pass. The user checked the text, the keys and the resize on 2026-11-30. |
| Contract tests (fixtures, reconnect, term sockets) | Pass. 22 tests, plus 2 live tests against the Bun server. |
| macOS and Windows | Not run. CI builds them after the first push of `native-gpui`. |

Measured with `native/scripts/measure.sh` on the Linux release build, 1 worker:

| State | PSS | CPU |
|---|---|---|
| Idle | 79.5 MB | 0.3% of one core |
| Streaming, about 800 lines/s | 81.6 MB | 16.7% of one core |

The phase 1 target is 200 MB or less. The current app uses 513 MB at 6 workers.

Separate release line: the native app has its own version (`native/Cargo.toml`), its own tags (`native-vX.Y.Z`) and its own workflow (`native-release.yml`, pre-release only). The current app and its `v*` releases do not change.

Gate: the user said go on 2026-11-30.

## Phase 1 result

Date: 2026-11-30. Branch `native-gpui`, release `native-v0.2.0`. The native app is a client of the Bun server.

Measured with `native/scripts/measure.sh` on the Linux release build. The workers ran a stub agent. Each streaming worker printed about 200 lines/s in tmux.

| Case | App PSS | App CPU | Target |
|---|---|---|---|
| Idle, 3 tiles | 105 MB | 0.0% | — |
| 6 streaming workers | 96.8 MB | 2.2% of one core | 200 MB or less, 30% or less |
| 30 workers (6 streaming), all on screen | 110.5 MB | 3.5% of one core | below 100% of one core |

Done in phase 1: canvas with live tiles (move, resize, pan, zoom, Fit All, keys), focus terminal (history, paste, details, Interrupt, VS Code, Stop/Resume), Needs You (Allow, Deny, Answer, Open), command bar, Selection, Activity, tray, one running copy, window frame, server start.

Not in phase 1: plan Task 12 (the CLI opens the native app). It changes the current app, so it waits until `native-gpui` merges. The Electrobun app stays.

Gate: phase 2 (Rust core) starts under the user's goal of a full migration (2026-11-30).
