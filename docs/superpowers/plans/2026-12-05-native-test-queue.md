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

## Bulk gate log

| Date and time | Phase | Rows | fmt | clippy | cargo test (pass/fail/ignored) | bun test / typecheck | Duration |
|---|---|---|---|---|---|---|---|
| 2026-12-05 20:41 | 1 | 1–4 | pass | pass (7 s, `-j 4`) | 879 / 0 / 2 | not run (no `src/` or `tests/` change) | 6 min 41 s (test build 6 min 17 s) |
| 2026-12-05 20:53 | 2 | 5–7 | — | — (no Rust change after gate 1) | — | — | release build 35 s; package checks 10 s; bench 2 runs of about 1 min |
