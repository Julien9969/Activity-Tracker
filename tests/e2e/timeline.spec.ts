import { expect, test, type Page } from "@playwright/test";
import { mockTauriIPC } from "./helpers";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

/** Local midnight of the test day, so fixture times are wall-clock stable. */
function todayMidnight(): number {
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/**
 * Formats `ms` the same way the page does — computed in the browser so the
 * locale, time zone and hour cycle are guaranteed identical to the render.
 */
async function browserTime(page: Page, ms: number): Promise<string> {
  return page.evaluate(
    (ms: number) =>
      new Date(ms).toLocaleTimeString(undefined, {
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      }),
    ms
  );
}

/** All recorded `get_timeline_sessions` calls, in order. */
async function timelineCalls(page: Page): Promise<Array<{ cmd: string; args: unknown }>> {
  return page.evaluate(() => {
    const w = window as unknown as {
      __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
    };
    return (w.__E2E_CALLS__ ?? []).filter((c) => c.cmd === "get_timeline_sessions");
  });
}

function session(
  id: number,
  startMs: number,
  durationMs: number,
  appName: string,
  title: string,
  isIdle: boolean,
  category: string
) {
  return { id, startMs, endMs: startMs + durationMs, appName, title, isIdle, category };
}

/**
 * The session card button for `appName`. The app name is also rendered as an
 * <option> in #app-filter, so a plain getByText would hit a strict-mode
 * violation; the card button's accessible name starts with the app name.
 */
function appCard(page: Page, appName: string) {
  return page.getByRole("button", { name: new RegExp(`^${appName} `) });
}

// Three sessions with unique apps, titles, durations and categories —
// duplicate visible strings would break strict-mode locators.
function fixtureSessions(base: number) {
  return [
    session(1, base + 9 * HOUR, 90 * MINUTE, "Code", "main.rs refactor", false, "Focus"),
    session(2, base + 11 * HOUR, 25 * MINUTE, "Firefox", "docs page", false, "Uncategorized"),
    session(3, base + 14 * HOUR, 50 * MINUTE, "Chat", "notifications", true, "Work"),
  ];
}

test("timeline renders recorded sessions and drops the fake demo data", async ({ page }) => {
  const base = todayMidnight();
  const sessions = fixtureSessions(base);
  await mockTauriIPC(page, { get_timeline_sessions: sessions });

  await page.goto("/timeline");

  // The loading state must be gone once data arrives.
  await expect(page.getByText("Loading sessions…")).toHaveCount(0);
  await expect(page.getByText("3 sessions")).toBeVisible();

  // Apps, window titles and durations come from the backend rows.
  for (const s of sessions) {
    await expect(appCard(page, s.appName)).toBeVisible();
    await expect(page.getByText(s.title, { exact: true })).toBeVisible();
  }
  await expect(page.getByText("1h 30m", { exact: true })).toBeVisible();
  await expect(page.getByText("25m", { exact: true })).toBeVisible();
  await expect(page.getByText("50m", { exact: true })).toBeVisible();

  // Categories are the joined names from the query. Scoped to <main>: the
  // sidebar nav also renders a "Focus" link (focus page, item 36), and a
  // page-wide locator would hit both in strict mode.
  await expect(page.locator("main").getByText("Focus", { exact: true })).toBeVisible();
  await expect(page.getByText("Uncategorized", { exact: true })).toBeVisible();
  await expect(page.getByText("Work", { exact: true })).toBeVisible();

  // Start times in the time column, formatted in the browser's locale.
  for (const s of sessions) {
    await expect(page.getByText(await browserTime(page, s.startMs), { exact: true })).toBeVisible();
  }

  // None of the old hardcoded demo entries may survive. "project-alpha.ts"
  // is matched without `exact` on purpose: the old page rendered it as part
  // of "project-alpha.ts - Editing", so an exact match could never have
  // failed against the fake-data page this test replaces.
  for (const fake of ["Visual Studio Code", "Google Chrome", "Discord", "Idle Time"]) {
    await expect(page.getByText(fake, { exact: true })).toHaveCount(0);
  }
  await expect(page.getByText("project-alpha.ts")).toHaveCount(0);
});

test("zoom scales the rows and the badge tracks the level", async ({ page }) => {
  const base = todayMidnight();
  // One 180-minute session: 180 min × 0.75 px/min × zoom/100. Long enough
  // that the scaled height exceeds the 88px row floor at every zoom tested,
  // so the attribute shows the zoom-scaled value rather than the floor.
  await mockTauriIPC(page, {
    get_timeline_sessions: [session(1, base + 9 * HOUR, 180 * MINUTE, "Code", "main.rs refactor", false, "Focus")],
  });

  await page.goto("/timeline");

  const row = page.locator("[style*='min-height']").first();
  const zoomIn = page.getByRole("button", { name: "Zoom in" });
  const zoomOut = page.getByRole("button", { name: "Zoom out" });

  await expect(page.getByText("100%")).toBeVisible();
  await expect(zoomOut).toBeDisabled();
  // 180 × 0.75 = 135px at 100%.
  await expect(row).toHaveAttribute("style", /135px/);

  await zoomIn.click();
  await expect(page.getByText("125%")).toBeVisible();
  // 135 × 1.25 = 168.75px: the row grows with zoom.
  await expect(row).toHaveAttribute("style", /168\.75px/);
  await expect(zoomOut).toBeEnabled();

  // Clamp at 300%: zoom-in disables and the level badge stops there.
  for (let i = 0; i < 7; i++) await zoomIn.click();
  await expect(page.getByText("300%")).toBeVisible();
  await expect(zoomIn).toBeDisabled();

  await zoomOut.click();
  await expect(page.getByText("275%")).toBeVisible();
  await expect(zoomIn).toBeEnabled();
});

test("app filter and idle toggle narrow the list", async ({ page }) => {
  const base = todayMidnight();
  await mockTauriIPC(page, { get_timeline_sessions: fixtureSessions(base) });

  await page.goto("/timeline");
  await expect(page.getByText("3 sessions")).toBeVisible();

  // App filter: only the selected app's rows remain.
  await page.selectOption("#app-filter", "Firefox");
  await expect(appCard(page, "Firefox")).toBeVisible();
  await expect(appCard(page, "Code")).toHaveCount(0);
  await expect(appCard(page, "Chat")).toHaveCount(0);
  await expect(page.getByText("1 sessions")).toBeVisible();

  await page.selectOption("#app-filter", "all");
  await expect(page.getByText("3 sessions")).toBeVisible();

  // Idle toggle: off hides the idle row, on brings it back.
  const idleButton = page.getByRole("button", { name: "Idle" });
  await expect(idleButton).toHaveAttribute("aria-pressed", "true");
  await idleButton.click();
  await expect(idleButton).toHaveAttribute("aria-pressed", "false");
  await expect(appCard(page, "Chat")).toHaveCount(0);
  await expect(appCard(page, "Code")).toBeVisible();
  await expect(page.getByText("2 sessions")).toBeVisible();

  await idleButton.click();
  await expect(idleButton).toHaveAttribute("aria-pressed", "true");
  await expect(appCard(page, "Chat")).toBeVisible();
  await expect(page.getByText("3 sessions")).toBeVisible();
});

test("clicking a session expands its details and collapses on second click", async ({ page }) => {
  const base = todayMidnight();
  const only = session(1, base + 9 * HOUR, 90 * MINUTE, "Code", "main.rs refactor", false, "Focus");
  await mockTauriIPC(page, { get_timeline_sessions: [only] });

  await page.goto("/timeline");

  // The details panel is a <dl> that only exists while expanded.
  await expect(page.locator("dl")).toHaveCount(0);

  await page.getByText("main.rs refactor").first().click();

  // The details panel shows exact times, duration, category and full title.
  const details = page.locator("dl");
  await expect(details).toBeVisible();
  await expect(details.getByText("Start")).toBeVisible();
  await expect(details.getByText("End")).toBeVisible();
  await expect(details.getByText("Duration")).toBeVisible();
  await expect(details.getByText("Category")).toBeVisible();
  await expect(details.getByText("Title")).toBeVisible();
  const endTime = await browserTime(page, only.endMs);
  await expect(page.getByText(endTime, { exact: true })).toBeVisible();
  // Duration and title now render twice: card badge/detail plus details row.
  // The category count is scoped to <main> because the sidebar nav item
  // also renders the text "Focus" — outside the page content it stays 1.
  await expect(page.getByText("1h 30m", { exact: true })).toHaveCount(2);
  await expect(page.getByText("main.rs refactor", { exact: true })).toHaveCount(2);
  await expect(page.locator("main").getByText("Focus", { exact: true })).toHaveCount(2);

  // Second click collapses: the panel rows are gone, the session card stays.
  await page.getByText("main.rs refactor").first().click();
  await expect(page.locator("dl")).toHaveCount(0);
  await expect(page.getByText(endTime, { exact: true })).toHaveCount(0);
  await expect(appCard(page, "Code")).toBeVisible();
});

test("an empty day shows the no-activity message", async ({ page }) => {
  await mockTauriIPC(page, { get_timeline_sessions: [] });

  await page.goto("/timeline");

  await expect(page.getByText("Loading sessions…")).toHaveCount(0);
  await expect(page.getByText("No activity recorded for the selected day.")).toBeVisible();
  await expect(page.getByText("0 sessions")).toBeVisible();
});

test("filtering away every loaded session shows the filter empty state", async ({
  page,
}) => {
  const base = todayMidnight();
  // Both sessions are idle: with the Idle toggle on everything shows, and
  // turning it off hides every row. That is the second empty state —
  // sessions exist in the store but the filters exclude them all — and it
  // must not be confused with "nothing recorded".
  await mockTauriIPC(page, {
    get_timeline_sessions: [
      session(1, base + 9 * HOUR, 60 * MINUTE, "Code", "refactor", true, "Focus"),
      session(2, base + 11 * HOUR, 30 * MINUTE, "Firefox", "docs", true, "Uncategorized"),
    ],
  });

  await page.goto("/timeline");
  await expect(page.getByText("2 sessions")).toBeVisible();

  await page.getByRole("button", { name: "Idle" }).click();

  await expect(
    page.getByText("No sessions match the current filters.")
  ).toBeVisible();
  await expect(
    page.getByText("No activity recorded for the selected day.")
  ).toHaveCount(0);
  await expect(page.getByText("0 sessions")).toBeVisible();
});

test("timeline surfaces backend failures", async ({ page }) => {
  await mockTauriIPC(page, {
    get_timeline_sessions: { __throws: "timeline exploded" },
  });

  await page.goto("/timeline");

  // The store holds the command's raw rejection string (Tauri rejects with
  // the `Err(String)` payload as-is) and the branch renders it bare.
  await expect(page.getByText("timeline exploded")).toBeVisible();
  await expect(page.getByText("Loading sessions…")).toHaveCount(0);
  await expect(page.getByText("No activity recorded for the selected day.")).toHaveCount(0);
});

test("the day picker reloads the timeline for the new day", async ({ page }) => {
  await mockTauriIPC(page, {
    get_grouped_data: [],
    get_timeline_sessions: [],
  });

  await page.goto("/timeline");
  await expect(page.getByText("No activity recorded for the selected day.")).toBeVisible();

  const tomorrow = new Date();
  tomorrow.setHours(0, 0, 0, 0);
  tomorrow.setDate(tomorrow.getDate() + 1);
  const dayAfter = new Date(tomorrow);
  dayAfter.setDate(dayAfter.getDate() + 1);

  await page.getByRole("button", { name: "Next day" }).click();

  // The second query covers the new local day: midnight → next midnight.
  await expect
    .poll(async () => (await timelineCalls(page)).length)
    .toBeGreaterThanOrEqual(2);
  const calls = await timelineCalls(page);
  const last = calls[calls.length - 1].args as { startTime: number; endTime: number };
  expect(last.startTime).toBe(tomorrow.getTime());
  expect(last.endTime).toBe(dayAfter.getTime());
});