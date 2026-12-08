# Plan: Rename "Agent Console" to "Ayojak"

- Date: 2026-12-08
- Status: phases 1 to 3 implemented on `native-gpui` (2026-12-08), not pushed. Phase 4 is done in the same branch, because `native-gpui` contains `main`. Phase 5 (repository rename, installs, Mac Mini) and phase 6 are open.
- Owner decisions (2026-12-08): the version is **1.0.0** for the app, the native app and the desktop app. The Bun app stays, also for "open in browser". The `native-v0.4.0` step is folded into `native-v1.0.0`. The other questions take the proposed answers in section 6.
- Changes from the plan during the work:
  - No `.tar` backup. The move is one `rename()` plus a link, and it deletes nothing.
  - The migration runs in `serve` only (Rust and Bun). All other readers use the rule "new folder, else the old folder when only it exists".
  - The remote session folder: new remote sessions write to `~/.config/ayojak/sessions/<id>`. The files are written at each start and resume, so no move over ssh is needed. Old remote files stay unused.
  - The tmux attach hint keeps the fixed text `tmux -L agent-console`, because the socket name does not change.
- Name: **Ayojak** (Hindi: planner, organiser). Lowercase form for files and commands: `ayojak`.
- Scope: the native app (branch `native-gpui`, `native/`), the Bun app (branch `main`), packaging, docs, and the installs on this laptop and the Mac Mini.

## Checklist for this plan

- [x] Make an inventory of all places with the old name (repository and live machine, read-only).
- [x] Classify each place: rename, keep, or rename with a compatibility step.
- [x] Check if the name "Ayojak" is used by a known package, crate or product. Nothing is registered.
- [x] Put the work in phases, with checks and an estimate.
- [x] List the open questions for the owner.

## 1. Summary

1. Rename the visible name everywhere: window title, tray, app menu entry, package, commands, docs.
2. Keep the internal names that a user does not see and that live sessions depend on: the `ac-*` crates, the `AC_*` variables, the `x-ac-*` headers, port 7878, the tmux socket `agent-console`, and the tmux session prefix `ac-`.
3. Move the config folder from `~/.config/agent-console` to `~/.config/ayojak` one time. Leave a symlink at the old path. The old binary, the live sessions and a rollback then continue to work.
4. Keep the command `agent-console` as an alias of `ayojak` for at least two releases.
5. The new `.deb` package `ayojak` replaces the package `agent-console` with `Conflicts`, `Replaces` and `Provides`.

The most important rule: **an upgrade must not lose workers, sessions or settings.** Workers live in tmux, not in the server. A server restart does not stop them. The plan keeps the tmux socket name, so the new server finds the old workers again.

## 2. Inventory and decisions

Legend: **R** = rename. **K** = keep. **R+C** = rename with a compatibility step.

### 2.1 Product name and UI text

| Place | Current value | Decision | Notes |
|---|---|---|---|
| Window title | `Agent Console` (`native/crates/ac-ui/src/main.rs:43`) | R | `Ayojak`. |
| Toolbar and start screen | `native/crates/ac-ui/src/toolbar.rs:36,458`, `canvas.rs:2935,2975` | R | Includes "Ayojak could not start". |
| Tray menu | `Open Agent Console` (`native/crates/ac-ui/src/tray.rs:42`) | R | `Open Ayojak`. |
| Web UI | `web/index.html:6,13,14` | R | Title, heading, version tooltip. |
| PWA manifest | `src/appwindow.ts:70`, `native/crates/ac-server/src/appwindow.rs:266` | R | `name`, `short_name`. |
| Electrobun desktop | `desktop/src/bun/index.ts:100–122` | R | Only if the owner keeps the Bun desktop app (question Q4). |
| Advisor system prompt | "You are the ADVISOR in Agent Console … agent-console tools" | R | Change together with the MCP server name (2.6). |
| `doctor` and error text | for example `See agent-console doctor` (`ac-core/src/workers.rs:952`) | R | Use `ayojak doctor`. |

### 2.2 Binaries, crates and build outputs

| Place | Current value | Decision | Compatibility step |
|---|---|---|---|
| CLI binary | `agent-console` (`ac-cli/Cargo.toml:12`, `dist/agent-console`) | R+C | Ship `ayojak`. Ship `agent-console` as a symlink to `ayojak` for two releases. The `.deb` puts the symlink in `/usr/bin`. The laptop install puts it in `~/.local/bin`. |
| Desktop binary | `agent-console-desktop` (`ac-ui/Cargo.toml:8`) | R | `ayojak-desktop`. No user starts it by name. |
| Old stdio MCP helper | `agent-console mcp` | R+C | Sessions from before HTTP MCP call it by name. The alias keeps them working. |
| Crate names | `ac-cli`, `ac-core`, `ac-server`, `ac-client`, `ac-term`, `ac-ui` | K | Internal. Not published. A rename makes a large diff for no user value. |
| Cargo workspace version | `native/Cargo.toml` `0.4.0` | R (version step) | The rename is a visible change: MINOR step. See section 5. |
| npm package name | `package.json` `name` | R | Only on `main` (question Q4). |
| Release file names | `agent-console_<v>_<arch>.deb`, `AgentConsole-<v>-<arch>.AppImage`, `AgentConsole-*` for macOS and Windows | R | `ayojak_<v>_<arch>.deb`, `Ayojak-<v>-<arch>.AppImage`. Update `.github/workflows/native-release.yml` and `release.yml`. |
| Tests with the name | for example `run_doctor_port_used_by_the_running_agent_console…`, `remote_new_session_runs_ssh_tmux_l_agent_console…` | R or K | Rename a test only when the behaviour it tests changes. The tmux tests keep `agent-console` (socket kept). |

### 2.3 Linux packaging

| Place | Current value | Decision | Compatibility step |
|---|---|---|---|
| `.deb` package name | `agent-console` (native: `native/scripts/package-linux.sh:79`; Bun: `scripts/package-linux.sh:49`) | R+C | New control fields, see 2.3.1. |
| Desktop file | `/usr/share/applications/agent-console.desktop` | R+C | `ayojak.desktop`. The old file goes away with the old package. |
| User desktop file | `~/.local/share/applications/agent-console.desktop` (made by `ac-server/src/appwindow.rs:283`) | R+C | The new app writes `ayojak.desktop` and removes the old file at the first start. |
| `StartupWMClass` and Wayland `app_id` | `agent-console` (`ac-ui/src/main.rs:53`, deb desktop file) | R | `ayojak`. A dock pin of the old entry stops matching. The user pins again (question Q6). |
| Icons | `hicolor/*/apps/agent-console.png`, `~/.local/share/icons/agent-console.svg` | R | `ayojak.png`, `ayojak.svg`. The artwork stays the same unless the owner wants a new logo (question Q3). |
| Doc folder | `/usr/share/doc/agent-console` | R | `/usr/share/doc/ayojak`. |
| Old Bun install folder | `/opt/agent-console` (old Bun `.deb`) | K | The old package owns it. `Conflicts` removes it. |
| AppImage folder | `AgentConsole.AppDir` | R | Build folder only. |
| `verify-linux-packages.sh` | checks `Exec=agent-console`, `Name=Agent Console` | R | Add checks for the new control fields and the alias symlink. |

#### 2.3.1 New `.deb` control fields

```
Package: ayojak
Version: 0.5.0
Provides: agent-console
Conflicts: agent-console
Replaces: agent-console
```

- `Conflicts` + `Replaces`: `apt install ./ayojak_0.5.0_amd64.deb` removes the old package `agent-console` (native or Bun) in the same step. The files that the two packages share do not cause an error.
- `Provides`: scripts that test for `agent-console` still find it.
- The package holds no configuration. A package removal never touches `~/.config`. Settings and sessions stay safe during the swap.
- An optional transitional package (`agent-console` 0.5.0, empty, `Depends: ayojak`) is needed only if an apt repository exists. Today the `.deb` is a direct download. Do not make it unless the owner adds an apt repository (question Q7).

#### 2.3.2 Rollback of the package

1. Install the old file: `sudo apt install ./agent-console_0.4.0_amd64.deb`.
2. apt removes `ayojak`, because `ayojak` conflicts with `agent-console`.
3. The old binary reads `~/.config/agent-console`. The symlink from section 2.4 points to `~/.config/ayojak`. All settings, the token, the hosts and the sessions are there.
4. Restart the server. It finds the workers on the tmux socket `agent-console`.
5. To remove the migration fully: stop the server, delete the symlink `~/.config/agent-console`, then rename `~/.config/ayojak` back to `~/.config/agent-console`.

### 2.4 Config and data folders

| Place | Current value | Decision | Compatibility step |
|---|---|---|---|
| Config folder | `~/.config/agent-console` (`ac-core/src/paths.rs:116`, `src/store.ts`) | R+C | One-time move with a symlink, see 2.4.1. |
| `AC_CONFIG_DIR` override | env variable | K | When it is set, no migration runs. |
| Contents | `config.json` (hosts, Mac Mini), `token`, `state.json` (workers, links, activity), `sessions/<id>/{settings.json,mcp.json}`, `ssh/<host>.sock`, `desktop.sock`, `desktop-window.json`, `ui-state.json`, `serve.log` | K (moved as one folder) | No file is renamed inside the folder. |
| Electrobun data | `~/.local/share/dev.agentconsole.desktop` | K | Old Bun desktop only. Remove later with that app. |
| Laptop backups | `~/.local/bin/agent-console.*.bak` | K | Do not touch. |

Live facts found on this laptop (2026-12-08): the running `claude` processes have absolute paths in their command line, for example `--settings ~/.config/agent-console/sessions/advisor/settings.json`. The ssh control socket of the Mac Mini is `~/.config/agent-console/ssh/mac-mini.sock`. A plain move without a symlink breaks these live processes. The symlink keeps them working.

#### 2.4.1 Migration steps (code in `ac-core/src/paths.rs` and `src/store.ts`)

The resolver runs at each start of `ayojak`, `ayojak serve` and `ayojak-desktop`:

1. If `AC_CONFIG_DIR` is set, use it. Stop.
2. If `~/.config/ayojak` exists, use it. If `~/.config/agent-console` is also a real folder (not a symlink), `doctor` shows a warning. Stop.
3. If `~/.config/agent-console` does not exist, make `~/.config/ayojak`. Stop.
4. If a console runs (port 7878 answers `/api/version`, or `desktop.sock` accepts a connection), use the old folder for this run. Write one line to the log. Do not move. Stop.
5. Else write a backup archive: `~/.config/ayojak-migration-<date>.tar` (skip the sockets).
6. Rename `~/.config/agent-console` to `~/.config/ayojak`. One `rename()` on the same file system is atomic.
7. Make the symlink `~/.config/agent-console` → `~/.config/ayojak`.
8. Write `migrated-from` with the old path and the date in the new folder.

Tests (temporary HOME): new install; old folder only; both folders; old path is a symlink; console runs; `AC_CONFIG_DIR` set; rename fails (read-only parent) → use the old folder and report it.

### 2.5 Environment variables

| Variable | Decision | Reason |
|---|---|---|
| `AC_CONFIG_DIR`, `AC_PORT`, `AC_URL`, `AC_TOKEN`, `AC_ID`, `AC_ROLE`, `AC_TMUX_SOCKET` | K | Live sessions have them in their environment. Hooks and the Codex MCP headers read them. `AC` stays as a short internal prefix. |
| `AC_FORCE_CSD`, `AC_DEBUG_RENDER`, `AC_SHELL_SCREENSHOT`, `AC_TEST_LIVE`, `AC_TEST_SERVER_BIN` | K | Developer only. |
| `AGENT_CONSOLE_BIN`, `AGENT_CONSOLE_DESKTOP` | R+C | Read `AYOJAK_BIN` and `AYOJAK_DESKTOP` first. Read the old names as a fallback for two releases. |
| HTTP headers `x-ac-token`, `x-ac-id` | K | Same reason as `AC_*`. |

### 2.6 MCP server and tool names

| Place | Current value | Decision | Compatibility step |
|---|---|---|---|
| MCP server name in `sessions/<id>/mcp.json` (`ac-core/src/agents/claude.rs:293`) | `agent-console` | R+C | The server writes `mcp.json` at each worker start and resume. A live session keeps the old name until its next start. The server does not check the name, so both work. |
| Codex MCP config (`ac-core/src/agents/codex.rs:135–140`) | `mcp_servers.agent-console.*` | R+C | Passed with `-c` at each launch. Same rule. |
| `serverInfo.name` (`ac-server/src/mcp.rs:381`, `src/mcp.ts:40`) | `agent-console` | R | `ayojak`. |
| Tool names seen by Claude | `mcp__agent-console__send_to_worker` and others | R (effect) | They become `mcp__ayojak__*`. Update the Advisor prompt, skills and memory files that name the old tools. |
| Activity history in `state.json` | old tool names in text | K | History only. Do not rewrite it. |
| Permission allowlists | the server writes them per session | R | No user file names `mcp__agent-console__` today (checked `~/.claude/settings.json` and `~/.claude.json`). |

Risk: other Claude sessions outside the console can have the MCP server as `agent-console` in their own config. Today `~/.claude.json` has no such entry. The `doctor` command can check this later.

### 2.7 tmux, ports and hooks

| Place | Current value | Decision | Reason |
|---|---|---|---|
| tmux socket | `-L agent-console` (`ac-server/src/serve.rs:114`, `src/serve.ts:25`; also on the Mac Mini) | K | All live workers (local and Mac Mini) are on this socket. A new name hides them from the new server. The user sees the name only in the `tmux -L … ls` hint. A later rename needs a "use the old socket while it has `ac-*` sessions" rule (question Q5). |
| tmux attach hint in UI | `tmux -L agent-console attach -t ac-<id>` (`ac-ui/src/canvas.rs:2260`) | K | Must match the socket. Read the socket from the server, not a fixed text. |
| tmux session prefix | `ac-<id>` | K | Same reason. |
| Port | `7878` | K | No name in it. The Mac Mini tunnel uses `-R 127.0.0.1:7878:127.0.0.1:7878`. |
| Hooks | HTTP to `$AC_URL/hook/<event>`, curl for `SessionStart` | K | No name in them. |
| Single-instance socket | `desktop.sock` in the config folder | K | It moves with the folder. The symlink keeps one path. |

### 2.8 Other machines (Mac Mini)

| Place | Current value | Decision | Compatibility step |
|---|---|---|---|
| Host entry | `config.json` `hosts[mac-mini]`, `scaffplan@Scaffplans-Mac-mini.local` | K | Moves with the config folder. |
| ssh control socket | `~/.config/agent-console/ssh/mac-mini.sock` (laptop) | K (moved) | The symlink keeps the running master usable. New connections use the new path. |
| Remote session folder | `~/.config/agent-console/sessions/<id>` on the Mac Mini (`ac-core/src/workers.rs:894`) | R+C | Same migration steps as 2.4.1, run over ssh at the first connect, only when the remote tmux socket has no `ac-*` session. Else keep the old path. |
| Remote tmux socket | `agent-console` | K | See 2.7. |
| An install of the app on the Mac Mini | unknown | — | Question Q8. If one exists, the macOS package rules in 2.9 apply. |

### 2.9 macOS and Windows packages

| Place | Current value | Decision | Compatibility step |
|---|---|---|---|
| macOS bundle name | `AgentConsole.app` / `Agent Console` | R | `Ayojak.app`. |
| macOS bundle ID | `dev.agentconsole.native` (`native/scripts/package-macos.sh:31`) | K (proposed) | A new ID makes macOS treat it as a new app. The user loses granted permissions (for example Accessibility). Question Q2. |
| Electrobun identifier | `dev.agentconsole.desktop` | K | Old Bun desktop only. |
| Windows MSI product name and folder | `Agent Console Native` (`native/scripts/agent-console.wxs`) | R | `Ayojak`. |
| Windows MSI `UpgradeCode` | `C38CBED5-D255-4667-AC8B-A44B71E3296C` | K | Must stay the same. Then the new MSI upgrades the old one in place. |
| `.wxs` file name | `agent-console.wxs` | R | `ayojak.wxs`. |

### 2.10 Docs, repository and other records

| Place | Decision | Notes |
|---|---|---|
| `README.md`, `AGENTS.md`, `CLAUDE.md` | R | Add one line: "Ayojak was named Agent Console before v0.8.0 / native-v0.5.0." |
| Old plans, specs, release notes, `.archify/` | K | They are history. Do not rewrite them. |
| New release notes | R | Explain the rename, the alias, the folder move and the rollback. |
| GitHub repository `chiragbairwa/agent-console` | R (owner action) | GitHub redirects the old URL after a rename. Update `Homepage`, `Source` and the workflow URLs. Question Q1. |
| Local folders `agent-console`, `agent-console-public` | K | The Claude memory folder and WorkBrain links use these paths. Do not rename them in this plan. |
| Git tags `v*`, `native-v*` | K | Do not move or rename tags. |
| WorkBrain playbook `install-agent-console-laptop` and `Projects/agent-console` | R (after the release) | Add the new commands. Keep the old note names, or rename with Obsidian links updated. |
| Claude memory and skills that name `mcp__agent-console__*` | R (after Phase 3) | Search and update. |

## 3. Name check for "Ayojak" (2026-12-08, read-only)

| Registry or source | Result |
|---|---|
| crates.io `ayojak`, `ayojak-cli`, `ayojak-desktop` | Not found (404). Free. |
| npm `ayojak`, `ayojak-cli` | Not found (404). Free. |
| PyPI `ayojak` | Not found (404). |
| Debian sources, Ubuntu packages | No package with this name. |
| Snap Store, Homebrew formula and cask | Not found. |
| Flathub | No match (only fuzzy results for other apps). |
| GitHub organization `aYojak` | **Exists.** Empty organization, made 2025-04-06, 0 public repositories. The URL `github.com/ayojak` is not available. Use `chiragbairwa/ayojak`. |
| GitHub repositories | Two small cricket projects ("Cricket-Ayojak"), 0 stars. No conflict in this field. |
| Web search | No product named "Ayojak" found. A similar name exists: "Yojak", an iOS app for building materials (Bizcon Innovations). It is a different field. |

Limits: this check does not include a trademark search (India IP office, USPTO, EUIPO) or domain names. Nothing was registered.

### 3.1 Owner rule: fallback name `ayojak-ai`

The owner gave this rule on 2026-12-08: **if `ayojak` already exists as a CLI name, use `ayojak-ai` in all places.**

- Result on 2026-12-08: `ayojak` is free as a CLI name. It is not on PATH, not in apt (Ubuntu or Debian), crates.io, npm, PyPI, Snap or Homebrew. Decision: use `ayojak`.
- `ayojak-ai` is also free (crates.io, npm and Homebrew 404, no GitHub repositories). It is the reserve name.
- The GitHub organization `aYojak` is not a CLI. It does not start the rule.
- Run the same check again in Phase 0 and before the Phase 2 release. If `ayojak` is taken then, replace `ayojak` with `ayojak-ai` in every place of this plan: binary (`ayojak-ai`, `ayojak-ai-desktop`), package, desktop file, icons, `app_id`, config folder (`~/.config/ayojak-ai`), MCP server name (tool names `mcp__ayojak-ai__*`), `AYOJAK_AI_BIN` / `AYOJAK_AI_DESKTOP`, release files and repository name. The display name stays "Ayojak" unless the owner says otherwise (question Q11).

## 4. Phases

Rules for all phases:
- Native work happens on `native-gpui`. Bun work happens on `main` with a `feat/` branch.
- Run one heavy job at a time.
- Do not restart the running server on this laptop without the owner's OK.
- Do not push, merge or tag-push without the owner's OK.

### Phase 0 — Decisions (owner, about 0.5 hour)

- Get answers to the open questions in section 6.
- Run the CLI name check of section 3.1 again. Select `ayojak` or `ayojak-ai`.
- Exit check: each question has an answer in this file. The name for files and commands is fixed.

### Phase 1 — Compatibility layer, no visible change (about 1 day)

1. Add the config folder resolver and the migration (2.4.1) in `ac-core/src/paths.rs`. Add the same logic in `src/store.ts` on `main` if Q4 says yes.
2. Read `AYOJAK_BIN` and `AYOJAK_DESKTOP`, with the old names as a fallback.
3. Make the tmux attach hint read the socket name from the server.
4. Add `doctor` checks: two real config folders; a broken symlink; the alias is missing.
5. Add the remote session folder rule (2.8) behind the "no live `ac-*` session" check.

Checks: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (in `native/`). New unit tests for each case in 2.4.1. A manual test with a copy of the config folder and `AC_CONFIG_DIR` unset in a temporary HOME.

### Phase 2 — Visible rename of the native app (about 1 day)

1. Change the UI text, the tray, the window title and the `app_id` (2.1, 2.3).
2. Rename the binaries to `ayojak` and `ayojak-desktop`. Add the `agent-console` symlink.
3. Change `package-linux.sh`, `verify-linux-packages.sh`, `package-macos.sh`, `package-windows.ps1`, the `.wxs` file and `native-release.yml` (2.2, 2.3, 2.9).
4. Remove the old user desktop file at the first start. Write `ayojak.desktop`.
5. Version step: `native/Cargo.toml` to `0.5.0`. Commit `chore(native): release native-v0.5.0`. Tag `native-v0.5.0`. Release notes in `native/release-notes/native-v0.5.0.md`.

Checks:
- The three cargo checks.
- `native/scripts/verify-linux-packages.sh` on the new `.deb`.
- An upgrade test in a clean Ubuntu 24.04 container or VM:
  1. Install `agent-console_0.4.0_amd64.deb`. Start the server. Make two workers.
  2. Stop the server. Install `ayojak_0.5.0_amd64.deb`.
  3. Check: `dpkg -l agent-console` shows the package removed; `ayojak doctor` passes; `agent-console --help` works; `~/.config/agent-console` is a symlink; the two workers show again.
  4. Rollback: install `agent-console_0.4.0_amd64.deb` again. Check that the two workers and the settings show.
- `lintian` on the `.deb`, if lintian is installed.

### Phase 3 — MCP name, prompts and docs (about 0.5 day)

1. Change the MCP server name and `serverInfo.name` to `ayojak` (2.6).
2. Change the Advisor prompt text.
3. Update `README.md`, `AGENTS.md`, `CLAUDE.md` (2.10).
4. Search the Claude memory, skills and WorkBrain for `mcp__agent-console__`. List each hit for the owner before a change.

Checks: start a new worker in a test console (`AC_CONFIG_DIR` and `AC_TMUX_SOCKET` set to test values, a test port). Check that `mcp__ayojak__list_workers` works. Resume an old worker and check the same.

### Phase 4 — Bun app on `main` (about 0.5 to 1 day, only if Q4 says yes)

- The same changes for `src/`, `web/`, `scripts/package-linux.sh` and `desktop/`.
- App version: `0.7.3` → `0.8.0` in `package.json` and `src/mcp.ts`. Desktop version step only if `desktop/` changes.
- Checks: `bun test`, `bun run typecheck`, the same upgrade and rollback test with the Bun `.deb`.

### Phase 5 — Repository and machines (about 0.5 day, owner actions)

1. Owner renames the GitHub repository to `ayojak`. Update the `origin` URL in local clones (GitHub redirects the old URL in the meantime).
2. Install the new build on this laptop with the playbook. Back up the old binary first. Restart the server only with the owner's OK.
3. Connect the Mac Mini. Check that the remote workers show and that a new remote worker starts.
4. Update the WorkBrain playbook and the project note.

Checks: `ayojak doctor` on the laptop. `tmux -L agent-console ls` shows the same sessions before and after the restart.

### Phase 6 — Cleanup (after two releases, about 1 hour)

- Remove the `agent-console` symlink from the package and the install script.
- Remove the fallback for `AGENT_CONSOLE_BIN` and `AGENT_CONSOLE_DESKTOP`.
- Keep the config folder symlink. It costs nothing and protects rollbacks.

### Estimate

| Phase | Time |
|---|---|
| 0 Decisions | 0.5 h |
| 1 Compatibility layer | 1 d |
| 2 Native rename and packages | 1 d |
| 3 MCP name, prompts, docs | 0.5 d |
| 4 Bun app (optional) | 0.5–1 d |
| 5 Repository and machines | 0.5 d |
| 6 Cleanup (later) | 1 h |
| **Total** | **about 3.5 to 4.5 working days** |

## 5. Versions

- Native: `0.4.0` → `0.5.0` (MINOR: visible change). Note: the `0.4.0` version step is not committed yet (`native/Cargo.toml`, `native/Cargo.lock` are modified). Commit and tag `native-v0.4.0` first, so the upgrade test has a real old package.
- Bun app (if Q4): `0.7.3` → `0.8.0`.
- MAJOR does not change. Only the owner changes MAJOR.

## 6. Open questions for the owner

| ID | Question | Proposed answer |
|---|---|---|
| Q1 | Rename the GitHub repository `chiragbairwa/agent-console` to `chiragbairwa/ayojak`? | Yes, in Phase 5. |
| Q2 | Keep the macOS bundle ID `dev.agentconsole.native`, or change it (for example `dev.ayojak.app`)? | Keep. A new ID loses the macOS permissions. |
| Q3 | Keep the current icon artwork, or make a new logo? | Keep for this release. |
| Q4 | Rename the Bun app on `main` too, or only the native app? | Native first. Bun only if it still ships. |
| Q5 | Keep the tmux socket name `agent-console` for good, or rename it later with a two-socket rule? | Keep for good. Users do not see it. |
| Q6 | Is a lost dock pin (new `app_id`) acceptable, or must the migration update the GNOME favourites list? | Acceptable. Say it in the release notes. |
| Q7 | Will an apt repository exist? Then a transitional `agent-console` package is needed. | No apt repository now. |
| Q8 | Does the Mac Mini run its own install of the app, or only tmux and Claude for remote workers? | Check before Phase 5. |
| Q9 | Should the `AC_*` variables get `AYOJAK_*` names too? | No. Keep `AC_*`. |
| Q10 | Is a trademark or domain check needed before the public release? | Owner decides. |
| Q11 | If the fallback `ayojak-ai` is used, is the display name "Ayojak" or "Ayojak AI"? | "Ayojak". |
