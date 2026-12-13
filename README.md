# Activity Tracker

Privacy-first desktop activity tracking for Windows: a SvelteKit UI over a Tauri (Rust) backend with a local DuckDB store. Everything stays on your machine — the app makes no connections outside it, and there is no cloud sync, telemetry, screenshots, keystroke logging, or media recording.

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
- **Optional media rescue** — with "Audio and Fullscreen Count as Active" on (default off), audio playback or a truly fullscreen window keeps time active while you watch or listen (videos, calls).

Behaviour that cannot be automated (real window tracking, audio-session detection, sleep/lock, tray, autostart, visual appearance) is documented with concrete test steps in [MANUAL_CHECKS.md](MANUAL_CHECKS.md) and is never claimed as verified without it.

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


# TODO 
total time on hover calendar 
snooze