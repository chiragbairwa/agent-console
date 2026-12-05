# Native Rust + GPUI App — Feature Parity Checklist

Date: 2026-11-30. Base: app version `0.7.0` (commit `f97a592`).
Related: [design](2026-11-26-native-rust-gpui-design.md), [phase 0–1 plan](../plans/2026-11-26-native-shell-phase0-1.md).

## How to use this list

- The Rust + GPUI app must do every item in parts A to N, P and Q. The behaviour must be the same as in `0.7.0`.
- Part O lists improvements. They are optional. Do each one only after the user accepts it.
- Each item names the source file of `0.7.0` that defines the behaviour. Read that file before you port the item.
- Mark an item `[x]` only when a test or a manual check on the native app proves it.
- Column "Phase" uses the phases of the design: 1 = native shell, 2 = Rust core, 3 = parity, 4 = release.

Status markers: `[ ]` not started, `[~]` partly done or blocked, `[x]` done and verified.

**Status 2026-12-06** (based on `native-v0.3.0` plus the native UI wiring, B5 contract checks phases 1 to 3 of the completion handoff and the phase 4 Xvfb checks): **129 done, 14 partly done, 0 not started** (143 items).

- A core item (parts A to G, I, J, N) is `[x]` when Rust tests in `ac-core`, `ac-server` or `ac-cli` prove it. The desktop uses direct Rust state, terminal and request dispatch for a locally owned service. It connects to an existing server over HTTP/WebSocket. Packaging and performance remain part of batch B6 (`docs/superpowers/plans/2026-11-30-native-core-phase2.md`).
- The app uses `toolbar` and saves the theme through `restore`. The remaining canvas restore and screens listed below still need wiring or verification.
- Open review findings: `docs/superpowers/reviews/2026-12-02-codex-phase2-b1-b4.md`.

---

## A. CLI and process model (`src/cli.ts`, `src/serve.ts`, `src/open.ts`, `src/appwindow.ts`) — phase 2

- [x] A1. `agent-console` with no command starts the server and opens the app. Today it opens the desktop app, or the browser app window when no desktop app is installed.
  - Status 2026-12-05: the release executable with no command started the Rust service and showed the canvas on isolated Xvfb (`bench-linux.sh`). The deb carries the same file (`verify-linux-packages.sh`).
- [x] A2. `agent-console serve` runs the server with no window.
  - Status 2026-12-05: process test `serve_runs_the_server_and_opens_no_window_when_a_page_reconnects` (`3ffe417`).
- [x] A3. `--no-open` starts the server and opens no window.
  - Status 2026-12-05: the desktop executable passed the shared `serve --no-open` e2e without a display.
- [x] A4. `agent-console open` opens the app and starts the console first when it is not running. `open --browser` opens the browser app window.
  - Status 2026-12-05: process test `open_starts_the_console_first_then_opens_the_desktop_app` covers `open` and `open --browser` with fake launchers (`3ffe417`).
- [x] A5. Browser app window: Chrome, Edge, Chromium or Brave with `--app`. A normal tab when no Chromium browser exists. WSL uses Edge on the Windows side.
- [x] A6. `agent-console install-launcher` adds "Agent Console" to the Linux app menu.
- [x] A7. `agent-console doctor` checks: tmux version, config folder, `roots` and `advisorCwd` readable (macOS warning), port free or used by the running console.
- [x] A8. `agent-console doctor --host <id>` checks one remote host.
- [x] A9. `agent-console rotate-token` makes a new token.
- [x] A10. `agent-console hook` and `agent-console mcp` stay as legacy commands. Sessions that started before HTTP hooks and HTTP MCP still use them.
- [x] A11. `help`, `-h`, `--help` print the usage.
  - Status 2026-12-05: process test of `help`, `-h`, `--help` and a bad command (`3ffe417`).
- [x] A12. The process reads the `PATH` of the login shell (nvm, fnm, volta, asdf installs of `claude`).
- [~] A13. One executable file for each OS.
  - Status 2026-12-06. The combined `ac-ui` binary (`agent-console-desktop`) opens the desktop with no arguments and handles explicit CLI commands such as `serve`, `doctor` and `--help`. The `ac-cli` binary (`agent-console`) starts the server with no arguments and supplies the standalone CLI archives. Its `open` command can use `AGENT_CONSOLE_DESKTOP` to point to the bundled desktop executable. Linux help checks passed for both binaries. Hosted macOS and Windows builds and manual desktop checks are pending.

## B. Config, state and files (`src/paths.ts`, `src/store.ts`, `src/dirs.ts`) — phase 2

- [x] B1. `~/.config/agent-console/config.json`, all keys optional: `roots`, `port` (7878), `advisorCwd`, `guardPatterns`, `templates`, `hookTimeoutSec` (590), `advisorDigestMin` (5), `agents`, `defaultWorkerAgent`, `advisorAgent`, `hosts`.
  - Status 2026-12-05: review #16 (`c941ca9`) and #20 (`8ad0d32`) fixed. The 0.7.0 fixture loads every key.
- [x] B2. Default `roots` and `advisorCwd` = the Desktop folder: OneDrive Desktop or `%USERPROFILE%\Desktop` (Windows), `~/Desktop` (macOS), `XDG_DESKTOP_DIR` or `~/Desktop` (Linux), else home.
- [x] B3. Token file `~/.config/agent-console/token`, mode 0600.
- [x] B4. `state.json`: workers, positions, sizes, links, cut links, activity, steps. Writes are debounced. A flush runs on exit.
  - Status 2026-12-05: `state_writes_are_debounced_200_ms_and_flush_writes_at_once` (`8ad0d32`).
- [x] B5. Per-session folder `sessions/<id>/` with the hook settings and the MCP config. The app passes them with `--settings` and `--mcp-config`. The app never changes `~/.claude/settings.json`.
- [x] B6. The file format of `config.json` and `state.json` stays the same. A `0.7.0` user upgrades with no data loss.
  - Status 2026-12-05: a raw 0.7.0 `config.json` and `state.json` fixture loads, saves hosts and saves the state with no loss (`8ad0d32`).

## C. HTTP and WebSocket contract (`src/server.ts`, `src/types.ts`) — phase 2

- [x] C1. `GET /?token=` sets the `ac_token` cookie and redirects to `/app`.
- [x] C2. Auth by `x-ac-token` header, `token` query or `ac_token` cookie.
- [x] C3. Host header check: `127.0.0.1:<port>`, `localhost:<port>` or a tunnel port. The server listens on `127.0.0.1` only.
- [x] C4. `/manifest.webmanifest` and `/icon.svg` (PWA install).
- [x] C5. `GET /api/health`, `/api/state`, `/api/dirs`, `/api/branches`, `/api/agents`, `/api/repos`, `/api/hosts`, `/api/external`, `/api/workers`.
  - Status 2026-12-05: review #18 fixed. `GET /api/workers` routes tested (`63c22b1`).
- [x] C6. `POST /api/hosts` (save list, `import`, `<id>/check`, `<id>/connect`, `<id>/disconnect`, `<id>/shell`).
  - Status 2026-12-05: disconnect route tested with its state reply (`63c22b1`).
- [x] C7. `POST /api/hook`, `/api/tool`, `/api/send`, `/api/links` (connect, `cut`), `/api/needs/<nid>`, `/api/advisor`, `/api/reviewer` (`remove`, `swap-roles`), `/api/external`.
  - Status 2026-12-05: review #19 fixed and tested (`63c22b1`).
- [x] C8. `GET /api/workers/<id>/transcript`, `/docs`, `/send-preview`.
  - Status 2026-12-05: transcript, send-preview and docs field order tested; review #18 fixed (`63c22b1`).
- [x] C9. `POST /api/workers` (spawn) and `POST /api/workers/<id>/<action>`: `move`, `resize` (`reset`), `interrupt`, `stop`, `restart` (`resume`), `remove`, `send` (Send to Host: `to`, `brief`, `folder`), `open-editor`.
  - Status 2026-12-05: route test covers interrupt, stop, restart with and without resume, open-editor and remove (`63c22b1`).
- [x] C10. `/ws/state`: first message `snapshot` (with `version`), then the events `worker`, `removed`, `links`, `needs`, `pulse`, `activity`, `queued`, `steps`, `host`.
  - Status 2026-12-05: `ws_state_carries_every_event_type` covers all ten event types; the host event has its own test (`63c22b1`).
- [x] C11. `/ws/term/<id>`: raw bytes out; input bytes, `{"resize":[c,r]}` and `{"typing":1}` in.
  - Status 2026-12-05: output, input, control frames and the late-viewer screen tested. Review #7 fixed: bounded viewer queue (`63c22b1`).
- [x] C12. `/hook/<Event>` for Claude HTTP hooks. `PreToolUse` waits with no time limit.
  - Status 2026-12-05: waiter registration fixed and tested. Fractional timeout (#16) fixed and tested (`c941ca9`).
- [x] C13. `/mcp`: MCP over streamable HTTP, header `x-ac-id`.
  - Status 2026-12-05: review #12, #13 and #14 fixed and tested through the HTTP entry point (`63c22b1`).
- [x] C14. `/view/<hex>/<id>/<path>`: file viewer content on a separate sandbox origin.
- [x] C15. Error codes and error texts stay the same (the web UI and the tests read them).
  - Status 2026-12-05: the shared e2e test checks seven errors on both binaries. `remaining_error_responses_match_0_7_0` checks ten more (`63c22b1`).
- [x] C16. One contract test suite runs against the Bun server and the Rust server.
  - Status 2026-12-05: Bun and Rust builds each pass `tests/e2e.test.ts` (21 assertions) and both live-client tests.

## D. Sessions, tmux and agents (`src/workers.ts`, `src/tmux.ts`, `src/pty.ts`, `src/agents/*`) — phase 2

- [x] D1. Each session runs in tmux socket `-L agent-console`, session `ac-<id>`. Manual attach works.
- [x] D2. Sessions keep running when the app or the server stops. On start, the app finds the existing sessions (`discover`).
- [x] D3. Roles: one advisor, at most one reviewer, many workers, shell boxes.
- [x] D4. Status values: `running`, `needs-you`, `waiting`, `done`, `idle`, `stopped`.
- [x] D5. Spawn: name, repo, optional prompt, template, agent, agent options, host.
- [x] D6. Worktree spawn: new branch from a base branch (local or remote branch list).
- [x] D7. Stop, interrupt (Esc to the agent), remove, restart with resume, restart fresh, resume last session.
  - Status 2026-12-05: Resume Last Session and Start Fresh tested on a stopped worker (`6fe4db6`).
- [x] D8. Claude adapter: `--settings`, `--mcp-config`, permission mode from the template, resume by session id.
- [x] D9. Codex adapter: model and reasoning options, bypass mode, trust for the folder, rules through `developer_instructions`, resume.
- [x] D10. Fail-closed guard for Codex: no answer from the console = deny.
- [x] D11. OTel: add `agent.role`, `agent.name`, `agent.repo` to `OTEL_RESOURCE_ATTRIBUTES`.
- [x] D12. Error text in the box when the agent is not on `PATH`, when it exits at once, and when macOS blocks a folder.
- [x] D13. Slug and unique id rules for names (`src/slug.ts`).

## E. Hooks, guard and Needs You (`src/hookserver.ts`, `src/guard.ts`, `src/hook.ts`) — phase 2

- [x] E1. Hook events: `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Notification`, `Stop`, `SubagentStop`, `SessionEnd`.
- [x] E2. `SessionStart` uses a `curl` command hook (Claude skips HTTP hooks on that event).
- [x] E3. Bash fail-safe: removed in v0.7.1. Do not port it. The HTTP PreToolUse hook is the only guard.
- [x] E4. Default guard patterns: `git push`, `az pipelines … run`, `az pipelines runs … approv…`, `terraform apply`. Plus `guardPatterns` from config. A bad regex is skipped.
- [x] E5. A guarded command waits for Allow or Deny. `hookTimeoutSec` sets the limit.
  - Status 2026-12-05: waiter registers before publication. Fractional timeout (#16) fixed and tested (`c941ca9`).
- [x] E6. Need kinds: `guard` (Allow, Deny), `question` (Answer text), `permission` (Open the terminal), `waiting`.
  - Status 2026-12-05: one route test covers the four kinds (`c941ca9`). A short GUI check of the four need cards is in the phase 4 list.
- [x] E7. Needs clear when the session moves on (for example, a new prompt or a tool end).
- [x] E8. Tool start and tool end tracking, used by the message queue (H3).

## F. MCP tools and roles (`src/tools.ts`, `src/mcp.ts`) — phase 2

- [x] F1. Advisor tools: `list_workers`, `read_worker`, `send_to_worker`, `spawn_worker`, `stop_worker`, `interrupt_worker`, `connect`, `disconnect`, `ask_user`, `ask_second_opinion`.
- [x] F2. Reviewer tools: `list_workers`, `read_worker`, `advise`.
- [x] F3. Worker tools: `send_message`, `list_connections`.
- [x] F4. Every call is checked against the role table first. Same refusal texts.
- [x] F5. The advisor cannot re-make a link that the user cut.
- [x] F6. The reviewer links only to the advisor. `ask_second_opinion` with no reviewer gives the same error text.
- [x] F7. MCP server name `agent-console`, version = app version.

## G. Links and messages (`src/workers.ts`) — phase 2

- [x] G1. Links between boxes, made by the advisor or by you. Cut links are kept in `cut`.
- [x] G2. A message from a box to a box needs a link (except advisor to worker).
- [x] G3. Pulse event on each message (the canvas animates the link).
  - Status 2026-12-05: review #10 closed. Pulse publishes under the registry lock. Order and lag tests pass (`e068589`).
- [x] G4. Messages are one line. Line breaks and control characters become spaces or are removed.
- [x] G5. Reviewer answers arrive at the lead as `[from Reviewer] …`.

## H. Command bar and delivery (`web/app.ts`, `src/workers.ts`) — phase 1 (UI), phase 2 (core)

- [x] H1. Plain text goes to the advisor. `@name text` goes to one worker. `@reviewer text` goes to the reviewer.
  - Status 2026-12-05: Xvfb GUI check passed for plain text, `@name` and `@reviewer` (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] H2. With a selection, the text goes to each selected box.
- [x] H3. Queue: a message waits while the user types in that box or a tool runs. The box shows the queued count.
  - Status 2026-12-05: Xvfb GUI check passed: "1 queued" on a busy box (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] H4. A linked session refuses send with "type in its own tab, or Move into Console".
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).

## I. Advisor and reviewer seats (`src/advisor.ts`, `src/digest.ts`) — phase 2 core, phase 3 UI

- [x] I1. Top bar "Advisor: <agent> ▾" switch with a confirm click.
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] I2. Each agent keeps its own conversation in the seat (`lastSessions`). Switch back resumes it.
- [x] I3. Add Reviewer… (pick the agent), Remove Reviewer, Swap Roles (each seat resumes its own session).
  - Status 2026-12-05: Xvfb GUI check passed: add, swap (Claude and Codex) and remove (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] I4. Status digest every `advisorDigestMin` minutes: one line for each worker. Nothing is sent when nothing changed.
- [x] I5. Removing the advisor keeps the user cuts of its worker links.

## J. Steps and Flow (`src/steps.ts`, `src/chatlist.ts`, `web/flow.ts`) — phase 1 (UI), phase 2 (core)

- [x] J1. Steps from a Markdown checklist in the transcript (`- [ ] 1. …`, `1. [x] …`, `[~]`).
- [x] J2. Steps from `TodoWrite` and `TaskCreate`/`TaskUpdate`.
- [x] J3. With no checklist: one step for each prompt.
- [x] J4. Each step: state (done ✓, running, next), time on the right, tool calls (✓ / ▶) and result on hover.
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] J5. KPI strip and advisor box KPIs: agents running, steps done, needs you, longest step, finished. Hover shows the current step of each agent.
  - Status 2026-12-05: Xvfb GUI check passed, with the hover card (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] J6. Global switch Terminals | Flow. Per-box ⇄ switch. The choice is saved on this client.
  - Status 2026-12-05: Xvfb GUI check passed; both switches survive a restart (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] J7. Codex boxes and remote boxes show no steps (same as `0.7.0`).
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).

## K. Canvas and boxes (`web/canvas.ts`, `web/app.ts`, `web/lanes.ts`, `web/restore.ts`) — phase 1

- [x] K1. Infinite canvas: pan, zoom (buttons and Ctrl+wheel), Fit All (`F`), Auto Layout.
  - Status 2026-12-05: Xvfb GUI check passed: Fit All, zoom buttons, Ctrl+wheel, pan, `F`, Auto Layout (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] K2. Group by Host: one lane for each host with a light frame. Boxes stay draggable.
  - Status 2026-12-05: Xvfb GUI check passed: one lane for each host; boxes still drag (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] K3. Box: title bar (drag to move, double-click to focus, Shift/Ctrl/Cmd+click to select), host badge, status, queued count.
  - Status 2026-12-05: Xvfb GUI check passed: drag, double-click focus, Shift+click, host badge, queued count (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] K4. Box buttons: Focus ⤢, ⇄, More ⋯, purple ● port (drag to another box to connect), resize grip (double-click resets). Size is saved.
  - Status 2026-12-05: Xvfb GUI check passed: ⤢, ⇄, ⋯, port link, resize saved and reset (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] K5. Live mini terminal in each box (font 8, scrollback 100). Wheel scrolls the terminal. Ctrl+wheel zooms the canvas. A hidden window stops the stream. On resume, the server sends a fresh screen.
  - Status 2026-12-05: the terminal sends mouse reports when tmux asks for them (`mouse on`). The wheel scrolls the tmux history in a box and in focus; clicks and drags go to tmux in focus. Unit tests and an Xvfb check prove it.
- [x] K6. Click a link line to cut it ("Cut Connection").
- [x] K7. ⋯ menu of a worker: Add to Selection, Focus Terminal, Interrupt, Restart (Resume), Resume Last Session, Start Fresh, Stop, Open in VS Code, Remove Worker.
- [x] K8. ⋯ menu of the advisor: also Add Reviewer…, Remove Reviewer, Swap Roles.
- [x] K9. ⋯ menu of a linked card: Move into Console, Add to Selection, Open in VS Code, Unlink (Keeps It Running).
- [x] K10. Keys: `/` focuses the command bar, `A` selects all, `F` focuses one selected box or fits all, `1`–`9` focus a box, Esc clears.
  - Status 2026-12-05: Xvfb GUI check passed for `/`, `A`, `F`, `1`–`9` and Esc (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] K11. Select All, Clear Selection, Selection panel.
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] K12. Restore on start: pan/zoom, selection and the open focus terminal.
  - Status 2026-12-05: Xvfb GUI check passed: pan, zoom, selection and focus come back after a restart (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [~] K13. Drop a file on a terminal: the path is typed (the file content is not read).
  - Status 2026-12-06: an XDND file source on Xvfb delivered the exact quoted UTF-8 path with a trailing space to the fake PTY in a canvas tile and in focus mode. GNOME Wayland delivered file-drop events to the window. The scratch terminal did not capture the expected quoted path, so the Wayland terminal drop remains open. [Evidence](../evidence/2026-12-06-native-input/k13/README.md).
- [x] K14. Two clients on one box: the last client that fits the terminal sets the size.
  - Status 2026-12-05: Xvfb check passed with a second `/ws/term` client: the last client sets the size (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).

## L. Focus mode, details and file viewer (`web/term.ts`, `web/viewer.ts`, `src/viewer.ts`, `src/docpath.ts`) — phase 1

- [x] L1. Full-size terminal (font 14, scrollback 5000, cursor blink). It resizes the PTY and gives the box size back on close.
  - Status 2026-12-05: Xvfb GUI check passed: larger font, PTY resize and size back. 0.7.0 has no cursor blink (`cursorBlink: false`), and neither has the native app (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] L2. Leave with Shift+Esc or Back to Map. Plain Esc goes to the agent.
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] L3. Focus header: Files, Details, Interrupt, Open in VS Code, Send to Host…, Stop.
  - Status 2026-12-05: Xvfb GUI check passed; Send to Host… shows only with a host, as in 0.7.0 (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] L4. Details panel: activity and data of the box (show or hide).
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] L5. Bracketed paste. Typing and paste send the typing signal.
  - Status 2026-12-06: on Xvfb, Ctrl+Shift+V captured exact bracketed and plain paste bytes in a raw PTY. Each paste and a separate keystroke advanced `lastUserInputAt`. The GNOME Wayland scratch terminal also captured the probe text within the bracketed paste markers. [Evidence](../evidence/2026-12-06-native-input/l5/README.md).
- [x] L6. Files: list of `.md` and `.html` below the worker folder, newest first, filter box. No hidden files. `.gitignore` applies in a Git repo.
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] L7. Markdown in GitHub style: tables, task lists, code blocks, `mermaid` diagrams.
  - Status 2026-12-05: Xvfb GUI check passed; Mermaid opens the browser (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] L8. HTML files shown as pages. Source button shows plain text.
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] L9. Click a `.md` or `.html` path in the focus terminal to open it in the viewer.
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] L10. Sandbox: each file has its own origin. A script in a file cannot read the token or call the API.
  - Status 2026-12-05: Xvfb check passed: separate view token, CSP sandbox, API refuses the view token (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] L11. Esc closes the viewer. The terminal keeps running.
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [~] L12. Files for remote workers through SSH (`src/remotefs.ts`).
  - Status 2026-12-05: needs a real host (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).

## M. Side panels and dialogs (`web/index.html`, `web/app.ts`) — phase 1 (needs), phase 3 (rest)

- [x] M1. Needs You panel with Allow, Deny, Answer, Open.
- [x] M2. Activity feed.
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] M3. Hosts summary in the side panel.
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] M4. Add Worker: host, agent, model and options, repository list, Browse Folders…, new worktree branch, from branch, template, Start Worker.
  - Status 2026-12-05: Xvfb GUI check passed: a worktree worker started from the form (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] M5. Folder chooser: starts on the Desktop, shortcuts Desktop, Home and roots, ⎇ marks a Git repo, Up one folder, clear the folder, works on remote hosts. The API also takes `hidden=1`.
  - Status 2026-12-05: Xvfb GUI check passed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] M6. Import Sessions: list Claude sessions that run in your own terminals. Per session: Link, Move into Console, Skip. The session that runs the console cannot move.
  - Status 2026-12-05: Xvfb GUI check passed with a fake outside session (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] M7. Linked card: shows the latest messages from the transcript, polls the session status.
  - Status 2026-12-05: Xvfb GUI check passed: the card shows the transcript messages (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] M8. Theme: Auto, Light, Dark.
  - Status 2026-12-05: Xvfb GUI check passed; the choice is saved (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] M9. Version in the header. "Reload for vX" when the client is older than the server.
  - Status 2026-12-05: Xvfb GUI check passed. The native client shows the server version, so no reload prompt is needed (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] M10. Server connection state (● live, ● offline) and auto reconnect.

## N. Remote hosts (`src/hosts.ts`, `src/ssh.ts`, `src/hostpool.ts`, `src/hostcheck.ts`, `src/sendtohost.ts`) — phase 2 core, phase 3 UI

- [~] N1. Hosts dialog: table (Name, Server, Group, Labels, Status, Workers), + Add Host, Import `~/.ssh/config`, Edit, Run Doctor, Open Shell, double-click to connect.
  - Status 2026-12-05: Xvfb GUI check passed except Open Shell, which needs an up host (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] N2. Host editor tabs Basic, Advanced, Behaviour, Notes: name, SSH alias or `user@host`, port, key file, ProxyJump, repo folders, tunnel port, group, labels, colour, auto connect, reconnect, sleep warning. Test Connection, Save, Save and Connect.
  - Status 2026-12-05: Xvfb GUI check passed: four tabs; Save writes `config.json` (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] N3. No passwords: a `password` key is refused. Duplicate ids are refused.
- [x] N4. SSH master connection with `BatchMode`. Reverse tunnel on `127.0.0.1:<tunnelPort>` carries hooks and MCP. Port-in-use error names the port.
- [~] N5. Host state events with latency and last error. Auto reconnect. Boxes show "Host offline". Dead master detection. No orphan master after a crash.
  - Status 2026-12-05: needs a real host that goes down. On Xvfb a worker on a down host showed the SSH error, not "Host offline" (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [~] N6. Remote spawn, stop, remove and restart in the host tmux. Remote dirs, branches and repos.
  - Status 2026-12-05: needs a real host (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] N7. Shell box: login shell on the host, no agent, no links, no agent access.
- [~] N8. Send to Host: preflight checks, git bundle of the branch, patch of tracked changes (UTF-8), brief, optional Extra folder by `rsync` 3.0+ (home and hidden home folders refused). A free new host branch (`name`, `name-host`, `-2` …). Step results in the dialog.
  - Status 2026-12-05: the dialog opens on Xvfb. Sending needs a real host (`docs/superpowers/plans/2026-12-05-native-phase4-gui-checks.md`).
- [x] N9. Every remote argument is shell-quoted (`src/shq.ts`).
- [x] N10. Token on the host in files with mode 600.

## P. Desktop shell (`desktop/src/bun/index.ts`) — phase 1

- [x] P1. Starts the console server when it is not running, then shows the canvas.
  - Status 2026-12-05: the desktop PID owned the localhost listener and opened a canvas on isolated Xvfb.
- [~] P2. Tray: Open Agent Console, Open in Browser, Retry, Quit (Sessions Keep Running). Closing the window keeps the tray.
  - Status 2026-12-06: all four menu actions passed with a private D-Bus tray and Xvfb. Closing the window keeps the same process and server alive. Quit keeps the fake advisor session alive. macOS and Windows tray checks are pending.
- [~] P3. One copy: a second start brings the window to the front (Unix socket `desktop.sock`).
  - Status 2026-12-06: X11 and GNOME Wayland captured activation requests for the existing window. On both, a second launch after close reopened the window in the first process. macOS and GNOME foreground focus are pending. The socket name is shared with Electrobun.
- [x] P4. Window size and position saved in `desktop-window.json`.
- [x] P5. Error page with Retry when the server does not start.
  - Status 2026-12-06: an occupied port shows the error page. Clicking Retry after freeing the port starts the server in the same process on Xvfb.
- [x] P6. App icon at 32, 256 and 512 px. macOS iconset.
  - Status 2026-12-06: verified the three native PNGs and all ten macOS iconset sizes. The built Debian package contains all three sizes. macOS bundle conversion is tracked in Q2.
- [~] P7. Linux window frame (`native/crates/ac-ui/src/frame.rs`). Verify on GNOME Wayland:
  1. Drag the empty part of the top bar to move the window.
  2. Double-click the top bar to maximize and restore the window.
  3. Minimize, maximize, restore, and close using the window buttons. Closing keeps the app in the tray.
  4. Resize from all four edges and all four corners. Check that the cursor changes on the edges.
  5. Check the shadow and rounded corners. Both disappear when the window is maximized or tiled.
  - Status 2026-12-06: frame unit tests and forced-frame Xvfb button rendering passed on 2026-12-05. The GNOME Wayland trace confirms move, maximize, minimize, and window close. The same process kept its server and tray registration after close. Restore, all resize directions and cursors, and shadow and corner appearance are pending.

## Q. Packaging and release (`.github/workflows`, `scripts/build.ts`) — phase 4

- [~] Q1. Linux AppImage and `.deb` (installs the command and the app menu entry).
  - Status 2026-12-06: the native release workflow builds, verifies, and stages both packages. The Linux workflow commands passed 13 checks locally. GitHub-hosted release execution is pending.
- [~] Q2. macOS `.dmg` (arm64) and CLI archives for darwin-arm64 and darwin-x64.
  - Status 2026-12-06. The workflow builds the app bundle and DMG on `macos-15` (arm64) and the standalone CLI archives on `macos-15` and `macos-15-intel` (x64). The app bundle is ad hoc signed. Developer ID signing and notarization are absent. Local checks covered DMG staging with stand-ins for Apple tools and archive extraction and CLI help with a Linux binary. The three macOS outputs are unverified until the hosted jobs run. Finder launch and Gatekeeper behavior are pending. [GitHub-hosted runner labels](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)
- [~] Q3. Windows `.msi` (new in the native app; workers through WSL or a remote host).
  - Status 2026-12-06. The workflow builds an unsigned x64 MSI on `windows-2025` with WiX 3 and checks the extracted payload and its CLI help. Linux `wixl` compiled the installer definition with a fixture payload. WiX execution and Windows Installer extraction are unverified until the hosted job runs. Interactive install, Start menu launch and uninstall are pending. Windows tmux and worker operation are unverified. Local workers invoke tmux directly and have no WSL adapter. Remote workers need a validated Windows SSH client path for the existing control socket and reverse tunnel. [Windows 2025 runner image](https://github.com/actions/runner-images/blob/main/images/windows/Windows2025-Readme.md)
- [x] Q4. `SHA256SUMS` file.
  - Status 2026-12-06: the release workflow makes and verifies a single checksum file for the staged assets. The exact step passed locally on the Debian package, AppImage, and combined Linux tarball.
- [~] Q5. Release notes in `release-notes/vX.Y.Z.md`.
  - Status 2026-12-06. Q5 stays pending. The user deferred the version change and release notes for this milestone. The native workflow validates the tagged version and reads `native/release-notes/native-vX.Y.Z.md` per the native release rules. The top-level `release-notes/v0.3.0.md` belongs to the legacy release.
- [x] Q6. The native release workflow runs without Bun or Electrobun.
  - Status 2026-12-06: the native workflow uses the committed browser assets, Cargo, and Python for the Linux package smoke test. Bun is used for browser asset regeneration in development. The separate legacy workflow still builds and releases the Bun and Electrobun app.

---

## O. Improvements (optional, each needs user OK)

These items are not in `0.7.0`. Do them after parity, or when the native app makes them cheap.

| # | Improvement | Why |
|---|---|---|
| O1 | Off-screen boxes stop rendering. Boxes far out of view show a snapshot. | The main CPU cost today is many live terminals. |
| O2 | Command palette (Ctrl+K): spawn, focus, stop, switch view. | Fast keyboard use with many boxes. |
| O3 | Search in the scrollback of the focus terminal (Ctrl+F). | Not possible today. |
| O4 | Native OS notification on a new Need (guard, question, permission). | The user sees needs when the window is hidden. |
| O5 | Tray badge with the count of open needs. | Same reason. |
| O6 | Keep the message queue in `state.json`. | Today a server restart drops queued messages. |
| O7 | Multi-line messages in the command bar (Shift+Enter). | Today messages are one line. |
| O8 | Guard checks the parsed command (`sh -c`, aliases, scripts). | Today the regex misses a push in a script. |
| O9 | Steps and transcript for remote and Codex workers. | Today Flow is empty for them. |
| O10 | Send untracked files in Send to Host (opt-in). | Today they are not sent. |
| O11 | Per-box memory and CPU in the details panel. | Shows the cost of each agent. |
| O12 | Native folder chooser and native menus. | Matches the OS. |
| O13 | Typing in a direct tmux attach also holds the queue. | Today only typing in the app does. |

## Not in scope

- A Windows worker without WSL or SSH (tmux has no Windows build).
- Changes to the web UI. It stays and uses the same contract.
