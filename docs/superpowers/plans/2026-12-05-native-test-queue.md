# Native Test Queue (2026-12-05)

Add one row for each change that is written but not built or tested yet. The bulk gate runs on all rows together. See "Batch mode" in `2026-12-05-native-completion-handoff.md`.

Status values: `queued` (written, not built), `pass` (bulk gate passed), `fail` (bulk gate failed; see Notes), `gui` (needs an on-screen check in phase 4).

## Queue

| # | Phase | Item | Change | Files | Test that proves it | Status | Notes |
|---|---|---|---|---|---|---|---|
| 1 | 1 | D7 | Tests for Resume Last Session and Start Fresh on a stopped worker | `ac-core/tests/workers.rs` | `restart_resume_last_session_of_a_stopped_worker_resumes_its_session_id`, `restart_start_fresh_of_a_stopped_worker_starts_with_no_resume` | pass | `6fe4db6` |
| 2 | 1 | E5 (#16) | `hookTimeoutSec` is `f64`; the guard wait uses milliseconds with fractions; the Codex limit rounds up | `ac-core/src/{types,store}.rs`, `ac-core/src/agents/{types,codex}.rs`, `ac-server/src/hookserver.rs`, tests in `ac-core/tests/{store,codex,workers}.rs`, `ac-server/tests/hookserver.rs` | `load_config_keeps_a_fractional_hook_timeout_sec_review_16`, `hook_timeout_sec_fraction_rounds_the_limit_up_review_16`, `handle_hook_a_fractional_hook_timeout_sec_waits_that_long_review_16`, `hook_timeout_ms_converts_seconds_with_fractions` | pass | `c941ca9` |
| 3 | 1 | E6 | Route test for each need kind: guard (Allow), question (Answer), permission and waiting (cleared by the session) | `ac-server/tests/server.rs` | `needs_of_each_kind_come_from_hooks_and_tools_and_resolve_by_route` | pass | `c941ca9`. GUI check of the four need cards stays for phase 4 (M1/E6 screen). |
| 4 | 1 | G3 (#10) | `pulse` publishes under the registry lock; order and lag tests | `ac-core/src/workers.rs`, `ac-core/tests/{workers,tools}.rs`, `ac-server/tests/server.rs` | `a_pulse_keeps_its_order_after_the_snapshot_boundary_and_lag_is_reported`, `send_to_worker_publishes_the_pulse_before_the_activity`, `server_api_ws_state_closes_on_lag_and_a_new_socket_gets_a_snapshot` | pass | `e068589` |
| 5 | 2 | B6 | AppImage self-path: hooks, MCP and the launcher name `$APPIMAGE`, not the extracted copy | `ac-server/src/serve.rs` | `verify-linux-packages.sh`: "AppImage launcher names the AppImage" | pass | `9e04384` |
| 6 | 2 | B6 / Q1 / Q4 | Linux `.deb` and AppImage packaging with `SHA256SUMS` | `native/scripts/package-linux.sh` | `verify-linux-packages.sh`: metadata, files, checksums, packaged help, e2e, legacy MCP | pass | `9e04384`; 13/13 checks |
| 7 | 2 | B6 | Package check, benchmark and key-to-pixel scripts (replace the lost `/tmp` scripts) | `native/scripts/{verify-linux-packages.sh,bench-linux.sh,key-latency.py}` | Run on the release executable; numbers in the B6 record of `2026-11-30-native-core-phase2.md` | pass | `4cc6ea5`. First bench run was invalid: screen too small (window cut off, 3 of 6 boxes in view). Fixed the harness and ran again. |
| 8 | 3 | A2, A4, A11 | Process tests of `serve`, `open`, `open --browser` and help, with fake launchers and no display | `ac-cli/tests/cli.rs` | `help_h_and_dash_dash_help_print_the_usage_and_a_bad_command_exits_2`, `serve_runs_the_server_and_opens_no_window_when_a_page_reconnects`, `open_starts_the_console_first_then_opens_the_desktop_app` | pass | `3ffe417`. |
| 9 | 3 | B4 | Debounce and flush test of `state.json` | `ac-core/tests/workers.rs` | `state_writes_are_debounced_200_ms_and_flush_writes_at_once` | pass | `8ad0d32`. |
| 10 | 3 | B6 | Raw 0.7.0 `config.json` and `state.json` fixture: load, save hosts, round trip | `ac-core/tests/store.rs`, `ac-core/tests/v070_fixtures/` | `a_v070_config_loads_with_every_key`, `saving_hosts_keeps_every_other_v070_config_key`, `a_v070_state_loads_with_no_loss_and_saves_in_the_same_format` | pass | `8ad0d32`. |
| 11 | 3 | C5, C6, C8, C9, C10, C11, C15 | Route tests: GET /api/workers, disconnect, transcript, send-preview, worker actions, event matrix, terminal socket, error responses | `ac-server/tests/server.rs` | the 9 tests under "parity C5, C6, C8, C9, C10, C11, C15" | pass | First gate: failed (the test expected the first activity event; `connect` also writes one). Fixed the test. `63c22b1`. Tests put a fake `code` first on PATH. |
| 12 | 3 | #7 (C11) | Bounded viewer queue (512 messages). A full viewer is dropped and reconnects; the last dropped viewer stops the attach | `ac-server/src/{pty,routes}.rs`, `ac-ui/src/local_client.rs`, `ac-server/tests/pty.rs` | `a_viewer_with_a_full_queue_is_dropped_and_the_other_viewer_keeps_its_output`, `the_attach_stops_when_its_only_viewer_is_dropped_for_a_full_queue` | pass | `63c22b1`. |
| 13 | 3 | #12, #13, #14 (C13) | MCP GET/DELETE as the SDK; protocol header checked after decode; `clientInfo` schema; concurrent batches; stdio task reaping | `ac-server/src/{mcp,routes}.rs`, `ac-server/tests/{mcp,server}.rs` | `http_get_and_delete_follow_the_sdk_transport_review_12`, `http_initialize_schema_and_protocol_header_order_review_13`, `http_batch_members_run_together_review_14`, `mcp_get_delete_and_protocol_header_follow_the_sdk_over_http` | pass | `63c22b1`. |
| 14 | 3 | #18 (C5, C8) | Docs `truncated` only when true; locale-like tie sort; dirs field order | `ac-core/src/{viewer,dirs}.rs`, `ac-server/src/routes.rs`, tests | `docs_and_dirs_replies_keep_the_field_order_review_18`, `docs_with_the_same_time_sort_like_locale_compare`, `locale_cmp_puts_case_second_and_lowercase_first` | pass | `63c22b1`. |
| 15 | 3 | #19 (C7) | `js_string` follows JavaScript `String` | `ac-server/src/routes.rs`, `ac-server/tests/server.rs` | `post_api_send_coerces_the_text_as_javascript_string_review_19` | pass | `63c22b1`. |
| 16 | 3 | #20 (B1) | One port parser for `AC_PORT`; config port never wraps | `ac-core/src/store.rs`, `ac-server/src/serve.rs`, `ac-cli/src/{cli,open}.rs`, `ac-core/tests/store.rs` | `parse_port_accepts_the_number_forms_of_javascript_and_checks_the_range`, `load_config_does_not_wrap_a_port_out_of_range_review_20` | pass | `8ad0d32`. `ac-client` keeps its own `AC_PORT` read (no `ac-core` dependency). |
| 17 | 4 | K5 | Mouse reports: `TermGrid::mouse_report` (SGR and X10); the view sends the wheel (box and focus) and clicks/drags (focus) to tmux | `ac-term/src/{grid,lib}.rs`, `ac-term/tests/grid.rs`, `ac-ui/src/term_view.rs`, `ac-ui/tests/term_view.rs` | 5 `ac-term` mouse tests, 4 `term_view` tests; Xvfb check: the wheel puts tmux in copy mode | pass | RED seen for both crates before the code. Xvfb: the wheel on a box gives tmux copy mode `[88/88]`; wheel down leaves it; a drag in focus copies a tmux selection. |

## Bulk gate log

| Date and time | Phase | Rows | fmt | clippy | cargo test (pass/fail/ignored) | bun test / typecheck | Duration |
|---|---|---|---|---|---|---|---|
| 2026-12-05 20:41 | 1 | 1–4 | pass | pass (7 s, `-j 4`) | 879 / 0 / 2 | not run (no `src/` or `tests/` change) | 6 min 41 s (test build 6 min 17 s) |
| 2026-12-05 20:53 | 2 | 5–7 | — | — (no Rust change after gate 1) | — | — | release build 35 s; package checks 10 s; bench 2 runs of about 1 min |
| 2026-12-05 21:09 | 3 | 8–16 | pass | pass (5 s) | 904 / 1 / 2 | not run (no `src/` or `tests/` change) | 3 min 51 s |
| 2026-12-05 21:14 | 3 | 8–16 (re-run) | pass | pass (1 s) | 905 / 0 / 2 | not run | 20 s |
| 2026-12-05 21:58 | 4 | 17 | pass | pass (3 s) | 914 / 0 / 2 | not run (no `src/` or `tests/` change) | 4 min 51 s; release build 33 s |
