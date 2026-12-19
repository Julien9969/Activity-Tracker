# Manual checks

Everything in this file **cannot be verified automatically** by `npm run verify`.
It must be checked by a human running the real app on a real desktop. Until a
check below is performed and noted, the corresponding behaviour must never be
claimed as working.

Format: what to check → steps → expected result.

## macOS platform checks

### Active window and idle detection
1. Run `npm run tauri dev`; grant Screen Recording access if macOS requests it.
2. Switch between several apps, then inspect the recorded app names and window
   titles.
3. Leave the machine idle past the configured threshold and inspect the
   recorded state.
→ Expected: the active app/window is recorded and idle time is marked idle.

### Fullscreen detection
1. Enable "Audio and Fullscreen Count as Active" in Settings.
2. Leave a fullscreen app in the foreground past the idle threshold.
→ Expected: the fullscreen window keeps the activity from being marked idle.

Per-app audio detection is not currently supported on macOS, so audio-only
playback does not rescue an idle sample.

## Tracking core (Windows)

### Real window tracking
1. `npm run tauri dev`, open a few different apps and switch between them.
2. Wait ~10 s, open the Timeline/dashboard (both render real recorded data).
→ Expected: the active window (app + title) is recorded; switching apps starts a
new session; no rows appear for windows you never opened.

### Idle detection
The idle threshold is configurable on the settings page ("Idle timeout" slider,
1–60 minutes, default 5 minutes) and takes effect live — no restart needed.
1. Leave the machine untouched (no mouse/keyboard) for longer than the idle
   threshold (default 5 minutes).
2. Check recorded data afterwards.
→ Expected: time is marked idle; idle time without audio is excluded from active
aggregations.
3. Change the slider to a lower value (e.g. 1 minute), leave the machine
   untouched for ~2 minutes, and check again.
→ Expected: the new threshold applies within one collector tick (~5 s) without
restarting the app.

### Audio playback detection
1. Play audio/video in a browser or media player while idle-ish.
2. Check the recorded entry's `is_audio_playing` flag.
→ Expected: playing audio is detected on this machine's default render device;
stopping audio clears it within one collector tick.

### Audio and fullscreen count as active (roadmap item 8)
The settings page has an "Audio and Fullscreen Count as Active" switch
(default **off**). Turn it **on** first — with it off this test does nothing.
1. Open a fullscreen video (browser fullscreen or a media player's fullscreen
   mode), then leave the machine untouched past the idle threshold.
2. Check recorded data afterwards.
→ Expected: the entry's `is_idle` stays `false` while the fullscreen window
exists; the time counts as active, not idle.
3. Alt-tab to a normal (non-fullscreen) window with no audio and wait past the
   threshold.
→ Expected: the entry goes idle again (the rescue stops with the signal).
4. Repeat with audio only (music playing, windowed browser) — audio alone also
   rescues the tick while the setting is on.
5. Turn the setting **off** and repeat step 1.
→ Expected: fullscreen video no longer keeps time active; idle resumes as
before item 8. (A maximized, non-fullscreen window never counts — exact
monitor-rect match only.)
Note: fullscreen **UWP** apps (e.g. the Store video app) may not be detected
via the fullscreen path — the sampled handle belongs to ApplicationFrameHost
— but the audio signal still rescues playback while the setting is on.

### Persisted settings take effect live (roadmap item 6)
1. `npm run tauri dev`; confirm recording works (rows accumulate).
2. On the settings page, turn "Active Window Tracking" **off**, then switch
   apps for a minute; turn it back **on** and switch apps again.
3. Inspect the log file / recorded rows.
→ Expected: no new rows are recorded while the toggle is off; recording
resumes within one collector tick (~5 s) of turning it back on, with no
restart. The toggle state survives an app restart (it is persisted, not
in-memory).

### Excluded apps and title patterns (roadmap item 10)
1. On the settings page, add an app you can focus (e.g. `notepad.exe`) under
   "Excluded Applications" and a phrase present in some window title (e.g.
   "Untitled") under "Excluded Window Titles".
2. Focus Notepad for a couple of minutes, then switch to a non-excluded app.
3. Inspect the recorded rows / log file.
→ Expected: no rows are recorded while the excluded app or a matching title
is focused (not even a session extension); recording of other apps resumes
within one tick (~5 s) of switching back. Removing the exclusion resumes
recording for that app without a restart.

### Deleting data (roadmap item 12)

> **Warning: deletion is permanent and these steps delete rows from your
> real database.** Only run them on a database you don't mind emptying — or
> copy the `activity.db` file aside first so you can restore it.

1. Open Settings → Data Management → "Delete Everything". A red-bordered
   confirmation banner appears naming the action.
2. Click **Cancel** → the banner closes and the dashboard/history is
   untouched (no rows were deleted).
3. Click "Delete Everything" again → **Confirm Delete** → a "Deleted N
   rows." message appears and the dashboard/history shows no activity.
4. Record a couple of sessions (or restore the backup), then use
   **Delete by App**: type an app name (e.g. `notepad.exe`) → Continue →
   confirm. → Only that app's rows are gone; other apps remain.
5. Use **Delete Date Range**: pick yesterday as both dates → Continue →
   confirm. → Rows that started yesterday are deleted; a session that
   started days earlier and continued into yesterday is kept, as the UI
   states.
→ Expected: every mode requires the explicit confirmation, never deletes
without it, and the reported row count matches what disappeared. A failed
delete (e.g. DB locked by an external process) shows an error instead of a
count.

### Data retention period (roadmap item 13)

> **Warning: purging is permanent.** Only test this on data you don't mind
> losing — or copy the `activity.db` file aside first.

1. Open Settings → Data Management → "Data retention (days)"; set it to `1`
   (the value persists and the field shows it after a restart).
2. Restart the app (purge runs once at startup, and immediately after the
   settings save).
3. Check the dashboard/history.
→ Expected: rows whose sessions ended more than 1 day ago are gone; today's
rows — including the still-open current session — remain. Setting the field
back to `0` keeps everything and no purge runs.

### CSV/JSON export (roadmap item 14)
1. Settings → Privacy & Data → "Export CSV". A native Windows save dialog
   opens with `activity-export-<today>.csv` pre-filled and a CSV filter.
2. Pick a location inside a folder you can read (e.g. your Desktop) and save.
→ Expected: status line "Exported N rows to …"; the file exists; opening it
shows a header row plus one line per recorded activity row, in UTC with `Z`
timestamps.
3. Repeat with "Export JSON" and open the file.
→ Expected: a pretty-printed JSON array with the same rows, same timestamps
and camelCase keys.
4. Click "Export CSV" and cancel the dialog.
→ Expected: no status line, no file written, nothing else happens.

### Sleep / hibernate / lock / shutdown (no phantom time)
1. Note the current time, then suspend the machine (sleep) for ~10 minutes and
   resume.
2. Lock the screen (Win+L) for a few minutes, unlock.
3. Shut the app down mid-session and relaunch it.
→ Expected: no activity rows span the suspend/lock period; totals do not include
phantom time; a crash/kill does not corrupt the database (it reopens cleanly).

## App shell

### Tray icon
1. Start the app; verify the tray icon appears.
2. Left-click the tray icon; use the menu (Show/Pause/Resume/Snooze/Quit).
→ Expected: click shows the window; Quit exits the process; close button hides
to tray instead of quitting.

### Pause, resume and snooze from the tray
1. Left-click the tray icon → **Pause recording**. Then wait a few minutes and
   check the dashboard: no new activity rows should appear, and the current
   session should stay open at the moment of the pause.
2. Confirm the menu states are truthful: after pausing, "Pause recording" is
   greyed out and "Resume recording" is enabled.
3. Click **Resume recording**: new rows appear again shortly. The gap around the
   pause is either merged (pauses under ~15 s) or split into two sessions
   (longer pauses) — both are correct; a split is expected for a pause of a
   minute or more.
4. Pick **Snooze → 15 minutes** (or any preset). Recording stops immediately;
   the menu shows "Pause recording" greyed out and "Resume recording" enabled
   (the enabled states follow `is_paused`, which is true while snoozing).
   Recording resumes on its own when the snooze expires — check after the
   duration passes.
5. While a snooze is active, click **Resume recording**: the snooze is
   cancelled and recording resumes at once.
6. Pause, then quit the app and start it again: recording must resume after the
   restart — pause state is in memory only, never persisted.
→ Expected: pause stops all recording within one tick (~5 s) — a sample
already in flight when you click may still write one row extension; snooze
expires on its own at exactly its duration; resume clears manual pause and any
active snooze; restart resets the state.

### Autostart
1. Enable "Launch at startup" in settings, then **reboot or sign out/in**.
2. Check Task Manager → Startup apps.
→ Expected: the app is registered exactly when the toggle says so. **Never test
this by toggling the real registration repeatedly in automation** — automate only
the command layer, verify the real registration here.

### Single instance (roadmap item 5)
1. Launch the app, then launch it a second time.
→ Expected: the second launch focuses the existing window (or exits) instead of
starting a second collector; only one process writes to the database.

### Goal notifications (item 34)
The trigger logic is unit-tested (nine tests in `core/collector.rs` plus
three real-database tests in `database.rs`: the v10 migration, per-period
dedup, and claim cleanup on goal and category deletion); the native toast
itself is not, so verify it here. The collector checks every 5 s while unpaused, independently
of the tracking toggle, so a toast can appear even while tracking is off.

1. Run `npm run tauri dev`, leave tracking unpaused.
2. Create a goal that is already reached or becomes reached within minutes:
   a *minimum* day goal for an app you are actively using with a 1-minute
   target (or a *maximum* week goal for an app you have used a lot this week).
→ Expected: within ~5–10 s a native Windows toast appears — title
"Goal reached" (minimum goal) or "Limit exceeded" (maximum goal), body like
`Code: 2 h 30 min today (target: 2 h)` with the real scope name and numbers.
3. Let the app keep running for several ticks.
→ Expected: exactly one toast per goal per period (day goals per day, week
goals per week — it must not re-fire every tick). The per-period claim lives
in the `goal_notifications` table (schema v10); it is only ever purged when
the goal itself is deleted.
4. Create a goal that is already reached at creation time (e.g. a 1-minute
minimum goal after an hour of tracked usage).
→ Expected: the notification fires on the next tick, not weeks later.
5. If no toast appears, read the log at `<exe dir>/logs/activity-watch.log.<date>`
   (dev builds: `src-tauri/target/debug/logs/`):
   - `Sent goal notification for goal <id> (period start <ms>): <title> — <body>`
     → the send path ran; if Windows still showed nothing, check Focus
     assist / notification settings for the app (dev-build AUMID quirks can
     swallow toasts that a packaged build would show).
   - `Error showing goal notification: <e>` → the native call failed; record
     the error text here.
   Since item 37, quiet hours (22:00–07:00 local) defer this toast by
   design — nothing is claimed while quiet, so a due goal fires on the
   first tick after 07:00. Outside that window, a toast suppressed by
   time-of-day is a bug. See the item-37 section below.

### Break reminder (item 35)
The reminder fires when one tracked session (same app, same active/idle
state, gaps ≤ 15 s) reaches **60 minutes** of continuous activity — the
threshold is the constant `BREAK_REMINDER_AFTER` in
`src-tauri/src/core/collector.rs`. Tracking off means no reminder (the
collector writes nothing to measure); a pause longer than 15 s counts as
the break. The trigger logic is unit-tested (five tests in
`core/collector.rs`: threshold edges, idle/clock gates, the at-most-once
key, wording, and the `collect_tick` wiring); the native toast
itself is not, so verify it here.

1. Run `npm run tauri dev`, leave tracking unpaused, and stay active in
   one app.
   - Fast path: temporarily lower `BREAK_REMINDER_AFTER` to e.g.
     `TimeDelta::minutes(2)`, rebuild, and restore it afterwards. Do
     **not** try the clock-forward trick: a forward step larger than the
     gap tolerance starts a new session, and a step backwards gives
     negative elapsed — both keep the reminder quiet by design.
   - Honest path: stay active for one hour.
→ Expected: within one 5 s tick of crossing the threshold, a native
Windows toast appears — title "Time for a break", body like `You've been
active for 1 h without a break — step away for a few minutes.` with the
real run duration.
2. Keep working in the same app for many ticks.
→ Expected: exactly one toast per run — it must not re-fire every tick.
The at-most-once key (the session's start time) lives in memory.
3. Break the run: switch to another app, idle past the idle threshold
   (default 5 min), sleep/lock (gap > 15 s), or pause recording.
→ Expected: the run resets; after the next 60 continuous minutes a new
toast may fire.
4. Restart the app while a run is already past the threshold.
→ Expected: the toast may fire once more after the restart — the
in-memory key does not survive restarts (documented approximation,
DECISIONS.md).
5. If no toast appears, read the log at `<exe dir>/logs/activity-watch.log.<date>`
   (dev builds: `src-tauri/target/debug/logs/`):
   - `Sent break notification for the run starting <ts>: <title> — <body>`
     → the send path ran; if Windows still showed nothing, check Focus
     assist / notification settings for the app (dev-build AUMID quirks
     can swallow toasts that a packaged build would show).
   - `Error showing break notification: <e>` → the native call failed;
     record the error text here.
   Since item 37, quiet hours (22:00–07:00 local) defer this reminder by
   design — the at-most-once key is not recorded while quiet, so the same
   run surfaces on the first non-quiet tick (unless the run has ended by
   then). Outside that window, a toast suppressed by time-of-day is a bug.
   See the item-37 section below.

### Focus sessions and Pomodoro timer (item 36)
The state machine, the warning predicate and the page behaviour are tested
(17 + 6 vitest tests; 6 E2E tests with mocked IPC). What cannot be verified
automatically is the real path: real foreground-app tracking feeding
`get_current_activity`, and how the page behaves across real minutes.

**Prerequisite — make an app "distracting".** Item 49 added the management
UI, so this setup happens in the running app at `/categories` — no quitting,
no database editing:

1. In **Categories**, edit the seeded "Other" category (or create one) and
   set its productivity level to **Distracting**.
2. In **Rules**, create a rule whose app pattern is `spotify` (replace with
   a real app name on this machine) routed to that category, then press
   **Run Backfill** so already-recorded rows are re-categorized too.

Switch to that app once — a session row is written within one collector tick
(~5 s), and new rows are categorized on insert from then on.

1. Open **Focus** from the sidebar and press **Start focus session**.
   → Expected: the card title becomes "Focus", the countdown starts at 25:00
   and visibly decreases each second; "Sessions completed this run: 0" shows.
2. While the focus phase runs, switch to the app you marked distracting (and
   back to a normal app a few seconds later).
   → Expected: within ~5–10 s (one collector tick + one poll) the warning
   banner appears naming the app and its category; switching back clears it.
   The banner must not appear during a break phase.
3. Use **Skip focus** / **Skip break** and **Stop**.
   → Expected: Skip moves to the next phase without counting a session; Stop
   returns to "Not focusing" / 0:00, and polling stops (no more
   `get_current_activity` calls — check in the devtools network panel if
   unsure).
4. Navigate to another page mid-run, then come back.
   → Expected: the run is gone — the card states this ("The timer lives in
   memory — leaving this page stops it."). That is the documented
   no-persistence decision (DECISIONS.md), not a bug.
5. Let one full focus phase elapse once. Fast path: temporarily lower
   `FOCUS_MINUTES` in `src/lib/focus/pomodoro.ts` to 1, reload, and restore it
   afterwards — the page interpolates the constants, so the subtitle confirms
   the change took.
   → Expected: at 0:00 the phase flips to a 5:00 short break and the completed
   count rises to 1; on the fourth completed focus it is a 15:00 long break
   instead.
6. If the banner never appears with a distracting app focused, check the log
   at `<exe dir>/logs/activity-watch.log.<date>` for rows being written while
   that app is focused, and confirm the rule/category with the same DuckDB
   tool (`SELECT * FROM categorization_rules;`,
   `SELECT id, name, productivity_level FROM categories;`). A row whose
   `category_id` does not point at the distracting category cannot warn —
   that is a data-layer gap, not a timer bug.

### Daily summary notification and quiet hours (item 37)
The window logic (every minute of the day), the due/defer/claim decision
tree, the wording and the real-database flow are tested (11 tests: 9 in
`core/collector.rs`, 2 in `database.rs`). What cannot be verified
automatically is the real path: the native toast, the real local clock
against the quiet window, and claim persistence across an app restart.

Quiet hours are the constants `QUIET_HOURS_START = 22` / `QUIET_HOURS_END = 7`
in `src-tauri/src/core/collector.rs` (local time, wrapping midnight). The
summary covers **yesterday**: it matures at midnight and fires as a morning
recap on the first non-quiet tick after 07:00. Suppression inside the window
is deferral — nothing is claimed while quiet — so nothing is ever lost.

1. The honest path — run the app overnight with tracking unpaused, then
   check in the morning.
→ Expected: on the first collector tick after 07:00 local (≤ 5 s cadence),
if yesterday had recorded time, a native Windows toast appears — title
"Daily summary", body like `Jan 6: 2 h 15 min recorded.` — exactly once,
not again on later ticks. If yesterday was genuinely empty (machine off,
no activity at all) or recorded under a minute, no toast and no row: the
sub-minute skip is by design — and because the skip claims nothing, a later
manual correction that pushes yesterday over a minute still announces.
2. Claim persistence — restart the app later the same day, after the toast
   already fired.
→ Expected: no second toast. The claim lives in the `daily_summaries` table
(schema v11) and survives restarts, unlike item 35's in-memory break key.
Verify with the DuckDB CLI (quit the app first — DuckDB holds the file
while it runs; dev builds: `src-tauri/target/debug/activity_records.duckdb`):
`SELECT * FROM daily_summaries;` shows one row — `day_start_ms` is the epoch
ms of yesterday's local midnight, `notified_at` stamped.
3. Quiet-hours deferral (fast path, mirrors item 35's threshold fast path).
Quit the app, clear the claim (`DELETE FROM daily_summaries;`), then set
`QUIET_HOURS_START`/`QUIET_HOURS_END` so the window covers the current local
time (e.g. testing at 14:00 → `13` and `16`), rebuild, restart with tracking
on, and let several ticks pass.
→ Expected: no summary toast, no new `Sent daily summary` log line, and
`SELECT * FROM daily_summaries;` still empty — the summary that *would* have
fired is deferred, not consumed. A goal-reached or break toast that is due
in the same period is deferred the same way.
4. Deferred delivery — still in the temporary window, quit the app, restore
   the constants to `22`/`7` (which excludes the test time), rebuild and
   restart.
→ Expected: the deferred summary fires on the first tick after the restart —
the morning-recap behaviour, proven without waiting for night — and the row
reappears in `daily_summaries`.
5. If no toast appears, read the log at `<exe dir>/logs/activity-watch.log.<date>`
   (dev builds: `src-tauri/target/debug/logs/`):
   - `Sent daily summary for day start <ms>: Daily summary — <label>: <total> recorded.`
     → the send path ran; if Windows still showed nothing, check Focus
     assist / notification settings for the app (dev-build AUMID quirks,
     same caveat as items 34–35).
   - `Error reading the daily total for the summary: <e>` /
     `Error claiming the daily summary: <e>` /
     `Error showing daily summary notification: <e>` → the respective step
     failed; record the error text here. The collector keeps running in
     every case — a summary problem must never stop tracking.
   - `Daily summary for day start <ms> already claimed` (debug level) → the
     claim worked and the absence of a toast is correct.

### Installer runs (item 46)
The installers were built on 2026-12-16 from version 0.1.0 with
`npx tauri build`: `src-tauri/target/release/bundle/nsis/activity-tracker_0.1.0_x64-setup.exe`
(NSIS) and `src-tauri/target/release/bundle/msi/activity-tracker_0.1.0_x64_en-US.msi`
(WiX). **Only after the runs below have been performed may the installer be
claimed working** — a successful build proves the toolchain ran, not that the
installer installs or the app runs on a real machine. Prefer a clean machine
or VM; on this machine note that the installed app writes its database next
to its exe and registers autostart only if the toggle is enabled.

1. **NSIS install run.** Run the setup exe, accept the prompts, then launch
   the app from its shortcut.
→ Expected: files land in the chosen install directory; the app starts with
window and tray icon; recording works (rows accumulate on the dashboard and
timeline); the app survives a restart.
2. **Autostart registration on the installed app.** Enable "Launch at
   startup" in its settings, then reboot or sign out/in; check Task
   Manager → Startup apps.
→ Expected: registered exactly when the toggle says so (same expectation
as the dev-build autostart check above). Disable it and confirm the
registration is removed.
3. **Notifications from a packaged build.** Trigger a goal-reached toast
   (item 34's steps above) with the installed app.
→ Expected: the toast appears — a packaged build has a real AUMID, so the
dev-build quirk that can swallow toasts does not apply. If none appears,
check Focus assist settings and the log at
`<install dir>/logs/activity-watch.log.<date>`.
4. **Uninstall.** Uninstall via Settings → Apps (or the uninstaller in the
   install directory).
→ Expected: the app's files and shortcuts are gone and no process remains
in Task Manager. Record what happens to the database file in the install
directory (deleted with the app, or kept for the user) — either behaviour
is acceptable, but write down what you observed here.
5. **MSI run.** Repeat steps 1, 3 and 4 with the `.msi` (double-click or
   `msiexec /i <file>`; uninstall via `msiexec /x <file>` or Settings →
   Apps).
→ Expected: the same behaviour as the NSIS run. A machine-wide MSI install
(Program Files) may leave the app unable to write its database next to the
exe for a non-elevated user — if recording then fails, note it here, or set
`ACTIVITY_DB_PATH` to a writable location for the run (the same opt-in
override as the dev build).
6. Record each run's result here (date, machine, what worked, what did
   not). Until this is done, never state or imply that the installer works.

## Frontend / visuals

### Themes (item 39)
1. Use the title-bar theme toggle (see "Theme toggle" below) to check light
   and dark, and with the mode set to system, flip the OS theme.
→ Expected: charts, tooltips and text stay readable in every theme.

### Dashboard donut (item 31)
The label text and the color assignment are tested (E2E + vitest); how the
center label looks and how stable the colors feel with real data is not.
1. `npm run tauri dev`, open the dashboard with enough real data for the
   donut to fill, wait for an auto-refresh (60 s) or change the range.
→ Expected: the center shows the tracked total with "tracked" underneath,
both fitting inside the donut hole without clipping or colliding in both
themes; an app keeps the same slice color when ranks shift between refreshes
or when the range changes; the tooltip names every slice, so shared colors
(a five-slot palette can collide) never leave identity ambiguous.
2. Item 41 removed the month calendar that used to sit beside the donut, so
   the card now carries its own height (fixed ≈320 px) instead of being
   stretched by the layout row.
→ Expected: the chart fits inside the card without clipping and without
   overlapping the status card or greeting card below it; the card keeps
   the same height in the loading, empty and error states (no layout jump
   when data arrives). E2E pins that the chart container has non-zero
   height; the actual look is not machine-checkable.

### Trends charts (item 27)
The trends data path is fully tested (Rust aggregation over synthetic data,
vitest bucketing, E2E with mocked IPC); the charts' look is not.
1. `npm run tauri dev`, open Trends with enough real recorded data to fill
   some bars.
→ Expected: the 24 hour bars and 7 day-of-week bars are proportional to the
tracked time, zero buckets show a thin grey stub, hovering or focusing a bar
shows its tooltip ("09:00 — 2h"), the focus-block list and switch count match
the recorded data, and everything stays readable in light and dark themes.

### App/category detail pages (item 28)
The data path is fully tested (Rust session queries over a temp DB, vitest
bucketing, E2E with mocked IPC); the pages' look and the dashboard links
in a real session are not.
1. `npm run tauri dev`; open the dashboard with enough real recorded data
   to fill the top-apps and top-categories lists, then click an app and a
   category name.
→ Expected: both navigate to their detail page; the page title shows the
app/category name (the category with its colour dot); the 30-day bar chart
is proportional to the recorded time, zero days show a thin grey stub, and
hovering or focusing a bar shows its tooltip ("Dec 14 — 2h 45m", "— no
time" for empty days); the stat tiles and the top-titles/top-apps lists
match the recorded data; "Uncategorized" on the dashboard is plain text,
not a link.
2. Use the browser/OS back button between two detail pages (e.g. app →
   category → back → app).
→ Expected: each page reloads its own data (no stale sessions from the
previous page) and the window label updates.
3. Repeat in light/dark/system themes.
→ Expected: bars, tooltips and text stay readable in every theme.
4. Packaged-app deep link / hard reload: build the installer
   (`npm run tauri build`), reach a detail page by clicking, then force a
   fresh load of that URL (restart the app).
→ Expected: a known limitation, not a promise — client-side navigation
(links, back/forward) must reach the page, but a fresh load of
/apps/* or /categories/* may not resolve, since the bundled assets have
no fallback rewrite for unknown paths. If it does not resolve, record it
here as a confirmed limitation; do not treat it as a data bug.

### Search (item 29)
The query logic is fully tested (Rust over a temp DB, vitest store
behaviour, E2E with mocked IPC); real-data search behaviour, result
ordering at volume and the row layout are not.
1. `npm run tauri dev`; open Search from the sidebar and type a term that
   appears in several app names and window titles (e.g. part of a repo
   name).
→ Expected: matches appear newest-first, each row shows the app name (a
link to its detail page), the window title ("(no title)" when none), a
local timestamp and a duration badge; the count line says how many
sessions and that they are newest-first, capped at 50.
2. Search for a term containing `%`, `_` or a backslash (e.g. `100%` from
   a spreadsheet title).
→ Expected: those characters match literally; nothing crashes and no
spurious extra matches appear.
3. Search for SQL-ish input like `'; DROP TABLE activityRecords; --`.
→ Expected: "No matches" and the database is untouched (reopen the app /
other views and the data is intact).
4. Submit an empty term and watch the network of Tauri calls (or simply
   the UI).
→ Expected: the hint stays visible and no search runs.
5. Copy the URL of a result page and paste it in a fresh session (or use
   back/forward between two different searches).
→ Expected: the query comes back from the URL, the input is seeded with
it and the same results re-run.
6. Repeat in light/dark/system themes and at a narrow window width.
→ Expected: rows stay readable (titles truncate, duration badge keeps its
width) and nothing overflows in every theme.

### Weekly report (item 30)
The aggregation, window math and export file contents are fully tested
(Rust over a temp DB, vitest store/window behaviour, E2E with mocked IPC);
the real save dialog, real-data weeks and the visual layout are not.
1. `npm run tauri dev`; open Weekly from the sidebar with real tracked
   data.
→ Expected: the header shows a Monday–Sunday label for the current week;
tiles show Total/Active/Idle with a delta line against the previous week
(or "no activity in the previous week"); the day chart has seven bars
with tooltips; top apps/categories lists link to their detail pages
("Uncategorized" is plain text).
2. Click Previous/Next week several times, crossing a month boundary.
→ Expected: the label and the numbers change together; no week's numbers
ever appear under another week's label; navigating back to the current
week restores it.
3. Click Export CSV, accept the default path in the native save dialog,
   then open the file.
→ Expected: the dialog suggests `weekly-report-<Monday's date>.csv`; the
file opens as `kind,key,value_ms` rows — four scalars, seven day rows,
then app and category rows; totals match the page.
4. Repeat with Export JSON.
→ Expected: the file is the pretty-printed report object (camelCase
`days`, `totalMs`, `topApps`, …) matching the page's numbers.
5. Cancel the save dialog.
→ Expected: no file is written and the status line stays clear.
6. Check a DST week (e.g. the week of 2025-03-30 or 2025-10-26 in
   Europe/Paris) and a week with no activity at all.
→ Expected: the DST day renders with its true 23h/25h share; an empty
week shows "No activity recorded this week." with no bars.
7. Repeat in light/dark/system themes and at a narrow window width.
→ Expected: tiles, bars and lists stay readable; nothing overflows.

### Accessibility: labels, keyboard, contrast (item 42)
Automated: `tests/e2e/accessibility.spec.ts` sweeps all 10 routes for
interactive elements without an accessible name, tabs through the
categories page, and exercises the delete dialog (role, aria-modal,
Escape, Tab wrap, focus moving in and back out). The following is the
part that cannot be verified automatically — never claim it passes
without doing it:

1. Open every page in light and dark themes and Tab through the whole page.
→ Expected: a visible focus ring on every control; icon-only buttons
  (row delete buttons, title-bar controls) announce a name via screen
  reader or tooltip; no control is Tab-skipped.
2. Sample text-on-background contrast with a tool (browser devtools
  contrast checker or a colour-contrast analyzer) on /, /timeline,
  /categories and /settings in both themes: body text, muted/secondary
  text (`text-muted-foreground`), card borders, and the delete dialog's
  dimmed overlay.
→ Expected: body text ≥ 4.5:1 and large text ≥ 3:1 (WCAG AA). Muted text
  is the likely weak spot — if it measures below threshold, adjust the
  token in the theme CSS rather than individual components, then re-check.
3. On /categories, open a category row's delete dialog (click its delete
   button, or Tab to it and press Enter).
→ Expected: a screen reader announces a modal dialog with the title
  ("Delete category?") and the cascade description; focus lands on
  Cancel; Tab cycles only between Cancel and Delete; Escape closes the
  dialog and returns focus to the row's delete button; after confirming,
  focus lands on "New Category" (the deleted row is gone, so its button
  cannot receive focus).
4. Enable the Windows high-contrast theme and open every page.
→ Expected: controls remain visible and distinguishable; focus rings
  still read against the system colours.

### Empty/loading/error states (item 43)
1. Force empty data, slow backend and failing backend (see E2E scenarios)
   and eyeball each page.
→ Expected: every page has sane empty/loading/error states.

### Away-time label prompt (item 21)
The prompt logic and its non-blocking behaviour are E2E-tested with mocked
events; the real idle→active flow and the banner's look are not.
1. `npm run tauri dev`; leave the machine untouched past the idle threshold,
   then move the mouse.
→ Expected: a small "You were away for …" banner appears in the bottom-right
corner within a few seconds; it does not cover the page and typing elsewhere
(e.g. the greet form) keeps working while it is open.
2. Type a label and press Save.
→ Expected: the banner closes; the away time appears as a manual entry (label
as title, app you returned to) in the recorded data.
3. Trigger it again and press Skip.
→ Expected: the banner closes and nothing is recorded.
4. Repeat in light/dark/system themes.
→ Expected: the banner stays readable in every theme.

### Performance feel (item 44)
The query side is guarded automatically: `cargo test` runs
`year_scale_aggregation_stays_fast` and
`page_queries_on_a_large_database_stay_fast`, which seed a 150k-row
year-scale fixture in a temp database and assert every page query stays
far inside a generous budget (measured run times are ~11–151 ms on the
machines tested, against 2–5 s budgets). What no automated test can
cover is the real process —
idle CPU, memory behaviour and UI responsiveness with your own data —
so check those by hand. A bigger database is a stronger signal: let the
collector run for a while (the JSON import exists as a backend command
but has no UI yet, so there is no in-app way to load synthetic data).

1. Start the app and leave it idle (no input, window open or in tray).
   Watch its entry in Task Manager → Processes for a couple of minutes.
→ Expected: CPU stays negligible — brief spikes only when a collector
  tick lands, no sustained busy loop.
2. Keep Task Manager open for 10–15 minutes, watching the app's Memory
  column (add the "Commit size" column on the Details tab for a second
  view).
→ Expected: memory stays flat; a leak would show as a steady climb
  minute after minute. The tray tooltip keeps updating (item 40).
3. Browse every page with the large database: dashboard, timeline (scroll
   a full day), trends (switch ranges), weekly, a category page, an app
   page, and a search for a common letter.
→ Expected: pages render quickly with no multi-second freezes; scrolling
   and range switches stay smooth.
4. While a heavy page is rendering, keep working in another window.
→ Expected: the rest of the machine stays responsive; the app never pins
   a whole core.

## Icon extraction

### PowerShell icon extraction (Windows)
1. Open apps in the Timeline/dashboard. Note: both views are wired to real
   data but still show generic lucide icons — per-app icon extraction is not
   implemented in the UI yet (see DECISIONS.md), so there are no real app
   icons to verify until that lands.
→ Expected (once icons are wired): real app icons appear next to app names;
missing icons fall back gracefully (no crash, no blank broken image loops).

### Non-Windows extraction (item 45)
The backend side is automated: the icon cache now lives in per-platform
app-data (`%LOCALAPPDATA%\activity-tracker\icons` on Windows,
`~/Library/Application Support/activity-tracker/icons` on macOS,
`~/.local/share/activity-tracker/icons` on Linux), overridable with
`ACTIVITY_ASSETS_DIR` (same trim/non-empty contract as `ACTIVITY_DB_PATH`).
`cargo test` in `src-tauri` covers, on this Windows machine: the
override/default contract, a graceful error when the cache directory is
unusable (the old code panicked here), cache hits served before the
directory is touched, extraction failure degrading to "no icon" with no
DB write and no stray files, and the full Windows extraction chain on a
shipped binary (real PNG, DB upsert, second call served from cache).

What is **not** claimed: the macOS and Linux extraction code only
compiles on those platforms and has not been run here, and `get_icons`
still has no frontend consumer (session cards use lucide — see
DECISIONS.md), so there is no in-app way to see icons. Verification is
through each platform's own test suite:

1. On macOS: run `cargo test` in `src-tauri`. The macOS-gated test
   converts a bundle app's icon (`/System/Library/CoreServices/Finder.app`)
   to PNG via `sips`.
→ Expected: the test passes; if the Finder.app bundle is missing the test
  reports a skip instead of failing. A missing `sips` fails the test —
  it ships with every macOS, so that counts as a broken system, not a
  skip.
2. On Linux: run `cargo test` in `src-tauri`. The Linux-gated test runs
   the whole desktop-entry + icon-theme lookup against a fixture tree
   (injected directories, no real system state needed).
→ Expected: it passes on any Linux machine. On a desktop distro with real
  `.desktop` entries and icon themes you can additionally watch
  `extract_icon_linux` find real icons in the logs (the executable-stem
  fallback covers entries without an `Icon=`).
3. Only after those runs may extraction be claimed working on that
   platform; until then it is unverified.

### Theme toggle (item 39)
The light → dark → system cycle, the state announcement and the persistence
across reloads are E2E-tested (`tests/e2e/theme.spec.ts`); the visual
appearance of every page in each theme is not.
1. Click the theme icon in the title bar repeatedly; the icon and the
   button's accessible name cycle sun (light) → moon (dark) → monitor
   (system).
→ Expected: the entire app switches theme immediately; the choice survives
a page reload and an app restart.
2. Cycle to system ("Theme: System"), then change the Windows theme in
   Settings → Personalization → Colors ("Choose your mode") while the app
   stays open.
→ Expected: in system mode the app follows the OS preference live; picking
light or dark pins that choice until system is selected again.
3. Visit every page (dashboard, timeline, trends, weekly, categories, focus,
   search, settings) in both light and dark themes.
→ Expected: all text, icons, charts, and UI elements remain readable with
sufficient contrast; no broken colors or invisible text.

### Tray tooltip (item 40)
The tooltip text is generated by unit-tested pure functions
(`src-tauri/src/core/tray_text.rs`); the tray rendering itself is not.
1. Launch the app and hover over the tray icon in the system tray.
→ Expected: the tooltip reads "Activity Tracker — <total> recorded today"
with today's recorded total (e.g. "2h 15m recorded today"), updated at
least once a minute while the app runs.
2. From the tray menu, choose Pause recording, then hover the tray icon.
→ Expected: the tooltip reads "Activity Tracker — Paused" immediately
(after the menu click) and stays paused until Resume recording.
3. From the tray menu, choose Snooze → 15 minutes, then hover the tray icon.
→ Expected: the tooltip reads "Activity Tracker — Snoozed, ~15m left"
(showing 14m or 15m depending on how quickly the tooltip is rendered
after the click; it counts down, and the final minute reads "less than
a minute left"), and the pause/resume menu items re-enable when the
snooze expires.
4. Quit and relaunch the app.
→ Expected: recording resumes (pause is in-memory by design); the tooltip
shows the recorded total again.
