# Decisions

Recorded per `AUTOPILOT.md`: every dependency added and every ambiguity resolved
without asking, with the reason.

## Dependencies

- **`tempfile` (Rust dev-dependency)** — Rust tests need isolated databases; each
  test gets a `TempDir` so the real `activity_records.duckdb` is never opened by
  tests. Dev-only, not shipped.
- **`vitest` + `jsdom` (dev-dependencies)** — `AUTOPILOT.md` Phase 0 requires Vitest
  for TypeScript tests. jsdom provides the DOM/browser globals (e.g. `window`,
  timers) the frontend services expect outside a real browser.
- **`@playwright/test` + Chromium (dev-dependency + browser download)** — Phase 0
  requires UI tests against the Vite dev server with Tauri IPC mocked. Chromium is
  downloaded into the Playwright cache (outside the repo, standard tooling
  behaviour, not a project dependency).

No other dependencies were added. Notably **no** `tauri-plugin-single-instance`,
notification, hotkey or other runtime plugins yet — they will be added (and
recorded here) when the corresponding roadmap items are built.

## Database and testing

- **`Database` struct replaces the global `OnceCell`** — the connection is now
  created via `Database::open(path)` and stored in Tauri managed state as
  `DbState = Mutex<Database>`. This lets tests open temporary databases
  independently; the app behaviour is unchanged.
- **`ACTIVITY_DB_PATH` environment override** — `paths::database_path()` honours
  this variable when set (trimmed, so stray whitespace cannot create a near-miss
  filename), so a test/dev instance can point elsewhere. The default stays "next
  to the executable" so existing user data is not relocated.
- **`GROUPABLE_COLUMNS` allowlist** — `group_by` arrives from the frontend, so it
  is validated against `["app_name", "process_path", "title"]` instead of being
  interpolated into SQL. Tested with injection attempts.
- **Schema creation stays `CREATE TABLE IF NOT EXISTS`** — non-destructive by
  construction; versioned migrations arrive with roadmap item 1.
- **Migrations rely on per-statement idempotency, not explicit transactions**
  (roadmap item 1). The version row is inserted *last*, so a crash mid-migration
  leaves the version behind and the next open retries every statement safely
  (`IF NOT EXISTS` DDL). `schema_meta.version` is a `PRIMARY KEY`, so a regressed
  version guard fails loudly instead of accumulating duplicate bookkeeping rows.
  Future migrations that cannot be made idempotent (e.g. `ALTER TABLE ADD COLUMN`
  — DuckDB has no `IF NOT EXISTS` for it) must wrap their statements in
  `BEGIN`/`COMMIT` with `ROLLBACK` on error, or gate on
  `information_schema.columns` like the retry path does.

## Code structure

- **Flattened `commands/` and `database/` modules** — `commands/mod.rs` +
  `commands/commands.rs` collapsed into `src/commands.rs` (+ `commands/autostart.rs`),
  `database/mod.rs` + `database/database.rs` into `src/database.rs` (+
  `database/timeline.rs`), fixing clippy `module_inception`.
- **`GroupedEntry.key` renamed to `name`** — the backend struct serialises to
  camelCase and the frontend expects `{ name, totalMs }`; the field previously
  could not deserialise on the frontend side.
- **Collector mutex scoping** — `get_latest_entry()` is bound to a local before
  the `match`, because temporaries in a match scrutinee live until the end of the
  match and would deadlock the non-reentrant `std::sync::Mutex`.

## Frontend testing

- **Vitest covers TypeScript only** (services, utilities) in `jsdom`; component
  tests, if added later, will extend `vitest.config.ts` with the Svelte plugin.
  E2E behaviour is covered by Playwright instead.
- **E2E IPC mocking via inline bootstrap** — `tests/e2e/helpers.ts` rewrites
  document responses, injecting a classic script (scenario JSON) plus an inline
  module script that imports `mockIPC`/`mockWindows` directly from
  `node_modules/@tauri-apps/api/mocks.js` with `shouldMockEvents`. Reasons:
  - SvelteKit restricts Vite's `server.fs.allow` to `src`, `.svelte-kit` and
    `node_modules`, so a helper module under `tests/` would 403.
  - Importing `mocks.js` by its real path avoids on-the-fly dependency
    re-optimisation (and possible page reloads) since `@tauri-apps/api/mocks` is
    not part of the app's import graph.
  - Module scripts execute in document order, so the mock is installed before
    the SvelteKit entry module — no races.
- **`localhost` instead of `127.0.0.1` in `playwright.config.ts`** — Vite binds
  to `localhost` (IPv6-first on this machine); `127.0.0.1` refuses connections.
- **Playwright `webServer` reuses an existing dev server** when not in CI, so
  repeated `verify` runs do not pay the Vite startup cost.
- **`verify` installs the Chromium binary itself** (`playwright install chromium`
  before `test:e2e`). Idempotent and ~1 s when already cached; on a fresh clone
  or CI runner it downloads once. Without this the e2e gate would silently
  depend on a manually cached browser.
- **`tsconfig.test.json` + `npm run check:tests` type-check the test layer**
  (e2e specs, `playwright.config.ts`, `vitest.config.ts`). svelte-check only
  covers `src/`, and Playwright transpiles specs without type-checking, so
  without this step type regressions in tests would only surface at runtime.
- **E2E bootstrap injection is verified, not assumed** — `mockTauriIPC` throws
  if the document HTML has no `<head>` to inject into, instead of silently
  serving an unmocked page that fails later with cryptic invoke errors.

## Process

- **Single `verify` script** chains: `svelte-check` → test-layer type check →
  Playwright browser install → unit tests → E2E tests → frontend build →
  `cargo fmt --check` → `cargo clippy --all-targets -- -D warnings` →
  `cargo test`. Any failure exits non-zero.
- **Conventional Commits**, one per feature, with the roadmap item marked `[x]`
  in the same commit.