# Ayojak

A local web canvas for Claude Code. Each box is a live terminal with `claude` running in tmux. One **advisor** session is the single point of contact. It sends work to the **worker** sessions, watches them, and decides which ones may talk to each other.

- One executable file: `ayojak`. It is built with Bun.
- The work continues when you close the browser or stop the server. The sessions live in tmux.
- Push, deploy and gate-approval commands wait for your **Allow** or **Deny** in the browser.

> **Ayojak was named Agent Console before v1.0.0.** An upgrade keeps your workers, sessions and settings:
> - The first `ayojak serve` moves `~/.config/agent-console` to `~/.config/ayojak` and leaves a link at the old path. It moves the folder only when no console runs.
> - The `agent-console` command stays as a link to `ayojak`. The `.deb` package `ayojak` replaces the package `agent-console`.
> - The sessions stay on the tmux socket `agent-console`, so a restart finds the running workers again.
> - The MCP tools are now `mcp__ayojak__*`. A running session gets the new name at its next start.
> - To go back, install the old package. It reads the old path, and the link points it to the same folder.

## Install the app

Download the app from the [latest release](https://github.com/chiragbairwa/agent-console/releases/latest). You do not need to build it. To build it yourself, see [Build from source](#build-from-source).

### What you need first

- **tmux.** The sessions run in tmux.
- **Claude Code.** Install it and log in one time. Run `claude` in a terminal and follow the login steps.
- **Codex** is optional. You need it only for Codex workers.

### Linux: AppImage (any distribution)

1. Install tmux:

   ```bash
   sudo apt install tmux        # Debian, Ubuntu
   sudo dnf install tmux        # Fedora
   sudo pacman -S tmux          # Arch
   ```

2. Download `Ayojak-<version>-x86_64.AppImage` from the [latest release](https://github.com/chiragbairwa/agent-console/releases/latest).
3. Make the file executable:

   ```bash
   chmod +x ~/Downloads/Ayojak-*-x86_64.AppImage
   ```

4. Start it. Double-click the file, or run it from a terminal:

   ```bash
   ~/Downloads/Ayojak-*-x86_64.AppImage
   ```

The AppImage has the `ayojak` command inside. To use that command in a terminal, install the `.deb` or the CLI archive instead.

### Debian or Ubuntu: .deb package

1. Install tmux:

   ```bash
   sudo apt install tmux
   ```

2. Download `ayojak_<version>_amd64.deb` from the [latest release](https://github.com/chiragbairwa/agent-console/releases/latest).
3. Install it. Replace `<version>` with the version of the file:

   ```bash
   sudo apt install ~/Downloads/ayojak_<version>_amd64.deb
   ```

4. Start **Ayojak** from the app menu. Or run `ayojak` in a terminal.

The package installs the `ayojak` command and the desktop app.

### macOS (Apple silicon): .dmg and the CLI

The desktop app needs the `ayojak` command. Thus install both.

1. Install tmux with [Homebrew](https://brew.sh):

   ```bash
   brew install tmux
   ```

2. Download two files from the [latest release](https://github.com/chiragbairwa/agent-console/releases/latest):
   - `Ayojak-<version>-darwin-arm64.dmg` (the app)
   - `ayojak-<version>-darwin-arm64.tar.gz` (the command)
3. Open the `.dmg`. Drag **Ayojak** to **Applications**.
4. The app is not signed with an Apple Developer ID. Thus macOS blocks it after a browser download. Run this command one time:

   ```bash
   xattr -dr com.apple.quarantine "/Applications/Ayojak.app"
   ```

5. Install the command in `~/.local/bin`:

   ```bash
   mkdir -p ~/.local/bin
   tar -xzf ~/Downloads/ayojak-*-darwin-arm64.tar.gz -C ~/.local/bin
   chmod 755 ~/.local/bin/ayojak
   ```

6. Give the app **Full Disk Access**. Do this step before the first start:
   1. Open **System Settings** → **Privacy & Security** → **Full Disk Access**.
   2. Click **+** and choose **/Applications/Ayojak.app**.
   3. Turn on the switch next to **Ayojak**.
   4. If Ayojak is open, quit it and open it again.

   macOS protects Desktop, Documents, Downloads and other folders. Without Full Disk Access, the sessions, the folder chooser and the **Files** viewer cannot read these folders. A session then stops with "macOS blocks access to …".
7. Open **Ayojak** from Applications.

**Intel Mac:** there is no `.dmg` for Intel. Use `ayojak-darwin-x64.tar.gz` in step 5, then run `ayojak` in a terminal. The console opens in your browser.

**The command in a terminal:** when you start `ayojak` from Terminal or iTerm, the console uses the permissions of that terminal app. Then also give **Full Disk Access** to the terminal app, as in step 6.

### Windows

The sessions run in tmux, and tmux is not a Windows program. Install [WSL](https://learn.microsoft.com/windows/wsl/install) with Ubuntu. Then follow the Debian or Ubuntu steps inside WSL.

### Check a download

The release has a `SHA256SUMS` file. Put it in the same folder as your download, then run:

```bash
sha256sum -c SHA256SUMS --ignore-missing     # Linux
shasum -a 256 -c SHA256SUMS --ignore-missing # macOS
```

## First start

1. Start the app. The console starts its server and opens its window.
2. The **Advisor** box starts a Claude session. Talk to it in the command bar at the bottom.
3. Tell the console where your repositories are. Set `roots` and `advisorCwd` in `~/.config/ayojak/config.json`. Then restart the app. See [Config](#config).

   ```json
   {
     "roots": ["/home/you/code"],
     "advisorCwd": "/home/you/code"
   }
   ```

4. If something does not work, run `ayojak doctor` in a terminal. It checks tmux, claude, the config folder and the port.

## Troubleshooting

**macOS says that the app "cannot be opened" or that it is "damaged":** do step 4 of the macOS install. The app is not signed with an Apple Developer ID.

**A session stops at once and its box shows "macOS blocks access to …":** macOS protects the Desktop, Documents and Downloads folders. Give Ayojak access in System Settings → Privacy & Security → Full Disk Access (step 6 of the macOS install). Another option is to keep your repositories outside these folders. On macOS, `ayojak doctor` shows a warning when it cannot read a folder in `roots` or `advisorCwd`. When you run `ayojak doctor` from Terminal, it uses the permissions of Terminal. Thus it can say that a folder is readable while the app is blocked.

**A box shows "claude not found on PATH":** Claude Code that you install with nvm, fnm, volta or asdf is on the `PATH` of your shell profile only. Since v0.5.1 the console reads the `PATH` of your login shell. If `claude` is still not found, link it into `~/.local/bin`:

```bash
mkdir -p ~/.local/bin
ln -s "$(command -v claude)" ~/.local/bin/claude
```

**A box shows "… exited right after start":** run the same agent in a terminal in that folder to see the error. For example, run `claude` in the repository folder.

## Use

```bash
ayojak                # starts the server and opens http://127.0.0.1:7878/?token=…
ayojak --no-open      # start the server, but do not open the browser
ayojak open           # open the desktop app (or --browser for a browser window); starts the console first
ayojak install-launcher   # Linux: add "Ayojak" to the app menu
```

- **Command bar:**
  - Plain text goes to the advisor.
  - `@name text` goes straight to one worker.
  - Shift+click title bars to select several sessions; the text then goes to each one.
- **Focus mode:**
  - Open a terminal full size: double-click a title bar, click ⤢, or press `1`–`9`.
  - Leave focus mode: **Shift+Esc** or **Back to Map**. Plain Esc goes to Claude.
- **Files (Markdown and HTML viewer):**
  - In focus mode, click **Files**. The list shows the `.md` and `.html` files in the folder of the worker. The newest file is first.
  - Type in the filter to find a file. Click a file to read it. **Source** shows the plain text.
  - Click a `.md` or `.html` path in the focus terminal to open that file in the viewer.
  - Markdown shows in GitHub style: tables, task lists and code blocks. A `mermaid` block shows a diagram (this needs the network).
  - The viewer shows only files below the folder of the worker. It does not show hidden files or folders, for example `.env` or `.git`. In a Git repository, `.gitignore` applies to the list.
  - **Esc** closes the viewer. The terminal continues to run behind it.
  - Security: each file shows in a sandbox with its own origin. A script in a file cannot read the console cookie or call the console API.
- **Box size:**
  - Drag the grip in the bottom-right corner of a box to resize it. The console saves the size.
  - Double-click the grip to go back to the default size.
  - Limit: when two browser tabs show the same box, the last tab that fits the terminal sets the terminal size. This also applies when one tab shows the box in focus mode.
- **Connections:**
  - Make one: drag the purple ● port onto another box.
  - Cut one: click its line. The advisor cannot re-make a connection that you cut.
- **Needs You:**
  - Guarded commands: Allow or Deny.
  - Advisor questions: type an answer.
  - Permission prompts: click Open and answer in the terminal.
- **Terminals or Flow:**
  - The top bar switch **Terminals | Flow** changes all boxes. Terminals is the default.
  - The **⇄** button on a box changes only that box. The browser keeps your choice.
  - In Flow, a box shows the agent's checklist as steps: done ✓, running, and next. The time of each step shows on the right.
  - The advisor box and the strip above the canvas show the KPIs: agents running, steps done, needs you, longest step, and finished.
  - Hover a step to see its tool calls (✓ done, ▶ running) and its result. Hover a KPI to see the current step of each agent.
  - The steps come from the hooks:
    - A Markdown checklist in the agent's replies (`- [ ] 1. …`, `1. [x] …`, `[~]`). The console reads the transcript.
    - `TodoWrite` and `TaskCreate`/`TaskUpdate`, when the session has these tools.
    - With no checklist: one step for each prompt.
- **Add Worker, any folder:**
  - **Browse Folders…** opens a folder chooser. It starts on your Desktop, with shortcuts to Desktop, Home and your roots. ⎇ marks a Git repository.
  - Type a **New worktree branch** to work in a Git worktree. **From branch** then lists the local and remote branches; the current branch is the default.
- **Add Worker:** pick a repository under your roots. You can give a new worktree branch and a template.
- **Without the browser:** `tmux -L agent-console attach -t ac-<id>` (detach with `Ctrl-b d`).

## Codex workers

- **Start one:** in Add Worker, set **Agent** to Codex. You can set a model and a reasoning level. The API takes `POST /api/workers` with `agent: "codex"` and `options`.
- **Bypass mode:** a Codex box always runs with no sandbox and no Codex approval prompts. The console guard is the only gate for guarded commands, such as `git push`.
- **Fail-closed guard:** when the console is down or does not answer, the hook denies the tool call. No tool runs until the console is back. The console does not use `ask` for Codex (not verified). A timeout gives `deny`.
- **Trust dialog:** the console marks the folder of the box as trusted for this start. Codex does not ask "Trust this folder?".
- **No Flow plan steps:** a Codex box shows no checklist steps in Flow. Terminals shows the box as usual.
- **Resume:** Restart with resume keeps the same Codex conversation.

## Desktop app (optional)

`desktop/` holds an Electrobun app that shows the console in a native window (WebKitGTK on Linux, WKWebView on macOS, WebView2 on Windows). It does not contain the console: it starts the installed `ayojak` server when it is not running, then opens the page.

- **Build and install (Linux):** install Hutch (`npx electrobun` downloads it once), then `cd desktop && hutch install && hutch run build`. Extract `artifacts/linux-x64-Ayojak-Setup.tar.gz` and run `./installer`. It installs into `~/.local/share/dev.agentconsole.desktop/` and adds an app-menu entry and a Desktop icon.
- **Tray:** Open Ayojak, Open in Browser, Retry, Quit. Closing the window keeps the tray icon. Quit ends the app; the console server and the sessions keep running.
- **One copy:** a second start brings the window to the front, through `~/.config/ayojak/desktop.sock`.
- **Window:** size and position are saved in `~/.config/ayojak/desktop-window.json`.
- **Memory:** about 290 MB, measured on 20 Nov 2026. The app window (`ayojak open`) inside a Chrome that already runs needs about 100 MB, so it is the lighter choice when Chrome is open anyway.

## Advisor agent

- **Switch:** click `Advisor: <agent> ▾` in the top bar. Pick an agent, then click again to confirm. The API call is `POST /api/advisor {"agent":"codex"}`.
- **Conversations:** each agent keeps its own conversation. The console saves the session id when you leave. It resumes that session when you switch back.
- **First agent:** the `advisorAgent` key in `config.json` selects the agent at first start.
- **Codex advisor:** it runs without a sandbox. The guard still applies to it.
- **Rules:** the Codex advisor gets the advisor rules through `developer_instructions`.

## Reviewer

- **Off by default:** the reviewer is a second advisor seat. Add it in the advisor `⋯` menu ("Add Reviewer…"). The API call is `POST /api/reviewer {"agent":"codex"}`. Remove it with `POST /api/reviewer/remove`.
- **Link:** the reviewer has one link, to the lead. It has no link to a worker.
- **Tools:** the reviewer has `list_workers`, `read_worker` and `advise`. It has no tool that changes a worker or a link.
- **Read access:** the reviewer can read any box with `read_worker`, also the lead, for context. It still cannot change anything.
- **Second opinion:** the lead calls `ask_second_opinion`. The reviewer answers with `advise`, and the answer arrives at the lead as `[from Reviewer] …`.
- **Direct message:** type `@reviewer text` to write to the reviewer. Plain text goes to the lead.
- **Swap Roles:** this menu item swaps the agents of the two seats. Each seat resumes its own session. The API call is `POST /api/reviewer/swap-roles`.
- **Limit:** the read-only rule is a cooperative rule. The console tool checks enforce it. It is not a security boundary.
- **Why:** all sessions run as the same operating system user, and Codex runs without a sandbox. Each session can read the console token file. A hostile agent can bypass the rule.

## Remote hosts

Ayojak can run workers on other machines over SSH. A remote worker runs in tmux on the host. Its box appears on your canvas with a host badge.

### What the host needs

- `tmux`, `claude` and `curl` on the `PATH` of a non-interactive SSH login. SSH runs the commands of the console without the interactive shell profile, so a `PATH` set in `~/.zshrc` does not apply. On macOS with Homebrew, add `export PATH=/opt/homebrew/bin:$PATH` to `~/.zshenv` on the host.
- `rsync` 3.0 or newer on both machines, only for the Extra folder in Send to Host. On macOS, run `brew install rsync`. The macOS default is too old.
- A Claude login that works over SSH. On macOS the keychain can stay locked in an SSH session. Then run `claude setup-token` on the host. Put the token in the shell profile of the host as `CLAUDE_CODE_OAUTH_TOKEN`.
- A Mac host must not sleep. Run `sudo pmset -a sleep 0` on it.

### Add a host

1. Click **Hosts**, then **+ Add Host**. Or click **Import ~/.ssh/config** to take the entries of your SSH config.
2. Enter the SSH alias or `user@host`. Use `ssh-agent` or a key file for the login.
3. Click **Save and Connect**. Click **Run Doctor** to check the host.

The console stores no password. It only stores aliases and key file paths. A `password` key in the host data is refused.

Each host has a **Tunnel port**. A reverse tunnel carries the hooks and the console tools from the host to this console. Give each host a port that nothing else uses on that host. When a console also runs on the host, change **Tunnel port** to a different number. A port in use makes the connect fail. The error names the port.

To check one host from the shell, run:

```bash
ayojak doctor --host <id>
```

### Group by Host

Click **Group by Host** in the toolbar. The boxes move into one lane for each host. A light frame shows each lane. You can still drag the boxes.

### Send to Host

Use **Send to Host** in the focus header of a worker to move its work to another host. The dialog sends:

- the branch, as a git bundle,
- the uncommitted changes of tracked files. Untracked files are not sent,
- the brief of the task,
- an optional extra folder, sent with `rsync`. The home folder is refused. A hidden folder in your home folder is refused, unless the folder is inside the worker folder.

### Shell box

Click **Open Shell** on a connected host. A shell box opens a plain login shell on the host. No agent runs in it. Only you can type into it. The console gives agents no way to read it or type into it. The advisor and the workers cannot link to it. This is not a security boundary: see **Not a sandbox** in [Known limits](#known-limits-version-1).

### When the connection drops

The remote workers keep running in tmux. Their boxes show `Host offline`. The console reconnects on its own. When the laptop sleeps, the hooks of the remote workers fail fast. The guard cannot check a command while the console does not answer.

### Known limits of remote hosts

- Send to Host works only from a local worker.
- Send to Host does not send untracked files.
- The patch of uncommitted changes must be UTF-8 text.
- The console token is visible for a short time in the process lists of both machines.
- The step checklist and the transcript view are empty for a remote worker.
- The Extra folder needs `rsync` 3.0 or newer on both machines.

### Security

- The web server stays on `127.0.0.1`. The reverse tunnel binds to `127.0.0.1` on the host. Nothing listens on the network.
- The token travels in the SSH tunnel and in files of mode 600 on the host.
- SSH runs with `BatchMode`. A host that needs a password or a prompt fails. It does not wait.
- The console quotes every argument of a remote command. A repo path or branch name from the UI cannot inject a command.

## Config

`~/.config/ayojak/config.json` (all keys are optional):

```json
{
  "roots": ["/home/you/code"],
  "port": 7878,
  "advisorCwd": "/home/you/code",
  "guardPatterns": ["\\bnpm publish\\b"],
  "templates": [{ "name": "qa", "prompt": "Run the QA checklist", "permissionMode": "plan" }],
  "hookTimeoutSec": 590,
  "advisorDigestMin": 5
}
```

- **Status check:** every `advisorDigestMin` minutes (default 5, `0` = off) the console sends the advisor one line for each worker: state, current step, time in the step, and what it waits on. When nothing changed, the console sends nothing, so a quiet fleet costs no tokens.
- **Defaults:** `roots` and `advisorCwd` are your Desktop, so a teammate needs no config. The console finds the Desktop on each system:
  - Windows: the OneDrive Desktop when it exists, else `%USERPROFILE%\Desktop`.
  - macOS: `~/Desktop`.
  - Linux: `XDG_DESKTOP_DIR` from `~/.config/user-dirs.dirs`, else `~/Desktop`.
  - No Desktop: the home folder.
- **Windows:** the sessions run in tmux, and tmux is not a native Windows program. Run the console in WSL.
- **Token:** `~/.config/ayojak/token` (mode 0600). `ayojak rotate-token` makes a new one. Restart the server and the sessions after you rotate it.
- **State:** `~/.config/ayojak/state.json` holds the boxes, the positions, the connections and the activity.
- **Per-session files:** `~/.config/ayojak/sessions/<id>/`. They hold the hooks and the MCP config, and they are passed with `--settings` and `--mcp-config`. Your global `~/.claude/settings.json` is never changed. The global hooks, env and MCP servers still apply (tested).
- **Which window opens:** when the desktop app is installed, `ayojak` and `ayojak open` open it, and never a browser. Without it, or with `open --browser`, the browser app window opens.
- **App window:** the console opens in its own window (`--app`) of Chrome, Edge, Chromium or Brave, with no tabs and no address bar. When that browser already runs, the window shares its processes, so it costs about the same memory as a tab. With no Chromium browser, it opens a normal tab. WSL uses Edge on the Windows side. On macOS and Windows you can also use the browser menu: Install Ayojak.
- **HTTP hooks:** Claude Code posts each hook event to `http://127.0.0.1:<port>/hook/<Event>`. No process starts for a hook. One small `curl` command remains:
  - `SessionStart`, because Claude Code skips HTTP hooks on that event.
  - There is no Bash fail-safe. When the console does not answer, the HTTP guard hook fails and Claude Code runs the command. A guarded command is not checked while the console is down.
  - Sessions started before this change keep the old `ayojak hook` commands until you restart them.
- **MCP over HTTP:** each session reaches the console tools at `http://127.0.0.1:<port>/mcp` with its token and id in headers. No helper process runs for each session. A session started before this change keeps its old `ayojak mcp` helper until you restart it (⋯ → Restart (Resume)).
- **OTel:** every session adds `agent.role`, `agent.name` and `agent.repo` to your existing `OTEL_RESOURCE_ATTRIBUTES`.

## Known limits (version 1)

- **The guard is light.** It is a regex on the Bash command text: `git push`, `az pipelines … run`, gate approvals and `terraform apply`. A push through an alias, a script or `sh -c` is not caught. Claude Code's own permission prompt is then the only check.
- **Not a sandbox.** All sessions run as your own user. A worker (or a script it runs) can read the token file, call the console API, or use `tmux -L agent-console send-keys` directly. The role checks and the guard stop mistakes, not a hostile process. Do not run untrusted code in a worker.
- **Typing in a direct attach is not seen.** Typing in `tmux -L agent-console attach` does not hold back queued messages. Only typing in the browser does.
- **Queued messages are kept in memory only.** A server restart drops them.
- **Messages are one line.** Line breaks and control characters in advisor and worker messages become spaces or are removed.
- Linux only.

## Build from source

Do this only when you want to change the code, or when there is no download for your system. You need [Bun](https://bun.sh), git, tmux and Claude Code.

### Linux

1. Install tmux and Bun. Then open a new terminal.

   ```bash
   sudo apt install tmux git
   curl -fsSL https://bun.sh/install | bash
   ```

2. Get the code and build the command. `install-bin` copies it to `~/.local/bin`:

   ```bash
   git clone https://github.com/chiragbairwa/agent-console.git
   cd ayojak
   bun install
   mkdir -p ~/.local/bin && bun run install-bin
   ```

3. Check the setup and start the console:

   ```bash
   ayojak doctor
   ayojak
   ```

4. Optional: add **Ayojak** to the app menu with `ayojak install-launcher`.

### macOS

1. Install tmux and git with Homebrew, then install Bun. Then open a new terminal.

   ```bash
   brew install tmux git
   curl -fsSL https://bun.sh/install | bash
   ```

2. Get the code and build the command:

   ```bash
   git clone https://github.com/chiragbairwa/agent-console.git
   cd ayojak
   bun install
   mkdir -p ~/.local/bin && bun run install-bin
   ```

3. Make sure that `~/.local/bin` is on your `PATH`. The default macOS shell is zsh, so add this line to `~/.zprofile`. Then open a new terminal.

   ```bash
   export PATH="$HOME/.local/bin:$PATH"
   ```

4. Check the setup and start the console:

   ```bash
   ayojak doctor
   ayojak
   ```

5. Optional: build the desktop app. The first command makes the app icon (`assets/icon.iconset`) with `sips`. The build writes the app to `desktop/artifacts/`.

   ```bash
   cd desktop && sh scripts/mac-iconset.sh && npx -y electrobun@2.0.7 build --env=stable
   ```

## Develop

```bash
bun test                     # 100+ tests; the e2e test runs only when dist/ayojak exists
bunx tsc --noEmit
bun src/cli.ts serve         # run from source
```

