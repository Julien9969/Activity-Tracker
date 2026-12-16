# Roadmap

Derived from the backlog in `AUTOPILOT.md`, adjusted to what the code actually contains.
An item is marked `[x]` only when a test proves its acceptance criteria (usually via
`npm run verify`). Items that cannot be verified automatically are listed in
`MANUAL_CHECKS.md` and must never be claimed as working without that note.

## M1. Reliable tracking

- [x] 1. Versioned, non-destructive database migrations
  - Accept: a `schema_version` (or equivalent) is recorded; opening a legacy database file migrates it without losing rows; a test builds an "old schema" DB, upgrades it, and asserts all pre-existing data survives and new schema features work.
- [x] 2. Merge consecutive samples into sessions; fast aggregation over a year of data
  - Accept: consecutive samples of the same app/state collapse into single session rows (test with synthetic samples); an aggregation query over ~100k+ synthetic rows in a temporary database stays within a sane time budget.
- [x] 3. Correct handling of sleep, hibernate, screen lock, shutdown and crashes (no phantom time)
  - Accept: gap/overlap detection between samples is a tested pure function (no time counted across implausible gaps); lock/sleep/shutdown behaviour is verified via `MANUAL_CHECKS.md` and never claimed otherwise.
- [x] 4. Correct splitting across midnight, time zones and DST changes
  - Accept: session-splitting logic is unit-tested against synthetic timestamps crossing local midnight and a DST transition (fall-back and spring-forward).
- [x] 5. Single-instance app; collector recovers from errors and logs them locally
  - Accept: a failing insert does not kill the collector loop (test with an injected failure); logs are written to a local file; single-instance behaviour is verified via `MANUAL_CHECKS.md` (launch twice).
- [x] 6. Persisted settings, wired to the settings page
  - Accept: settings round-trip through commands into a testable storage path; settings page controls read and write them (unit + E2E tests); no fake/localStorage-only values remain in the wired paths.
- [x] 7. Configurable idle threshold (replaces the hardcoded 10 seconds; default 5 minutes)
  - Accept: idle classification is a pure, unit-tested function of (idle seconds, configured threshold); default is 300 s; the collector uses the configured value, not a literal.
- [x] 8. Audio or fullscreen playback can count as active (videos, calls), configurable
  - Accept: the active/idle classification combines audio and fullscreen signals per settings in a unit-tested function; real audio-session detection and fullscreen detection are listed in `MANUAL_CHECKS.md`.

## M2. Control and privacy

- [x] 9. Pause and resume from the tray, plus snooze for a chosen duration
  - Accept: pause stops recording (test: collector respects the paused flag); snooze duration logic is unit-tested; tray interaction is in `MANUAL_CHECKS.md`.
- [x] 10. Excluded apps and window-title patterns, never recorded
  - Accept: entries matching an exclusion are never inserted (test with a temp DB); pattern matching is unit-tested; exclusions are manageable from the settings page (E2E).
- [x] 11. Option to record app names without window titles
  - Accept: with the option off, no window title is stored (test: title column empty); toggle is wired to settings.
- [x] 12. Delete data by date range, app or everything, with in-app confirmation
  - Accept: delete commands remove exactly the matching rows in a temp DB (tests for each mode); the UI requires an explicit confirmation (E2E).
- [x] 13. Data retention period
  - Accept: purge removes rows older than the configured retention and keeps newer ones (temp-DB test); retention is a persisted setting.
- [x] 14. Export to CSV and JSON
  - Accept: exported content matches DB rows for a fixed dataset in a temp DB (test); export writes through a save dialog (manual check for the dialog itself).
- [x] 15. Database backup, restore and import from a JSON export
  - Accept: backup produces a copy that reopens with data intact; restore replaces the live DB (temp paths only in tests); JSON import recreates rows 1:1 (tests).

## M3. Organization

- [x] 16. Categories with colors, including sensible defaults
  - Accept: default categories are seeded on a fresh DB (test); categories have CRUD + colors.
- [x] 17. Automatic categorization rules (app, process path, title pattern), with priority, applied to past data too
  - Accept: rules match on app/process/title with priority ordering (unit tests); a backfill applies rules to existing rows (temp-DB test); new entries are categorized on insert (test).
- [x] 18. Productivity level per category (productive, neutral, distracting)
  - Accept: level is stored per category and readable through commands (test).
- [x] 19. Projects and tags
  - Accept: projects/tags CRUD with many-to-many linking to entries/categories (temp-DB tests); filtering by tag works (test).
- [x] 20. Manual time entries and editing of recorded entries
  - Accept: manually created entries are flagged and never overwritten by the collector (test); editing an entry persists (test).
- [x] 21. When returning from idle, offer to label the away time (never block the app)
  - Accept: the UI offers a label prompt on idle→active transition without blocking input (E2E with mocked events); skipping is always possible.
- [x] 22. Website tracking from browser window titles
  - Accept: a unit-tested parser extracts domains from browser window titles; only title parsing is implemented — a browser extension is out of scope unless it can be tested.
- [x] 49. Custom app groups: create categories and assign apps with categorization rules
  - Accept: users can create and manage custom categories and app-matching rules in the UI; rules categorize matching historical and future activity; the category detail page shows combined tracked time for its apps (backend tests and UI/E2E tests).

## M4. Views and reports

- [x] 23. Dashboard: today's total, active vs idle, top apps and categories, comparison with the previous period
  - Accept: dashboard renders from `get_grouped_data`-backed real queries (temp-DB tests for the queries; E2E with mocked IPC proves rendering); previous-period comparison is computed and shown.
- [x] 24. Timeline built from recorded activity, with zoom, filters and details
  - Accept: fake timeline data is removed; the timeline renders sessions from backend queries (temp-DB test for the query, E2E for rendering); zoom/filter/details work (E2E).
- [x] 25. Calendar using real data, with total time on hover
  - Accept: the fake calendar card is replaced by a real-data calendar; per-day totals come from a tested query; hover shows the total (E2E).
- [x] 26. Date range picker: day, week, month, year, custom
  - Accept: range computation is unit-tested (including month/year boundaries); the picker drives `selectedRange` (E2E or unit).
- [x] 27. Trends: hours of day, days of week, longest focus blocks, app switching frequency
  - Accept: each trend is a tested aggregation over synthetic data; pages render the results (E2E with mocked IPC).
- [x] 28. Per-app and per-category detail pages
  - Accept: detail routes exist and render per-app/per-category breakdowns from tested queries (temp-DB tests + E2E).
- [x] 29. Search across apps and window titles
  - Accept: parameterized search query returns matching entries and nothing else (temp-DB test, including SQL-injection attempts); search UI works (E2E).
- [x] 30. Weekly report page, exportable
  - Accept: weekly aggregation is unit/temp-DB tested; the page renders it (E2E); export produces a file matching the report data (test).
- [x] 31. Donut chart center label and consistent colors
  - Accept: the "TODO ?" placeholder is replaced with a meaningful center label (E2E); colors are stable per app (unit test on the assignment function).

## M5. Goals and focus

- [x] 32. Daily and weekly goals: minimum or maximum time per app or category
  - Accept: goals CRUD with kind (min/max), scope (app/category) and period (day/week) (temp-DB tests).
- [x] 33. Goal progress, history and streaks
  - Accept: progress computation and streak counting are unit-tested against synthetic data, including edge cases (missed days, resets).
- [x] 34. Native notifications when a goal is reached or a limit is exceeded
  - Accept: trigger logic is unit-tested; notification delivery is in `MANUAL_CHECKS.md`.
- [x] 35. Break reminders after continuous activity
  - Accept: continuous-activity/break scheduling logic is unit-tested; reminder delivery is in `MANUAL_CHECKS.md`.
- [x] 36. Focus sessions and Pomodoro timer, with a warning when a distracting app is opened
  - Accept: session/timer state machine is unit-tested; the distracting-app warning fires per category productivity level (test); UI is E2E-tested with mocked IPC.
- [x] 37. Daily summary notification, with quiet hours
  - Accept: quiet-hours window logic is unit-tested (including overnight windows); delivery is in `MANUAL_CHECKS.md`.

## M6. Desktop polish

- [x] 39. Light, dark and system themes
  - Accept: theme toggle persists and applies (E2E); visual appearance in all themes is in `MANUAL_CHECKS.md`.
- [x] 40. Tray shows today's total and tracking state
  - Accept: tray tooltip/menu text is generated from a tested function; actual tray rendering is in `MANUAL_CHECKS.md`.
- [x] 41. Remove duplicated calendar from main page keeping the one from side bar

- [x] 42. Accessibility: keyboard navigation, labels, contrast
  - Accept: interactive elements are reachable and labelled (E2E keyboard-navigation checks); contrast/visual audit is in `MANUAL_CHECKS.md`.
- [x] 43. Empty, loading and error states on every page
  - Accept: every route renders defined empty/loading/error states (E2E per route with mocked IPC returning empty and failing responses).
- [ ] 44. Low resource use: measure CPU and memory while idle, and add a performance test on a large database
  - Accept: a performance test over a large synthetic database (temp DB) stays within a budget; idle CPU/memory measurement is in `MANUAL_CHECKS.md`.
- [ ] 45. Better icon storage, and icon extraction beyond Windows
  - Accept: icon cache storage is tested (temp DB); non-Windows extraction is in `MANUAL_CHECKS.md` and only claimed for tested platforms.
- [ ] 46. Installer build that succeeds, with a version number and changelog
  - Accept: version is set consistently and a CHANGELOG exists; running the installer is in `MANUAL_CHECKS.md` (never claim it works without it).
- [ ] 47. Remove or disable any settings control that still does nothing
  - Accept: every control on the settings page is wired to persisted state or removed (audit + E2E); no fake toggles remain.
- [ ] 48. cleanup database migration, only need to be able to migrate from database of commit 972ed6a832eaf3f1c3bef85abcfc8a3f63b3af6b