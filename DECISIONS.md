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
- **`mode-watcher` (npm, added in d2e7340 for item 39)** — light/dark/system
  theming: runes-based state, follows the OS preference in system mode, and
  persists the choice in localStorage. Recorded here late — the dependency
  predates the review pass that found the toggle could not reach "system"
  (see "Item 39 follow-up" below).

- **`tauri-plugin-single-instance` (runtime plugin)** — added for roadmap item
  5: exactly one collector process may ever write to the database, and the
  plugin is the supported way to enforce that (see "Code structure" below).
- **MSVC 14.5x workaround for duckdb's vendored fmt (build fix, no dependency
  change)** — the VS 18 STL removed the deprecated `stdext` namespace, but
  duckdb 1.4.4 vendors fmt 6.1.2, which references `stdext::checked_array_iterator`
  under `#ifdef _SECURE_SCL` (the STL always defines that macro), so a fresh
  `libduckdb-sys` build failed with error C2653 on every target. `src-tauri/.cargo/config.toml`
  sets `CXXFLAGS=-FI…/build-support/msvc-secure-scl-shim.h`; cc-rs appends it to
  every C++ compile. The shim includes the STL headers, then `#undef`s
  `_SECURE_SCL`, so fmt 6.1.2 takes its portable `checked_ptr = T*` branch —
  the same one later fmt versions use. Iterator debugging is off in these
  compiles, so nothing else changes. Upgrading duckdb was rejected: the
  available versions are a large, untested jump that would put every committed
  database test at risk. Known limitations, accepted: the `-FI` flag is
  MSVC-only and the config path is machine-specific, and cargo only discovers
  `.cargo/config.toml` from the working directory upwards (the verify chain
  runs cargo inside `src-tauri`, so it applies there). The desktop CI workflow
  supplies the runner-specific shim path on Windows and clears this Windows-only
  flag on macOS. Non-Windows local builds and checkouts moved elsewhere must
  adjust or remove it — deferred to roadmap item 45, which is the first item
  that needs to build off-Windows.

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
- **Session gap tolerance of 15 s** (roadmap item 3, no phantom time) — the
  collector samples every 5 s; a sample whose gap to the previous session's end
  exceeds 15 s (sleep, hibernate, shutdown, crash, long lock, or ~3 dropped
  ticks) starts a new session instead of extending, so time across the gap is
  never counted. The tolerance is deliberately tight: splitting sessions at a
  gap is cheap because aggregations sum durations regardless of boundaries,
  while phantom time is not.
- **New sessions start strictly after the previous end** (roadmap item 3) —
  `update_latest_entry` matches by `MAX(start_time)` and the schema has no
  uniqueness on `start_time`, so two rows sharing a `start_time` would let one
  update overwrite several rows and make `get_latest_entry` arbitrary. The pure
  `next_session_start` therefore normally returns `now`, but when the clock
  steps backwards (NTP correction) and `now` is at or before the previous end,
  it returns `previous_end + 1 ms`. Collector-written rows are thus strictly
  ordered, never overlap, and can never tie. `next_session_end` is the mirror
  clamp for extensions (`now.max(recorded_end)`), so `end_time` never regresses
  below `start_time`. Trade-off, accepted: during a large backwards step, real
  activity between the true step time and the previous end goes unrecorded
  (an under-count, never phantom time), and starts shift by at most 1 ms.
  All three decision functions (`is_time_continuous`, `next_session_start`,
  `next_session_end`) are pure and unit-tested; real sleep/lock/shutdown
  verification stays manual (see `MANUAL_CHECKS.md`) and is never claimed
  otherwise.
- **Day attribution clips overlapping sessions (roadmap item 4)** —
  `get_grouped_entry` aggregates sessions *overlapping* `[start, end)` with
  each duration clipped to the range (`LEAST`/`GREATEST`), replacing the old
  "starts inside the range" filter that attributed a midnight-crossing
  session wholly to its start day and left the next day's view short. The
  window is half-open: rows touching a boundary have zero overlap and drop
  out; an empty or inverted range returns nothing. Day totals therefore stay
  correct across midnight, time zones and DST.
- **Calendar-day math lives only in the frontend; the backend is pure epoch
  ms (roadmap item 4)** — `get_icons` previously computed "UTC midnight +
  24 h" in Rust, which is wrong for any local zone (off by the UTC offset,
  and blind to 23 h/25 h DST days). It now takes `startTime`/`endTime` like
  `get_grouped_data`, and `toStartOfDay` (built from JS local calendar
  getters, DST-correct by construction) computes the local day span.
  Callers pass the first millisecond of the day *after* the selected end day
  as the exclusive `endTime`, matching the backend's half-open window, so no
  millisecond is dropped at a day boundary.
- **DST is tested with fixed offsets and a pinned TZ — no `chrono-tz`**
  (roadmap item 4). Rust tests build real Europe/Paris 2025 transition
  windows from fixed winter/summer offsets (CET +1 h / CEST +2 h): the
  fall-back day of Oct 26 spans 25 h of real time, the spring-forward day of
  Mar 30 spans 23 h, and both directions clip spanning sessions exactly.
  The Vitest config sets `TZ=Europe/Paris` so the frontend boundary tests
  assert the same transitions deterministically on any machine. A
  timezone-database dependency would add weight for no extra coverage.
- **Collector persistence goes through an `ActivityStore` seam (roadmap
  item 5)** — `collect_tick(store, sample, now)` holds the whole per-tick
  decision and write logic (extend-or-insert, gap tolerance, clock clamps)
  with the store and clock injected, so tests can inject failing
  reads/inserts/updates and prove a bad tick degrades to a skipped emit
  instead of killing the loop; recovery on the next tick is tested too.
  System-API sampling (`sample_environment`) stays outside the seam. A tick
  whose write fails is logged and emits nothing, rather than emitting an
  entry that was never persisted; an update that matches zero rows (the row
  vanished between read and write — only possible once a second DB writer
  exists) is likewise treated as not persisted, and recovery is tested on the
  *same* store instance (fail, then succeed → extend, never re-insert).
- **The collector survives a poisoned mutex (roadmap item 5)** — a panic
  while the `DbState` lock was held would otherwise kill the collector task
  on the next `lock().unwrap()`, silently stopping tracking. DuckDB
  statements are atomic, so the data stays usable; the loop recovers with
  `unwrap_or_else(|e| e.into_inner())` instead of dying.
- **Single instance via `tauri-plugin-single-instance` (roadmap item 5)** —
  the plugin enforces one OS-level process; a second launch focuses the
  existing window instead of starting a second collector (only one process
  ever writes to the database). The double-launch check is manual and lives
  in `MANUAL_CHECKS.md`.
- **Local logging is tested through the writer the app actually uses** —
  `log_file_writer` (daily-rolling `activity-watch.log.*`) is shared by
  `init_tracing` and a test that logs through a scoped subscriber
  (`with_default`, so no global init conflicts) and reads the file back from
  disk.

## Settings (roadmap item 6)

- **One JSON document under `app_settings.key = 'app'`, added by migration v2**
  — all settings live in a single `value TEXT` row serialised with serde, so
  reading and writing is one round trip and new fields need no schema work:
  `#[serde(default)]` on the struct means a document saved by an older version
  falls back to field defaults. A corrupt document is an **error**, never a
  silent reset to defaults (tested): the user must see a failure instead of
  having their preferences quietly replaced. `set_settings` repairs the
  document by overwriting it.
- **`get_settings`/`set_settings` return `Box<dyn Error>`** — `duckdb::Error`
  has no generic variant for serde/UTF-8 errors, and the same file already
  uses `Box<dyn std::error::Error>` for `get_grouped_entry`; following that
  precedent keeps `?` auto-boxing working without inventing a wrapper enum.
- **The collector re-reads settings on every tick** — `ActivityStore::settings()`
  is called at the top of `collect_tick` (before any DB read or write), so a
  toggle takes effect within one tick (≤ 5 s) with no restart. A settings read
  failure degrades to a skipped, logged tick like any other DB failure; the
  real-database gate is tested end to end (default → off → on).
- **The settings page auto-persists; Save/Discard is gone** — every control
  writes through `set_settings` on change, and a failed write rolls the UI back
  to the last known-good document. `settingsLoaded` is set **only after a
  successful fetch**, so a transient load failure leaves placeholder defaults
  in the UI without writing them over the real document (E2E-tested: the mock
  throws on `get_settings`, a toggle must produce no `set_settings` call).
  Writes are serialized on a single promise chain: a slider drag emits many
  changes, and concurrent unsynchronized saves could land on the backend out
  of order (an older value persisting last, silently diverging from the UI).
  Chaining keeps write order equal to intent order, so the backend always ends
  with the newest value and the UI converges to it.
- **Fake settings removed, not faked forward** — `localStorageOnly` (the app
  is always local, per the hard rules), `dataEncryption` (out of scope without
  a tested migration path) and `hardwareAcceleration` (no implementation
  exists) were deleted from the page rather than kept as inert toggles; item
  47 audits the remainder. `Add App` stays inert until item 10 wires
  exclusions management.
- **E2E asserts on recorded calls, with a primeable backend** — the bootstrap
  in `tests/e2e/helpers.ts` records every `invoke` into `window.__E2E_CALLS__`
  *before* the scenario lookup, and `updateScenario` can change a canned
  response mid-session. Tests trigger a UI action and assert the exact
  `set_settings` arguments the page sent, then prime `set_settings` to return
  the persisted document so the UI reflects what a real backend would store.

## Idle threshold (roadmap item 7)

- **Idle classification is a pure function of (idle seconds, threshold)** —
  `classify_idle(idle_secs, threshold_secs) -> bool`, unit-tested with no
  system timer behind it; `is_user_idle(threshold_secs)` only wraps
  `get_idle_time()` and delegates. The old hardcoded `> 10` seconds (and its
  TODO) are gone: `run_collector` reads `settings.idle_timeout_seconds` from
  the store each tick and passes it through `sample_environment`, so the
  configured value — default 300 s — is never shadowed by a literal.
- **The boundary is inclusive** (`idle_secs >= threshold_secs`): with the
  default 300 s the user is idle once no input has been seen for *at least*
  5 minutes, matching "stop tracking after a period of no input". Unit tests
  cover 299/300/301 at the default and 59/60, 899/900 at custom thresholds,
  plus `Settings::default().idle_timeout_seconds == 300`.
- **System API sampling stays outside the seam** — `get_idle_time()` remains
  in `is_user_idle` (the same split as window tracking: the pure decision is
  testable, the untestable OS call is a thin wrapper).
- **A settings failure skips the tick, like any other DB failure** — the
  threshold read in `run_collector` degrades to a logged `continue`; the loop
  never dies on a settings error. The threshold is re-read per tick (like the
  tracking gate in `collect_tick`), so a slider change applies live within
  one tick.
- **Accepted review trade-offs** (from the fresh-context review of this item,
  no code change):
  - Settings are read **twice per tick** — once in `run_collector` for the
    threshold, once in `collect_tick` for the tracking gate. Consolidating
    would change the established, tested `ActivityStore` seam; the duplicate
    read is harmless (the two reads can at most observe different documents
    mid-toggle, which merely delays the new value by one tick).
  - The settings → threshold → `classify_idle` **wiring is pinned by review
    and the MANUAL_CHECKS live-change step, not by a unit test** — a hardcoded
    literal in `run_collector` would keep the suite green. Making the wrapper
    testable would require injecting the OS idle getter, a design change
    beyond this item; the pure classification itself is fully unit-tested.

## Media counts as active (roadmap item 8)

- **One opt-in setting, default off** — `fullscreen_and_audio_count_as_active`
  (default `false`) keeps existing behaviour unchanged until the user opts in:
  with it off, only time-based activity decides. The flag lives in the single
  JSON settings document with `#[serde(default)]`, so it needs no migration
  (the struct-level rule from item 6 applies).
- **The decision is a pure function** — `counts_as_active(is_idle_by_time,
  is_audio_playing, is_fullscreen, media_counts_as_active)`: a tick is active
  if it is not idle by time, or (the setting on **and** audio is playing or
  the window is fullscreen). The decision table is unit-tested across every
  outcome-determining combination (12 assertions; the 4 unasserted ones are
  all not-idle-by-time variants, active regardless of the media signals), and
  a FakeStore test proves the combined value is what reaches the persisted
  entry (`is_idle = false` for audio-only and fullscreen-only samples when
  enabled; `true` for both when disabled).
- **Fullscreen = exact monitor rectangle** — a window counts as fullscreen
  only when `GetWindowRect(hwnd)` equals its monitor's `rcMonitor`
  (exact match; exclusive fullscreen and true borderless fullscreen qualify,
  maximized does not). `MonitorFromWindow(..., MONITOR_DEFAULTTONEAREST)` +
  `GetMonitorInfoW` locate the monitor; both calls fail safe to "not
  fullscreen".
- **The handle comes from the already-sampled `window_id`** —
  `active-win-pos-rs` gives the foreground window id as the Debug format of
  the HWND (`HWND(0x00007FF6E3A0B2C0)`); `parse_window_hwnd` parses it back
  and `is_active_window_fullscreen` queries that handle directly. A second
  `GetForegroundWindow` call would race window switches (the window sampled
  could differ from the one checked); parsing the existing id avoids the race.
  Unparseable or failed queries degrade to `false` with a debug log — never a
  tick kill. The parser pins the format the crate actually emits
  (`format!("{:?}", hwnd)` over windows 0.48's raw-pointer `Debug`: lowercase,
  unpadded) and also accepts uppercase/zero-padded variants as hardening.
- **Known limitation: UWP fullscreen video** — for UWP apps
  `active-win-pos-rs` keeps the `ApplicationFrameHost.exe` handle in
  `window_id` while swapping in the real app's name/path, so the probe
  measures the frame host's rectangle and a fullscreen UWP video usually
  does not qualify. The audio signal still rescues such playback (audio
  detection follows the real app path), and the miss degrades safely.
- **Accepted trade-off: the fullscreen probe runs every tick** — even with
  the setting off, `sample_environment` computes `is_fullscreen` (the value
  is simply discarded). That is ~3 syscalls per 5 s — negligible — and
  gating it on the setting inside `sample_environment` would push a settings
  read into the currently pure sampling seam. Not worth the churn.
- **No schema change** — the combined signal is written to the existing
  `is_idle` column; nothing about the stored format changed. The two new
  `windows-0.58` crate features (`Win32_Graphics_Gdi`,
  `Win32_UI_WindowsAndMessaging`) are features of an existing dependency, not
  a new dependency.
- **Wiring pinned by review and MANUAL_CHECKS, like item 7** — the OS
  fullscreen probe sits outside the pure seam (`is_active_window_fullscreen`),
  so real fullscreen detection is a manual check, not a unit test. The
  settings → flag → decision wiring mirrors item 7's accepted trade-off.

## Pause and snooze (roadmap item 9)

- **Pause state is in memory only** — `PauseState` (an `AtomicBool` for the
  manual pause plus an `AtomicI64` snooze deadline in epoch milliseconds) is
  managed as Tauri state and is never persisted. A restart always resumes
  recording. Rationale: a persisted pause that silently outlives a reboot
  would contradict "pause is an explicit, temporary act", and persisting it
  would need schema changes with no acceptance criterion asking for them.
- **Clock injected into `is_paused(now_ms)`** — the same seam pattern as
  items 7 and 8: the decision is a pure function of a supplied timestamp, so
  the six tests exercise expiry boundaries with a fake clock and never sleep.
  The real clock (`Utc::now().timestamp_millis()`) is read at the two call
  sites only (collector tick, tray handler).
- **Semantics, each pinned by a test**: snooze expiry is exclusive (paused at
  `expiry - 1 ms`, running at exactly `expiry`); a manual pause outlasts an
  expiring snooze; `resume()` clears both the manual flag and any active
  snooze; a second `snooze()` replaces the first deadline rather than
  extending it.
- **Collector skips ticks entirely while paused** — no sampling, no DB writes,
  no status emit; only a transition-edge `info!` log each time the state
  changes. Pause gaps reuse the already-tested session-gap logic
  (`SESSION_GAP_TOLERANCE`, 15 s): pauses shorter than the tolerance merge
  into one session, longer ones split at the gap. **Accepted trade-off**: a
  short pause (under ~15 s) is indistinguishable from a normal gap in the
  timeline; no extra machinery is warranted for it.
- **Tray menu wiring** — "Pause recording"/"Resume recording" are enabled
  opposite to each other and re-synced after every menu event and every tray
  click via cloned `MenuItem` handles. Tauri's `gen_wrappers!` macro-generated
  menu types implement `Clone` (over `Arc`) with `unsafe impl Send/Sync`, so
  capturing them in the event closures is sound (verified in the vendored
  `tauri-2.10.2` sources). Snooze presets carry their length in the item id
  (`snooze_15`/`snooze_30`/`snooze_60`/`snooze_120`), parsed as `u64` with a
  `> 0` guard.
- **"Collector respects the paused flag" is satisfied by the PauseState unit
  suite plus wiring pinned by review and MANUAL_CHECKS** — `run_collector`
  itself is untestable in-process (it owns the interval and the app handle),
  the same accepted trade-off as items 7 and 8.
- **No frontend command yet** — pause/snooze are tray-only for this item; a
  UI toggle can reuse the same `PauseState` later without a schema change.

## Exclusions (roadmap item 10)

- **New settings field needs no migration** — `excluded_title_patterns` joins
  `Settings`, which is `#[serde(default)]`: documents saved by an older
  version fall back to the empty list. No schema change, so the "schema
  changes must be migrations" rule is not engaged.
- **App matching compares three spellings** — the exclusion entry is
  matched case-insensitively against the sample's `app_name`, its process
  file stem and its process file name, so both "Spotify" and "Spotify.exe"
  work no matter which form the OS or the user provides. Blank entries are
  ignored.
- **Title patterns are case-insensitive substrings** — not globs, not
  regexes. Substring matching is the simplest rule that is actually useful
  for "never record windows titled *…confidential…*"; a glob or regex would
  add parsing, escaping and error-surface for no acceptance criterion.
  Blank (or whitespace-only) patterns are ignored: the empty string is a
  substring of every title, so one accidental blank entry must never
  silently stop all recording.
- **An excluded tick writes nothing at all** — `collect_tick` checks the
  exclusion right after the tracking gate and returns `None` before the
  latest-entry read: no insert, no session extension, no emit. The pure
  decision lives in `is_excluded(sample, settings)` (the items 7–9 seam
  pattern); the temp-DB test proves an excluded sample is never persisted
  while a non-excluded one records right after.
- **Accepted trade-off** — excluded time shorter than `SESSION_GAP_TOLERANCE`
  (15 s) merges into the previous session when the user returns to it, the
  same as any other short gap; longer exclusions split the timeline via the
  existing tested gap logic, so excluded time counts for nothing.
- **Management UI** — the settings page gained working inline add inputs
  (the previous "Add App" button was inert) for both lists, with trim,
  blank-skip and case-insensitive dedupe; entries persist through the
  existing auto-save chain and are covered by two new E2E tests.
- **Pre-existing trace log noted, unchanged** — `get_active_window_infos`
  logs the full active window (including the title) at `trace` level. The
  default filter is `debug`, so it is off unless someone opts into trace
  logging; it predates this item and was not changed here. The exclusion
  log line itself is static text and leaks nothing.

## Window-title recording (roadmap item 11)

- **Field name and default** — `record_window_titles`, `true` by default:
  the option records the app name *without* the window title when turned
  off, so the positive-sense flag keeps the existing behaviour untouched and
  makes "off" the privacy opt-in. `Settings` is `#[serde(default)]`, so old
  documents fall back to `true` with no migration (same pattern as items 6,
  8 and 10).
- **Blanking happens at insert, once** — `collect_tick` builds the new
  session's `ActivityEntry` with an empty `title` when the flag is off. The
  extend path never touches the stored title, so a session started before
  the toggle keeps its title; only sessions *started after* it loses the
  title. Rewriting historical rows would be a destructive migration with no
  acceptance criterion behind it, so it is not done. The emitted entry
  carries the same (blank) title as the persisted row — what the UI sees is
  what is stored. While a session that predates the toggle is extended, the
  `info!` update log and the `status-update` emit echo the *stored* row —
  title included — until that session ends, consistent with "historical
  rows are never rewritten"; the raw window dump stays at `trace` level
  (see the exclusions notes).
- **Tests** — a FakeStore test pins the decision (off → empty title, app
  name kept; on → title stored), and the acceptance test against a real
  (migrated) database asserts the stored `title` column is literally empty
  — including while the open session is extended (pinned by `start_time`,
  so a re-insert regression cannot pass) — and that turning the flag back
  on records titles again (settings are re-read every tick, so it takes
  effect live). A `structs.rs` unit test deserializes a document missing
  every newer field and pins the `serde(default)` fallback, making the
  no-migration guarantee explicit per field.
- **Frontend** — a "Record Window Titles" switch in the tracking card,
  wired through the existing auto-save chain. E2E coverage: flipping the
  toggle asserts the exact saved document and the persisted off state; a
  second test loads a document that is *already off* and asserts the switch
  renders off and writes nothing — the mapping gap that a placeholder-valued
  default would otherwise hide.

## Deleting data (roadmap item 12)

- **Three commands, all parameterized, all returning the row count** —
  `delete_all_entries`, `delete_entries_between(start, end)` and
  `delete_entries_for_app(app)` in `commands.rs` over matching `Database`
  methods. The row count is what the UI reports ("Deleted N rows."), so the
  user sees exactly what went away. Defensive guards return `Ok(0)` for a
  degenerate input (inverted or empty range, empty app name) instead of
  deleting everything or erroring — an empty `app_name` must never be
  treated as "no filter". App names are trimmed on both sides and matched
  **case-sensitively**: stored values are the real process names (e.g.
  `Spotify.exe`), so typing `spotify.exe` deletes 0 rows — a safe failure
  the UI reports honestly rather than a fuzzy match that could over-delete.
- **Range semantics: anchored to the row start, both dates inclusive** — a
  row is deleted when `start_time` falls in `[start_ms, end_ms)`, i.e. start
  inclusive, end exclusive. The frontend sends the end as *the next local
  midnight after the chosen end date*, so both chosen calendar days count as
  deleted. A session that started before the range and continues into it is
  **kept**: rewriting or splitting historical rows to partially delete them
  is destructive surgery with no acceptance criterion behind it, and the UI
  says so ("Sessions that started earlier and continue into the range are
  kept."). Dates are converted to local midnight with `${date}T00:00:00` and
  the next day via `setDate(+1)` on a real `Date`, which is DST-robust — no
  hand-computed offsets.
- **Two-step inline confirmation, not a dialog** — every mode goes through
  an explicit confirmation banner naming exactly what will be deleted
  ("Delete ALL recorded activity?", the chosen date range, or the quoted
  app name) before any IPC call. The repo has no dialog component (and
  adding bits-ui's dialog for this was judged heavier than the feature
  needs), so the confirmation follows the item-10 add-flow pattern: a
  pending-action state, a destructive banner with "Confirm Delete" /
  "Cancel", and a `role="status"` result line. Cancelling never issues a
  command; a failed delete shows the error and keeps the confirmation up so
  it can be retried.
- **Tests** — temp-DB acceptance per mode: boundary pinning for the range
  (row starting exactly at `start` deleted, exactly at `end` kept, spanning
  row kept, both ends of the day verified against `epoch_ms`), per-app
  deletes only that app (unknown and empty names → 0 rows), and delete-all
  empties the table including the "latest entry" read. E2E per mode: the
  confirmation is required (zero delete calls before "Confirm Delete",
  zero after "Cancel"), the validation errors (inverted range, missing date,
  empty app name) issue no IPC at all, the successful call is asserted with
  its exact arguments — the range's epoch values are computed in the page's
  own timezone inside the assertion, so the test cannot flake across TZs —
  and the reported count is shown.
- **Export Data stays inert** — the button is a placeholder until item 14;
  this item only ships the delete paths.

## Data retention period (roadmap item 13)

- **Field: `retention_days: u32`, default `0` = keep forever** — zero is the
  "off" value, chosen over `Option<u32>` so the UI mapping is a plain number
  and `#[serde(default)]` gives old documents no purging with no migration
  (the `structs.rs` fallback test now pins it).
- **The anchor is `end_time`, not `start_time`** — a row is purged when its
  session *ended* before the cutoff. "Older than the retention" is about data
  no longer needed, and a session that is still open — or was extended
  minutes ago — is not old even if it began long ago; anchoring on the start
  would delete the live session's row. This is deliberately different from
  item 12's date-range delete (anchored on the start): that answers "which
  sessions happened on these days", this answers "which data is old".
- **Comparison via `epoch_ms(end_time)`** — the same true-UTC-epoch pattern
  as the verified delete and read paths, so purge boundaries cannot drift
  from the dashboard's. The cutoff itself is the pure function
  `retention_cutoff(now, days) -> Option<DateTime<Utc>>` (`None` = disabled),
  unit-tested without a clock or a database.
- **Overflow-proof cutoff** — the subtraction uses `checked_sub_signed`,
  not `-`: `u32::MAX` days is ~11.7 million years, which predates chrono's
  date range, where `-` panics. That panic would happen in `set_settings`
  while holding the database lock (poisoning it, and Tauri never answers a
  panicking command, so the frontend's save chain would block forever) and
  again at collector startup on the next launch. An unrepresentable cutoff
  degrades to `None` — "nothing is old enough to purge", the same behaviour
  as a disabled retention, which is exactly what a period that long means.
  The review's suggested `max` attribute on the input was judged redundant
  now that the backend cannot fail on any value; an arbitrary cap would
  also silently change what a huge number means.
- **When purging runs** — once at collector startup (before the first tick,
  so an app launched after a long absence cleans up immediately) and right
  after a successful `set_settings`, so changing the period applies without
  a restart. Both call sites are one-liners on a single seam,
  `Database::purge_if_retention_configured(&settings)`, so the shared
  behaviour is unit-tested in one place. A purge failure is logged and
  swallowed in the seam: it must never stop the collector, and failing the
  save command after the document is already persisted would trigger the
  frontend's rollback chain for a save that actually succeeded.
- **Frontend** — a number input in the Data Management block, kept as a
  string mirror so empty means "off"; blank, invalid or negative input
  parses to `0` (`Math.max(0, Math.floor(Number(...) || 0))`), never
  `NaN`/`null`. `Number` rather than `parseInt` so `"1e5"` is 100000, not
  1; `floor` so a fractional entry becomes whole days. After a save the UI
  converges to the backend's returned document like every other field.
- **Tests** — temp-DB purge test: an old row is deleted while a boundary row
  (end exactly at the cutoff, comparison is strict `<`), a spanning row
  (started before the cutoff, ended after), a recent row and an open session
  (end extended into the future) all survive, and a second purge at the
  same cutoff is a no-op. `retention_cutoff` is pinned for `0`, normal
  shifts and `u32::MAX` (no panic, `None`). The seam is pinned with a
  clock-deterministic old row (year 2000) and a fresh row (one hour before
  "now"): disabled purges nothing, enabled purges only the old row. E2E:
  typing a period produces a `set_settings` call carrying it with the rest
  of the document unchanged, and clearing the field saves `0` — never
  `NaN`.

## Export formats (roadmap item 14)

- **Dependency: `tauri-plugin-dialog` (Rust + JS)** — the export path is
  chosen in the *native* save dialog, which no pure-`tauri` command can do;
  the plugin is the official, maintained way. Only `dialog:allow-save` is
  granted in capabilities, so the app can never open/read arbitrary files
  through the dialog bridge.
- **Serializers are pure functions** in `src/core/export.rs` (no DB, no Tauri):
  the exact bytes are unit-tested, and the command layer serializes in memory
  *before* touching the file system — a serialization bug can never leave a
  half-written export file, and the DB lock is released before any I/O.
- **One timestamp rendering for both formats**: RFC 3339 in UTC with a `Z`
  suffix and fixed three subsecond digits (`SecondsFormat::Millis`), e.g.
  `2026-01-02T03:04:05.678Z`. The database stores `TIMESTAMP` (microsecond
  precision) and rows come from `Utc::now()`, so an export truncates
  sub-millisecond components — a deliberate, documented precision choice;
  item 15's JSON import must compare at millisecond granularity and must not
  assume a byte-perfect round trip. A single shared helper means CSV and
  JSON can never disagree about time.
- **CSV**: header `startTime,endTime,title,processPath,appName,isIdle,
  isAudioPlaying` — the same camelCase field names as the JSON; RFC 4180
  quoting (fields containing `,`, `"`, CR or LF are quoted with inner quotes
  doubled); LF line endings; booleans as lowercase `true`/`false`; empty
  dataset exports as the header row alone. The file is BOM-less UTF-8:
  standards-correct for every programmatic reader. Windows Excel defaults to
  the ANSI code page when double-clicking a BOM-less CSV, so non-ASCII titles
  can look garbled there; the correct Excel path is Data → From Text/CSV
  with UTF-8. A BOM was declined to keep the bytes strictly RFC 4180.
- **JSON**: pretty-printed array of camelCase objects; empty dataset is `[]`.
  `serde_json::to_string_pretty` on plain values cannot fail; the
  `.expect(...)` documents that a panic here would be a bug, not a
  recoverable condition.
- **Row order is chronological** (`ORDER BY start_time`) — the natural
  reading order for a timeline export.

## Backup, restore and JSON import (roadmap item 15)

- **Backup = refuse self-copy, `CHECKPOINT`, release the handle, copy to a
  temp file, atomic rename, reopen** — `std::fs::copy` has no same-file
  guard, so `backup_to` first canonicalizes both paths and rejects
  `dest == live path` (copying the live database onto itself would truncate
  the only copy that exists — a future save dialog with a `*.duckdb`
  filter would make selecting the live file an easy mistake). DuckDB runs
  in WAL mode, so committed rows can live in the write-ahead log and a
  plain copy of the file could miss the newest writes; `CHECKPOINT`
  (via `execute_batch`; the duckdb crate exposes no native checkpoint
  method) flushes the log into the main file first. (Dropping the parked
  connection below also performs a clean-shutdown checkpoint — the explicit
  `CHECKPOINT` is kept so a WAL flush failure fails early and loudly, as
  defence in depth.) DuckDB holds the database file in a way that **blocks
  external reads on Windows** (verified empirically: `std::fs::read` on an
  open database fails with a sharing violation, while the same read
  succeeds once the connection is parked). `Database::backup_to` therefore:
  guards → checkpoints → parks the live connection on
  `Connection::open_in_memory()` (releases the OS handle) → copies the file
  to `<dest>.tmp` → **atomically renames** it onto `dest` → **reopens the
  live file whatever happened to the copy**. The temp-file-plus-rename step
  means a failure (disk full, kill mid-copy) cannot destroy a previous good
  backup at `dest`: the worst case is a half-written `.tmp`, removed
  best-effort. The backup test inserts a row, *updates* the latest entry,
  backs up, reopens the copy in a fresh connection and sees the update; the
  copy is a complete standalone database that opens like any other. No
  extra machinery (zip, compression, incremental diffs, SQL `EXPORT
  DATABASE`) is warranted for an acceptance criterion that asks for "a copy
  that reopens with data intact".
- **The "never left parked" guarantee has one residual window, and it is
  logged** — the reopen of the live file runs whatever the copy's outcome,
  but the reopen itself can fail (external interference such as antivirus
  or a race with deletion). In that case the error is logged at `error!`
  level and the backup's error — when there is one — takes precedence;
  until the app restarts, writes would go to the in-memory database and be
  lost. The live *file* is untouched by a backup, so this never corrupts
  data; it is a documented residual window, not something the method can
  fully close.
- **Restore probes first, parks the live handle, then replaces and reopens
  through a temp file** — on Windows an open file cannot be overwritten, so
  the order is fixed: (0) the backup path must exist as a file — DuckDB
  *creates* a missing file on open, so without this check a mistyped path
  would produce an empty database that the restore then copies over the
  live one, wiping it (the failed-restore test pins exactly this); (1) the
  backup is opened as a probe and checked for the `activityRecords` table:
  a valid DuckDB file that is *not* a backup of this app (another tool's
  database, a freshly created file) is rejected here — otherwise restore
  would report success and leave the live DB holding foreign content. The
  probe is deliberately **not migrated**: migrating it would write to a
  file the user considers a pristine backup (the foreign-file test pins
  both halves); (2) the live `Connection` is swapped to
  `Connection::open_in_memory()`, which releases the OS handle on the live
  file (parking the old state — nothing else holds a reference); (3) the
  backup is copied to `<live>.tmp` and **atomically renamed** onto the live
  path — a kill or I/O failure mid-copy cannot leave a truncated live
  database behind (the old code copied in place; the rename shrinks the
  corrupt-live window to ~zero, which is the standard mitigation and needs
  no rollback machinery); the live file is then reopened on the real path
  and (4) migrations run again. Re-migrating is safe by construction (item
  1's idempotent DDL with the bookkeeping row last), and is a no-op for an
  up-to-date backup. A restored file from a newer build gets the same
  "newer than this build supports" warning `Database::open` emits.
  **Failure handling**: if step 3 fails (disk full, source deleted
  mid-restore), the half-written `.tmp` is removed best-effort and a
  best-effort reopen of the live file still runs before the error is
  reported, so the app is not left parked on an in-memory database — the
  only state in which writes would be silently lost on restart. If that
  reopen also fails (the live file itself is now damaged), the original
  restore error is what the caller sees.
- **`entries_from_json` is strict and loud** — the parser rejects anything
  that is not a JSON array, any missing required field, and any timestamp
  that is not RFC 3339, naming the offending value or field in the error.
  The two booleans (`isIdle`, `isAudioPlaying`) are optional with
  `#[serde(default)]`: exports always carry them, and a hand-written minimal
  document then imports with both `false` rather than failing. Parsing is
  pure (`&str` in, `Result<Vec<ActivityEntry>, String>` out) and unit-tested
  on malformed documents independently of any database.
- **Import reads and parses *before* taking the database lock** — the
  command reads the file and parses the whole document first, so a missing
  or malformed file can never touch the database at all.
- **Import appends; it does not dedupe or replace** — importing the same
  export twice doubles the rows. Deliberate: dedupe would need a content
  hash or a uniqueness constraint (a schema change with no acceptance
  criterion behind it), and "recreate rows 1:1" means the import reproduces
  the document faithfully, duplicates included. The append behaviour is
  pinned by the 1:1 test (a second import brings the total to 6). Import is
  also **not transactional**: a failure mid-document leaves the rows
  inserted so far — documented on `insert_entries`, same reasoning as the
  parked-restore edge above (the realistic failure, a bad document, is
  rejected before any insert).
- **Round-trip granularity** — per the item-14 note, exports truncate
  sub-millisecond timestamps. The 1:1 test fixtures use whole seconds, so
  the export → import round trip is exact there; real collector rows can
  lose sub-millisecond components through the file, which is the documented
  precision choice, not a bug.
- **No UI in this item** — the acceptance criteria are test-only ("temp
  paths only in tests"), so backup/restore/import ship as three registered
  commands (`backup_database`, `restore_database`, `import_activity_json`)
  without settings-page buttons. A UI would need its own confirmation flow
  (restore *replaces* the live database, which demands item-12-style
  explicit confirmation) and no roadmap item asks for it yet; the commands
  are the IPC surface a later item can build on.

## Categories (roadmap item 16)

- **Storage is a dedicated `categories` table added by migration v3** —
  `id INTEGER PRIMARY KEY`, `name TEXT NOT NULL UNIQUE`, `color TEXT NOT
  NULL` (an `#rrggbb` string the frontend can use directly), with the
  version-3 bookkeeping INSERT written last, following the same
  idempotent-migration discipline as v1/v2. `name` is UNIQUE because
  duplicate names would make the categorization rules (item 17) and the
  future UI ambiguous.
- **Defaults are seeded once, per id, and never resurrected** —
  `DEFAULT_CATEGORIES` (Work, Meetings, Communication, Learning, Personal,
  Other, fixed ids 1–6) is inserted only when its id is missing, so a
  crash between the seed INSERTs and the bookkeeping row retries safely.
  Once the version row exists, migrate_v3 never runs again, so defaults a
  user later deletes are not re-created on re-open (pinned by test).
- **DuckDB has no auto-increment → ids via `MAX(id) + 1`** —
  `create_category` computes the next free id and inserts under the same
  lock hold; all database access is already serialized behind the single
  `Mutex<Database>`, so the read-then-insert is race-free without extra
  machinery. A deleted id can be reused by the next create; that is
  harmless today because nothing references category ids yet — linking
  arrives with items 17/19, and if those add foreign keys the id-reuse
  semantics get revisited there.
- **Missing ids fail loudly** — `update_category`/`delete_category` run
  `require_category` first; `query_row` on no rows is exactly
  `duckdb::Error::QueryReturnedNoRows`, which the command layer maps to
  "Category {id} does not exist". A stale id can never silently update
  or delete nothing (pinned by `matches!` in the CRUD test).
- **No UI in this item** — the acceptance criteria are test-only
  ("seeded on a fresh DB (test)", "CRUD + colors"), so categories ship as
  four registered commands (`get_categories`, `create_category`,
  `update_category`, `delete_category`) and the `Category` IPC type.
  Managing them in the UI and applying them to entries comes with items
  17–19; this item's CRUD deliberately leaves activity entries untouched.
- **Duplicate names are rejected by a pre-check, never by the UNIQUE
  constraint** — empirical discovery while writing this item's tests: on
  DuckDB 1.4.4 a statement that fails on a constraint **poisons the
  connection**. After one duplicate-name INSERT was rejected, every later
  statement on that same connection either hung forever (CPU-spinning
  busy-wait, even a completely valid INSERT) or intermittently failed with
  `resource deadlock would occur` (seen in a parallel test run). Marker
  bisect pinned it to the failed statement, not the wrapper: duckdb-rs'
  execute path is standard and the error text comes from the compiled
  DuckDB C++ library. So `create_category`/`update_category` check name
  availability first (`SELECT COUNT(*) > 0 … WHERE name = ?1`, plus
  `AND id != ?2` on update) and return a friendly
  `Category name "…" is already in use` before any write. The UNIQUE
  constraint stays in the schema as a safety net the API cannot reach.
  All other write paths were audited against the same hazard:
  `upsert_icon_entry`/`set_settings` use update-then-insert-if-missing
  under the mutex (PK violations unreachable) and migration INSERTs are
  guarded by existence/version checks. The boxed-error returns
  (`Box<dyn std::error::Error>`, the codebase's established pattern) carry
  the friendly message, which also resolves the review nit about raw
  DuckDB error text on duplicates.
- **Remaining input validation is deferred to items 17/19** (review nits,
  considered and declined): an empty name or an arbitrary colour string is
  still accepted. The acceptance criterion is CRUD + colours at the
  storage/IPC layer, and the places that genuinely need validation — the
  rules engine (17) and the UI (19) — are where a friendly error belongs.

## Categorization rules (roadmap item 17)

- **Migration v4: `categorization_rules` table + `category_id` link column** —
  the rules table is `id INTEGER PRIMARY KEY`, `priority INTEGER NOT NULL`,
  three `*_pattern TEXT NOT NULL` columns, `category_id INTEGER NOT NULL`;
  `activityRecords` gains a nullable `category_id INTEGER` (guarded by an
  `information_schema.columns` check, the same pattern v4 uses for
  `ALTER TABLE ADD COLUMN` since DuckDB has no `IF NOT EXISTS` for it).
  Bookkeeping row is written last (item-11 discipline).
- **No foreign keys — integrity is enforced in code** — item 16's poisoning
  discovery (a failed constraint statement poisons the whole DuckDB
  connection; later statements hang or fail with `resource deadlock`) makes
  an FK violation a connection-level hazard, not a recoverable error. The
  schema carries no FKs; instead `create`/`update` rule pre-check the category
  exists (`SELECT COUNT(*)`, friendly error), and `delete_category` (1)
  deletes every rule routing to the category, (2) clears
  `activityRecords.category_id` to `NULL` so deleting a category never
  deletes recorded time. Deleting the referencing rules too is deliberate: a
  rule whose category is gone has nothing to route to, and keeping it would
  let the next backfill or insert silently re-assign the dangling id — which
  a later `MAX(id)+1` create could even reuse for a *different* category
  (review finding, pinned by test: after the delete, a re-backfill changes 0
  rows and a new matching entry stays `NULL`).
- **Matching semantics (pure `src/core/categorize.rs`, 7 unit tests)** —
  each pattern is a **case-insensitive substring** (trim, lowercase,
  contains); an empty/blank pattern field matches anything and is skipped as
  a conjunct, so a rule can be "app X only" or "title Y only". A rule
  matches when all three pattern fields match (`rule_matches` is an AND);
  `select_category` returns the **lowest priority number** that matches,
  ties broken by lower id (stable, order-independent via `min_by_key` on
  `(priority, id)`); no match → `None` → entry gets `category_id = NULL`.
  Negative and `i32::MIN/MAX` priorities are handled (pinned by test).
- **The backfill is set-based SQL, not a per-row loop — with a pinning
  agreement test** — `backfill_categorization` builds one
  `UPDATE activityRecords SET category_id = CASE … WHEN … THEN … END`
  statement whose arms mirror `select_category` exactly (same ordering,
  same blank-field skipping, `ELSE category_id` keeps unmatched values).
  The pure matcher stays the single definition of "what a rule means" for
  the insert path; the SQL mirror exists so thousands of rows classify in
  one statement. `backfill_applies_rules_to_existing_rows` compares
  **every** row against `categorize::select_category` after the backfill,
  so a divergence between the two implementations fails the suite.
  User data is always bound as parameters (LIKE patterns and category ids);
  only fixed column names and the arm count are interpolated.
- **LIKE metacharacters are escaped, quotes and all** — patterns go through
  `escape_like_pattern` (`!`→`!!`, `%`→`!%`, `_`→`!_`) with
  `ESCAPE '!'`, so a title pattern `50%_off!` matches those characters
  **literally** instead of acting as wildcards. Pinned by a test with
  metacharacters and single quotes in both the pattern and the row.
- **The changed-row count is computed with `IS DISTINCT FROM` before the
  UPDATE** — DuckDB's `UPDATE` row count cannot distinguish changed from
  touched rows, so the backfill first counts rows where the CASE result
  `IS DISTINCT FROM category_id`, skips the UPDATE entirely when the count
  is 0 (no-op backfills touch nothing), and reports the count as the number
  of rows actually re-categorized. Idempotency is pinned: a second run
  returns 0.
- **Categorization happens at insert, in one chokepoint** —
  `insert_activity_entry` loads the rules and runs `select_category` before
  the INSERT, so both the collector and the JSON import path (item 15)
  categorize new rows with no duplication. No rule matches → `NULL`.
- **Rules are seeded empty** — no default rules are created in v4 (unlike
  item 16's default categories): guessing which apps belong to which
  category is not derivable, and a wrong default would silently re-categorize
  a user's history on their first backfill.
- **Validation lives in `validate_rule`** — all three patterns blank
  (trimmed) is rejected ("A rule needs at least one non-empty pattern"): an
  all-blank rule matches every entry and would hijack the backfill.
  Unknown category is rejected with "Category {id} does not exist". Missing
  rule ids on update/delete map to "Rule {id} does not exist" via the same
  `QueryReturnedNoRows` downcast as categories (`rule_error`, mirroring
  `category_error`).
- **`category_id` is not yet in IPC reads** — `ActivityEntry` keeps its
  current shape; the column is storage-only for this item. The rules CRUD
  ships as five registered commands (`get_categorization_rules`,
  `create_categorization_rule`, `update_categorization_rule`,
  `delete_categorization_rule`, `backfill_categorization`) with no UI; the
  roadmap wires the UI later.
- **Tests** — 7 matcher unit tests + 6 database tests: hand-built v3-era
  database upgrades to v4 with data intact and a rule + backfill working
  after; new entries categorized on insert (Code → category, Firefox →
  NULL); backfill with mixed priorities/ids — including two same-priority
  rules matching one row, which pins the lower-id tie-break in the SQL
  mirror (review finding: the earlier fixture's same-priority rules never
  matched the same row) — manual-category preservation for unmatched rows,
  agreement with the pure matcher, idempotent second run; LIKE-escaping;
  category deletion clearing entries *and* their rules; rule CRUD
  validation and no-connection-poisoning after rejections (a delete still
  works after failed creates/updates).
- **Accepted nit: the insert path re-reads the rules per row** —
  `insert_activity_entry` loads the rule list for every INSERT, so a
  full-history JSON import is N+1 reads. Harmless at the collector's 5 s
  cadence; batching the import path would need a second insert function for
  no acceptance criterion.
- **Accepted nit: case-folding engines can differ on exotic characters** —
  the insert path lowercases in Rust (`str::to_lowercase`), the backfill in
  DuckDB (`lower()`); for characters like 'İ' the two mappings disagree, so
  such a pattern could classify differently on insert vs backfill. The
  agreement test pins ASCII; real patterns are app/window names. Comment in
  `backfill_categorization` documents it.

## Productivity levels (roadmap item 18)

- **Migration v5: `categories.productivity_level TEXT` (nullable) +
  backfill** — `ALTER TABLE ADD COLUMN` cannot carry a portable
  `NOT NULL DEFAULT` on this DuckDB build, so the column is added nullable
  and every existing row is set to `'neutral'` — the UPDATE fills NULLs
  only, so a retried migration never resets a level the user already chose
  (pinned by the bookkeeping-loss retry test). `list_categories` additionally
  maps a NULL to `"neutral"` as a second belt: a NULL is only observable in
  a hand-written row, since `Database::open` refuses to open a database
  whose migrations failed. The bookkeeping row lands last, so a retry is
  safe.
- **The three levels are the constants `PRODUCTIVITY_LEVELS =
  ["productive", "neutral", "distracting"]`** in `shared/structs.rs` — the
  single source of truth for the storage layer, the IPC commands and any
  future UI. The field is `String` (not a Rust enum) to keep the JSON shape
  a plain string; `#[serde(default = "default_productivity_level")]` maps a
  missing field to `"neutral"` as defensive graceful-degradation for JSON
  documents that predate the field — nothing deserializes `Category` from
  stored JSON today (IPC producers and consumers ship together, and export
  handles `ActivityEntry` only), but the attribute costs nothing and keeps
  future fixtures and payloads lenient.
- **Validation is case-sensitive and happens before any write** —
  `validate_productivity_level` rejects anything outside the three constants
  (so `"Productive"` fails) with the friendly
  `Invalid productivity level "…"` error. This follows the item-16/17
  discipline: a DuckDB constraint failure would poison the connection, so
  integrity is enforced by pre-checks, never by the engine. `create_category`
  and `update_category` both validate first (level before any lookup or
  write, matching the create path's discipline).
- **Defaults stay `"neutral"`** — the six seeded categories carry no
  productivity judgement until the user makes one. Seeding a guess (e.g.
  "Social Media" → distracting) would invent data the user never expressed.
- **IPC signature change is safe** — `create_category`/`update_category`
  gained a `productivity_level` argument; no frontend consumer calls the
  category commands yet (grep of `src/`), so nothing breaks.
- **Tests** — create/update round-trip the level through `list_categories`;
  invalid levels are rejected on both paths with the friendly message and
  the connection stays usable (a delete still works after two failed
  writes); a hand-built v4-era database (categories without the column,
  rules present, bookkeeping 1–4) opens as v5 with the stored value —
  checked in the row, not just via the read fallback — being `'neutral'`,
  and levels immediately writable; the v1-upgrade test additionally asserts
  every re-seeded default reads `"neutral"`; the bookkeeping-loss retry test
  sets a level to `"productive"` before rolling the bookkeeping back and
  asserts it survives the retried v5.

## Projects and tags (roadmap item 19)

- **Migration v6: `activityRecords.id` + four link tables, no foreign
  keys** — `ALTER TABLE ADD COLUMN id INTEGER`, then
  `UPDATE activityRecords SET id = rowid WHERE id IS NULL` (this
  assignment works on the bundled DuckDB build, empirically verified),
  then `CREATE TABLE IF NOT EXISTS` for `projects`, `tags`,
  `entry_projects`, `entry_tags`, `category_projects` and `category_tags`,
  with the bookkeeping row last so a retry is safe. The link tables
  deliberately carry **no PKs and no FKs**: a constraint violation poisons
  the connection on this build (later statements hang or fail with
  `resource deadlock`), so every integrity rule is a COUNT pre-check
  before any write instead — the same discipline as items 16–18. The
  schema has no FKs anywhere for the same reason.
- **Entry ids are unique among live entries, handed out as MAX(id) + 1,
  and may restart after a delete-all** — chosen over a persisted counter
  table or a sequence because the property that actually matters is
  "no link row outlives its entry", and every deletion path already
  enforces it: link rows are deleted **before** the entries they point
  at (subquery-first order), so a recycled id can never inherit links.
  A counter table would add schema surface and a second write per insert
  for a guarantee the deletion order already gives; the v6 migration
  backfill and the reuse test pin the behaviour.
- **`ActivityEntry` stays frozen — no `id` field** — the struct's shape
  is the export contract (export.rs builds CSV/JSON field by field) and
  the frontend payload. Entry identity for the link API is exposed
  separately through `all_entry_ids()` (ordered by `start_time, id`)
  rather than by widening the entry struct.
- **Projects and tags have independent name spaces** — uniqueness is
  per table, so a tag may carry the name a project already uses (and
  vice versa). Cross-entity name collisions are not conflicts; only
  same-table duplicates are rejected with
  `Project name "…" is already in use` / `Tag name "…" is already in
  use`.
- **The roadmap's "linking to entries/categories" is applied uniformly** —
  four link tables (`entry_projects`, `entry_tags`, `category_projects`,
  `category_tags`), one private `set_links` helper parameterised by
  table/column names (interpolated from internal constants only, never
  user input), and symmetric get/set commands for all four.
- **`set_*` replaces the full set** — de-duplicated in first-seen order,
  an empty list clears, and every target id is COUNT-pre-checked
  **before** any write: a failed set leaves the owner's old links
  intact and the connection unpolluted. Unknown targets fail with
  `"{table} id {id} does not exist"`; unknown owners fail the
  no-rows way, which the command layer maps to
  `"{Entity} {id} does not exist"`.
- **Deletion cleans up exactly its own links, on both sides** —
  `delete_category` clears the category's project/tag links;
  `delete_project` removes its `entry_projects` **and**
  `category_projects` rows; `delete_tag` removes its `entry_tags` **and**
  `category_tags` rows — while entries and categories survive. The
  category-side cleanup is not cosmetic: ids are reused via `MAX(id)+1`
  once a table empties, so a dangling `category_projects` row would
  silently re-link the category to the next project that inherits the
  old id (and the live-filtered getters would display it as a real
  link). All four entry-deletion paths (`delete_all_entries`,
  `delete_entries_between`, `delete_entries_for_app`,
  `purge_entries_older_than`) remove link rows via `WHERE entry_id IN
  (SELECT id FROM activityRecords WHERE <same predicate>)` before the
  entry DELETE.
- **List-with-links filters in Rust** — `list_entry_projects` & co. read
  the linked ids, then filter the full `list_projects()`/`list_tags()`
  (already `ORDER BY id`). These are small tables; fixed-text SQL plus
  an in-memory `contains` keeps the query surface free of dynamic SQL
  and returns read-backs in id order regardless of set order.
- **`entity_error` is shared** — the category and rule error mappers
  collapsed into one `entity_error(label, id, action, e)`, used by the
  12 item-19 commands that take an entity id, so every missing-entity
  IPC error reads `"{entity} {id} does not exist"`. The 6 id-less
  commands (`get_projects`, `create_project`, `get_tags`, `create_tag`,
  `get_entries_for_tag`, `get_all_entry_ids`) have no missing-entity
  case and surface their errors directly.
- **Tests** — a hand-built v5-era database (8-column entries, categorised
  categories, bookkeeping 1–5) opens as v6 with unique backfilled ids,
  links working on them immediately and fresh inserts continuing the
  sequence; CRUD covers the independent name spaces, same-table
  duplicates and missing ids; the linking test covers many-to-many in
  both directions, full-set replacement, de-duplication, empty-clears,
  unknown targets leaving old links intact, unknown owners, and deletes
  removing exactly their own links — asserted with **raw** link-row
  counts (the live-filtered getters hide rows pointing at deleted
  entities), including the id-reuse scenario: after a project is
  deleted and its id reused by a new project, the old category link is
  provably gone; tag filtering returns exactly the linked entries
  oldest-first; the entry-deletion test counts raw link rows (the public
  API cannot see links of entries that no longer exist) and proves the
  recycled id after a delete-all inherits nothing; the category-deletion
  test links a project and a tag, deletes the category, and raw-counts
  both link tables to zero while the entities survive.

## Manual entries and editing (roadmap item 20)

- **The `manual` flag lives in SQL only** — migration v7 adds
  `manual BOOLEAN DEFAULT FALSE` to `activityRecords` (guarded by an
  `information_schema` column check, plus an `UPDATE ... WHERE manual IS
  NULL` safety net; `DEFAULT FALSE` fills every pre-existing row, since
  all of them were collector-recorded). `ActivityEntry` stays frozen at
  its 7 public fields — the flag is not part of the struct the collector
  and the import path share, so row identity remains `all_entry_ids()`
  and no frozen-shape code changes.
- **The collector is protected with zero collector.rs changes** — both
  collector-facing reads are guarded in SQL: `get_latest_entry` skips
  manual rows (`WHERE manual IS NOT TRUE`), so a future manual row can
  never pin `next_session_start` and push recorded rows into the future;
  `update_latest_entry` guards the `MAX(start_time)` subquery *and* the
  outer `WHERE`, so a manual row newest by start is never the one
  extended. A NULL subquery result matches nothing → 0 rows updated.
  `IS NOT TRUE` treats a NULL flag as a collector row (impossible after
  the v7 backfill, but cheap defence).
- **`update_entry` edits exactly four fields** — start, end, title and
  app name. The manual flag, `category_id` and the project/tag links are
  deliberately untouched: an edit corrects what was recorded or typed,
  not how the row is classified or linked. Validation runs *before* any
  write (an inverted range is a friendly `InvalidInput` error on both the
  insert and the update path), a missing id fails loudly with
  `QueryReturnedNoRows` → `"Entry {id} does not exist"` via the shared
  `entity_error`, and a zero-length range stays legal (the collector
  inserts those too).
- **`update_entry` carries a tie guard** — `start_time` is what the
  collector keys on without a tie-break (the `MAX(start_time)` extend
  matches on equality), so the edit path runs a COUNT pre-check
  (`WHERE start_time = ? AND id != ?`) and rejects a start time already
  held by another live row with a friendly `InvalidInput` error
  *before any write* — otherwise an edit could make the extend match
  two rows and silently clobber one. The check is deliberately unscoped
  (not `manual IS NOT TRUE`): simpler and stricter, and identical start
  times confuse the UI anyway. The pre-existing JSON-import path
  (`insert_entries`) does not check ties — a pre-existing hazard, out of
  scope for item 20.
- **`insert_manual_entry` records no observed process** — `process_path`
  stays empty and the sensor flags false; they describe what was
  recorded, not typed. The row is categorized exactly like a recorded
  row (it goes through the same `write_entry` path).
- **Commands take epoch milliseconds** (`start_time_ms`/`end_time_ms`)
  converted by a small `millis_to_utc` helper — the same convention as
  the delete commands; the backend never does timezone or calendar
  derivation. No new dependency: `chrono` was already a crate dependency.
- **Tests** — a hand-built complete v6-era database (only v7 runs on a
  version-6 file, so every table the later code touches must already
  exist) upgrades to v7 with `manual` defaulting to FALSE on every row
  and the new features working without a reopen; the flag-skipping test
  proves the read skips a later manual row, the write never moves one —
  not even when it is newest by start, or when its start ties the
  recorded row's exactly — and the flag survives a re-open;
  the editing test proves an edit persists, stays legal at zero length,
  and keeps links and flag; the validation test proves inverted ranges
  are rejected before any write on both paths, a start time held by
  another row is rejected (tie guard), and a missing id fails
  loudly; and a collector test against a real database proves both tick
  branches (insert anchoring and extend) leave manual rows untouched —
  including the far-future manual row that an unguarded
  `next_session_start` would anchor the recorded start to.

## Idle→active label prompt (roadmap item 21)

- **Pure state machine, component-local state** —
  `src/lib/services/idlePrompt.ts` folds each `status-update` event into an
  `{ idleRunStart, runHadAudio }` state and returns an optional prompt; it is
  unit-tested without Tauri. The banner component holds the state — no new
  store, no service singleton to reset between mounts. Events with an
  unparseable timestamp are inert (they can neither start a run nor bound a
  prompt), so a malformed payload cannot poison the state with NaN.
- **Prompt only for observed idle runs** — a run starts at the *first* idle
  event's `startTime` (consecutive idle events keep the original start) and
  ends at the first active event after it. An active event with no run in
  progress — e.g. the first event the app ever sees — never prompts. The
  collector only extends a session while the idle flag holds, so the active
  event always opens a new session whose `startTime` is the moment of
  return; no minimum-duration magic number was added.
- **The entry is attributed to the app the user returned to** — the active
  event's `appName`; the typed label becomes the entry title. Attributing it
  to the app active when they left is wrong more often than right (the
  window usually changed while away).
- **No double-counting — audio-bearing runs are never offered** — grouped
  queries already exclude *pure* idle rows (`is_idle = 0 OR is_audio_playing
  = 1`), so saving the prompt *adds* the away segment as labeled time via
  `create_manual_entry` (epoch ms — the item-20 convention) instead of
  overlapping it. That holds only for rows the grouping excludes: a tick that
  is idle-by-time but had audio playing persists `(is_idle = 1,
  is_audio_playing = 1)`, and the grouping predicate **includes** those rows
  — the time is already counted. The state machine therefore folds an
  `isAudioPlaying` flag into the run and suppresses the prompt entirely when
  any row of the run had audio; offering it would silently inflate the
  primary metric. Such windows stay recordable through manual entries
  (item 20), so the user keeps full control while the automatic path never
  double-counts.
- **Non-blocking by construction** — a fixed-position banner: no modal
  overlay, no focus trap, no autofocus. The E2E proves the greet input stays
  typeable while the prompt is open. Save is disabled until the label is
  non-empty (a skipped label would be meaningless); Skip closes the prompt
  and is disabled only while a save is in flight — the entry is being created
  regardless, and the invoke settles in milliseconds, so the user is never
  trapped. A save failure keeps the banner open with the error shown, so the
  user can retry or skip; the E2E mock's `__throws` sentinel exercises that
  path (see Frontend testing).
- **Prompts queue, never replace** — a second away segment observed while
  the first prompt is unanswered is offered after it, so no segment is
  silently dropped. Dismissal is by object identity, so a settled save or a
  redelivered event can never close a newer prompt; identical prompts (the
  E2E re-emit pattern) are deduped on the way into the queue.
- **Runtime dates are strings** — the Tauri event serializes `DateTime<Utc>`
  as RFC3339 even though `ActivityEntry` declares `Date`; the service
  re-parses through `new Date(...)` and a unit test feeds it the string
  shape to prove it.
- **Visual appearance is a manual check** — the banner's look across themes
  is in `MANUAL_CHECKS.md` (item 21), never claimed automatically.

## Website tracking parser (roadmap item 22)

- **Parser only, per the acceptance criteria** — item 22 asks for "a
  unit-tested parser extracts domains from browser window titles" and puts
  browser extensions out of scope. `src-tauri/src/core/browser.rs` is a
  pure module (no window enumeration, no database, no Tauri commands);
  collector wiring is deferred, so the module declaration carries a scoped
  `#[allow(dead_code)]` with the reason inline until a caller exists.
- **Two composable functions** — `is_browser_app` matches whole tokens of
  the app name (split on non-alphanumerics, case-insensitive), so
  "Microsoft Edge" matches via "edge" while "Ledger" does not match via the
  substring "edge". `extract_website_domain` scans a title for the first
  domain-shaped token — a run of ASCII alphanumerics, dots and hyphens with
  at least two labels, each label well-formed, and a TLD of at least two
  ASCII letters — lowercased, with a single leading `www.` stripped. The
  TLD rule rejects IP addresses ("192.168.1.1") and version numbers
  ("2.5.1"). Future wiring composes the two: gate on the browser, then
  parse the title.
- **Heuristic, with the limitation documented** — browsers do not put the
  URL in the title by default; the parser targets titles that mention their
  site ("example.com — Example Domain"). A title mentioning "file.txt"
  matches, as it would for any title parser — a unit test pins that as the
  known false positive rather than hiding it. Non-ASCII titles are rejected
  rather than guessed at (ASCII only), and the first domain-shaped token
  wins when a title mentions several.
- **No new dependencies** — pure string logic on the standard library.

## Dashboard (roadmap item 23)

- **"Today" total is all recorded time; the donut is tracked time** — the
  dashboard tiles form an exact partition: `active_ms + idle_ms == total_ms`,
  with active = `is_idle = 0` and idle = `is_idle = 1` (including rows that
  were idle while audio played). The donut keeps `get_grouped_data`'s
  tracked-time predicate (`is_idle = 0 OR is_audio_playing = 1`), so the
  dashboard total and the donut center total deliberately differ — they are
  different metrics, and this entry records that so the divergence is not
  mistaken for a bug. The exact split keeps the three tiles self-consistent;
  folding audio-playing idle rows into the idle half preserves the partition.
- **Previous period = the same-length window immediately before** — computed
  in the backend inside the same call: `[start - span, start)` where
  `span = end - start`. For today-so-far (end = now) that is the same number
  of hours ending at today's midnight: at 14:30 the comparison window is
  yesterday 09:30 → 24:00, *not* yesterday 00:00 → 14:30. One command, no
  calendar logic in JavaScript, and the backend never derives calendar days
  itself (callers pass epoch ms, like `get_grouped_data`).
- **Top apps and categories use tracked time** — top apps reuse
  `get_grouped_entry`, literally the `get_grouped_data` query, so the list
  matches the donut exactly. Categories use `LEFT JOIN categories` with
  `COALESCE(c.name, 'Uncategorized')` so uncategorized time shows up rather
  than disappearing.
- **The dashboard owns a fixed "today" range** — `todayRange(now)` (local
  midnight → now) drives `get_dashboard_summary`; the date picker's
  `selectedRange` keeps driving the donut. The dashboard is "today at a
  glance", not a second range selector.
- **Its own 60 s auto-refresh timer** — `DashboardStats` owns
  `startDashboardAutoRefresh`/`stopDashboardAutoRefresh`, decoupled from the
  donut's timer; each feature manages its own refresh lifecycle.
- **Client-only date label** — the app is built with adapter-static, which
  prerenders pages at build time; a date computed at component init would be
  baked into the generated HTML with the build date. `todayLabel` is therefore
  set in `onMount`.
- **Minute-precision formatter** — the tiles show "3h 30m"/"45m", deliberately
  simpler than the away-prompt's seconds-precision formatter.
- **No new dependencies.**

## Timeline (roadmap item 24)

- **The backend query owns the window** — `get_timeline_sessions(start, end)`
  clips every raw session with `GREATEST/LEAST` to `[start, end)`, drops rows
  that only touch a boundary, sorts by `(clipped_start, end)`, and joins
  categories with `LEFT JOIN` + `COALESCE(c.name, 'Uncategorized')`.
  `COALESCE(is_idle, FALSE)` treats a NULL idle flag as active. Rows entirely
  outside the window return empty; `start >= end` returns empty rather than
  erroring.
- **Filters are client-side over one query per range** — the app filter and
  the idle toggle re-derive the visible list from the already-loaded sessions,
  so toggling never round-trips the database. The range (not the filters)
  triggers a reload.
- **Zoom keeps the card list, scaling row height** — zoom is clamped to
  [100, 300] in steps of 25; each row's `min-height` is
  `Math.max(88px, durationMinutes × 0.75px × zoom/100)` so long sessions read
  taller without clipping their text and short ones keep a usable floor. The
  floor is resolved in JS with `Math.max`, not a CSS `max(a, b)`: a CSS
  `max()` inside the interpolated `style` attribute does not survive Svelte's
  style handling (it arrives as `calc(88px)`).
- **Details are a click-to-expand panel** — clicking a session card toggles a
  `<dl>` with start/end/duration/category/title. A single `expandedKey` keeps
  one row open at a time; clicking the same card again collapses it.
- **CalendarInput is wired to `selectedRange` both ways** — its day picker and
  Next/Previous buttons funnel through `setRange`, and an effect mirrors
  `selectedRange.start` back into the input so the sidebar picker keeps it
  honest. Displaying a multi-day range shows its start day; any interaction
  narrows to a single day. Unlike the sidebar's CalendarRange, the input does
  NOT restrict future dates — picking tomorrow simply shows the empty state
  (the donut's restriction exists to keep its labels meaningful, not as a
  data rule).
- **The page reloads via an `$effect` on `$selectedRange`** — the same store
  the donut uses drives the timeline; a range change also resets the app
  filter and the expanded row. `rangeWindowMs(range)` is shared between
  `refreshData` and `refreshTimeline` so both compute the same midnight-based
  window (including DST-safe day boundaries).
- **No fake demo data remains** — the old hardcoded session list is gone; the
  E2E suite asserts the fake app names and titles never render.
- **E2E app-name assertions are role-scoped** — `getByText("Code")` matches
  both the card span and the `<option value="Code">` in the filter select, so
  the spec matches card buttons via `getByRole("button", { name: /^Code / })`.
- **Rows are keyed by their database id** — `sessionKey` includes the row
  `id`, so two identical sessions (the editing UI allows duplicate manual
  entries) expand independently instead of sharing one panel.
- **Overlapping timeline reloads are ordered** — `refreshTimeline` keeps a
  request counter; a response whose request is no longer the latest is
  dropped, so a slow query for yesterday cannot overwrite today's sessions.
- **A failed reload keeps the last rendered sessions** — the error banner
  only shows when nothing is rendered; a transient failure while the list is
  on screen does not flicker the view away. Deliberate: visible data beats a
  warning overlay, and the next successful reload replaces it.
- **Picker sync is one-way (store → CalendarInput)** — the sidebar's
  Calendar-range keeps its own local state and re-syncs on remount rather
  than mirroring the store. Mirroring was rejected because the timeline's
  day picker allows future days while the sidebar calendar disables them,
  and pushing a future start into it would set a disabled value.
- **Icon assets deferred** — the session cards use lucide components; a
  per-app icon cache would need the asset protocol and is noted in
  MANUAL_CHECKS.md as "once wired" rather than guessed at here.
  (Superseded by item 45: the cache is now implemented and tested in
  per-platform app-data; it still has no frontend consumer, so the
  "once wired" caveat stands.)
- **No new dependencies.**

## Calendar (roadmap item 25)

- **The client owns the calendar days, the backend owns the clipping** —
  `monthWindowMs(now)` builds the local midnights of every day of the month
  plus the exclusive end (the first midnight of the next month) from local
  `Date` getters, so DST is handled by the platform (a 23 h spring-forward
  day and a 25 h fall-back day simply appear as shorter/longer spans). The
  backend query only clips sessions to the windows it is handed; it never
  derives calendar days itself. One parameterized query covers the whole
  month: a `(?, ?)` `VALUES` table joined `LEFT JOIN` to `activityRecords`.
- **The `LEFT JOIN` keeps zero-days** — every requested day appears in the
  result (`SUM` of no rows is NULL → `COALESCE(..., 0)`), so the grid can
  distinguish "no time recorded" from "day not queried".
- **DuckDB's NULL-skipping `LEAST/GREATEST` needed an explicit guard** —
  unlike strict SQL, DuckDB's `LEAST`/`GREATEST` skip NULLs, so an unmatched
  join row would clip to `[day_start, day_end)` and charge the FULL day
  window to it. The `SUM` argument is wrapped in
  `CASE WHEN r.end_time IS NULL THEN 0 ELSE ... END` (`r.end_time` is NULL
  exactly when the join found no row); a temp-DB test pins this behaviour.
- **Per-day totals count ALL recorded time, idle included** — the same
  definition as the dashboard's "today total" tile, so the calendar can
  never disagree with the dashboard about how much time a day holds.
- **Current month only, no month navigation** — the simplest reasonable
  option for "calendar using real data": the card always shows the month
  containing now and refreshes on a 60 s timer like the dashboard. Month
  navigation can come with the range picker (item 26) if wanted.
- **A month rollover rebuilds the grid, not just the data** — the timer
  computes grid and query window from the same instant (`syncMonth` +
  `refreshCalendar(now)`), so an always-on page left open across a month
  boundary follows into the new month instead of silently rendering an
  empty grid under a stale label. Rebuild happens only when the month key
  actually changes.
- **Monday-first grid, leading blanks computed from the first day's
  weekday** — `(getDay() + 6) % 7` blanks before day 1; blanks are
  `aria-hidden` spans, day cells are buttons carrying `data-day-start-ms`
  so E2E can target a day without locale-dependent accessible-name matching.
- **The tooltip shows on hover AND keyboard focus** — one `activeDay`
  state (keyed by `dayStartMs`) drives a `role="tooltip"` span; days with
  time also carry a small dot indicator. Empty-day tooltip text is
  "No time recorded", distinct from the dashboard's "No activity recorded
  today." and the card's own "No activity recorded this month." so no
  strict-mode locator can collide.
- **Anti-flicker error policy, same as the timeline** — a failed refresh
  keeps the previously rendered totals and only shows the error when
  nothing is rendered yet; overlapping refreshes are ordered by a request
  counter so a stale response can never overwrite a newer month's totals.
- **No fake data remains** — the hardcoded "Upcoming (fake) entries" list
  is deleted and the E2E suite asserts its text never renders.
- **No new dependencies.**

## Range picker (roadmap item 26)

- **Pure `presetRange(preset, anchor)` in the service layer** — the
  day/week/month/year computation lives in `activityDataService.ts` as a
  pure function returning `{ start, end }` `CalendarDate`s, so the
  boundaries are unit-tested without a component or a DOM (including the
  month/year boundaries the acceptance criteria call out: Dec → Jan week
  rollover, 28- vs 29-day Februaries, 30- vs 31-day months). Weeks are
  Monday-first, matching the calendar grid. Everything is built from local
  `Date` getters and constructor arithmetic (which resolves day overflow
  and negatives), so DST and month/year rollovers are handled by the
  platform in both directions.
- **Presets are anchored on today, not on the current range** — the
  simplest reasonable option and the one that matches the app's "now"
  defaults (the dashboard is fixed to today, the calendar to the current
  month). It also makes the buttons order-independent: "Week" always means
  the current week whatever the selected range was before, and clicking
  the same preset twice is a no-op (`setRange` dedupes via `rangesEqual`).
  Navigation to arbitrary days stays with the existing day picker.
- **Command-style component** — `RangePicker.svelte` keeps its own `mode`
  state for the highlight; external range changes (sidebar picker, day
  picker) do not move it, and the next preset click re-applies from today.
  Presets apply immediately; only "Custom" needs a second step.
- **Custom uses two native `<input type="date">` fields plus Apply** — no
  popover calendar (the day picker already has one), and native inputs
  need no new dependency. Apply is disabled until both fields parse and
  are ordered (an inverted range can never reach `setRange`); the strings
  are parsed with a strict `YYYY-MM-DD` regex and handed to `CalendarDate`
  per field (never `Date.parse`, which would read them as UTC). The panel
  pre-fills the current range when opened and closes on a preset click.
- **Applied ranges flow through `setRange`** — the same store the sidebar
  and day picker use, so the timeline reloads (its `$effect` on
  `$selectedRange`) and `rangeWindowMs` produces the half-open query
  window unchanged. The E2E asserts the exact `get_timeline_sessions`
  window for each preset and for a custom range, computed in Node with
  the same calendar arithmetic (the browser shares the machine time zone).
- **No new dependencies.**

## Detail pages (roadmap item 28)

- **Categories are routed by name, resolved through `get_categories`** —
  the dashboard's category breakdown carries names only (no ids), so
  `/categories/[name]` looks the name up in the category list the page
  loads itself and then queries sessions by the resolved id. A name that
  never resolves renders a not-found state and the session query is never
  sent (the not-found gate runs before the detail gates, so a stuck
  "Loading…" is impossible). Routes are keyed by name because category
  ids are recycled by `MAX(id)+1` after a delete (item 19) — an id-based
  URL could silently point at a different category over time, while a
  name-based URL plus the unique-name constraint (item 16) cannot.
- **"Uncategorized" is a virtual bucket and is never a link** — rows with
  `category_id IS NULL` are grouped under it by `COALESCE`, but it has no
  id and no row in `categories`, so the dashboard renders it as plain
  text and the category page's not-found gate covers manual navigation to
  `/categories/Uncategorized`. Linking it would promise a page that
  cannot exist without inventing a pseudo-id. The exact name is also
  **reserved**: `create_category`/`update_category` reject it with a
  friendly pre-check error (temp-DB test), because a real category
  sharing the bucket's name would merge with it in every grouped query
  and break the dashboard's plain-text rendering.
- **The same timezone-free session contract as trends** — both pages get
  *whole tracked sessions* of the trailing 30 days from
  `get_app_sessions(app, start, end)` / `get_category_sessions(id, start,
  end)` (epoch-ms window, `(is_idle = 0 OR is_audio_playing = 1)`, ordered
  by `(start_time, id)`) and bucket everything client-side with
  `dayStartsInWindow`/`bucketByDay`/`topGroups`. Rationale is the item-27
  entry: DuckDB's `AT TIME ZONE` needs ICU, which the bundled build does
  not link and must not download at runtime. Per-app filtering is exact
  string equality on `app_name`; per-category filtering is `category_id =
  ?`, which excludes NULL-category rows by SQL semantics (pinned by a
  temp-DB test alongside whole-session, window-boundary and
  midnight-crossing cases).
- **Dynamic routes are client-only via the static adapter's fallback** —
  `svelte.config.js` sets `adapter({ fallback: "200.html" })` and each
  dynamic route's `+page.ts` exports `prerender = false`, so the build
  emits one shell (`build/200.html`) that serves `/apps/*` and
  `/categories/*` and lets SvelteKit route client-side. The E2E suite runs
  against the Vite dev server, which serves dynamic routes natively; the
  build output was checked to contain no prerendered `apps/`/`categories/`
  directories. SvelteKit percent-decodes route params at the client
  runtime (verified: `decode_params` in the generated client), so pages
  read `page.params` directly (`page` from `$app/state`, the rune-style
  reactive object — not the `$`-prefixed store syntax, which svelte-check
  rejects for it), and every link that builds a detail URL uses
  `encodeURIComponent`; an E2E test pins the round trip with "Code & Co".
- **Param-reactive loading uses `$effect`, not `onMount`** — navigating
  back/forward between two detail pages reuses the component instance, so
  the load is keyed on the route param inside an `$effect` (which also
  runs client-side only, keeping the build-date-free window label
  invariant). Stale-response guards follow the service's existing request
  counter pattern.
- **Detail sessions are cleared at request start, not only guarded** —
  the sessions stores are module-level and survive route changes within
  the document, so they can still hold the *previous* entity's data when
  a new detail page mounts (dashboard → app A → dashboard → app B reuses
  the same stores even though the component remounted). `refreshAppDetail`
  / `refreshCategoryDetail` therefore empty their store the moment a
  request starts: the page shows "Loading…" (or the error) instead of
  rendering another app's or category's totals under the new header —
  including on the error path, where stale data would otherwise persist
  indefinitely with no error. The request-counter guards still drop late
  responses. Pinned by one unit test per function and by E2E tests that
  go dashboard → entity A → back → entity B with B's request failing.
- **Deep links / hard reloads to `/apps/*` and `/categories/*` in the
  packaged app are an accepted limitation** — the Tauri webview resolves
  routes against the bundled static files, which have no fallback
  rewrite for unknown paths, so only client-side navigation (links,
  back/forward) is guaranteed to reach the dynamic pages; every detail
  page is reachable from the dashboard. Recorded in MANUAL_CHECKS.md as
  something to verify by hand in the packaged app, never claimed working.
- **No new dependencies.**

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
- **Failure injection via a `__throws` scenario sentinel** — a scenario value
  of the shape `{ __throws: "message" }` makes that command reject with
  `Error("message")`, so failure paths (the item-21 save-error banner) are
  tested instead of only happy paths. Normal canned values are unaffected.

## Process

- **Single `verify` script** chains: `svelte-check` → test-layer type check →
  Playwright browser install → unit tests → E2E tests → frontend build →
  `cargo fmt --check` → `cargo clippy --all-targets -- -D warnings` →
  `cargo test`. Any failure exits non-zero.
- **Conventional Commits**, one per feature, with the roadmap item marked `[x]`
  in the same commit.
- **"Verified via `MANUAL_CHECKS.md`" means the procedure is documented and
  the behaviour is never claimed working** (roadmap items 3, 5, …) — the hard
  rule puts anything not automatable there with steps to test it. Performing
  a live GUI double-launch would open the real database outside the repo
  (forbidden during automated runs), so the recorded procedure plus the
  automatable parts of the acceptance criteria satisfy the item; the manual
  step stays for the user to perform and confirm.

## Trends (roadmap item 27)

- **Client-side bucketing instead of SQL time zones** — the trends page
  (hours of day, days of week, longest focus blocks, app switching) gets
  *whole tracked sessions* from a timezone-free query (`get_trends_sessions`,
  epoch-ms window only) and buckets them in the frontend with `new Date()`
  on the machine's clock. Why: bucketing by local hour/weekday in DuckDB
  requires `AT TIME ZONE`, which needs the ICU extension — and the bundled
  `duckdb` 1.4.4 static build does not link ICU (libduckdb-sys's build.rs
  links only the core functions, and neither crate exposes an ICU feature).
  With autoloading enabled, DuckDB would **download a ~46 MB extension at
  runtime**, which violates the "no connections outside the machine" hard
  rule and breaks on fresh/offline machines. Rejected alternatives: bundling
  `icu.duckdb_extension` as a Tauri resource with `INSTALL FROM` a local path
  (46 MB artifact, version-pinned ABI, path-resolution machinery, fragile in
  tests); disabling autoloading and requiring a preinstalled extension
  (breaks fresh machines); a fixed client-computed UTC offset in SQL (wrong
  by an hour for half the year across DST). Client-side bucketing is DST
  correct by construction, needs no data, and extends the existing principle
  that the backend never derives calendar boundaries (calendar days were
  already client-computed for item 25). Sessions are never clipped: a
  session that starts inside the window keeps its full duration and is
  attributed whole to its start hour/weekday.
- **NULL `is_idle` rows stay excluded from trends** — the trends predicate
  is the raw `(is_idle = 0 OR is_audio_playing = 1)` shared with
  `get_grouped_entry` and the dashboard's top lists, under which a NULL
  flag matches neither side. The timeline and the dashboard's
  active/idle split deliberately `COALESCE(is_idle, FALSE)` (NULL counts
  as active); trends keeps the raw sibling predicate instead, because the
  app's write paths always set the flag and diverging from the two queries
  trends was documented against would add a third convention for a row
  shape that only hand-edited or corrupted databases produce. Pinned by
  `trends_excludes_rows_with_a_null_is_idle_flag`.

## Search (roadmap item 29)
- **Literal, case-insensitive substring matching via escaped `%term%`
  ILIKE** — the term is escaped for LIKE metacharacters (`\`, `%`, `_`,
  escape char first so `\\` cannot introduce a wildcard) and wrapped in
  wildcards for "contains" semantics; the whole pattern travels as a bound
  parameter (`ILIKE ?1 ESCAPE '\'`), so SQL injection is structurally
  impossible and metacharacters in the term match literally. Pinned by
  `search_matches_like_metacharacters_literally` and
  `search_terms_cannot_inject_sql_and_leave_the_database_intact`.
- **Search only finds recorded (tracked) activity** — the predicate is the
  same `(is_idle = 0 OR is_audio_playing = 1) AND end_time IS NOT NULL`
  used by every other analytical surface, so search results can never
  include idle or still-open rows that no other view counts.
- **Reuse of `TrendSession`** — search returns the existing
  `{ appName, title, startMs, durationMs }` shape instead of a new type:
  the frontend row renders the same fields the timeline and detail pages
  use, and no new serialization path is needed.
- **Most-recent-first with an id tie-break, and a bound limit** —
  `ORDER BY start_time DESC, id DESC` (id breaks ties deterministically),
  `LIMIT ?2` bound from the client. The frontend caps at
  `SEARCH_RESULT_LIMIT = 50`; the backend honors whatever limit it is
  given, and 0 legitimately returns nothing. Pinned by
  `search_orders_most_recent_first_and_honors_the_limit`.
- **Empty or whitespace-only terms match nothing** — short-circuited to an
  empty result in both the backend and the route: there is no
  "match everything" search, and a blank query shows a hint without ever
  reaching the backend.
- **The query lives in the URL (`/search?q=…`)** — results are linkable,
  and back/forward re-runs them (a `$effect` re-seeds the input from the
  URL, covering deep links). Typing alone never searches; only submit
  navigates. Both entry points trim the term (route and backend), so a
  padded deep link like `?q=%20code%20` searches exactly like the
  submitted form; re-submitting an unchanged term re-runs the request
  directly, because `goto()` to an identical URL is a no-op and the
  error state would otherwise be stuck. A negative limit is clamped to
  zero in the backend. The route declares `prerender = false` and is
  served through the static adapter's `200.html` fallback, like the
  item-28 detail pages.
- **Search rows show sub-minute precision** — durations below 60s render
  as seconds ("30s"), minute precision above: a 30-second window would
  round to "0m"/"1m" at minute precision, which is misleading for short
  windows.
- **No new dependencies** — search is one parameterized DuckDB query;
  nothing else was needed.

## Weekly report (roadmap item 30)

- **The week is Monday-first and page state** — `weekWindowMs(anchor)`
  computes the seven local midnights from `(getDay() + 6) % 7`, exactly
  like the calendar's week logic; the backend receives `day_starts` and
  `end_ms` and never derives calendar boundaries itself. Navigation shifts
  the anchor by whole weeks (`new Date(y, m, d ± 7)` — the Date
  constructor handles month/year overflow), so any anchor lands on the
  same weekday. DST is absorbed by the same local-midnight construction:
  a 23h or 25h day is simply the day whose span differs, pinned by the
  `weekWindowMs` DST tests (the spring-forward day is the week's *last*
  day, so its length is `endMs − dayStarts[6]`).
- **Clear-at-start staleness guard** — unlike the dashboard's
  request-id-only guard, `refreshWeeklyReport` clears `weeklyReport` to
  `null` and sets `weeklyLoading` at request start, because navigation
  changes *which week* is shown: a late response from the previous week
  must never render under the new week's label. The requestId guard still
  drops out-of-order responses entirely.
- **CSV is long format (`kind,key,value_ms`)** — one row per scalar
  (total/active/idle/prev_total), per day, per app and per category, with
  RFC 4180 quoting on text keys. A wide per-day matrix would need a new
  column per week and break on any schema change; the long format is
  self-describing, diff-friendly and matches how the existing export
  already quotes text fields. Pinned by
  `weekly_report_csv_is_the_exact_long_format_with_quoted_text_keys`.
- **JSON is the report object itself** — `serde_json::to_string_pretty`
  of the same `WeeklyReport` the UI renders (camelCase), so a JSON export
  round-trips to the page's data with no translation layer. Pinned by
  `weekly_report_json_is_the_report_object_itself`.
- **Exports are window-parameterized and return the day count** —
  `export_weekly_report_csv/json` take the same `day_starts`/`end_ms` the
  page queried with and return the number of days written (7), which the
  page renders as "Exported 7 days to …". The export re-queries at click
  time rather than re-serializing stale UI state, so the file always
  matches the database for the window shown.
- **Top lists slice client-side** — `get_grouped_entry` has no LIMIT
  (the trends and dashboard queries share it), so the page slices TOP_N =
  5 exactly like DashboardStats; the backend keeps returning every group.
- **"Uncategorized" stays a plain text row** — the virtual bucket has no
  category id and therefore no detail page; the same rule as the
  dashboard applies on the weekly page.
- **No new dependencies** — the page reuses the Card/Button components,
  the trends bar pattern and the settings export flow verbatim.

## Donut center label and stable colors (roadmap item 31)

- **The center label is "tracked"** — the donut's data comes from
  `get_grouped_data`, which excludes idle-without-audio rows, so the center
  number is tracked time, not the all-recorded total the dashboard tile
  shows. The label says what the number counts instead of the old
  "TODO ?" placeholder; the big number above it stays the range total.
- **Colors hash per app name (FNV-1a, 32-bit) onto the five chart tokens**
  (`appColor` in activityDataService). The previous index-based assignment
  repainted every app whenever ranks shifted between refreshes or ranges —
  color followed the slot, not the entity. Hashing makes the color a pure
  function of the app name: stable across refreshes, range changes and rank
  shifts, and deterministic across machines (integer arithmetic only, no
  locale involvement).
- **Collisions are accepted** — five palette slots cannot guarantee unique
  colors for arbitrary app names; the tooltip and legend name every slice,
  so identity never rests on color alone. "Other" hashes as a name like any
  other and therefore also keeps a fixed color.
- **The tests pin the algorithm, not just its outputs** — a reference FNV-1a
  implementation inside the test file recomputes the expected palette slot,
  so both the assignment function and the `refreshData` mapping are checked
  against an independent copy of the rule (determinism, palette membership,
  rank-order independence, non-constant spread).
- **No new dependencies** — the hash is ~6 lines of `Math.imul`.

## Build environment: DuckDB rebuilds (M4 close)

- **Always run cargo from `src-tauri/`** — the MSVC 14.5x shim
  (`[env] CXXFLAGS` in `src-tauri/.cargo/config.toml`, added in `eb739e0`)
  is only applied when cargo's config discovery finds that file, and
  discovery walks up from the *current directory*, not from
  `--manifest-path`. Invoking `cargo test --manifest-path
  src-tauri/Cargo.toml` from the repository root leaves `CXXFLAGS` unset,
  which mismatches the value recorded in the libduckdb-sys fingerprint and
  forces the build script to re-run.
- **A re-run of the libduckdb-sys build script is a full C++ rebuild** —
  cc-rs has no staleness skip: every execution recompiles all 275 DuckDB
  translation units and re-assembles the 2 GB archive (~4.5 min observed
  on this machine). With the fingerprint fresh (the normal case from
  `src-tauri/`), clippy and tests skip the C++ build entirely.
- **The 24-way `cl.exe` fallback is an OOM hazard here** — libduckdb-sys
  enables cc-rs's `parallel` feature; when jobserver tokens are unavailable
  cc falls back to `available_parallelism()` (24 on this machine). On a
  32 GB machine with ~15 GB free, 24 parallel compilations of the heavy
  DuckDB TUs get processes OOM-killed by Windows — exit code 2 with zero
  diagnostics, which looks like a compiler error but is not. Keep other
  heavy loads off the machine during any DuckDB rebuild, and treat silent
  `cl.exe` exit-2 failures as memory kills first.

## Item 32: goals schema and scope (M5)

- **`goals.scope_value` is TEXT for both scope kinds.** An app goal stores
  the app name; a category goal stores the category id in decimal text.
  Ids survive renames (names do not), and one column keeps the duplicate
  pre-check a plain equality test instead of a type-split query. The
  composite `UNIQUE (kind, scope_type, scope_value, period)` is a safety
  net the API cannot reach — the code-level pre-check runs first, exactly
  like `categories.name` — because a constraint violation at the DB level
  would poison the connection (item 16's lesson).
- **No foreign keys**, per the standing rule: `kind`/`period`/`scope_type`
  are validated against the `GOAL_KINDS`/`GOAL_PERIODS`/`GOAL_SCOPE_TYPES`
  constants, the target must be positive, and a category scope is
  COUNT-pre-checked against `categories` before any write.
- **`delete_category` now also deletes the category's goals** (same
  rationale as its rules and links): a dangling goal would silently start
  counting time for whichever category later reuses the id. App goals and
  recorded time are untouched (tested).
- **Backend-only for now.** The acceptance criterion is temp-DB CRUD
  tests; the UI (goal list, progress, Pomodoro) arrives with items 33–36,
  which consume these commands. The four Tauri commands (`get_goals`,
  `create_goal`, `update_goal`, `delete_goal`) are registered and ready.
- **Scope values are canonicalized on the way in** (`normalize_scope_value`,
  called by `create_goal`/`update_goal` before validation): trimmed, and a
  category id re-rendered in canonical decimal form, so `" Firefox "` and
  `"Firefox"` — or `" +2 "` and `"2"` — are the same goal. The re-render
  matters because Rust's parser accepts padded spellings that the COUNT
  pre-check would pass but the *string-equality* duplicate check and the
  `delete_category` cleanup (which matches the canonical `id.to_string()`)
  would miss. Matching against recorded `app_name` stays an exact
  (case-sensitive) equality when item 33 lands.

## Item 33: goal progress, history and streaks (M5)

- **Migration v9 adds `goals.created_at` with a two-step nullable + UPDATE
  backfill** — the shape migration v5 (item 18) already settled on, now for
  a harder reason: on this DuckDB build `ADD COLUMN ... NOT NULL` is a
  parser error ("Adding columns with constraints not yet supported"), and
  `ADD COLUMN ... DEFAULT (CURRENT_TIMESTAMP AT TIME ZONE 'UTC')` — which
  works in `CREATE TABLE` — crashes the process with an uncatchable C++
  exception (0xc0000409, "Rust cannot catch foreign exceptions"). Probed
  empirically with one connection per variant (a parser error poisons the
  connection); bare `DEFAULT CURRENT_TIMESTAMP` is accepted by `ALTER` but
  the TIMESTAMPTZ→TIMESTAMP default is shape-dependent enough to distrust
  (the `CREATE TABLE` probe measured local wall time, +1 h on a Paris
  winter machine). So v9 adds the column nullable, backfills with
  `Utc::now()` bound from Rust, and guards with `WHERE created_at IS NULL`
  — retried migrations never clobber a real creation moment. The
  bookkeeping row lands last. `create_goal` binds `Utc::now()` itself;
  `update_goal` never touches `created_at` (the creation moment is a fact,
  not an editable field).
- **Streak semantics** (pure `period_counts`/`current_streak`, unit-tested
  without a database): a period counts when it *met* a `"min"` target or
  stayed *under* a `"max"` limit (hitting the limit exactly reaches it, so
  it does not count for `"max"`). Grace: an in-progress period that has not
  counted yet neither extends nor breaks the streak — it holds at the run
  of counting past periods and joins once it counts. A **completed** period
  that missed resets the streak to 0. The walk stops at the first
  non-counting period **and** at `created_at`: periods that ended at or
  before creation never counted toward the goal, which is what keeps a
  `"max"` goal's streak from inflating over quiet pre-creation days that
  look identical to kept limits (both directions pinned by tests). The
  period straddling creation counts with all its recorded minutes —
  `created_at` only caps how far back the walk goes.
- **The client owns the calendar; the backend validates containment.**
  `day_start_ms`, `week_start_ms` and `now_ms` arrive from the frontend
  (the same Monday-first anchors the weekly report uses); the backend only
  checks that the week contains the day and that `now` sits inside the day,
  and errors otherwise — one call can then answer for both goal kinds
  without the backend reimplementing timezone math. The walk steps back in
  fixed `DAY_MS`/`WEEK_MS`, which is DST-approximate by design: per-period
  calendar math is deliberately not the backend's. An unknown `period`
  value (hand-edited DB only) falls back to the day window instead of
  failing.
- **Corrupt goals degrade, never fail.** A category scope that does not
  parse, a scope type outside the constants, or a bad period contribute
  **0 minutes** with a `debug!` log; one hand-edited row cannot take the
  whole progress/streak list down. Scope matching is exact: app goals by
  full case-sensitive `app_name` equality (the value the collector
  records), category goals by `category_id` (rename-proof). Tracked time
  uses the same clipping SQL as `get_grouped_entry` and the same
  `is_idle = 0 OR is_audio_playing = 1` predicate as `category_breakdown`
  — idle time counts only while audio plays.
- **History is per-day points in the caller's order, for both kinds.** A
  week goal's history is its week's days broken out per day (the caller
  passes the day starts it wants); an empty `day_starts` returns an empty
  vec; a missing id is `QueryReturnedNoRows` → "Goal {id} does not exist".
- **The v8→v9 upgrade test rolls back rather than hand-building.** It
  creates a fresh v9 database, then `ALTER TABLE goals DROP COLUMN
  created_at` + deletes the v9 `schema_meta` row to recover the exact v8
  shape, and reopens. The backfilled timestamps must land inside a
  `[before, after]` window captured around the reopen (±300 s slack for
  slow machines) — which is also what would catch any local-time backfill
  (+1 h ≫ the window). The test additionally deletes the v9 bookkeeping
  row a second time with the column still present, proving the migration
  retries cleanly.
- **Review hardening (post-review fixes, same commit).** Three guards the
  review round asked for, all turning hand-crafted-IPC extremes into
  friendly errors or bounded work instead of hangs/wrong answers:
  (1) `get_goal_streaks` now checks `now_ms` inside the **week** too —
  day-containment does not imply it (a late-Sunday `day_start_ms` lets
  `now_ms` run past `week_start + 7 d`, and week goals would then be
  measured against a *completed* week, resetting every streak).
  (2) A NULL `created_at` (hand-edited DB only) is read as `Option` and
  degrades the walk to the current period alone — same
  degrade-don't-fail contract as the corrupt-scope paths; an absurdly
  ancient `created_at` is cut off at `MAX_STREAK_PERIODS = 1_000`
  (~2.7 years of days / ~19 of weeks) so the capped walk can never hold
  the global mutex for millions of queries. The cap never truncates a
  legitimate streak: it would take an unbroken ~2.7-year daily streak,
  and the app is younger than the cap at any point on this roadmap's
  horizon. The corrupt-goal test pins the degrade by value (NULL-created
  goal → 0; ancient max goal → 1 + cap). (3) All three public functions
  range-guard client anchors at ±9e15 ms (~±285,000 years) — a factor of
  ~1000 of `i64` headroom for every `anchor + DAY_MS`/`+ WEEK_MS`/
  `cursor - period_len` step, while no legitimate anchor (current era
  ~1.8e12) comes within a factor of ~5,000. The progress test now also
  pins the documented id order (`list_goals` → `ORDER BY id`, progress
  keeps it).

## Item 34: native goal notifications (M5)

- **The collector drives notifications, not the UI (Design B).** The tick
  hook sits after the pause check in `run_collector` and runs every
  unpaused 5 s tick, independently of the tracking toggle — a reached goal
  must notify even when tracking is off, and the webview is hidden or
  throttled most of the time, so a frontend timer would miss periods. The
  trigger is exactly `get_goal_progress`'s `reached` flag: one code path
  answers for both `"min"` and `"max"` goals with the same progress the
  goals page shows, so a notification can never contradict the UI.
- **Documented exception to item 33's "client owns the calendar":** the
  backend computes the period anchor itself via `chrono::Local`
  (`local_calendar_anchors`: week → Monday-start week, day/unknown → local
  midnight). Item 33's rule holds for *user-facing queries* (the client
  sends its anchors); a background notifier has no client to send them, so
  the backend must own the calendar here. Local midnight is DST-robust
  (`local_midnight_ms` tries 00:00 then 01:00 via `and_local_timezone(Local)
  .earliest()`; an unreachable-spring-forward day falls back to UTC midnight
  of the same date — one day can be off by an hour, never by a day). The
  anchor travels with each due notification (`DueNotification::
  period_start_ms`) as the dedup key.
- **Dedup is claim-before-send, at-most-once.** Migration v10 adds
  `goal_notifications(goal_id, period_start_ms)` with the house table shape
  (no foreign keys, no UNIQUE, no indexes — ids/links are managed in Rust
  under the mutex, and a claim row is written by `INSERT` only after a
  `SELECT` miss). The claim is inserted *before* the native call: a failed
  send is never retried (a toast the user missed is not the app's to
  re-shout every 5 s), and a failed claim records nothing, so the next tick
  can still notify. There is deliberately **no retention purge** of claim
  rows: pruning by age would resurrect notifications for a period that is
  still in progress ("the Tuesday bug" — a week goal claimed Monday would
  re-fire mid-week once Monday's claim aged out). Claims are cleaned when
  the goal itself is deleted — by `delete_goal` and by `delete_category`
  (which deletes category-scoped goals; review caught the missed path) —
  because ids are reused (`MAX(id)+1`): a stale claim would silently
  swallow the next goal's first notification.
- **Already-reached-on-create notifies immediately**: the tick recomputes
  progress from scratch, so a goal created after the fact (or a limit
  crossed by a manual entry) fires on the next tick rather than waiting for
  the next natural period boundary.
- **Dependency: `tauri-plugin-notification = "=2.4.0"` (exact pin).** The
  toolchain is rustc/cargo 1.88.0 and stays there for the project's life;
  the plugin's Rust-side path (`app.notification().builder()…show()`) needs
  no capabilities entries (permissions gate the JS IPC only). Cargo.toml
  pins exactly because a caret range re-resolved once already during this
  item (see below) — the lockfile is the contract.
- **`notify-rust` is pinned to 4.17.0 in Cargo.lock** (`cargo update
  notify-rust@4.18.2 --precise 4.17.0`, which also downgrades
  `tauri-winrt-notification` 0.8.1→0.7.3). The plugin depends on
  `notify-rust = "4.11"` behind a cfg that includes Windows, so the resolver
  picked 4.18.2, whose MSRV is 1.89.0 — one past the toolchain ceiling
  (verified per-version via the crates.io API: the bump lands at 4.18.0;
  4.17.0 and earlier declare 1.63.0). The pin lives only in the lockfile;
  if a future dependency legitimately needs notify-rust ≥ 4.18, the
  toolchain must move first.
- **Quiet hours are item 37's, not this item's.** No settings, no
  suppression window here: the notification fires whenever a period is
  reached. Item 37 will add the daily-summary notification and the quiet
  window, and the suppression decision will apply to both.
- **`DueNotification::period_start_ms` stays on the struct** even though
  the lib code no longer reads it after the send: it *is* the per-period
  anchor logic, the tests assert on it, and the success log carries it
  (`Sent goal notification for goal <id> (period start <ms>)`) so a
  manual check can see exactly which period a toast belonged to.
- **Known approximations, accepted (review findings):** (1) the dedup key
  is the *local* calendar anchor, so a system timezone change or clock
  jump mid-period re-anchors the period — the same absolute day can then
  claim a "new" period (a duplicate toast) or move the anchor backward
  (a due toast suppressed). DST within one zone is handled; travel and
  manual clock changes are not, and the at-most-once tolerance makes both
  outcomes acceptable rather than a bug. (2) Every unpaused tick
  recomputes full goal progress under the global DB mutex (one `SUM` per
  goal over `activityRecords`), so lock-hold time grows with goals ×
  records. The collector never deadlocks (the native `show()` runs after
  the guard drops, and the collector is the only claim writer) and the
  workload is small for a single-user desktop app — but a heavy goal set
  would delay other DB users; revisit only if real data shows it.

## Item 35: break reminders after continuous activity (M5)

- **"Continuous activity" reuses the house session definition**: one
  session row — same app, same idle/audio state, gaps within
  `SESSION_GAP_TOLERANCE` (15 s). App switch, idle flip, sleep/lock, or a
  pause longer than the tolerance starts a new row and resets the run.
  The reminder hangs off the entry `collect_tick` already persists, so
  there is no second activity source and no new DB read.
- **Threshold is a hardcoded constant** (`BREAK_REMINDER_AFTER = 60 min`
  in `collector.rs`). The acceptance criterion asks for tested
  scheduling logic, not configurability, and `Settings` has no
  break-related field — adding one would drag the settings UI and
  validation along for no criterion. Precedent: `SESSION_GAP_TOLERANCE`
  is a constant too. A manual check can temporarily lower it in a dev
  build (MANUAL_CHECKS.md says so explicitly, because the clock-forward
  trick does *not* work: a forward step > tolerance starts a new
  session, a backwards step gives negative elapsed — both quiet by
  design).
- **Run key is `ActivityEntry.start_time`**: rows never tie on it (the
  `next_session_start` guarantee), so it uniquely identifies a run. The
  extend path preserves `start_time` (elapsed measures the whole run);
  the new-session path starts at `now` (elapsed ~0, never fires).
- **Dedup is an in-memory key in `run_collector`**
  (`break_reminded_for`), not a table: at most one toast per run per app
  lifetime, and no explicit reset — a new session simply presents a
  different key. Deliberately not persisted: an app restart mid-run may
  remind once more, which is the acceptable outcome for a health nudge;
  persisting it would mean a schema change and retention rules for a
  cosmetic edge case. (Item 34 needed a table because its dedup key
  spans calendar periods and must survive restarts; this one doesn't.)
- **Idle rows never fire** (`break_reminder_due` gate): idle time *is* the break,
  and idle samples split sessions anyway. Audio/fullscreen rescue keeps
  a run "active" per item 8 — the reminder follows the same activity
  definition the dashboard uses.
- **Backwards clock steps stay quiet**: negative elapsed is below any
  positive threshold; a future-start fixture pins this in the tests.
- **Tracking off means no reminders**: `collect_tick` returns `None`
  when tracking is disabled, so the check never sees an entry —
  inherent, since "continuous activity" is unknown without tracking.
  (Goal notifications keep working with tracking off; break reminders
  cannot.)
- **Pause = break**: ticks are skipped while paused; a pause longer than
  the gap tolerance starts a new session on resume, resetting the run.
  A pause shorter than the tolerance continues the run and the pending
  reminder state rides along.
- **Quiet hours deferred to item 37**, consistent with the item-34
  record: item 37 adds the suppression window and will apply it to the
  break reminder and the daily summary. MANUAL_CHECKS.md flags a
  time-of-day-suppressed toast at this stage as a bug.
- **Delivery mirrors item 34**: native channel via the registered
  plugin, Rust-side `show()` (no capability entry needed), failures
  logged and never retried, and the show call runs outside the DB lock
  (the entry is owned before the send). Success log line:
  `Sent break notification for the run starting <ts>: <title> — <body>`.

## Item 36: focus sessions and the distracting-app warning (M5)

- **The Pomodoro timer is frontend-only; the backend gained exactly one
  read.** The state machine is pure TypeScript (`src/lib/focus/pomodoro.ts`):
  phases, boundaries and the completed counter fold through `tick(state, now)`
  with an injected clock, so the 17 unit tests need no DOM, Tauri or database.
  The only backend need is "what is in the foreground now, and is its category
  distracting" — one new command, `get_current_activity`, returning the newest
  collector row (`WHERE manual IS NOT TRUE ORDER BY start_time DESC LIMIT 1`,
  the same manual-skip rule as `get_latest_entry`, so a hand-typed row can
  never pin the focus page's view) LEFT JOINed to its category for the name
  and productivity level. `CurrentActivity` serializes camelCase
  (`appName`, `isIdle`, `categoryName`, `productivityLevel`); an empty
  database is `Ok(None)` — "nothing recorded yet" is not an error, and the
  page simply has nothing to warn about. No timer state, no persistence, no
  schema change: the acceptance criteria ask for a tested state machine and a
  per-category warning, not a durable scheduler.
- **One transition per tick, no catch-up chaining.** `tick` crosses at most
  one phase boundary per call; a jump spanning two boundaries (a suspended
  laptop) crosses the second on the next tick. This matches Playwright's
  `fastForward` semantics ("only fires due timers at most once") and keeps the
  fold trivially testable; the cost is at most one heartbeat (≤ 1 s) of extra
  delay after a long suspension — invisible on a 25-minute timer. The page
  also re-syncs its display clock (`now = Date.now()`) inside Start/Skip, so
  a fresh phase never renders one second too long while the heartbeat lags.
- **No persistence across reload or navigation.** Leaving `/focus` unmounts
  the component and the run is gone — the card says so. Chosen over
  localStorage/session storage: a resurrected timer would have to answer "what
  should the countdown say after an hour away", and the honest answer (restart
  the phase) is exactly what a fresh mount does anyway.
- **Fixed classic durations: 25/5/15, long break every fourth focus.** The
  roadmap asks for "a Pomodoro timer"; the classic scheme is the simplest
  defensible reading, and the constants are exported and interpolated into the
  page subtitle so they are discoverable. No settings fields — same reasoning
  as item 35's hardcoded break threshold: no acceptance criterion asks for
  configurability, and a `Settings` field would drag the settings UI and
  validation along.
- **The warning is an in-app banner, during focus phases only.**
  `isDistractingActivity` (`src/lib/focus/warning.ts`, 6 unit tests) is a pure
  predicate: false for a missing activity, false while idle (idle time is
  already the break — item 35's rationale — and a banner for an unattended
  machine helps nobody), true only when
  `productivityLevel === "distracting"`, the exact string of the item-18
  constants, case-sensitive like every other level comparison in the codebase.
  The page renders the banner only while `phase === "focus"`: breaks are for
  stepping away, so a distracting app during a break is never nagged
  (E2E-pinned). In-app banner over native toast: the warning concerns the app
  the user is looking at right now, and a toast would compete with the timer
  UI for attention; the banner sits inside the focus card with `role="alert"`.
- **Activity polling runs only while a run is active.**
  `refreshCurrentActivity` fires immediately on Start and then every 5 s —
  the collector's own cadence, so polling faster would only read a row that
  has not changed yet. An idle page makes zero IPC calls (E2E-pinned). A
  failed poll sets `currentActivityError` and the page shows it beside the
  timer without stopping the countdown (E2E-pinned); the last known activity
  is kept.
- **No request-counter guard in `refreshCurrentActivity`.** The timeline's
  range reloads need one because overlapping queries can return out of order;
  here the poller is a single interval and each invoke is local IPC settling
  in milliseconds, so the store is always a latest-activity snapshot applied
  in arrival order — the worst case is one ≤ 5 s poll of staleness, corrected
  by the next poll and re-evaluated by the derived warning predicate on every
  store change.
- **Known gap: no category/rule management UI.** Categories and rules ship as
  storage + IPC only (items 16–18, backend-only by their acceptance
  criteria), so marking an app "distracting" for a real check is a documented
  storage-layer step in MANUAL_CHECKS.md. Item 36 does not add a UI for it —
  the criteria cover the warning logic and the focus page, and a management
  UI is its own feature with no roadmap item behind it yet.
- **E2E fake-clock pattern for timer tests** (reusable by item 37's
  quiet-hours tests): `page.clock.install({ time })` installs fake
  `Date`/timers but the clock keeps ticking with real time; the documented
  freeze is install → goto → let the page mount → `pauseAt(later)`. `pauseAt`
  refuses backward moves and the fake clock advances between the read and the
  call, so the spec reads `Date.now()` and pauses a few seconds ahead — the
  forward jump only fires the idle heartbeat once, a no-op.
  `fastForward(ticks)` fires each due timer at most once, which pairs with the
  one-transition-per-tick fold: jumping a full phase length always crosses the
  boundary regardless of how much time elapsed before the jump (countdown-
  precision assertions must account for the elapsed margin; phase assertions
  need not).
- **No new dependencies** — the page reuses the Card/Button components and
  the lucide icon set already in use.

## Item 37: daily summary notification and quiet hours (M5)

- **Quiet hours are hardcoded constants, like item 35's break threshold.**
  `QUIET_HOURS_START = 22`, `QUIET_HOURS_END = 7` (collector.rs) — the window
  wraps midnight, covering a typical night. The acceptance criterion asks for
  tested window logic, not a configurable setting, and `Settings` has no field
  for this; a settings field would drag the settings UI and validation along
  (same reasoning as item 36's fixed 25/5/15). MANUAL_CHECKS.md documents the
  temporary-constant-change fast path for testing the suppression live.
- **Suppression is deferral, not loss.** While quiet, nothing is claimed or
  consumed: goal notifications and the daily summary share one `if !quiet`
  gate in `run_collector` (one local-clock read per tick), and the break
  reminder's `break_reminded_for` key is only recorded when the reminder is
  actually sent. Whatever was due fires on the first non-quiet tick — a daily
  summary that matured at midnight lands as a morning recap around 07:00
  rather than a 00:00 toast, and a break reminder deferred at 21:59 surfaces
  on the next unpaused tick if the run is still going.
- **The summary covers yesterday, not "today so far".** The roadmap item is
  a daily recap, so `daily_summary_due` computes yesterday's local-midnight
  anchor and the half-open window `[yesterday, today)` via `local_midnight_ms`
  (DST-tolerant: ambiguous/skipped midnights handled, same helper the
  calendar aggregates use). Idle time counts, matching the dashboard's
  "today total" definition — the summary and the dashboard must never
  disagree about what a day totalled.
- **Sub-minute skip without claiming.** A day whose recorded total is below
  `MIN_SUMMARY_TOTAL_MS` (60 000 ms — a full minute) returns `None` *before*
  any claim is taken. Rounding the display was rejected: `div_ceil` overstates
  a 45-second day as "1 min", and round-half still renders "0 min" below 30
  seconds — either way the toast would announce a sub-minute day as if it
  mattered, and the claim would be spent so a later manual correction never
  fires. Skipping keeps the claim unspent, so a day whose entries land after
  midnight (manual corrections, a machine that was only on for 45 seconds)
  still announces once the total crosses the threshold. The trade-off is one
  `get_daily_totals` query per tick while the previous day is below the
  threshold; the query is a single indexed aggregate over a day of rows,
  negligible next to the sampling insert on the same tick.
- **The claim is persistent, not in-memory.** `daily_summaries(day_start_ms,
  notified_at)` (migration v11) mirrors `claim_goal_notification`: count-then-
  insert under the single DB mutex, claim taken **before** the OS show call so
  failures are logged, never retried (at-most-once). An in-memory `HashSet`
  would re-announce the same summary after every app restart; the table
  survives restarts like the goal claims do. **No retention pruning** — 365
  rows a year is negligible next to the activity tables, and the claim must
  outlive any plausible pruning window to stay at-most-once (noted in the
  `migrate_v11` comment).
- **`is_quiet_at` / `is_quiet` split for testability.** The pure integer core
  takes a minute-of-day and the two hour bounds, so tests sweep every one of
  the 1440 minutes without touching the machine's zone or clock: overnight
  wrap (quiet at ≥ start or < end), same-day window, and the empty window
  (`start == end` → never quiet) are each pinned by an exhaustive test. The
  `DateTime<Local>` adapter is the one-liner `run_collector` calls.
- **`daily_summary_due` takes `quiet` as an explicit parameter** and reaches
  the database through the `DailySummaryStore` trait (the same
  trait-for-testability pattern as item 34's `GoalNotificationStore`): the
  fake-store tests exercise quiet-defer, sub-minute skip, claim-once, tomorrow-
  independence and store-failure degradation without a clock or a database,
  and the real-database test passes `false` explicitly so it stays
  wall-clock independent. Store failures degrade to a log line, never a
  panic — the collector must survive a locked or corrupt table like every
  other DB read.
- **Wording is pure and pinned.** `summary_day_label` renders the `%b` month
  abbreviation plus the day number — "Jan 6" — (chrono's zone-independent
  English abbreviation); the toast is
  `("Daily summary", "{label}: {duration} recorded.")` via
  `format_duration_minutes` — the same humanization the dashboard uses.
- **Rollback-test surgery is part of every new migration.** Because
  `apply_migrations` reruns migrations with `version > MAX(schema_meta)`,
  the v8/v9/v10 downgrade tests must delete bookkeeping rows with
  `WHERE version >= <new>` (and drop the new table) — leaving the newest row
  in place would keep `MAX` high enough that the migration under test never
  re-runs. The stale-count sweep (schema_version, meta_rows, table-existence
  fixtures) runs with every schema change; one missed `("schema_meta", 10)`
  tuple entry in the v7 upgrade test was caught by the suite, not by grep.
- **No new dependencies** — the notification reuses the existing Tauri
  notification builder and the collector's own lock scope.

## Item 49: Custom app groups (categories and rules management UI)

The backend for categories and categorization rules shipped complete with
items 16–18 (database schema, CRUD commands, backfill), but the UI was
missing until now. This item builds the management layer on top:

- **Service layer owns the writes.** Following the settingsService precedent,
  `activityDataService.ts` exports thin wrappers (`createCategory`,
  `updateCategory`, `deleteCategory`, `createCategorizationRule`,
  `updateCategorizationRule`, `deleteCategorizationRule`,
  `backfillCategorization`) that cross IPC and let backend validation errors
  propagate as rejections. The page-level status messages live in the route,
  not the service, matching the settings page's two-step-delete pattern.
- **Placement and naming.** The route is `/categories/+page.svelte` (the
  existing `/categories/[name]` detail page already lives in that folder).
  The sidebar entry is titled "Categories" with the `shapes` icon from
  lucide, placed between Weekly and Focus to group it with the views rather
  than the settings.
- **Two-step delete confirmation.** Both category and rule deletions go
  through the same two-step pattern as settings: clicking Delete opens a
  confirmation overlay; only the overlay's Delete button triggers the
  backend call. The overlay is plain markup (no Dialog component yet) to
  avoid a new dependency — a review of this item found it lacks the dialog
  semantics (role/aria-modal/Escape) that the settings page never needed
  because its confirmation is inline; roadmap item 42 adds them.
- **The delete confirmation discloses the user-visible cascade.** A review
  of this item found the modal warned only about rules and uncategorization
  while `delete_category` (pre-existing backend, unchanged here) also
  deletes category-scoped goals and their notification claims
  (`database.rs:938-975`). The modal text now warns about goals too. The
  cascade also clears `category_projects`/`category_tags` links, but those
  tables have no UI or seed data (dormant commands only), so the modal does
  not mention them.
- **Preset color palette.** The UI offers the six seed colors from
  `database.rs:101-107` (Work blue, Meetings purple, Communication cyan,
  Learning amber, Personal green, Other gray) plus four extras (#e0245e,
  #16a34a, #f97316, #0ea5e9) for variety. The backend accepts any hex string,
  so the palette is a UI convenience, not a constraint.
- **Priority is a free-number field.** The backend orders rules by priority
  (lowest first, ties by id), so the UI lets users enter any integer. A new
  rule defaults to 100, leaving room for fine-grained ordering without
  renumbering existing rules.
- **Backfill surfaces the count.** The backfill button shows "No rows needed
  re-categorization." or "Re-categorized N row(s)." depending on the count
  returned by the backend, making the effect of a rule change visible.
- **Category detail page already shows combined time.** Criterion 4 of item
  49 ("the category detail page shows combined tracked time for its apps") was
  satisfied when the detail page shipped with item 28 — it already sums all
  sessions routed to the category and is pinned by the E2E tests in
  `detail-pages.spec.ts`. No change was needed there.
- **No new dependencies.** The page reuses the existing shadcn-style Card,
  Button, Input, Badge, and Label components plus the lucide icons already in
  the project.

## Item 40: Tray shows today's total and tracking state (M6)

- **The text generator is pure and lives in its own module.**
  `src-tauri/src/core/tray_text.rs` holds `format_duration_short` and
  `tray_tooltip`; both take plain values (total ms, paused flag, snooze
  deadline, `now_ms`) and return a `String`. No database, no wall clock, no
  tray — every wording choice (recording / paused / snoozed countdown, the
  sub-minute "less than a minute left" case, negative-total clamping, the
  expired-snooze-falls-back-to-paused case) is unit-tested with a fake
  clock, mirroring how `PauseState` itself is tested. The acceptance line
  ("generated from a tested function") is satisfied by those tests; actual
  tray rendering goes to `MANUAL_CHECKS.md`.
- **Snooze is shown as a countdown, not an absolute time.** A relative
  countdown ("Snoozed, 12m left") keeps the function free of timezone
  formatting, so the tests need no TZ fixtures. `PauseState` gained a
  `snoozed_until()` accessor (with its own test) so the tray can tell a
  snooze from a plain manual pause; an expired snooze under a still-active
  manual pause correctly falls back to "Paused".
- **The tooltip refreshes on interaction and once a minute.** Menu events
  push a fresh tooltip immediately (so pause/resume/snooze show up at
  once), and a background task re-renders it every 60 s because
  the recorded total grows while the app sits in the taskbar. The tray was
  given the id `main-tray` (`TrayIconBuilder::with_id`) so the event
  closures can fetch it back via `app.tray_by_id("main-tray")`.
- **A database failure never removes the tooltip.** A poisoned lock is
  recovered with `into_inner()` (the collector's established pattern, so a
  panic elsewhere can't pin the tooltip at "0m" forever) and a query error
  degrades the total to 0 — the tracking state is still shown, which matters
  more than the number. Refreshing on every tray *hover* event was
  deliberately dropped: each refresh runs a full dashboard aggregation, and
  menu actions plus the 60 s task already cover every state change.
- **No new dependencies.** `chrono` and `tokio` were already in use; the
  today-window anchor reuses the collector's tested
  `local_calendar_anchors` (item 34) instead of reimplementing local
  midnight.

## Item 41: Remove the duplicated calendar from the main page (M6)

- **Which calendar was "duplicated".** The main page showed `CalendarCard`
  (a month grid of per-day recorded totals, added in d410eeb) while the
  sidebar has its own `CalendarRange` — the bits-ui date-range picker
  that drives the app's date range, moved into the sidebar in 64474c4
  (the picker itself predates that commit). The roadmap
  asks to keep the sidebar's one, so `CalendarCard` is removed: its import
  and its flex-row wrapper come out of `+page.svelte`, the component file
  is deleted, and the main page now renders `DashboardStats`,
  `DonutChart` and `StatusDisplay` directly.
- **The donut card carries its own height.** The removed flex row
  (`items-stretch` + `[&>*>div]:h-full`) was what gave the donut card a
  definite height; without it the `h-full` chain resolved against an
  auto-height parent and the chart container collapsed to zero height —
  the layerchart svg only painted outside the box (`overflow-visible`),
  with the donut able to overlap the content below. Instead of
  reinstating a wrapper, `DonutChart`'s `Card.Root` now uses `h-80`
  (≈320 px, close to the old calendar column's height) and the E2E
  dashboard test pins a non-zero chart-container height. The visual
  result is in `MANUAL_CHECKS.md`.
- **The service layer stays.** `getDailyTotals`/`dailyTotals` in
  `activityDataService.ts` and the `get_daily_totals` Tauri command keep
  their unit tests and remain compiled. Nothing on the main page calls
  them any more, but the function is small, tested, and the command may be
  wanted by a future view — removing it is cleanup work (item 48-adjacent),
  not part of this item. Git preserves the deleted component's history.
- **The E2E spec was rewritten, not weakened.** The three old tests pinned
  the removed month grid (per-day totals on hover/focus, the exact
  `get_daily_totals` month window, backend-error surfacing); they died
  with the feature. The new spec pins the change itself: the main page
  renders no `button[data-day-start-ms]` and never issues
  `get_daily_totals`, and the expanded sidebar still renders the range
  calendar's `role="gridcell"`/`data-value` day cells.
- **A stale manual-check entry was removed.** `MANUAL_CHECKS.md` still
  had a "Global shortcut (item 41)" section from before the roadmap
  re-prioritization; there is no hotkey feature in the codebase (nothing
  in `Cargo.toml` or `lib.rs` registers one), so the entry described a
  feature that does not exist under the current numbering. It was deleted
  rather than left to mislead a future manual-check run. Item 41 is pure
  frontend and fully E2E-covered, so it needs no manual check.

## Item 39 follow-up: theme toggle correctness fixes (M6)

A fresh-context review of item 39's commit found one layout bug and two
claim/implementation gaps. All fixes are frontend-only; no new dependencies.

- **The title bar wrapped its own controls.** `.titlebar` is a fixed-height
  (38 px) grid with `grid-template-columns: 1fr auto`, but `TitleBar`
  renders three children (drag area, theme toggle, window controls) — the
  controls landed on an implicit second row and overflowed the header on
  every page. Fixed to `1fr auto auto`, and `tests/e2e/theme.spec.ts` now
  pins that the Close button sits inside the title bar's box.
- **System mode was unreachable after the first toggle.** mode-watcher has
  no cycle export: `toggleMode` writes only "light"/"dark", so once a user
  toggled there was no UI path back to the persisted "system" default
  (`resetMode` is never called in `src/`), while the roadmap item's title
  promises system themes. `ThemeModeToggle` now cycles light → dark →
  system via `setMode`/`userPrefersMode` (the persisted preference;
  `mode.current` is only the resolved light/dark and cannot distinguish
  system), with a sun/moon/monitor icon per preference and a dynamic
  accessible name ("Theme: Dark. Switch to System.") so the state is
  announced to assistive tech.
- **The persistence claim is now actually tested.** The old spec only
  checked that the `dark` class flipped, while ROADMAP `[x]` and
  MANUAL_CHECKS claimed persistence. The rewritten spec seeds
  `mode-watcher-mode`, walks all three modes (asserting stored value, html
  class and accessible name at each step) and reloads to prove the choice
  survives. MANUAL_CHECKS' unexecutable "set the OS theme to system (if
  supported) and toggle the app" step became concrete Windows steps.
- **The scaffolded nav-user dropdown keeps its own toggle.** `nav-user.svelte`
  (demo avatar, "Upgrade to Pro") still calls `toggleMode` from its
  "Theme: Light/Dark" item. It is template leftover for the cleanup pass,
  so it was left alone rather than half-migrated.

## Item 42: Accessibility — labels, keyboard navigation, dialog semantics (M6)

- **Nameless controls got names.** The dashboard's greet input relied on
  placeholder text alone (placeholders vanish while typing and are not
  reliably announced): it now carries `aria-label="Your name"`. The two
  dead time inputs on /settings (target/limit fields — item 47 removal
  targets) got `aria-label`s so they announce correctly until removed.
  `tests/e2e/accessibility.spec.ts` sweeps all 10 routes (the eight
  top-level pages plus the category and app detail routes) and fails on
  any visible interactive element without an accessible name (resolved
  from aria-label, aria-labelledby, `label[for]`, a wrapping label, or
  text content).
- **The delete dialog is a labelled modal.** The categories page's
  confirmation overlay gained `role="dialog"`, `aria-modal="true"`, and
  `aria-labelledby`/`aria-describedby` pointing at its title and cascade
  description. Escape cancels (ignored while a delete is in flight),
  focus moves to Cancel when the dialog opens, and focus returns to the
  triggering button when it closes. WebKit (macOS WKWebView, Linux
  webkit2gtk) does not focus buttons on mouse click, so there the
  trigger is not remembered (`<body>` is excluded from the capture) and
  closing falls back to the "New Category" button; Chromium and Firefox
  get exact focus return.
- **Focus fallback when the trigger unmounts.** Confirming a delete
  removes the row whose button opened the dialog, so focus cannot return
  to it; it falls back to the "New Category" button (marked
  `data-focus-fallback`) instead of dropping to `<body>`. The E2E suite
  pins both paths (Escape → trigger focused; confirm → fallback focused).
  A rejected delete keeps the dialog open and pulls focus back to Cancel
  (disabling the focused Delete button drops it to `<body>`); a pinned
  E2E test covers that path too.
- **The dialog traps Tab.** The overlay is the last element in the DOM
  and the background is not inert, so native Tab would walk out of the
  dialog into the page behind. `handleGlobalKeydown` wraps Tab between
  the dialog's first and last focusable control (Delete ↔ Cancel with
  the current two buttons; a third control would simply join the cycle)
  and pulls focus back in if it lands outside — e.g. on `<body>` after
  the Delete button is disabled. Pinned in both directions by the E2E
  suite.
- **Every route exposes exactly one `<main>` landmark.** /focus was the
  one page without one; its root element is now `<main>` like the rest.
  The sweep's ready-waits are scoped to `main` so they cannot be
  satisfied by sidebar text with the same wording. Diagnosing that fix
  also surfaced a second, pre-existing violation: the vendored
  `Sidebar.Inset` rendered `<main>` around every route's own `<main>`,
  so every page had nested `<main>` elements — invalid per the HTML
  spec. Inset now renders a `<div>`; its class list forces the same
  flex layout, no caller binds its ref, and no CSS selector targets
  `main`, so the change is visually inert.
- **The slider wrapper exposes `thumbLabel`.** The settings sweep
  caught a real defect: the Idle Timeout slider's thumb
  (`role="slider"`, made focusable by bits-ui) had no accessible name.
  The name could not be fixed at the call site by spreading an
  `aria-label` onto `<Slider>` — the wrapper forwards `restProps` to
  `Slider.Root`, but the role-bearing element is each Thumb, and
  bits-ui's `SliderThumbLabel` is visual-only with no ARIA wiring.
  The wrapper therefore accepts a `thumbLabel` prop and puts it as
  `aria-label` on every Thumb.
- **Contrast is a manual audit.** Contrast depends on rendered colours
  per theme and OS setting; the automated suite covers names and
  reachability only. Concrete steps — including the WCAG AA thresholds,
  the muted-text token as the likely weak spot, and a high-contrast-theme
  pass — are in MANUAL_CHECKS.md. No contrast claim is made here.

## Item 43: Empty, loading and error states on every page (M6)

An audit of all ten routes found every applicable state already
defined; the work was pinning the gaps in tests, giving /settings a
visible failure state of its own, and fixing two defects the audit
exposed (a doubled error prefix and a silent autostart write).

- **The state matrix.** Every data route renders a loading state
  (`Loading…`/`Loading sessions…`/`Loading trends…`/`Loading week…`/
  `Loading categories...`), an empty state (per-route wording such as
  "No activity recorded today.", "No categories yet.", "No matches
  for …"), and an error state fed by the shared service stores
  (`dashboardError`, `error` for the donut, `timelineError`,
  `trendsError`, `weeklyError`, `categoriesError`,
  `categorizationRulesError`, `categoryDetailError`, `appDetailError`,
  `searchError`, `currentActivityError`), which hold `String(err)` of
  the failing `invoke` rejection. `calendarError` also exists but is
  dead code — the dashboard calendar was removed in c275d18 and no
  component renders the store (unit tests still pin its service-side
  behaviour); removing it belongs to item 47. Routes without async data
  on load define what applies: /focus is an in-memory timer (initial
  "Start a session…" state, `currentActivityError` surfaced during a
  run), /settings is a form (see below), and the dashboard's Activity
  Status card is event-driven ("Waiting for status updates…" until the
  first `status-update` event).
- **Error text is the backend's raw string, rendered bare.** Every
  command returns `Result<T, String>` (e.g. "Error loading categories:
  …") and Tauri rejects the JS promise with that payload as-is, so the
  stores hold the message verbatim — context included, no "Error: "
  prefix. Eleven render sites display the store verbatim; /focus is the
  one site that deliberately adds its own context ("Could not check the
  current app: …") because a bare store string reads oddly mid-run.
- **The `/categories` error branches doubled the prefix.** The two
  error paragraphs there added their own literal `Error: ` in front of
  the store, which in production would have rendered "Error: Error
  loading categories: …". (In the E2E suite the doubling had been
  masked by the mocks themselves: `{ __throws }` used to reject with
  `new Error(msg)`, whose `String()` carries an "Error: " prefix. The
  mocks now reject with the bare string, matching production, and the
  tests assert the exact text — `toHaveText("list exploded")` — so the
  doubling cannot return.)
- **/settings failures are now visible.** Every async path there —
  load, autostart-status read, save, autostart write — used to fail
  silently into `console.error`; a failed load left the placeholder
  defaults indistinguishable from the real document. The page now keeps
  one `settingsError` banner (`role="alert"`) tagged with the failing
  domain ("settings" vs "autostart"); it is a single slot, so when both
  halves fail the latest failure is the one shown, and clearing is
  domain-scoped so a success in one half never erases the other half's
  error. A "Try again" button re-runs both loads. The save rollback and the autostart rollback contracts
  are unchanged. One latent bug fixed along the way: when the autostart
  status read failed, the write effect treated the placeholder `false`
  as "differs from the known state" and would fire
  `set_autostart(false)` on mount — an unwanted write; the failed read
  now sets the placeholder as the sync baseline, so nothing is written
  until the user actually toggles (and a failed toggle then rolls back
  to what the user saw).
- **Loading *appearance* is not directly asserted.** A mocked IPC
  round-trip can resolve before the first paint, so asserting the
  loading text is visible would be flaky by construction. The suite
  instead pins the resolved contract: data/empty/error state visible
  and the loading marker gone (`toHaveCount(0)`), which still fails if
  the loading branch ever stops clearing or the final state regresses.
- **Gaps the audit found and closed.** Three defined error branches had
  no failing-IPC test: the dashboard donut's own path (fresh
  `get_grouped_data` failure, distinct from the stats-tile failure),
  the /categories category-list and rules-list branches (one test
  fails both loads at once), and the category-detail page's
  `get_categories` branch (asserting the session query is never sent
  when the name can never resolve). The timeline's second empty state
  ("No sessions match the current filters.", reachable when the idle
  toggle hides every loaded session) gained a test as well. Everything
  else — empty states for all routes, failing-IPC tests for
  timeline/trends/weekly/search/focus/detail-pages/settings — was
  already pinned by the per-route specs, which together satisfy the
  "E2E per route with mocked empty and failing responses" acceptance
  criterion.

## Item 44: Performance test on a large database (M6)

- **What is automated and what is not.** Query speed on a large database
  is now guarded by two `cargo test` cases sharing one 150k-row "year
  scale" fixture (5-second samples every 210 s across ~365 days, 50
  apps, seeded by a single bulk `INSERT … SELECT … FROM generate_series`
  — row-by-row inserts through `insert_entries` would measure the
  collector's write path instead of the read queries, and the seed
  carries explicit ids to keep the post-v6 invariant that every live row
  has one): `year_scale_aggregation_stays_fast` (full-year grouping) and
  the new `page_queries_on_a_large_database_stay_fast`, which times the
  remaining page queries — dashboard summary (full year), timeline (1
  day), trends (30 days), weekly report (7 days), search (LIMIT 500)
  and one app's sessions (30 days). Idle CPU, memory behaviour and UI
  responsiveness of the real process cannot be measured from tests —
  and launching the real app would open the real activity database,
  which the project rules forbid during testing — so those stay manual
  steps in MANUAL_CHECKS.md, and nothing there is claimed to work until
  checked.
- **Budgets are regression guards, not benchmarks.** Measured run times
  are ~11–151 ms per query depending on the machine (dev machine:
  dashboard summary ~151 ms, weekly ~140 ms, search ~66 ms, trends ~36
  ms, timeline ~27 ms, app sessions ~17 ms; a review run on another
  machine saw 11–96 ms); the budgets are 2 s — 5 s for the dashboard
  summary,
  which runs four scans — at least an order of magnitude of headroom,
  so only a pathological plan (a missed index, an accidental O(n²)
  rewrite) can cross them and slow machines never flake. Alongside the
  budgets, exact result counts pin the fixture's arithmetic (411
  samples per day, 9,257 tracked rows per 30 days, the search LIMIT of
  500, 247 "App7" starts per 30 days), so a query that silently stops
  matching rows fails even while staying fast.

## Item 45: Icon cache storage and non-Windows extraction (M6)

- **The cache moved from the exe directory to per-platform app-data.**
  The old location (`<exe dir>/assets`) fails on installed builds whose
  exe directory is read-only, and the old code turned that failure into
  a panic (`.expect("Failed to create assets directory")`) that took the
  whole `get_icons` command down. New resolution order: an
  `ACTIVITY_ASSETS_DIR` override (trim, non-empty — the same contract as
  `ACTIVITY_DB_PATH`) → platform app-data (`%LOCALAPPDATA%`,
  `~/Library/Application Support`, `$XDG_DATA_HOME`/`~/.local/share`,
  each under `activity-tracker/icons`) → an exe-dir fallback when app-data
  cannot be resolved at all. `extract_app_icon` now returns
  `Option<PathBuf>` and never panics for icon-resolution reasons (a
  poisoned DB lock still propagates, as everywhere else in the
  codebase): an unusable directory or a failed extraction degrades to
  "no icon for this app" (warn, no DB write, no stray file), and
  `get_icons_path` filters those entries out.
- **A cache hit is served before the cache directory is touched.** The
  lookup was reordered so existing icons keep working even when the
  directory cannot be created — the old order panicked even on a pure
  cache hit. A test pins this (override pointed at a regular file).
- **Extraction beyond Windows is best-effort, cfg-gated, and never
  guessed at.** macOS: walk up to the `.app` bundle, take the first
  `.icns` in `Contents/Resources`, convert with `sips`. Linux: match
  `.desktop` entries' `Exec=` against the executable's stem, then search
  icon-theme directories for `<name>.png` (lowercase tried as well; SVG
  is skipped because copying an `.svg` into a `.png` cache file would be
  a lie). A bare executable outside a bundle has no icon resource
  reachable on macOS without launching the app, and both platforms fail
  gracefully. The `get_icons` command is still dormant (no frontend
  callers — session cards use lucide), so nothing user-visible changes;
  the macOS/Linux code does not compile or run on this Windows machine
  and is only claimed after each platform's own `cargo test` run
  (MANUAL_CHECKS.md carries the steps).
- **Tests (temp DB, no real app launch).** Five new tests in
  `core/icons.rs`: the override/default contract (via the pure resolver,
  no env mutation), graceful directory errors, the cache hit with an
  unusable directory, extraction failure leaving no DB entry and no
  stray files, and the full Windows chain on a shipped binary (real
  PowerShell extraction → PNG magic bytes → DB upsert → second call
  served from cache). macOS and Linux each have a cfg-gated end-to-end
  test that runs on those platforms (Finder.app + `sips`; an injected
  desktop-entry/theme fixture tree).

## Item 48: Migration cleanup — the 972ed6a path audited, chain kept (M6)

- **Audit: nothing dead to remove.** All eleven `migrate_vN` functions
  are referenced from `MIGRATIONS`, and `read_schema_version`'s legacy
  branch (no `schema_meta` → version 0), the `version > current` guard
  and the newer-schema warnings in `open`/`restore_from` are all
  load-bearing (clippy `--all-targets -D warnings` stays clean). The
  default database file and location are unchanged since commit
  972ed6a832eaf3f1c3bef85abcfc8a3f63b3af6b — `<exe dir>/activity_records.duckdb`,
  the same path that commit's `initialize_database` used — so the one
  legacy database the roadmap requires upgrading already opens through
  the current chain.
- **The legacy upgrade test is now a faithful 972ed6a reproduction.**
  Its fixture used to omit the `idx_start_time` index that the commit's
  DDL created; it now mirrors that DDL — the old `IF NOT EXISTS` clauses
  are no-ops because the fixture starts from a fresh file — and pins the
  commit hash, and a new assertion pins that migrate_v1's
  `CREATE INDEX IF NOT EXISTS` neither fails on nor duplicates the
  pre-existing index. The test's version walkthrough comment had gone
  stale at v10; it now names v11 too.
- **The chain is deliberately not squashed.** Collapsing v2–v11 into one
  migration would force rewriting or deleting the nine per-version
  upgrade tests (`v1_database_is_upgraded_...` through
  `v10_database_is_upgraded_...` — nine tests covering ten steps, since
  v2 has no standalone test and its behavior is pinned inside the v1
  test) plus the two bookkeeping-retry tests —
  they exist precisely to pin each step's idempotency discipline
  (roadmap item 1), and deleting or weakening tests to fit a new design
  is against the house rules. Squashing also buys no runtime benefit:
  the version guard already makes every completed step free, and a
  database left at an intermediate version by a dev build keeps working
  under the retained chain — a squash would strand it above the new
  current version, where the merged migration never runs. The 11-step
  chain is the honest history of the schema; the only path the roadmap
  requires — 972ed6a → current — is tested end to end.

## Item 46: Installer build, version pinning and changelog (M6)

- **npm packages pinned to the Rust crate versions.** `npx tauri build`
  refuses to bundle when `@tauri-apps/*` npm packages and their crates sit
  on different minor versions. The crates had been built and tested at
  tauri 2.10.2 / tauri-plugin-dialog 2.7.3, while the floating `^2` ranges
  in `package.json` had drifted to api 2.13.0 / plugin-dialog 2.9.0 — so
  the installers that were in `src-tauri/target/release/bundle/` (dated
  2026-05-30) could no longer be reproduced: the first fresh
  `npx tauri build` failed on exactly this version mismatch. Rather than
  bump the crates (full recompile plus re-test of the whole Rust stack for
  a packaging concern), npm was aligned downward: `@tauri-apps/api` →
  `2.10.1` and `@tauri-apps/plugin-dialog` → `2.7.3`, both exact-pinned so
  they can no longer silently drift again. The remaining `@tauri-apps/*`
  packages (`plugin-autostart ^2.5.1`, `plugin-opener ^2`, `cli ^2`) still
  float; they currently resolve benignly, but the same drift class could
  recur through them. The frontend only uses stable APIs (`invoke`,
  `listen`, `getCurrentWindow`, `save`, mocks); svelte-check, tsc and the
  147 unit tests were re-run green after the pin.
- **A nested second copy of `@tauri-apps/api` under plugin-dialog.**
  `plugin-dialog@2.7.3` declares `@tauri-apps/api ^2.11.0`, which the root
  pin 2.10.1 does not satisfy, so npm installed 2.13.0 nested under
  `node_modules/@tauri-apps/plugin-dialog/`. Left as-is: the api package
  is a thin wrapper over `window.__TAURI_INTERNALS__` (no duplicated
  runtime state), the CLI's version-consistency check looks at the top
  level and passed, and all gates were green. The bundle ships two copies
  of the wrapper; a future CLI that scans nested copies would surface this
  again.
- **Installer build.** `npx tauri build` succeeded on 2026-12-16: the
  release build took 2m43s (the cached `libduckdb-sys` artifacts
  revalidated without a C++ recompile), producing the NSIS (9.7 MB) and
  MSI (22.2 MB) bundles under `src-tauri/target/release/bundle/`. Building
  is not running: the installers remain unclaimed until
  `MANUAL_CHECKS.md` → "Installer runs (item 46)" has been performed by a
  human.
- **CHANGELOG.md created** (Keep a Changelog 1.1.0). Honest framing: the
  project is unreleased; features are grouped by ROADMAP milestone, not by
  release date, and nothing that requires a manual check is claimed.

## Item 47: Dead controls removed — settings audit, sidebar demo data, scaffold routes (M6)

- **Settings audit result.** Every control on `/settings` is wired to
  persisted state: Active Window Tracking, Audio/Fullscreen, Record Window
  Titles, the Idle Timeout slider, Excluded Apps add/remove, Excluded Title
  Patterns add/remove, Export CSV/JSON, Data retention, Delete Everything,
  Delete Date Range, Delete by App, Confirm/Cancel Delete, the "Try again"
  error banner, and Launch on Startup (direct `set_autostart` IPC). The one
  exception was the template's "Daily Goals & Limits" card: two static
  inputs (`value="06:00"`, `value="02:00"`, no binding) and a "Create New
  Goal" button with no handler. It was deleted rather than wired — the
  acceptance allows either, and building a goals UI is not this item's
  scope. The backend goals API (items 32–34) stays; its acceptance was
  always temp-DB/unit tests, never a settings-page card. Goals have no
  management UI anywhere in the app — they surface through native
  notifications (item 34), and the Focus page (item 36) is the Pomodoro
  timer. No test referenced the fake card controls.
- **Sidebar demo data removed.** `app-sidebar.svelte` still carried the
  shadcn template's fake `data.user` (m@example.com) and `data.teams` (Acme
  Inc / Acme Corp. / Evil Corp.), feeding `NavUser` (footer menu with dead
  Upgrade/Account/Billing/Notifications/Log out items) and `TeamSwitcher`
  (fake "Add team"). Both components were deleted; the header is now a
  collapse-aware brand header (Activity icon + "Activity Tracker", same
  name as the title bar). The only functional piece NavUser offered — the
  theme toggle — already exists as the always-visible `ThemeModeToggle` in
  the title bar, so nothing was lost (`theme.spec.ts` locates the theme
  control by its "Theme: " name, which was already unique).
- **Scaffold routes deleted.** `src/routes/second`, `src/routes/sidebar-07`
  and the empty `src/routes/blank` directory were template leftovers,
  referenced nowhere in `src/` or the tests (accessibility.spec.ts walks a
  hardcoded list of real routes).
- **Dead calendar stores removed.** `dailyTotals`, `calendarLoading`,
  `calendarError`, `monthWindowMs` and `refreshCalendar` in
  `activityDataService.ts` were item-41 remnants: the main-page calendar
  they fed was removed in item 41 (pinned by `calendar.spec.ts`), and these
  exports had zero callers. Their unit tests went with them. The `DailyTotal`
  type stays — `WeeklyReport.days` is typed with it.
- **`get_daily_totals` kept, frontend-dead.** With the calendar stores
  gone, no frontend code calls the `get_daily_totals` command anymore
  (`calendar.spec.ts` actively pins the main page away from it). The
  command, its DB method and its tests stay deliberately: the method has
  a production consumer in the collector (`core/collector.rs`), and
  removing a registered command plus its test coverage is outside item
  47's scope. The `get_daily_totals: []` keys in the E2E fixtures are
  likewise inert and kept so the mock answers any command a page might
  still issue.
- **MANUAL_CHECKS.md onboarding section removed.** The "First-run onboarding
  (item 38)" steps described a feature that was dropped from the ROADMAP and
  never built — stale guidance for a manual check nobody could perform (it
  also caused the CHANGELOG overclaim fixed in item 46).
- **E2E added.** `settings.spec.ts`: an idle-slider round-trip (600 s →
  ArrowRight → `set_settings` with 660 s, badge 10 min → 11 min) — the one
  wired control that had no coverage — plus a dead-controls-absent pin
  (positive control: the Settings heading renders). `dashboard.spec.ts`: a
  sidebar demo-data-absent pin with a real nav link ("Timeline") as the
  positive control.
