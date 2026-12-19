# Activity Tracker

Privacy-first desktop activity tracking for Windows and macOS: a SvelteKit UI over a Tauri (Rust) backend with a local DuckDB store. Everything stays on your machine — the app makes no connections outside it, and there is no cloud sync, telemetry, screenshots, keystroke logging, or media recording.

<p align="center">
	<img alt="Tauri" src="https://img.shields.io/badge/Tauri-2.x-000000?logo=tauri&logoColor=white" />
	<img alt="SvelteKit" src="https://img.shields.io/badge/SvelteKit-5.x-ff3e00?logo=svelte&logoColor=white" />
	<img alt="TypeScript" src="https://img.shields.io/badge/TypeScript-5.x-3178c6?logo=typescript&logoColor=white" />
	<img alt="Tailwind CSS" src="https://img.shields.io/badge/Tailwind%20CSS-4.x-38bdf8?logo=tailwindcss&logoColor=white" />
	<img alt="Vite" src="https://img.shields.io/badge/Vite-6.x-646cff?logo=vite&logoColor=white" />
</p>

## Screenshots

<p align="left">
	<img alt="Activity Tracker screenshot 1" src="docs/screenshots/1.png" width="50%" />
	<!-- <img alt="Activity Tracker screenshot 2" src="docs/screenshots/slide-02.svg" width="280" />
	<img alt="Activity Tracker screenshot 3" src="docs/screenshots/slide-03.svg" width="280" /> -->
</p>

## Tech Stack

- Tauri 2 (Rust)
- SvelteKit (Svelte 5) + Vite
- TypeScript
- DuckDB (local activity store)
- Tailwind CSS v4 + shadcn-svelte/bits-ui components

## Features (M1 — reliable tracking)

- **Versioned, non-destructive migrations** — an old database file upgrades in place with all rows preserved (covered by an upgrade test).
- **Sessions, not raw samples** — consecutive samples of the same app/state collapse into session rows; aggregation over 100k+ rows stays fast.
- **No phantom time** — sleep, hibernate, screen lock and shutdown gaps are detected by a tested pure function; midnight, time-zone and DST crossings split sessions correctly.
- **Robust collector** — single-instance app; a failing insert or settings read skips the tick with a local log entry instead of killing the loop.
- **Persisted settings, wired end to end** — active-window tracking on/off, configurable idle timeout (1–60 minutes, default 5, applied live without a restart), excluded applications; the settings page reads and writes them through the real backend path.
- **Optional media rescue** — with "Audio and Fullscreen Count as Active" on (default off), audio playback or a truly fullscreen window keeps time active while you watch or listen (videos, calls). Per-app audio detection is currently Windows-only; macOS fullscreen detection is supported.

Behaviour that cannot be automated (real window tracking, audio-session detection, sleep/lock, tray, autostart, visual appearance) is documented with concrete test steps in [MANUAL_CHECKS.md](MANUAL_CHECKS.md) and is never claimed as verified without it.

## Features (M2 — control and privacy)

- **Pause, resume and snooze** — the tray pauses recording instantly; snooze resumes after a chosen duration (unit-tested pause/snooze logic; tray interaction in MANUAL_CHECKS.md).
- **Exclusions that never record** — excluded apps and window-title patterns are filtered before anything reaches the database (tested with a temp DB; manageable from the settings page, E2E).
- **App names without titles** — an optional setting stores the app name only; with it off, no window title is ever written (tested).
- **Deletion with explicit confirmation** — delete by date range, by app, or everything; every destructive command removes exactly the matching rows (tested per mode) and the UI requires an explicit confirmation (E2E).
- **Automatic retention** — a configurable retention period purges rows older than the cutoff on startup and keeps newer ones (temp-DB test); the setting is persisted.
- **Export to CSV and JSON** — export the current dataset through the native save dialog; exported content matches the database rows for a fixed dataset (test).
- **Backup, restore and JSON import** — backup copies the database file to a location you choose; restore replaces the live database after probing the backup (a missing or corrupt backup is refused, never silently creating an empty one); importing a JSON export recreates rows one-to-one (all tested with temp paths).

## Features (M3 — Organization)

- **Categories with sensible defaults** — entries carry a colour-coded category; a sensible default set is seeded on first run and categories are manageable from the settings page.
- **Automatic categorization rules** — rules match on app name, process path and window-title pattern (case-insensitive substrings, all non-blank patterns must match); the lowest priority wins deterministically, and a backfill applies the rules to past rows too.
- **Productivity level per category** — productive, neutral or distracting, the foundation for focus analysis.
- **Projects and tags** — many-to-many links with full-set replace semantics (temp-DB tested).
- **Manual time entries and editing** — add missing time or fix a recorded session; edits are validated (range, existing id, no start-time collision with the collector's row key) and the collector never touches manual rows.
- **Away-time label prompt** — when an observed idle segment ends, a non-blocking banner offers to label the away time; runs containing audio-playing time are never offered (that time is already counted), and prompts queue so no segment is silently dropped.
- **Website-domain parser** — a pure, unit-tested parser extracts website domains from browser window titles and recognises browser app names; collector wiring is deferred (parser only, per the roadmap).

## Features (M4 — Views and reports)

- **Dashboard with real numbers** — today's total, active vs idle split, top apps and categories, each compared with the previous period of the same length; every figure comes from a tested query over the real store (temp-DB tests + E2E rendering).
- **Timeline from recorded activity** — sessions render from backend queries with zoom, filters and per-session details; the fake placeholder data is gone.
- **Date range picker** — day, week, month, year and custom ranges drive every page; the range computation is unit-tested, including month/year boundaries.
- **Trends** — hours of day, days of week, longest focus blocks and app-switching frequency, each a tested aggregation with rendered pages.
- **Per-app and per-category detail pages** — breakdowns from tested queries on dedicated routes.
- **Search across apps and window titles** — a parameterized query that matches case-insensitively and nothing else; SQL-injection attempts are covered by tests.
- **Weekly report, exportable** — a Monday-first week page with per-day bars and CSV and JSON export; the exported files match the report data (test).
- **Donut chart with a meaningful center label** — the center shows tracked time, and per-app colors are stable across renders (unit-tested assignment).

## Features (M5 — Goals and focus)

- **Daily and weekly goals** — minimum or maximum time per app or per category, per day or per week; validated CRUD with duplicate rejection and cleanup of a deleted category's goals (temp-DB tests).
- **Progress, history and streaks** — per-period progress, goal history and streak counting are unit-tested against synthetic data including missed days and resets.
- **Native notifications on goal events** — a toast when a minimum goal is reached or a maximum limit is exceeded, checked on every unpaused tick; one toast per goal per period via a persistent at-most-once claim that survives restarts (trigger logic unit-tested, delivery in MANUAL_CHECKS.md).
- **Break reminders** — one tracked session (same app and state, gaps ≤ 15 s) reaching 60 continuous minutes triggers a "Time for a break" toast, at most once per run; threshold and scheduling logic unit-tested, delivery in MANUAL_CHECKS.md.
- **Focus sessions (Pomodoro)** — a 25/5/15 timer with a long break every fourth session and a distracting-app warning banner driven by the category productivity level; the state machine is a tested pure fold (17 unit tests + E2E with mocked IPC).
- **Daily summary with quiet hours** — a morning-recap toast for yesterday's recorded total, at most once per day via a persistent claim; quiet hours (local 22:00–07:00, wrapping midnight) defer every proactive notification without consuming it, so nothing is ever lost (window logic unit-tested including an every-minute sweep, delivery in MANUAL_CHECKS.md).

## Features (M6 — Desktop polish)

- **Themes** — light, dark and system modes behind a title-bar toggle that persists and applies immediately (E2E-tested; the visual appearance of every theme is in MANUAL_CHECKS.md).
- **Tray status** — the tray tooltip and menu report today's total and the tracking state, produced by a tested function (tray rendering itself is in MANUAL_CHECKS.md).
- **Accessibility** — interactive elements are reachable and labelled, keyboard navigation is E2E-checked and dialogs manage focus (the contrast and visual audit is in MANUAL_CHECKS.md).
- **Empty, loading and error states** — every route renders defined states instead of a blank or stale view, E2E-tested per route with mocked empty and failing responses.
- **Performance guard** — a budgeted performance test runs the page queries over a 150k-row synthetic database (temp DB); idle CPU/memory measurement is in MANUAL_CHECKS.md.
- **App-data icon cache** — app icons are extracted once into the app-data directory without panicking on bad input (tested end to end on Windows; macOS and Linux extraction is a manual check only).
- **Installers and versioning** — 0.1.0 is consistent across `package.json`, `tauri.conf.json` and `Cargo.toml`; the NSIS and MSI installers build with `npx tauri build` (running an installer is a pending manual check), and CHANGELOG.md records the history.
- **Legacy migration proven** — the schema migrates a database from commit 972ed6a in place without data loss, proven by a faithful fixture test.
- **No dead UI** — every settings control is wired to persisted state or removed, and the template's fake sidebar data and scaffold routes are gone (audited + E2E).

## Development

```bash
npm install
npm run dev
```

## Desktop App (Tauri)

```bash
npm run tauri dev
```

## Build

```bash
npm run build
npm run tauri build
```

GitHub Actions builds Windows and macOS installers on pushes and pull requests in `.github/workflows/desktop-ci.yml`. Push a version tag to create a GitHub Release with the Windows MSI/NSIS installers and macOS DMG:

```bash
git tag v0.1.0
git push origin v0.1.0
```

These release packages are currently unsigned and macOS builds are not notarized.

## Checks and Tests

```bash
npm run check          # svelte-check
npm run check:tests    # type-check test files
npm run test:unit      # Vitest (services, utilities)
npm run test:e2e       # Playwright (UI flows against mocked IPC)
npm run verify         # the full chain above + Rust fmt/clippy/test
```

The Rust side lives in `src-tauri/`:

```bash
cd src-tauri
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

## Project Structure

- `src/` SvelteKit app (routes, lib services, UI components)
- `src-tauri/` Tauri (Rust) backend — collector, DuckDB store, commands
- `tests/e2e/` Playwright specs
- [ROADMAP.md](ROADMAP.md) — milestone plan with per-item acceptance criteria
- [DECISIONS.md](DECISIONS.md) — design decisions and their rationale
- [MANUAL_CHECKS.md](MANUAL_CHECKS.md) — how to verify what automation cannot