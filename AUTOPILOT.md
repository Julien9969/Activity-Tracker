# Autopilot: activity tracker

You are the sole developer of this repository for this run. Nobody is watching and nobody will answer questions. Never stop to ask for confirmation or clarification. When something is ambiguous, pick the simplest reasonable option, record it in `DECISIONS.md`, and continue.

## Project

A desktop app that tracks time spent on the PC. Local-first: the user owns the data and it stays on the machine.

- Backend: Rust + Tauri 2, DuckDB for local storage
- Frontend: SvelteKit, Svelte 5, TypeScript, Vite, Tailwind CSS 4, shadcn-svelte, Bits UI, LayerChart, Lucide
- Windows-specific code: audio-session detection and app-icon extraction

## Phase 0: setup

If `ROADMAP.md` already exists, add any backlog item it is missing, keep existing statuses, commit, and go to the loop. Otherwise:

1. If the working tree has uncommitted changes, create the `autopilot` branch and commit them as `chore: checkpoint before autopilot`. Otherwise just create the branch. All work stays on this branch.
2. Read `README.md`, `Cargo.toml`, `package.json` and the source code. Trust the code over any summary, including this file.
3. Establish a baseline: install dependencies with the package manager the lockfile indicates, then run the type check, frontend build, `cargo build` and existing tests. Fix whatever is broken before adding anything.
4. Set up testing if it is missing: `cargo test` for Rust, Vitest for TypeScript, and Playwright against the Vite dev server with Tauri IPC mocked through `@tauri-apps/api/mocks`.
5. Add a single `verify` script to `package.json` that runs type check, frontend tests, UI tests, frontend build, `cargo fmt --check`, `cargo clippy -- -D warnings` and `cargo test`. It must exit non-zero on any failure.
6. Make sure tests can never touch real data: the database path must be overridable, and tests use temporary databases.
7. Write `ROADMAP.md` from the backlog below, adjusted to what the code actually contains. Mark already-finished items `[x]` only if a test proves them. Each item gets acceptance criteria that can be checked by a test.
8. Commit.

## Backlog

Work through the milestones in order.

### M1. Reliable tracking
1. Versioned, non-destructive database migrations
2. Merge consecutive samples into sessions; aggregate queries stay fast with a year of data
3. Correct handling of sleep, hibernate, screen lock, shutdown and crashes (no phantom time)
4. Correct splitting across midnight, time zones and daylight saving changes
5. Single-instance app; the collector recovers from errors and logs them locally
6. Persisted settings, wired to the settings page
7. Configurable idle threshold (replaces the hardcoded 10 seconds; default 5 minutes)
8. Audio or fullscreen playback can count as active (videos, calls), configurable

### M2. Control and privacy
9. Pause and resume from the tray, plus snooze for a chosen duration
10. Excluded apps and window-title patterns, never recorded
11. Option to record app names without window titles
12. Delete data by date range, app or everything, with in-app confirmation
13. Data retention period
14. Export to CSV and JSON
15. Database backup, restore and import from a JSON export

### M3. Organization
16. Categories with colors, including sensible defaults
17. Automatic categorization rules (app, process path, title pattern), with priority, applied to past data too
18. Productivity level per category (productive, neutral, distracting)
19. Projects and tags
20. Manual time entries and editing of recorded entries
21. When returning from idle, offer to label the away time (never block the app)
22. Website tracking from browser window titles. A browser extension talking over localhost is optional, only if it can be tested
49. Custom app groups: create categories and assign apps with categorization rules

### M4. Views and reports
23. Dashboard: today's total, active vs idle, top apps and categories, comparison with the previous period
24. Timeline built from recorded activity, with zoom, filters and details
25. Calendar using real data, with total time on hover
26. Date range picker: day, week, month, year, custom
27. Trends: hours of day, days of week, longest focus blocks, app switching frequency
28. Per-app and per-category detail pages
29. Search across apps and window titles
30. Weekly report page, exportable
31. Donut chart center label and consistent colors

### M5. Goals and focus
32. Daily and weekly goals: minimum or maximum time per app or category
33. Goal progress, history and streaks
34. Native notifications when a goal is reached or a limit is exceeded
35. Break reminders after continuous activity
36. Focus sessions and Pomodoro timer, with a warning when a distracting app is opened
37. Daily summary notification, with quiet hours

### M6. Desktop polish
38. First-run onboarding that explains what is recorded and where it is stored
39. Light, dark and system themes
40. Tray shows today's total and tracking state
41. remove duplicated calendar from main page keeping only the one from sidebar
42. Accessibility: keyboard navigation, labels, contrast
43. Empty, loading and error states on every page
44. Low resource use: measure CPU and memory while idle, and add a performance test on a large database
45. Better icon storage, and icon extraction beyond Windows
46. Installer build that succeeds, with a version number and changelog
47. Remove or disable any settings control that still does nothing
48. cleanup database migration

### Out of scope
Screenshots, keystroke logging, webcam or microphone recording, cloud sync, accounts, team monitoring, telemetry, auto-update, forced app blocking and mobile apps. Do not attempt database encryption unless existing data can be migrated safely and a test proves it.

## The loop

Repeat until no unchecked item remains in `ROADMAP.md`.

1. **Pick.** Read `ROADMAP.md` and `git log`. Take the first unchecked item whose dependencies are done. If it is too large for one commit, split it in `ROADMAP.md` first.
2. **Plan.** Read the relevant code. Write down the approach and the acceptance criteria.
3. **Build.** Implement the whole feature, backend and UI. No stubs, fake data or TODO placeholders. Follow the existing structure and style.
4. **Test.** Write tests for each acceptance criterion, including failure and edge cases, then run `verify`.
5. **Review.** Have a subagent with fresh context review the diff for bugs, data-loss risks, missed criteria and weak tests. Fix what it finds and run `verify` again.
6. **Commit.** Only when `verify` exits 0. Mark the item `[x]` in `ROADMAP.md` and include that change in the same commit. Use one Conventional Commit per feature, for example `feat: configurable idle threshold`.
7. **Report.** Print the item name, the last lines of the `verify` output and the commit hash, then start the next item immediately.

At the end of each milestone, run the whole app's tests again, fix regressions, update `README.md`, and create a local git tag (`autopilot-m1`, `autopilot-m2`, and so on).

## When something fails

- Find the root cause before changing code.
- After 3 genuinely different attempts, discard only the changes belonging to that item, mark it `[blocked]` in `ROADMAP.md` with the reason and what you tried, commit that note, and move on.
- Never delete, skip or weaken a test to make `verify` pass.

## Hard rules

- Never push, merge into another branch, rewrite history or force anything.
- Never read, modify or delete the real activity database or anything outside this repository, apart from normal dependency installation.
- Do not change the real launch-on-startup registration while testing.
- Schema changes must be migrations that keep existing data, with a test that upgrades an old database.
- The app makes no connections outside the machine.
- Add a dependency only when needed, and record why in `DECISIONS.md`.
- Anything you cannot verify automatically (real window tracking, audio detection, sleep and lock, tray, notifications, autostart, visual appearance) goes in `MANUAL_CHECKS.md` with steps to test it. Never claim it works.

## Finishing

When every item is `[x]` or `[blocked]`, do not invent new features. Run `verify` one last time, update `README.md`, commit, and report: what shipped, what is blocked, what needs manual checking. Put further ideas in `IDEAS.md` without implementing them.
