# Native Shell (Phases 0 and 1) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the Electrobun desktop app with a native Rust + GPUI app that is a client of the existing Bun server, on Linux, macOS and Windows.

**Architecture:** A Cargo workspace in `native/` has three crates. `ac-term` keeps a terminal grid (alacritty_terminal). `ac-client` talks to the Bun server over the HTTP and WebSocket contract and keeps the console model. `ac-ui` is the GPUI binary `agent-console-desktop`. A tokio runtime runs on one background thread; it sends events to GPUI through `async_channel`. The Bun server, the web UI, hooks and MCP do not change, except the CLI default command (Task 12).

**Tech Stack:** Rust stable (edition 2021), `gpui` (git, pinned), `alacritty_terminal`, `tokio`, `tokio-tungstenite`, `reqwest` (rustls), `serde`, `serde_json`, `async-channel`, `tray-icon`, `interprocess`. Bun + TypeScript for Task 12 only.

**Spec:** `docs/superpowers/specs/2026-11-26-native-rust-gpui-design.md`

## Status (2026-12-02)

- Phase 0: done. Released as `native-v0.1.0`. The user said go on 2026-11-30.
- Phase 1: done. Released as `native-v0.2.0`. Numbers are in `## Phase 1 result` of the spec.
- Open: macOS and Windows manual checks, Task 12, and the `v0.6.0` steps of Task 13. All wait for the merge of `native-gpui`.
- Version note: the native version started at `0.1.0` on its own line, not `0.5.0` as Global Constraints says.
- Next work: `docs/superpowers/plans/2026-11-30-native-core-phase2.md`.

## Global Constraints

- GPUI dependency: `gpui = { git = "https://github.com/zed-industries/zed", rev = "<full 40-char sha of cd585371e8>" }`. Do not use the crates.io `gpui`.
- `alacritty_terminal`: the same version that `Cargo.toml` of Zed uses at the pinned `rev`.
- Only `ac-ui` depends on `gpui`. `ac-term` and `ac-client` build and test with no GPU and no window.
- The server binds `127.0.0.1` only. Every request sends header `x-ac-token: <token>`. The token comes from `<config dir>/token`; the port from `<config dir>/config.json` (`port`, default `7878`); env `AC_PORT` and `AC_CONFIG_DIR` win.
- Config dir: `$AC_CONFIG_DIR`, else `~/.config/agent-console` on Linux and macOS, `%APPDATA%\agent-console` on Windows. Use the same rule as `src/paths.ts`.
- Window frame file: `<config dir>/desktop-window.json`, format `{"x":..,"y":..,"width":..,"height":..}`. Default `{x:80,y:60,width:1400,height:900}`. Refuse width below 400 or height below 300.
- Tile terminal scrollback: 100 lines, font size 8. Focus terminal scrollback: 5000 lines, font size 14.
- The app does not stop the server or the tmux sessions when it quits.
- Versions: one app version for the branch: `0.5.0` → `0.6.0` (feat) in `package.json`, `src/mcp.ts` and `native/Cargo.toml` (`[workspace.package] version`). Commit `chore: release v0.6.0`, tag `v0.6.0`.
- Prose in docs and comments: Simplified Technical English.
- Before each commit: `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace` in `native/`. When a task changes `src/` or `tests/`: also `bun test` and `bun run typecheck`. Run one job at a time.

## Review Focus

1. **The Bun server restarts while the app is open.** Expect: tiles show `reconnecting…`, the app retries every 2 s, and the canvas comes back with no new window. → test `client_reconnects_after_server_restart` in Task 3.
2. **A worker is removed while its tile or focus terminal is open.** Expect: the view closes, no panic, no WebSocket stays open. → test `removed_worker_drops_tile` in Task 7.
3. **Invalid UTF-8 or a split escape sequence across two WebSocket frames.** Expect: the grid shows the same text as one frame would. → test `split_escape_across_feeds` in Task 2.
4. **Many workers (30) streaming at once.** Expect: off-screen tiles have no WebSocket; app CPU stays under one core. → test `only_visible_tiles_subscribe` in Task 7 and the 30-worker row in Task 13.
5. **A `guard` need arrives while the window is closed (tray only).** Expect: the tray icon shows the need count, and Open shows the needs panel first. → test `tray_badge_counts_needs` in Task 11.

---

## Phase 0: Spike

### Task 1: Toolchain, workspace and CI build

**Files:**
- Create: `native/Cargo.toml`, `native/rust-toolchain.toml`, `native/crates/ac-term/Cargo.toml`, `native/crates/ac-term/src/lib.rs`, `native/crates/ac-client/Cargo.toml`, `native/crates/ac-client/src/lib.rs`, `native/crates/ac-ui/Cargo.toml`, `native/crates/ac-ui/src/main.rs`
- Create: `.github/workflows/native.yml`
- Modify: `.gitignore` (add `native/target/`)

**Interfaces:**
- Produces: binary `agent-console-desktop` that opens one window titled `Agent Console`.

- [x] **Step 1:** Ask the user before installing Rust. Then run `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y`. Expect `cargo --version` to print a version.
- [x] **Step 2:** Get the full sha: `git ls-remote https://github.com/zed-industries/zed | rg cd585371e8`. If the short sha is not a ref tip, use `gh api repos/zed-industries/zed/commits/cd585371e8 --jq .sha`.
- [x] **Step 3:** Write the workspace with `[workspace.package] version = "0.5.0"`, the three crates and the pinned `gpui`. On Linux, install the GPUI build packages listed in Zed `script/linux` (Vulkan, Wayland, X11, xkbcommon, fontconfig).
- [x] **Step 4:** `main.rs` opens one GPUI window, title `Agent Console`, frame from the default in Global Constraints.
- [x] **Step 5:** Run `cargo run -p ac-ui`. Expect: a window opens and closes with no error in the log.
- [x] **Step 6:** `native.yml`: on pull requests that change `native/**`, run `cargo build -p ac-ui --release` and `cargo test --workspace` on `ubuntu-latest`, `macos-latest`, `windows-latest`.
- [x] **Step 7:** Commit `chore(native): add Rust workspace with pinned GPUI`.

### Task 2: `ac-term` terminal grid

**Files:**
- Create: `native/crates/ac-term/src/grid.rs`
- Test: `native/crates/ac-term/tests/grid.rs`

**Interfaces:**
- Produces:
  - `pub struct TermGrid` with `pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self`
  - `pub fn feed(&mut self, bytes: &[u8])`
  - `pub fn resize(&mut self, cols: u16, rows: u16)`
  - `pub fn row_text(&self, row: u16) -> String` (visible rows only, trailing spaces trimmed)
  - `pub fn cells(&self, row: u16) -> impl Iterator<Item = Cell>`; `pub struct Cell { pub ch: char, pub fg: Rgb, pub bg: Rgb, pub bold: bool, pub italic: bool, pub underline: bool }`
  - `pub fn take_damage(&mut self) -> Damage`; `pub enum Damage { None, Full, Rows(Vec<u16>) }`
  - `pub fn cursor(&self) -> (u16, u16)`
  - `pub fn history_len(&self) -> usize`

- [x] **Step 1: Write the failing tests**

```rust
#[test] fn plain_text() { let mut g = TermGrid::new(20, 5, 100); g.feed(b"hello\r\nworld"); assert_eq!(g.row_text(0), "hello"); assert_eq!(g.row_text(1), "world"); assert_eq!(g.cursor(), (5, 1)); }
#[test] fn split_escape_across_feeds() { let mut a = TermGrid::new(20, 5, 100); a.feed(b"\x1b[31mred"); let mut b = TermGrid::new(20, 5, 100); b.feed(b"\x1b[3"); b.feed(b"1mred"); assert_eq!(a.row_text(0), b.row_text(0)); assert_eq!(a.cells(0).next().unwrap().fg, b.cells(0).next().unwrap().fg); }
#[test] fn split_utf8_across_feeds() { let mut g = TermGrid::new(20, 5, 100); let s = "é".as_bytes(); g.feed(&s[..1]); g.feed(&s[1..]); assert_eq!(g.row_text(0), "é"); }
#[test] fn scrollback_is_capped() { let mut g = TermGrid::new(10, 2, 100); for i in 0..500 { g.feed(format!("{i}\r\n").as_bytes()); } assert_eq!(g.history_len(), 100); }
#[test] fn damage_lists_changed_rows() { let mut g = TermGrid::new(10, 5, 10); g.take_damage(); g.feed(b"\x1b[3;1Hx"); assert_eq!(g.take_damage(), Damage::Rows(vec![2])); assert_eq!(g.take_damage(), Damage::None); }
#[test] fn resize_keeps_text() { let mut g = TermGrid::new(20, 5, 100); g.feed(b"abc"); g.resize(40, 10); assert_eq!(g.row_text(0), "abc"); }
```

- [x] **Step 2:** Run `cargo test -p ac-term`. Expect: FAIL, `TermGrid` not found.
- [x] **Step 3:** Implement `TermGrid` on `alacritty_terminal::Term` with a `vte::ansi::Processor`. Map damage from `Term::damage()`.
- [x] **Step 4:** Run `cargo test -p ac-term`. Expect: 6 passed.
- [x] **Step 5:** Commit `feat(native): add terminal grid on alacritty_terminal`.

### Task 3: `ac-client` contract types and connections

**Files:**
- Create: `native/crates/ac-client/src/{types.rs,config.rs,rest.rs,ws.rs,runtime.rs}`
- Create: `native/crates/ac-client/tests/fixtures/*.json` (one file for each `StateEvent` variant and one `snapshot.json`)
- Create: `native/scripts/fixtures.ts` (Bun script: builds the fixtures from `src/types.ts` sample objects, so Rust and TypeScript use the same JSON)
- Test: `native/crates/ac-client/tests/{types.rs,live.rs}`

**Interfaces:**
- Produces:
  - Serde types that match `src/types.ts`: `Worker`, `Host`, `Link`, `Need`, `NeedKind`, `Activity`, `State`, `StateEvent` (`#[serde(tag = "t")]`, variants `snapshot`, `worker`, `removed`, `links`, `needs`, `pulse`, `activity`, `queued`, `steps`, `host`). Unknown fields are kept out of errors (`#[serde(default)]`, no `deny_unknown_fields`). `StepTrack` is `serde_json::Value` in this phase. `pub struct Snapshot { pub state: State, pub needs: Vec<Need>, pub queued: HashMap<String, u32> }` is the body of the `snapshot` variant; `GET /api/state` and the first `/ws/state` message both carry it.
  - `pub struct Endpoint { pub base: String, pub token: String }`; `pub fn Endpoint::from_env_and_config() -> Endpoint`
  - `pub struct Rest`: `health() -> Result<bool>`, `state() -> Result<Snapshot>`, `post(path: &str, body: serde_json::Value) -> Result<serde_json::Value>`
  - `pub enum ClientEvent { State(StateEvent), Term { id: String, bytes: Vec<u8> }, TermClosed { id: String }, Connection(ConnState) }`; `pub enum ConnState { Up, Reconnecting }`
  - `pub enum Command { SubscribeTerm { id: String, cols: u16, rows: u16 }, UnsubscribeTerm { id: String }, Input { id: String, bytes: Vec<u8> }, Resize { id: String, cols: u16, rows: u16 }, Typing { id: String }, Post { path: String, body: serde_json::Value } }`
  - `pub fn start(ep: Endpoint) -> (async_channel::Sender<Command>, async_channel::Receiver<ClientEvent>)` — spawns one thread with a tokio runtime.
- Wire rules: term input is a binary frame. Resize is the text frame `{"resize":[cols,rows]}`. Typing is the text frame `{"typing":1}`. Reconnect `/ws/state` every 2 s while down.

- [x] **Step 1:** Write `fixtures.ts` and run `bun native/scripts/fixtures.ts`. Expect: 11 JSON files in `tests/fixtures/`.
- [x] **Step 2: Write the failing tests**

```rust
#[test] fn every_fixture_parses() { for f in fixture_files() { serde_json::from_str::<StateEvent>(&read(f)).unwrap(); } }
#[test] fn snapshot_has_workers() { let s: Snapshot = serde_json::from_str(&read("snapshot.json")).unwrap(); assert!(!s.state.workers.is_empty()); }
#[test] fn unknown_field_is_ignored() { let w: Worker = serde_json::from_str(r#"{"id":"a","name":"a","role":"worker","cwd":"/","repo":"/","status":"idle","task":"","x":0,"y":0,"future":1}"#).unwrap(); assert_eq!(w.id, "a"); }
#[test] fn endpoint_env_wins() { /* AC_PORT=9999, AC_CONFIG_DIR=tmp with token "t" */ assert_eq!(ep.base, "http://127.0.0.1:9999"); assert_eq!(ep.token, "t"); }
```

`tests/live.rs` (marked `#[ignore]`, runs with `AC_TEST_LIVE=1` against `bun src/cli.ts serve --no-open` on a free port and a temp `AC_CONFIG_DIR`):

```rust
#[test] #[ignore] fn live_snapshot_first() { /* first ClientEvent::State is Snapshot */ }
#[test] #[ignore] fn client_reconnects_after_server_restart() { /* kill server, expect Connection(Reconnecting); start it, expect Connection(Up) then Snapshot within 5 s */ }
```

- [x] **Step 3:** Run `cargo test -p ac-client`. Expect: FAIL, types not found.
- [x] **Step 4:** Implement the types, `Endpoint`, `Rest` and `start`.
- [x] **Step 5:** Run `cargo test -p ac-client` and `AC_TEST_LIVE=1 cargo test -p ac-client -- --ignored`. Expect: all pass.
- [x] **Step 6:** Commit `feat(native): add console client for the HTTP and WebSocket contract`.

### Task 4: Spike view and measurement (phase 0 gate)

**Files:**
- Create: `native/crates/ac-ui/src/term_view.rs`, `native/crates/ac-ui/src/keys.rs`
- Create: `native/scripts/measure.sh`
- Test: `native/crates/ac-ui/tests/keys.rs`

**Interfaces:**
- Consumes: `TermGrid` (Task 2), `start`, `Command`, `ClientEvent` (Task 3).
- Produces:
  - `pub struct TermView` (GPUI view): `fn new(id: String, grid: TermGrid, font_size: f32, tx: Sender<Command>, cx) -> Self`. Paints only damaged rows. Sends `Resize` when its size in cells changes.
  - `pub fn encode_key(k: &gpui::Keystroke, app_cursor: bool) -> Option<Vec<u8>>`
  - `measure.sh <pid...>`: prints PSS (MB) from `/proc/<pid>/smaps_rollup` and CPU % from 3 `top` samples at 2 s, one line for each pid, then a total line.

- [x] **Step 1: Write the failing tests**

```rust
#[test] fn enter_is_cr() { assert_eq!(encode_key(&ks("enter"), false), Some(b"\r".to_vec())); }
#[test] fn ctrl_c() { assert_eq!(encode_key(&ks("ctrl-c"), false), Some(vec![3])); }
#[test] fn arrow_up_normal_and_app_mode() { assert_eq!(encode_key(&ks("up"), false), Some(b"\x1b[A".to_vec())); assert_eq!(encode_key(&ks("up"), true), Some(b"\x1bOA".to_vec())); }
#[test] fn escape() { assert_eq!(encode_key(&ks("escape"), false), Some(vec![0x1b])); }
#[test] fn plain_char() { assert_eq!(encode_key(&ks("a"), false), Some(b"a".to_vec())); }
```

- [x] **Step 2:** Run `cargo test -p ac-ui --test keys`. Expect: FAIL.
- [x] **Step 3:** Implement `encode_key` and `TermView`. `main.rs` takes `--worker <id>` and shows that worker in one `TermView` at font size 14.
- [x] **Step 4:** Run the tests. Expect: 5 passed.
- [x] **Step 5:** Manual check on Linux: start the Bun server, run `cargo run --release -p ac-ui -- --worker advisor`, type a prompt, resize the window. Expect: text matches the web UI, keys reach Claude, the layout follows the resize.
- [~] **Step 6:** Run the same check on macOS and Windows (Windows: worker on a remote host or in WSL). Write the result for each OS.
  - Blocked by: no macOS or Windows machine. CI (`native.yml`) builds and tests on the three OSes. A manual run is not done.
- [x] **Step 7:** Run `native/scripts/measure.sh` for the spike with 1 worker streaming. Add a `## Phase 0 result` section to the spec with the numbers and the OS results.
- [x] **Step 8:** Commit `feat(native): add spike terminal view and measure script`.
- [x] **Step 9: Gate.** Show the user the phase 0 result. Continue to phase 1 only after the user says go.

---

## Phase 1: Native shell

### Task 5: Console model

**Files:**
- Create: `native/crates/ac-client/src/model.rs`
- Test: `native/crates/ac-client/tests/model.rs`

**Interfaces:**
- Produces: `pub struct Console { pub workers: IndexMap<String, Worker>, pub links: Vec<Link>, pub cut: Vec<String>, pub needs: Vec<Need>, pub queued: HashMap<String, u32>, pub hosts: HashMap<String, HostState>, pub activity: VecDeque<Activity> }`; `pub fn apply(&mut self, ev: StateEvent) -> Changed`; `pub enum Changed { All, Worker(String), Removed(String), Links, Needs, Other }`; `pub fn needs_sorted(&self) -> Vec<&Need>`; `pub struct HostState { pub state: String, pub latency_ms: Option<u32>, pub last_error: Option<String> }` (from the `host` event).

- [x] **Step 1: Write the failing tests**

```rust
#[test] fn snapshot_replaces_all() { /* apply snapshot fixture, then a second snapshot with 1 worker: workers.len() == 1, Changed::All */ }
#[test] fn removed_deletes_worker_and_queue() { /* apply removed{id:"w1"}: !workers.contains_key("w1"), !queued.contains_key("w1") */ }
#[test] fn needs_order_guard_question_permission_waiting() { /* kinds in order waiting, guard, permission, question → sorted guard, question, permission, waiting */ }
#[test] fn activity_keeps_last_200() { /* apply 250 activity events: activity.len() == 200 */ }
```

- [x] **Step 2:** Run `cargo test -p ac-client --test model`. Expect: FAIL.
- [x] **Step 3:** Implement `Console::apply` and `needs_sorted`. The sort order is the one in `web/app.ts` line 225.
- [x] **Step 4:** Run the tests. Expect: 4 passed.
- [x] **Step 5:** Commit `feat(native): add console model`.

### Task 6: Canvas with worker boxes

**Files:**
- Create: `native/crates/ac-ui/src/canvas.rs`, `native/crates/ac-ui/src/camera.rs`, `native/crates/ac-ui/src/worker_box.rs`
- Test: `native/crates/ac-ui/tests/camera.rs`

**Interfaces:**
- Consumes: `Console` (Task 5), `Command::Post` (Task 3).
- Produces: `pub struct Camera { pub x: f32, pub y: f32, pub zoom: f32 }`; `fn world_to_screen(&self, p: Point) -> Point`; `fn screen_to_world(&self, p: Point) -> Point`; `fn zoom_at(&mut self, screen: Point, factor: f32)` (zoom clamped to 0.2..=3.0); `pub fn hit_test(workers: &[&Worker], world: Point) -> Option<String>` (top-most box wins; default box size from `web/canvas.ts`).
- Box header: name, status colour, host badge, queued count. Drag ends → `Post { path: "/api/workers/<id>/move", body: {x, y} }`. Resize ends → `/resize` with `{w, h}`. Middle drag or Space + drag pans. Ctrl + wheel zooms at the pointer.

- [x] **Step 1: Write the failing tests**

```rust
#[test] fn round_trip() { let c = Camera { x: 10., y: -5., zoom: 1.5 }; let p = pt(33., 44.); assert_eq!(c.screen_to_world(c.world_to_screen(p)), p); }
#[test] fn zoom_keeps_point_under_pointer() { let mut c = Camera::default(); let s = pt(200., 100.); let w = c.screen_to_world(s); c.zoom_at(s, 2.0); assert_eq!(c.screen_to_world(s), w); }
#[test] fn zoom_is_clamped() { let mut c = Camera::default(); c.zoom_at(pt(0., 0.), 100.); assert_eq!(c.zoom, 3.0); }
#[test] fn hit_test_top_most() { /* two overlapping boxes, later one wins */ }
```

- [x] **Step 2:** Run `cargo test -p ac-ui --test camera`. Expect: FAIL.
- [x] **Step 3:** Implement `Camera`, `hit_test` and the canvas view.
- [x] **Step 4:** Run the tests. Expect: 4 passed. Manual: move a box in the native app; the web UI shows the new position.
- [x] **Step 5:** Commit `feat(native): add canvas with worker boxes`.

### Task 7: Tile terminals with visibility control

**Files:**
- Create: `native/crates/ac-ui/src/tiles.rs`
- Test: `native/crates/ac-ui/tests/tiles.rs`

**Interfaces:**
- Consumes: `TermView` (Task 4), `Camera` (Task 6).
- Produces: `pub struct Visibility { last_seen: HashMap<String, Instant> }`; `pub fn update(&mut self, visible: &HashSet<String>, now: Instant) -> (Vec<String>, Vec<String>)` returns (subscribe, unsubscribe). A tile unsubscribes 2 s after it leaves the screen. A worker with `kind: "linked"` never subscribes.

- [x] **Step 1: Write the failing tests**

```rust
#[test] fn only_visible_tiles_subscribe() { /* 30 workers, 4 visible → subscribe.len() == 4 */ }
#[test] fn unsubscribe_after_two_seconds_off_screen() { /* visible at t0; hidden at t0+1s → no unsubscribe; at t0+2.1s → unsubscribe ["w1"] */ }
#[test] fn back_on_screen_cancels_unsubscribe() { /* hidden at t0+1s, visible at t0+1.5s → nothing at t0+3s */ }
#[test] fn removed_worker_drops_tile() { /* Changed::Removed("w1") while subscribed → unsubscribe ["w1"], no tile for w1 */ }
#[test] fn linked_worker_never_subscribes() { }
```

- [x] **Step 2:** Run `cargo test -p ac-ui --test tiles`. Expect: FAIL.
- [x] **Step 3:** Implement `Visibility` and the tile views (scrollback 100, font size 8, no cursor blink).
- [x] **Step 4:** Run the tests. Expect: 5 passed.
- [x] **Step 5:** Commit `feat(native): add tile terminals that stream only when visible`.

### Task 8: Focus terminal

**Files:**
- Create: `native/crates/ac-ui/src/focus.rs`
- Modify: `native/crates/ac-ui/src/canvas.rs` (double-click opens focus; Escape twice or the close button closes it)

**Interfaces:**
- Consumes: `TermView`, `encode_key` (Task 4).
- Produces: `pub struct FocusView` with scrollback 5000, font size 14, cursor blink. A key press sends `Command::Typing` before `Command::Input`, the same as the web page. Copy: Ctrl+Shift+C (Cmd+C on macOS). Paste: Ctrl+Shift+V (Cmd+V on macOS), sent as bracketed paste when the grid mode asks for it.

- [x] **Step 1: Write the failing test** in `tests/keys.rs`: `#[test] fn paste_is_bracketed_when_mode_on() { assert_eq!(paste_bytes("a\nb", true), b"\x1b[200~a\nb\x1b[201~".to_vec()); assert_eq!(paste_bytes("a\nb", false), b"a\rb".to_vec()); }`
- [x] **Step 2:** Run it. Expect: FAIL.
- [x] **Step 3:** Implement `paste_bytes(text: &str, bracketed: bool) -> Vec<u8>` in `keys.rs` and `FocusView`.
- [x] **Step 4:** Run `cargo test -p ac-ui`. Expect: all pass. Manual: run a long Claude task in focus; scroll back 1000 lines; resize; type during output.
- [x] **Step 5:** Commit `feat(native): add focus terminal`.

### Task 9: Needs panel

**Files:**
- Create: `native/crates/ac-ui/src/needs.rs`
- Test: `native/crates/ac-ui/tests/needs.rs`

**Interfaces:**
- Consumes: `Console::needs_sorted` (Task 5).
- Produces: `pub fn need_action(nid: &str, a: NeedAction) -> (String, serde_json::Value)`; `pub enum NeedAction { Allow, Deny, Answer(String) }`; `pub fn answer_ok(text: &str) -> bool` (false when the trimmed text is empty). Labels: guard `asks to run`, question `asks you`, permission `needs permission`, waiting `is waiting`. Buttons: guard → Allow, Deny, Open. question → text field + Answer. Others → Open. Empty text: `Nothing waits on you.`

- [x] **Step 1: Write the failing tests**

```rust
#[test] fn allow_body() { assert_eq!(need_action("n1", NeedAction::Allow), ("/api/needs/n1".into(), json!({"decision":"allow"}))); }
#[test] fn deny_body() { assert_eq!(need_action("n1", NeedAction::Deny).1, json!({"decision":"deny"})); }
#[test] fn answer_body_trims() { assert_eq!(need_action("n1", NeedAction::Answer("  yes ".into())).1, json!({"decision":"answer","text":"yes"})); }
#[test] fn empty_answer_sends_nothing() { /* Answer("  ") → the view does not send; test the guard fn `answer_ok("  ") == false` */ }
```

- [x] **Step 2:** Run `cargo test -p ac-ui --test needs`. Expect: FAIL.
- [x] **Step 3:** Implement `need_action`, `answer_ok` and the panel view.
- [x] **Step 4:** Run the tests. Expect: 4 passed. Manual: let a worker run `git push --dry-run`; Allow in the native app; the worker continues.
- [x] **Step 5:** Commit `feat(native): add needs panel with Allow, Deny and Answer`.

### Task 10: Send box and browser hand-off

**Files:**
- Create: `native/crates/ac-ui/src/sendbox.rs`, `native/crates/ac-ui/src/handoff.rs`

**Interfaces:**
- Produces: send box: `Post { path: "/api/send", body: {"targets": [names], "text": text} }`. Targets: the selected boxes, else the advisor. `pub fn browser_url(ep: &Endpoint, view: Option<&str>) -> String` → `<base>/?token=<token>`, plus `#<view>` when set. Menu items that open the browser for the screens not in phase 1: `Flow`, `Hosts`, `Add Worker`, `Send to Host`, `Advisor and Reviewer`.

- [x] **Step 1: Write the failing tests** in `tests/handoff.rs`: `browser_url` with no view equals `http://127.0.0.1:7878/?token=t`; with `Some("hosts")` ends with `#hosts`.
- [x] **Step 2:** Run. Expect: FAIL.
- [x] **Step 3:** Implement. If `web/app.ts` has no hash routes, open the plain URL and do not add `#<view>`; change the test to match and write why in the commit body.
- [x] **Step 4:** Run the tests. Expect: pass. Manual: send `hello` to a worker; it arrives.
- [x] **Step 5:** Commit `feat(native): add send box and browser hand-off`.

### Task 11: App shell: tray, one copy, window frame, server start

**Files:**
- Create: `native/crates/ac-ui/src/{tray.rs,single.rs,frame.rs,server.rs}`
- Test: `native/crates/ac-ui/tests/{frame.rs,server.rs,tray.rs}`

**Interfaces:**
- Produces:
  - `pub fn load_frame(path: &Path) -> Frame`; `pub fn save_frame(path: &Path, f: &Frame)` (writes only when changed).
  - `pub fn console_bin(env: &Env, home: &Path, exists: impl Fn(&Path) -> bool) -> Option<PathBuf>`: order `AGENT_CONSOLE_BIN`, `agent-console` on `PATH`, `~/.local/bin/agent-console`.
  - `pub async fn ensure_console(ep: &Endpoint) -> Result<(), String>`: when `/api/health` fails, start `<bin> serve --no-open` detached (`setsid` on Unix, `DETACHED_PROCESS` on Windows), log to `<config dir>/serve.log`, poll 60 × 250 ms. Error texts are the same as `desktop/src/bun/index.ts` lines 63 and 72.
  - Single instance: local socket `<config dir>/desktop.sock` (Unix) or named pipe `agent-console-desktop` (Windows). A second copy sends `open\n` and exits.
  - Tray menu: `Open Agent Console`, `Open in Browser`, `Retry`, separator, `Quit (Sessions Keep Running)`. `pub fn tray_title(needs: usize) -> String` → `Agent Console` or `Agent Console (3)`.
  - Closing the window keeps the tray. Quit ends only this app.

- [x] **Step 1: Write the failing tests**

```rust
#[test] fn frame_default_when_missing() { assert_eq!(load_frame(&tmp("none.json")), Frame { x: 80., y: 60., width: 1400., height: 900. }); }
#[test] fn frame_too_small_is_refused() { /* file {x:0,y:0,width:300,height:200} → default */ }
#[test] fn frame_round_trip() { }
#[test] fn console_bin_order() { /* AGENT_CONSOLE_BIN wins; then PATH; then ~/.local/bin */ }
#[test] fn tray_badge_counts_needs() { assert_eq!(tray_title(0), "Agent Console"); assert_eq!(tray_title(3), "Agent Console (3)"); }
```

- [x] **Step 2:** Run `cargo test -p ac-ui`. Expect: FAIL.
- [x] **Step 3:** Implement the four modules. When the window opens from the tray and a `guard` need exists, show the needs panel first.
- [~] **Step 4:** Run the tests. Expect: all pass. Manual on each OS: start two copies (second one focuses the first); close the window (tray stays); Quit (tmux sessions stay: `tmux -L agent-console ls`).
  - Partly done: the tests pass. Linux is listed as done in `## Phase 1 result` of the spec. macOS and Windows are not checked.
- [x] **Step 5:** Commit `feat(native): add tray, single instance, window frame and server start`.

### Task 12: CLI opens the native app by default

**Files:**
- Modify: `src/cli.ts` (default command `open`; usage text), `src/appwindow.ts:42-59` (`desktopLauncher` finds `agent-console-desktop`), `src/serve.ts:37-42` (`serve` opens the browser, never the desktop app)
- Test: `tests/appwindow.test.ts`, `tests/` CLI test for the default command

**Interfaces:**
- Produces: `desktopLauncher()` search order: `AGENT_CONSOLE_DESKTOP`, `agent-console-desktop` next to the running binary, `agent-console-desktop` on `PATH`, then the old Electrobun launcher path (kept until Task 13 step 6). `uiCommand(url, { browser: true })` is unchanged.
- New usage lines:
  - `agent-console [open]          open the native app (starts the console when it is not running)`
  - `agent-console serve [--no-open]   start the console and open it in the browser`
  - `agent-console open --browser  open the console in a browser window`

- [~] **Step 1: Write the failing tests**

```ts
test('desktopLauncher prefers the native app next to the binary', () => { expect(desktopLauncher({ env: {}, home: '/h', exists: p => p === '/opt/ac/agent-console-desktop', selfDir: '/opt/ac' })).toBe('/opt/ac/agent-console-desktop'); });
test('desktopLauncher falls back to the Electrobun launcher', () => { /* only the old path exists → old path */ });
test('serve opens the browser even when the native app exists', () => { expect(serveUi('http://x', { desktop: '/opt/ac/agent-console-desktop' }).kind).not.toBe('desktop'); });
test('no command means open', async () => { /* main([]) calls openApp */ });
```

- [~] **Step 2:** Run `bun test tests/appwindow.test.ts`. Expect: FAIL.
- [~] **Step 3:** Implement. Add `selfDir` to the `desktopLauncher` options; add `serveUi(url, o)` in `src/appwindow.ts` and use it in `src/serve.ts`.
- [~] **Step 4:** Run `bun test` and `bun run typecheck`. Expect: all pass.
- [~] **Step 5:** Commit `feat: agent-console opens the native app; serve opens the browser`.
  - Blocked by: the merge of `native-gpui` into `main`. This task changes the current app (see `## Phase 1 result` in the spec). The Rust CLI has the same rule in `ac-cli` (`ui_command_*` tests).

### Task 13: Measure, gate, release

**Files:**
- Modify: `docs/superpowers/specs/2026-11-26-native-rust-gpui-design.md` (add `## Phase 1 result`), `.github/workflows/release.yml` (build `agent-console-desktop` for the three OSes and attach it), `CLAUDE.md` (version files: add `native/Cargo.toml`), `package.json`, `src/mcp.ts`, `native/Cargo.toml`
- Create: `release-notes/v0.6.0.md`

- [x] **Step 1:** Run `native/scripts/measure.sh` with 6 streaming workers, then with 30 workers (4 tiles on screen). Expect: 6 workers meet the phase 1 targets in spec section 3. 30 workers: app CPU below 100% of one core.
- [x] **Step 2:** Write the numbers in `## Phase 1 result`.
- [~] **Step 3:** Add the `agent-console-desktop` build to `release.yml`. Keep the Electrobun job until step 6.
- [~] **Step 4:** Version check (`rg -n '"version"' package.json; rg -n "version: '" src/mcp.ts`), then set `0.6.0` in the three files. Write `release-notes/v0.6.0.md`. Update `CLAUDE.md` section 3 to name `native/Cargo.toml`.
- [~] **Step 5:** Run all checks from Global Constraints. Commit `chore: release v0.6.0`. Tag `git tag -a v0.6.0 -m "v0.6.0: native desktop app (Rust + GPUI)"`. If the tag exists, stop and tell the user.
- [~] **Step 6: Gate.** Show the user the phase 1 result. Only after the user says yes, remove `desktop/`, the Electrobun job and the old launcher path in a separate branch `chore/remove-electrobun`.
  - Changed by the user on 2026-11-30: the native app got its own release line (`native/Cargo.toml`, tags `native-vX.Y.Z`, `native-release.yml`). Released: `native-v0.1.0` (phase 0) and `native-v0.2.0` (phase 1). Steps 3 to 6 wait for the merge into `main`. The Electrobun app stays until then.
