# Activity Tracker

Privacy-first desktop activity tracking for Windows and macOS: a SvelteKit UI over a Tauri (Rust) backend with a local DuckDB store. Everything stays on your machine — the app makes no connections outside it, and there is no cloud sync, telemetry, screenshots, keystroke logging, or media recording.

<p align="center">
  <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri-2.x-000000?logo=tauri&logoColor=white" />
  <img alt="SvelteKit 5" src="https://img.shields.io/badge/SvelteKit-5.x-ff3e00?logo=svelte&logoColor=white" />
  <img alt="TypeScript" src="https://img.shields.io/badge/TypeScript-5.x-3178c6?logo=typescript&logoColor=white" />
  <img alt="Tailwind CSS 4" src="https://img.shields.io/badge/Tailwind%20CSS-4.x-38bdf8?logo=tailwindcss&logoColor=white" />
</p>

## Explore the app

Screenshots show the app in dark mode with illustrative sample activity, not personal usage data.

<table>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/dashboard.png" alt="Dashboard with daily totals, active and idle time, top apps, categories, and usage chart" width="100%" />
      <p align="center"><strong>Dashboard</strong><br />Daily totals, active time, top apps, categories, and usage at a glance.</p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/timeline.png" alt="Timeline of app sessions with durations, categories, filters, and date controls" width="100%" />
      <p align="center"><strong>Timeline</strong><br />Explore recorded sessions by day, week, month, or a custom range.</p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/trends.png" alt="Charts showing activity by hour and weekday, app switches, and longest focus blocks" width="100%" />
      <p align="center"><strong>Trends</strong><br />See patterns by hour and weekday, app switching, and longer focus blocks.</p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/weekly.png" alt="Weekly report with daily activity bars, totals, top apps, and categories" width="100%" />
      <p align="center"><strong>Weekly report</strong><br />Review a Monday-first weekly summary and export it as CSV or JSON.</p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/categories.png" alt="Categories and prioritised rules for automatically organizing activity" width="100%" />
      <p align="center"><strong>Categories</strong><br />Organize apps with color-coded categories and automatic matching rules.</p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/focus.png" alt="Focus timer running a 25-minute focus session" width="100%" />
      <p align="center"><strong>Focus</strong><br />Use timed focus sessions, breaks, and category-aware distraction warnings.</p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/search.png" alt="Search results matching apps and window titles" width="100%" />
      <p align="center"><strong>Search</strong><br />Find recorded sessions by app name or window title.</p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/settings.png" alt="Settings for tracking, privacy, exclusions, data retention, and deletion" width="100%" />
      <p align="center"><strong>Settings</strong><br />Choose what to track, exclude apps or titles, manage retention, export, and delete data.</p>
    </td>
  </tr>
</table>

## Features

- **Useful reports:** daily dashboard, session timeline, activity trends, weekly reports, and per-app or per-category details.
- **Personal organization:** automatic categorization rules, productivity levels, goals, progress history, and streaks.
- **Focus tools:** Pomodoro-style focus and break timers, break reminders, and goal notifications.
- **Control over your data:** configure idle detection, exclude apps or window-title patterns, choose whether titles are stored, set retention, export, back up, restore, or delete activity.
- **Desktop integration:** system tray controls, startup option, notifications, and light, dark, or system themes.
- **Built for reliability:** local database migrations, defined loading and error states, and automated tests across the UI and backend.

## Privacy and platform support

Activity is stored on your computer. The app makes no external network connections, has no cloud sync or telemetry, and does not capture screenshots, keystrokes, or media. Window-title recording is configurable, and exclusions are applied before matching activity is stored.

Available for **Windows and macOS**. Fullscreen detection is supported on macOS; per-app audio detection is currently Windows-only. Release packages are not code-signed, and macOS builds are not notarized.

## Build and run

Install the JavaScript dependencies, then run the web UI or native desktop app:

```bash
npm install
npm run dev
npm run tauri dev
```

Build the frontend or package the desktop app on its native platform:

```bash
npm run build
npm run tauri build
```

Native Windows and macOS builds run on their respective GitHub Actions runners in [desktop-ci.yml](.github/workflows/desktop-ci.yml). A pushed version tag creates a GitHub Release with Windows MSI/NSIS installers and a macOS DMG:

```bash
git tag v0.1.0
git push origin v0.1.0
```

## Development checks

```bash
npm run check
npm run check:tests
npm run test:unit
npm run test:e2e
npm run verify
```

The backend is in `src-tauri/`; the SvelteKit app is in `src/`. See [ROADMAP.md](ROADMAP.md) for planned work, [DECISIONS.md](DECISIONS.md) for design rationale, and [MANUAL_CHECKS.md](MANUAL_CHECKS.md) for platform behavior that requires hands-on verification.
