# Native Test Queue (2026-12-05)

Add one row for each change that is written but not built or tested yet. The bulk gate runs on all rows together. See "Batch mode" in `2026-12-05-native-completion-handoff.md`.

Status values: `queued` (written, not built), `pass` (bulk gate passed), `fail` (bulk gate failed; see Notes), `gui` (needs an on-screen check in phase 4).

## Queue

| # | Phase | Item | Change | Files | Test that proves it | Status | Notes |
|---|---|---|---|---|---|---|---|

## Bulk gate log

| Date and time | Phase | Rows | fmt | clippy | cargo test (pass/fail/ignored) | bun test / typecheck | Duration |
|---|---|---|---|---|---|---|---|
