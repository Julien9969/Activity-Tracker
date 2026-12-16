# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

Nothing has been publicly released yet. Version 0.1.0 is set consistently
in `package.json`, `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml`,
and the NSIS and MSI installers build with `npx tauri build` (2026-12-16:
`activity-tracker_0.1.0_x64-setup.exe`, `activity-tracker_0.1.0_x64_en-US.msi`),
but running an installer is a pending manual check
(`MANUAL_CHECKS.md` → "Installer runs (item 46)"). No installer may be
claimed working until that check has been performed.

The features below describe what the app currently contains, grouped by
ROADMAP.md milestone. The grouping reflects development order, not
releases. Behaviour that cannot be verified automatically — real window
tracking, audio detection, sleep and lock handling, tray, notifications,
autostart, visual appearance — is covered by the manual checks in
`MANUAL_CHECKS.md` and is not claimed verified here.

### Added — M1. Reliable tracking

- Versioned, non-destructive DuckDB schema migrations (11 steps). A legacy
  database from commit 972ed6a ("IA start") upgrades in place without data
  loss, proven by a test that reproduces that commit's exact schema.
- Session merging of consecutive samples, with gap/overlap detection that
  never counts phantom time across sleep, hibernate, lock or shutdown
  (unit-tested pure functions; real behaviour covered by manual checks).
- Correct splitting across midnight, time zones and DST transitions
  (unit-tested against synthetic timestamps).
- Single-instance app; the collector survives insert failures and logs
  errors to a local file.
- Persisted settings wired to the settings page, including a configurable
  idle threshold (default 5 minutes) and an option to count audio or
  fullscreen playback as active.

### Added — M2. Control and privacy

- Pause and resume from the tray, with snooze for a chosen duration.
- Excluded apps and window-title patterns are never recorded; optionally
  record app names without window titles.
- Delete data by date range, by app, or everything, always behind an
  explicit in-app confirmation; purge via a configurable retention period.
- CSV and JSON export through the native save dialog; database backup,
  restore and import from JSON exports.

### Added — M3. Organization

- Categories with colors and sensible defaults; automatic categorization
  rules (app, process path, title pattern) with priority, applied to past
  data via backfill; per-category productivity level.
- Projects and tags with many-to-many linking and tag filtering.
- Manual time entries, editing of recorded entries, and an idle-return
  labeling prompt that never blocks the app.
- Website tracking derived from browser window titles (unit-tested
  parser); custom app groups.

### Added — M4. Views and reports

- Dashboard with today's total, active vs idle, top apps and categories,
  and comparison with the previous period; timeline with zoom, filters and
  details.
- Date-range picker (day, week, month, year, custom); trends for hours of
  day, days of week, longest focus blocks and app-switch frequency.
- Per-app and per-category detail pages; search across apps and window
  titles (parameterized, injection-safe); exportable weekly report;
  donut chart with a center label and stable per-app colors.

### Added — M5. Goals and focus

- Daily and weekly goals (minimum or maximum time per app or category),
  with progress, history and streaks.
- Native notifications when a goal is reached or a limit is exceeded;
  break reminders after continuous activity; focus sessions with a
  Pomodoro timer and a distracting-app warning; daily summary notification
  with quiet hours.

### Added — M6. Desktop polish

- Light, dark and system themes; tray tooltip and menu showing today's
  total and the tracking state.
- Keyboard navigation, accessible names and focus-managed dialogs; empty,
  loading and error states on every route.
- Performance guard on a 150k-row database; app-data icon cache with
  no-panic icon extraction (tested end to end on Windows; the macOS and
  Linux paths are manual checks only).
- Migration audit and a faithful legacy-fixture test for the 972ed6a
  upgrade path; consistent 0.1.0 version across all manifests and
  installers that build successfully.

### Removed — M6. Desktop polish

- The dashboard's month calendar with per-day totals (item 41), removed as
  a duplicate of the sidebar's date-range picker; per-day totals remain in
  the weekly report and the per-app and per-category day charts.
- Dead template scaffolding from the settings page and sidebar: the
  non-functional "Daily Goals & Limits" card (static inputs and a
  handler-less "Create New Goal" button — goals are managed by the backend
  API and surface through native notifications, never on a settings card),
  the fake demo user and team data with their dead footer menu, and
  unused scaffold routes. The sidebar header now shows the app name, and
  the theme switch remains in the title bar.

[Keep a Changelog]: https://keepachangelog.com/en/1.1.0/
[Semantic Versioning]: https://semver.org/spec/v2.0.0.html