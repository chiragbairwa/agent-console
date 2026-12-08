# Repository Guidelines

## Project structure

Ayojak has a Bun/TypeScript CLI and server in `src/`. Agent-specific adapters live in `src/agents/`. Edit browser behavior, HTML, and CSS in `web/`. The Electrobun desktop wrapper has its own source and assets in `desktop/src/` and `desktop/assets/`. The separate Rust/GPUI application is a Cargo workspace under `native/`, with implementation crates in `native/crates/`.

## Development commands

Run these commands from the repository root:

- `bun install` installs TypeScript project dependencies.
- `bun run src/cli.ts --help` shows the commands available when running the CLI from source.
- `bun run build` compiles the executable to `dist/ayojak`.
- `bun run typecheck` checks TypeScript without emitting files.
- `bun test` runs the Bun test suite.

## Coding style and tests

Follow the surrounding TypeScript style: two-space indentation, single quotes, semicolons, camelCase functions, and PascalCase types. Use `import type` for type-only imports.

Place Bun tests in `tests/<module>.test.ts`. Use descriptive test names that identify observable behavior. Check `tests/fakes.ts` for reusable test doubles. Run a focused file with `bun test tests/slug.test.ts`, then run the full suite and typecheck before submitting.

For native changes, run these checks sequentially from `native/`: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`.

## Commits and pull requests

Branch from `main` using `feat/<short-name>` or `fix/<short-name>` for the TypeScript app. Native work also branches from `main` (`feat/native-<short-name>` or `fix/native-<short-name>`). Use imperative commit subjects with a type and optional scope, as in `test(native): verify the shared server contract`.

In the pull request, describe the behavior change and report the checks you ran. Follow the release rules below for version updates, release commits, and annotated tags. Obtain approval before pushing, merging, or deleting a branch.

## Release rules: branches, versions and tags (automatic)

Do these steps for each fix or feature. You do not need to ask first.

### 1. Make a branch before the first code change

- A feature: `feat/<short-name>`. A fix: `fix/<short-name>`.
- Make the branch from `main`. Use a worktree under `.worktrees/<short-name>` when other work runs in the main checkout.
- Do not change code on `main` directly.

### 2. Select the version step

The app version uses `MAJOR.MINOR.PATCH`.

| Change | Step | Example |
|---|---|---|
| `feat`: new behaviour that a user can see or use | MINOR | `0.1.3` → `0.2.0` |
| `fix`: a bug fix, with no new behaviour | PATCH | `0.1.3` → `0.1.4` |
| Docs, tests, refactor or chore only | No version step | — |

- Never change MAJOR. Only the user changes MAJOR.
- One branch gets one version step. Use the largest step of its commits: a branch with a feat and a fix gets MINOR.

### 3. Update the version in all places

The app version is in two files. They must always show the same value:

- `package.json` → `"version"`
- `src/mcp.ts` → `new McpServer({ name: 'ayojak', version: '…' })`

The desktop app has its own version (`desktop/package.json` and `desktop/electrobun.config.ts`). Change it only when the branch changes files in `desktop/`. Use the same MINOR/PATCH rule, and keep these two desktop files the same.

### 4. Commit the version step

- Make the version step the last commit on the branch, after the tests pass.
- Commit message: `chore: release vX.Y.Z`.

### 5. Tag the version commit

- Make an annotated tag on that commit: `git tag -a vX.Y.Z -m "vX.Y.Z: <one-line summary>"`.
- The tag name is the new app version with a `v` prefix.
- If the tag exists already, stop and tell the user. Do not move or delete a tag.

### 6. Before you finish

- Run `bun test` and `bun run typecheck`. Report the result.
- Tell the user the branch name, the old and the new version, and the tag.
- Merging into `main`, pushing and deleting a branch still need the user's approval.

### Version check

Before a version step, check that the two app version files agree:

```bash
rg -n '"version"' package.json; rg -n "version: '" src/mcp.ts
```

If they do not agree, tell the user. Use the higher value as the base.

## Native app (Rust + GPUI) — on `main`

The native app merged into `main` on 2026-12-08 (v1.0.0). It is the main app for users. The `native-gpui` branch is not used for new work.

- Branch: from `main`, as for the TypeScript app. Merging into `main` still needs the user's OK.
- Version: `native/Cargo.toml` → `[workspace.package] version`. It starts at `0.1.0`. It is independent of `package.json` and `src/mcp.ts`.
- Do not change the app version (`package.json`, `src/mcp.ts`) or the `v*` tags for native work.
- Version step: the same MINOR/PATCH rule as above, on the native version.
- Commit: `chore(native): release native-vX.Y.Z`. Tag: `git tag -a native-vX.Y.Z -m "native-vX.Y.Z: <summary>"`.
- Release notes: `native/release-notes/native-vX.Y.Z.md`.
- Release workflow: `.github/workflows/native-release.yml`. It runs only on `native-v*` tags and makes the "latest" release. `release.yml` (the Bun app, `v*` tags) never sets "latest".
- CI: `.github/workflows/native.yml` runs for `main` and for pull requests into `main`.
- Checks before a native commit, in `native/`: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. One heavy job at a time.
- Live client tests: `AC_TEST_LIVE=1 cargo test -p ac-client -- --ignored`. They use a private tmux socket and never touch the real sessions.
