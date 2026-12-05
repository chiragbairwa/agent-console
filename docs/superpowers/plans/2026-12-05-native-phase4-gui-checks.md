# Phase 4: On-Screen Checks of the Native App (2026-12-05)

Use this list for the on-screen checks of the parity checklist (`docs/superpowers/specs/2026-11-30-native-rust-gpui-parity-checklist.md`). The checks are in screen order: K, L, M, I, J, N, H.

## Setup

- Run the release executable on an isolated Xvfb display. Use a private config folder, a private tmux socket and a free port. Do not use the real sessions.
- Use a fake `claude` that writes a few lines, names a Markdown file (`notes/plan.md`) and then waits. The terminal echoes typed keys.
- Start the advisor and three workers (`w1`, `w2`, `w3`). Put `notes/plan.md` (with a table, a task list, a code block and a `mermaid` block) and `page.html` in the folder of `w1`.
- Make hook events with `POST /api/hook` (needs, steps). Make host entries with `POST /api/hosts`. No real SSH host is needed for the dialog checks.
- Send input with XTest (`native/scripts/xdo.py`). Take one screen after each step. Keep the screens in `native/target/parity-evidence/2026-12-05/phase4/`.

Result values: `pass`, `fail` (write what is wrong), `n/a on Xvfb` (needs a real desktop or a real host).

## K. Canvas and boxes

| Item | Steps | Expected |
|---|---|---|
| K1 | Click zoom +, zoom −. Ctrl+wheel over the canvas. Press `F` with no selection. Click Auto Layout. Drag the empty canvas. | The zoom label changes. Fit All shows all boxes. Auto Layout moves the boxes into a grid. The canvas pans. |
| K2 | Click Group by Host with one host worker. | One lane for each host with a light frame. A box in a lane can still be dragged. |
| K3 | Drag a title bar. Double-click a title bar. Shift+click two title bars. | The box moves and keeps the place after a restart. Double-click opens focus mode. Shift+click selects both. The status and the host badge show. A queued count shows when a message waits. |
| K4 | Click ⤢, ⇄ and ⋯ of a box. Drag the ● port to another box. Drag the resize grip, then double-click it. | ⤢ opens focus, ⇄ switches the box view, ⋯ opens the menu. The drag makes a link. The resize changes the size and is saved. Double-click resets the size. |
| K5 | Look at a box while its session writes. Scroll the wheel over a box. Ctrl+wheel over a box. | The mini terminal shows live output in a small font. The wheel scrolls the terminal. Ctrl+wheel zooms the canvas. |
| K10 | Press `/`, `A`, `F` (one selected), `1`, Esc. | `/` focuses the command bar. `A` selects all. `F` focuses the selected box. `1` focuses box 1. Esc clears. |
| K11 | Click Select All, then Clear Selection. | All boxes are selected, and the Selection panel lists them. Clear removes the selection. |
| K12 | Pan, zoom, select a box, open focus. Quit and start again. | The same pan, zoom, selection and focus terminal come back. |
| K13 | Drop a file on a terminal. | The quoted path is typed. (n/a on Xvfb: no drag source.) |
| K14 | Open the same box in two clients. Resize the second client. | The last client that fits the terminal sets the size. |

## L. Focus mode, details and file viewer

| Item | Steps | Expected |
|---|---|---|
| L1 | Open focus on a box. Type keys. | A full-size terminal with a larger font and a blinking cursor. The PTY gets the new size. Back to Map gives the box size back. |
| L2 | Press Shift+Esc. Open focus again, press Esc. | Shift+Esc goes back to the map. Plain Esc goes to the agent (the box stays in focus). |
| L3 | Look at the focus header. | Files, Details, Interrupt, Open in VS Code, Send to Host…, Stop. |
| L4 | Click Details, then click it again. | The details panel shows the box data and activity, then hides. |
| L5 | Paste text. Type in the terminal. | Bracketed paste. The typing signal reaches the server (`lastUserInputAt`). |
| L6 | Click Files. Type in the filter box. | `.md` and `.html` files, newest first. No hidden files. The filter narrows the list. |
| L7 | Open `notes/plan.md`. | GitHub-style Markdown: table, task list, code block. Mermaid opens in the browser. |
| L8 | Open `page.html`. Click Source. | The page opens in the browser sandbox. Source shows plain text. |
| L9 | Click the `notes/plan.md` path in the focus terminal. | The viewer opens that file. |
| L10 | Check the URL of a browser preview. | A `/view/<token>/<id>/` URL on the sandbox. The console token is not in it. |
| L11 | Press Esc in the viewer. | The viewer closes. The terminal keeps running and gets the focus. |
| L12 | Open Files for a remote worker. | The list comes from the host. (n/a on Xvfb: needs a real host.) |

## M. Side panels and dialogs

| Item | Steps | Expected |
|---|---|---|
| M2 | Make a few activity lines. | The Activity feed shows them, newest first, with the time. |
| M3 | Add a host. | The Hosts summary shows the host card with its state. |
| M4 | Fill Add Worker: agent, repository, name, worktree branch, template. Click Start Worker. | A new box starts with the values. |
| M5 | Click Browse Folders…. Use Desktop, Home, Up and a ⎇ repo. | The chooser lists folders, marks Git repos, and fills the repository field. |
| M6 | Click Import Sessions with one outside session. | The list shows the session with Link, Move into Console and Skip. |
| M7 | Link an outside session. | A linked card with the latest messages of the transcript. |
| M8 | Click Theme: Auto, Light, Dark. | The colours change. The choice is saved. |
| M9 | Look at the header. | The version shows. |

## I. Advisor and reviewer seats

| Item | Steps | Expected |
|---|---|---|
| I1 | Click "Advisor: Claude ▾", choose Codex, confirm. | Two clicks switch the seat. The label changes. |
| I3 | Use the ⋯ menu of the advisor: Add Reviewer…, Swap Roles, Remove Reviewer. | The reviewer box comes and goes. Swap changes the agents of the seats. |

## J. Steps and Flow

| Item | Steps | Expected |
|---|---|---|
| J4 | Send TodoWrite and tool hooks for a worker. Open Flow. | Step rows with done ✓, running and next, the time on the right, tool calls, and the result on hover. |
| J5 | Look at the KPI strip and the advisor box. Hover a KPI. | Agents running, steps done, needs you, longest step, finished. Hover shows the current step of each agent. |
| J6 | Click Terminals or Flow. Click ⇄ of one box. Restart the app. | The global switch and the per-box switch work and are saved. |
| J7 | Look at a Codex box, a shell box and a linked card in Flow. | No steps for Codex and remote boxes. Linked cards and shell boxes keep their own view. |

## N. Remote hosts

| Item | Steps | Expected |
|---|---|---|
| N1 | Open Hosts. Use + Add Host, Import ~/.ssh/config, Edit, Run Doctor, Open Shell, double-click. | The table has Name, Server, Group, Labels, Status, Workers. Each action opens its view. |
| N2 | Open the host editor. Use the Basic, Advanced, Behaviour and Notes tabs. Save. | The fields of each tab are there. Save stores the host. |
| N5 | Make the host go down. | The host boxes show "Host offline". (n/a on Xvfb: needs a real host.) |
| N6 | Start, stop and restart a worker on a host. | (n/a on Xvfb: needs a real host.) |
| N8 | Open Send to Host… for a worker. | The dialog shows the preview steps and the options. |

## H. Command bar and delivery

| Item | Steps | Expected |
|---|---|---|
| H1 | Type plain text, `@w1 text`, `@reviewer text` in the command bar. Press Enter. | Plain text goes to the advisor, `@w1` to w1, `@reviewer` to the reviewer. |
| H3 | Mark a box as busy (a tool runs). Send it a message. | The box shows the queued count. |
| H4 | Send a message to a linked card. | The error "type in its own tab, or Move into Console" shows. |

## Results

Write the results below, one line for each item: item, result, screen file, note.

Run on 2026-12-05 by Claude with `native/scripts/gui-lab.sh` and `native/scripts/xdo.py` on Xvfb `:95` (1600x1000), release executable sha256 `3f23844a…6c86`. Screens: `native/target/parity-evidence/2026-12-05/phase4/`.

| Item | Result | Screen | Note |
|---|---|---|---|
| K1 | pass | `k1-*.png` | Fit All 57 %, zoom + 65 %, Ctrl+wheel 87 %, pan exactly 200x50 px, `F` fits, Auto Layout pulls a far box in. |
| K2 | pass | `k2-lanes.png` | "This computer" and "Mac mini" lanes with frames. A box in a lane still drags. |
| K3 | pass | `k3-shiftclick.png`, `h3`, `k2-lanes.png` | Drag saves the position. Double-click opens focus. Shift+click selects. Host badge and "1 queued" show. |
| K4 | pass | `k4-*.png` | ⤢ focus, ⇄ view switch, ⋯ menu, port drag makes a "you" link, resize saved (718x476), double-click resets. |
| K5 | **fail** | `k5-*.png` | Live output shows. The wheel does not scroll: the native terminal sends no mouse reports, and tmux runs with `mouse on`. |
| K10 | pass | `k10-*.png` | `/`, `A`, `F` (one selected and none), `2`, Esc. |
| K11 | pass | `k11-*.png` | Select All and Clear Selection. |
| K12 | pass | `k12-*.png` | Pan, zoom 40 %, selection and the focus terminal came back after a restart. |
| K13 | n/a on Xvfb | — | No drag source on Xvfb. |
| K14 | pass | — | A second `/ws/term` client: 80x20, native focus 153x46, second client 90x25. The last client wins. |
| L1 | pass | `l1-focus.png` | Larger font, PTY 120x36 → 153x46 → 120x36. No blink, same as 0.7.0 (`cursorBlink: false` in `web/term.ts`). |
| L2 | pass | `l2-*.png` | Plain Esc goes to the agent (`^[`). Shift+Esc goes back to the map. |
| L3 | pass | `n5-k2-before.png` | Files, Details, Interrupt, Open in VS Code, Stop, Send to Host… (only with a host, as 0.7.0). Interrupt and Open in VS Code work. |
| L4 | pass | `l4-*.png` | Details shows and hides. |
| L5 | partial | `l2-typed-esc.png` | Typing reaches the terminal and sets `lastUserInputAt`. Paste not checked (no clipboard owner on Xvfb). |
| L6 | pass | `l6-*.png` | Newest first, no hidden file, the filter narrows the list. |
| L7 | pass | `l7-markdown.png` | Table, task list, code block. Mermaid opens the browser. |
| L8 | pass | `l8-*.png` | HTML opens in the browser sandbox. Source shows plain text. |
| L9 | pass | `l9-pathclick.png` | A click on `notes/plan.md` in the terminal opens it. |
| L10 | pass | — | `/view/<view token>/w1/…`, CSP `sandbox`, no console token in the URL, the view token gets 403 on the API. |
| L11 | pass | `l11-esc.png` | Esc closes the viewer. Typing reaches the terminal again. |
| L12 | n/a on Xvfb | — | Needs a real host. |
| M2 | pass | `00-start.png` | Newest first, with the time. |
| M3 | pass | `n1-card.png` | Host card with state, worker count, error, Run Doctor, Connect, Edit. |
| M4 | pass | `m4-*.png` | Host switch, agent switch with Codex options, folder, name, worktree branch and base: w4 started in `worktrees/w2-feat-x`. |
| M5 | pass | `m5-*.png` | Desktop, Home, roots, ⎇ marks, Up, Show hidden, Use This Folder, clear (✕). |
| M6 | pass | `m6-import.png` | Link, Move into Console, Skip. Link made a linked card. |
| M7 | pass | `m7-linked.png` | The latest prompt and reply from the transcript. |
| M8 | pass | `m8-combined.png` | Light, Dark, Auto. Saved in `ui-state.json`. |
| M9 | pass | `00-start.png` | The version shows. The native client shows the server version, so no reload prompt is needed. |
| I1 | pass | `i1-*.png` | Two clicks switch the advisor to Codex. The label changes. |
| I3 | pass | `i3-*.png` | Add Reviewer… (Claude), Swap Roles (advisor Claude, reviewer Codex), Remove Reviewer. Each with a confirm click. |
| J4 | pass | `j4-*.png` | Done, running (time), next. Hover lists ✓ Bash and ▶ Read. |
| J5 | pass | `j4-flow.png`, `j5-hover.png` | KPI strip and advisor box KPIs. Hover lists the current step of each agent. |
| J6 | pass | `j6-restart.png` | Global Flow and the w1 flip are saved and come back after a restart. |
| J7 | pass | `j4-flow.png` | Codex and remote boxes show no steps. The linked card keeps its card. |
| N1 | partial | `n1-*.png` | Table, Import ~/.ssh/config, + Add Host, Edit, double-click connects, Run Doctor. Open Shell needs an up host. |
| N2 | pass | `n2-*.png` | Basic, Advanced, Behaviour, Notes. Save writes `config.json`. |
| N5 | n/a on Xvfb | — | Needs a real host that goes down. |
| N6 | n/a on Xvfb | — | Needs a real host. |
| N8 | partial | `n8-*.png` | The dialog opens and lists the host. An offline host cannot be picked, so the steps need a real host. |
| H1 | pass | — | Plain text to the advisor, `@w1` to w1, `@reviewer` to the reviewer (checked with `tmux capture-pane`). |
| H3 | pass | `e6-needs.png` | "1 queued" on a busy box. |
| H4 | pass | `h4-linked.png` | The linked-session error shows. |
| E6 | pass | `e6-*.png` | Guard (Allow reached the hook), question (Answer reached the tool), permission (Open opens focus), waiting (soft card). |

### Findings

1. K5: the native terminal sends no mouse reports. With tmux `mouse on`, the wheel cannot scroll the history, and clicks do not reach Claude Code. 0.7.0 passes both through xterm.js.
2. Esc does not close the ⋯ box menu. In 0.7.0, Esc closes an open menu first.
3. An API error shows as a toast "Error: /api/send: …" that stays on screen. 0.7.0 writes "Error: …" into the Activity feed.
4. The Advisor agent menu opens at the left edge of the window, not under its button.
5. In Flow, the hover card of a running step shows a shorter time than the row (12 s and 23 s).
6. The "Workers" header of the Hosts table wraps onto two lines.
7. A worker on a down host tries an SSH attach, and its box shows the SSH error, not "Host offline".
8. New boxes (a new worker, a new reviewer) can land on top of boxes that the user moved.
9. Checklist L1 asked for a blinking cursor, but 0.7.0 has `cursorBlink: false`.
