import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { mockTauriIPC, updateScenario } from "./helpers";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

/**
 * The trailing-30-calendar-days window ending today, midnight-aligned —
 * computed in Node with the same local Date logic as the app (identical
 * to trends.spec.ts): Playwright runs without a `timezoneId`, so the
 * browser uses the machine's timezone and both compute identical
 * midnights.
 */
function trendsWindow(): { startTime: number; endTime: number } {
  const now = new Date();
  const year = now.getFullYear();
  const month = now.getMonth();
  const day = now.getDate();
  return {
    startTime: new Date(year, month, day - 29).getTime(),
    endTime: new Date(year, month, day + 1).getTime(),
  };
}

/** Local wall-clock time `days` away from today, TZ-stable like `at()`. */
function at(daysFromToday: number, hour: number, minute = 0): number {
  const d = new Date();
  d.setDate(d.getDate() + daysFromToday);
  d.setHours(hour, minute, 0, 0);
  return d.getTime();
}

/** Local midnight `daysFromToday` days from today — for bar selectors. */
function midnight(daysFromToday: number): number {
  const d = new Date();
  d.setDate(d.getDate() + daysFromToday);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

type TrendSession = {
  appName: string;
  title: string;
  startMs: number;
  durationMs: number;
};

function session(
  appName: string,
  title: string,
  startMs: number,
  durationMs: number
): TrendSession {
  return { appName, title, startMs, durationMs };
}

async function findCall(
  page: Page,
  cmd: string
): Promise<{ cmd: string; args: unknown } | null> {
  return page.evaluate((cmd: string) => {
    const w = window as unknown as {
      __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
    };
    return (w.__E2E_CALLS__ ?? []).find((c) => c.cmd === cmd) ?? null;
  }, cmd);
}

// Three tracked Code sessions: two today (2h + 45m) and one yesterday
// (30m). Total 3h 15m over 2 active days; top titles main.rs 2h,
// tests 45m, cargo 30m.
const APP_FIXTURE: TrendSession[] = [
  session("Code", "main.rs", at(0, 9), 2 * HOUR),
  session("Code", "tests", at(0, 11, 30), 45 * MINUTE),
  session("Code", "cargo", at(-1, 14), 30 * MINUTE),
];

// Two tracked sessions in category "Work": Code today (2h), Firefox
// yesterday (1h). Total 3h over 2 active days.
const CATEGORY_FIXTURE: TrendSession[] = [
  session("Code", "main.rs", at(0, 9), 2 * HOUR),
  session("Firefox", "docs", at(-1, 10), 1 * HOUR),
];

const WORK_CATEGORY = {
  id: 7,
  name: "Work",
  color: "#3b82f6",
  productivityLevel: "productive",
};

const OTHER_CATEGORY = {
  id: 8,
  name: "Personal",
  color: "#22c55e",
  productivityLevel: "neutral",
};

test("the app detail page renders per-day bars, stat tiles and top titles", async ({
  page,
}) => {
  await mockTauriIPC(page, { get_app_sessions: APP_FIXTURE });

  await page.goto("/apps/Code");

  // The route param becomes the page title.
  await expect(page.locator("h1[data-app-name]")).toHaveText("Code");
  await expect(page.locator("h1[data-app-name]")).toHaveAttribute(
    "data-app-name",
    "Code"
  );

  // 30 day bars, one per day of the window.
  await expect(page.locator("button[data-day-start]")).toHaveCount(30);

  // Stat tiles: total, session count, active days.
  await expect(page.locator("[data-total-ms]")).toHaveText("3h 15m");
  await expect(page.locator("[data-session-count]")).toHaveText("3");
  await expect(page.locator("[data-active-days]")).toHaveText("2");

  // Top window titles, biggest first.
  const titles = page.locator("[data-top-title]");
  await expect(titles).toHaveCount(3);
  await expect(titles.nth(0)).toHaveAttribute("data-top-title", "main.rs");
  await expect(titles.nth(0)).toContainText("2h");
  await expect(titles.nth(2)).toHaveAttribute("data-top-title", "cargo");
  await expect(titles.nth(2)).toContainText("30m");

  // Tooltips: today's bar carries both of today's sessions (2h + 45m),
  // yesterday's carries the third, and a day without activity says so.
  // The date part of the label is locale-dependent, so only the duration
  // is asserted.
  await page.locator(`button[data-day-start="${midnight(0)}"]`).hover();
  await expect(page.getByRole("tooltip")).toContainText("2h 45m");

  await page.mouse.move(0, 0);
  await page.locator(`button[data-day-start="${midnight(-1)}"]`).hover();
  await expect(page.getByRole("tooltip")).toContainText("30m");

  await page.mouse.move(0, 0);
  await page.locator(`button[data-day-start="${midnight(-2)}"]`).hover();
  await expect(page.getByRole("tooltip")).toContainText("no time");
});

test("the app detail page requests the exact app and window", async ({ page }) => {
  await mockTauriIPC(page, { get_app_sessions: APP_FIXTURE });

  await page.goto("/apps/Code");
  await expect(page.locator("button[data-day-start]")).toHaveCount(30);

  // The backend receives the app name and the client-computed trailing
  // 30-day window — no timezone, no calendar boundaries server-side.
  expect(await findCall(page, "get_app_sessions")).toEqual({
    cmd: "get_app_sessions",
    args: { appName: "Code", ...trendsWindow() },
  });
});

test("the app detail page decodes percent-encoded route params", async ({
  page,
}) => {
  // "Code & Co" encoded the way the dashboard links encode it.
  await mockTauriIPC(page, { get_app_sessions: [] });

  await page.goto("/apps/Code%20%26%20Co");

  await expect(page.locator("h1[data-app-name]")).toHaveAttribute(
    "data-app-name",
    "Code & Co"
  );
  expect(await findCall(page, "get_app_sessions")).toEqual({
    cmd: "get_app_sessions",
    args: { appName: "Code & Co", ...trendsWindow() },
  });
});

test("the app detail page shows the empty state when nothing was recorded", async ({
  page,
}) => {
  await mockTauriIPC(page, { get_app_sessions: [] });

  await page.goto("/apps/Code");

  await expect(
    page.getByText("No tracked activity for this app in the last 30 days.")
  ).toBeVisible();
  await expect(page.locator("button[data-day-start]")).toHaveCount(0);
});

test("the app detail page surfaces backend failures", async ({ page }) => {
  await mockTauriIPC(page, {
    get_app_sessions: { __throws: "app detail exploded" },
  });

  await page.goto("/apps/Code");

  // The store holds the command's raw rejection string (Tauri rejects with
  // the `Err(String)` payload as-is) and the branch renders it bare.
  await expect(page.getByText("app detail exploded")).toBeVisible();
  await expect(
    page.getByText("No tracked activity for this app in the last 30 days.")
  ).toHaveCount(0);
});

test("the category detail page resolves its name and renders the breakdown", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_categories: [WORK_CATEGORY, OTHER_CATEGORY],
    get_category_sessions: CATEGORY_FIXTURE,
  });

  await page.goto("/categories/Work");

  // The name resolves against the category list; the header shows it
  // with the category's colour.
  await expect(page.locator("h1[data-category-name]")).toHaveAttribute(
    "data-category-name",
    "Work"
  );
  // Chromium serializes inline style colours as rgb(), so assert the
  // computed background rather than the attribute text.
  await expect(page.locator("h1 span").first()).toHaveCSS(
    "background-color",
    "rgb(59, 130, 246)"
  );

  // 30 day bars, stat tiles, top apps (Code 2h, Firefox 1h).
  await expect(page.locator("button[data-day-start]")).toHaveCount(30);
  await expect(page.locator("[data-total-ms]")).toHaveText("3h");
  await expect(page.locator("[data-session-count]")).toHaveText("2");
  await expect(page.locator("[data-active-days]")).toHaveText("2");

  const apps = page.locator("[data-top-app]");
  await expect(apps).toHaveCount(2);
  await expect(apps.nth(0)).toHaveAttribute("data-top-app", "Code");
  await expect(apps.nth(0)).toContainText("2h");
  await expect(apps.nth(1)).toHaveAttribute("data-top-app", "Firefox");
  await expect(apps.nth(1)).toContainText("1h");

  // The top-app row links back to that app's detail page.
  await expect(apps.nth(0).locator("a")).toHaveAttribute(
    "href",
    "/apps/Code"
  );
});

test("the category detail page requests the exact category and window", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_categories: [WORK_CATEGORY, OTHER_CATEGORY],
    get_category_sessions: CATEGORY_FIXTURE,
  });

  await page.goto("/categories/Work");
  await expect(page.locator("button[data-day-start]")).toHaveCount(30);

  // The id comes from the resolved category, and the window is the same
  // client-computed trailing 30 days as trends. The no-arg command is
  // recorded with the empty object the Tauri API normalises missing
  // arguments to.
  expect(await findCall(page, "get_categories")).toEqual({
    cmd: "get_categories",
    args: {},
  });
  expect(await findCall(page, "get_category_sessions")).toEqual({
    cmd: "get_category_sessions",
    args: { categoryId: 7, ...trendsWindow() },
  });
});

test("the category detail page shows not-found for an unknown name", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_categories: [WORK_CATEGORY],
    get_category_sessions: CATEGORY_FIXTURE,
  });

  await page.goto("/categories/Ghost");

  await expect(
    page.getByText("No category named “Ghost”.")
  ).toBeVisible();
  // The name never resolves, so the session query is never sent.
  expect(await findCall(page, "get_category_sessions")).toBeNull();
});

test("the category detail page shows the empty state when nothing was recorded", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_categories: [WORK_CATEGORY],
    get_category_sessions: [],
  });

  await page.goto("/categories/Work");

  await expect(
    page.getByText("No tracked activity for this category in the last 30 days.")
  ).toBeVisible();
  await expect(page.locator("button[data-day-start]")).toHaveCount(0);
});

test("the category detail page surfaces backend failures", async ({ page }) => {
  await mockTauriIPC(page, {
    get_categories: [WORK_CATEGORY],
    get_category_sessions: { __throws: "category detail exploded" },
  });

  await page.goto("/categories/Work");

  await expect(page.getByText("category detail exploded")).toBeVisible();
  await expect(
    page.getByText("No tracked activity for this category in the last 30 days.")
  ).toHaveCount(0);
});

test("the category detail page surfaces category-list failures", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_categories: { __throws: "list exploded" },
  });

  await page.goto("/categories/Work");

  // The store holds the raw rejection string and the branch renders it
  // bare — no literal "Error: " prefix is added in front of it.
  await expect(page.getByText("list exploded")).toBeVisible();
  // Without the list the name never resolves, so the session query is
  // never sent — the detail error branch stays untouched.
  expect(await findCall(page, "get_category_sessions")).toBeNull();
});

test("the dashboard's top lists link to the detail pages", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: {
      totalMs: 3 * 3600_000,
      activeMs: 3 * 3600_000,
      idleMs: 0,
      prevTotalMs: 0,
      topApps: [{ name: "Code", totalMs: 2 * 3600_000 }],
      topCategories: [
        { name: "Work", totalMs: 2 * 3600_000 },
        { name: "Uncategorized", totalMs: 3600_000 },
      ],
    },
    get_app_sessions: APP_FIXTURE,
    get_categories: [WORK_CATEGORY],
    get_category_sessions: CATEGORY_FIXTURE,
  });

  await page.goto("/");

  // Every top app and every real category is a link to its detail page;
  // "Uncategorized" is a virtual bucket with no id, so it stays plain.
  const appLink = page.locator('[data-top-app-link="Code"]');
  await expect(appLink).toHaveAttribute("href", "/apps/Code");
  const categoryLink = page.locator('[data-top-category-link="Work"]');
  await expect(categoryLink).toHaveAttribute("href", "/categories/Work");
  await expect(
    page.locator('[data-top-category-link="Uncategorized"]')
  ).toHaveCount(0);
  await expect(page.getByText("Uncategorized", { exact: true })).toBeVisible();

  // Clicking the app link navigates to the app's detail page.
  await appLink.click();
  await expect(page).toHaveURL(/\/apps\/Code$/);
  await expect(page.locator("h1[data-app-name]")).toHaveAttribute(
    "data-app-name",
    "Code"
  );
  await expect(page.locator("[data-total-ms]")).toHaveText("3h 15m");

  // And the category link to the category's detail page.
  await page.goBack();
  await categoryLink.click();
  await expect(page).toHaveURL(/\/categories\/Work$/);
  await expect(page.locator("h1[data-category-name]")).toHaveAttribute(
    "data-category-name",
    "Work"
  );
  await expect(page.locator("[data-total-ms]")).toHaveText("3h");
});

test("re-entering the app page never renders the previous app's data", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: {
      totalMs: 5 * 3600_000,
      activeMs: 5 * 3600_000,
      idleMs: 0,
      prevTotalMs: 0,
      topApps: [
        { name: "Code", totalMs: 2 * 3600_000 },
        { name: "Firefox", totalMs: 3 * 3600_000 },
      ],
      topCategories: [],
    },
    get_app_sessions: APP_FIXTURE,
  });

  await page.goto("/");
  await page.locator('[data-top-app-link="Code"]').click();
  await expect(page.locator("[data-total-ms]")).toHaveText("3h 15m");

  // Back to the dashboard, then make the next app's request fail. The
  // sessions store is module-level and survives route changes within the
  // document, so the page must drop Code's sessions at request start —
  // otherwise Code's totals render under Firefox's header, and the error
  // never surfaces because its gate waits for empty sessions.
  await page.goBack();
  await updateScenario(page, {
    get_app_sessions: { __throws: "firefox detail exploded" },
  });

  await page.locator('[data-top-app-link="Firefox"]').click();
  await expect(page.locator("h1[data-app-name]")).toHaveAttribute(
    "data-app-name",
    "Firefox"
  );
  await expect(page.getByText("firefox detail exploded")).toBeVisible();
  await expect(page.locator("[data-total-ms]")).toHaveCount(0);
  await expect(page.getByText("3h 15m")).toHaveCount(0);
});

test("re-entering the category page never renders the previous category's data", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: {
      totalMs: 5 * 3600_000,
      activeMs: 5 * 3600_000,
      idleMs: 0,
      prevTotalMs: 0,
      topApps: [],
      topCategories: [
        { name: "Work", totalMs: 2 * 3600_000 },
        { name: "Personal", totalMs: 3600_000 },
        { name: "Uncategorized", totalMs: 3600_000 },
      ],
    },
    get_categories: [WORK_CATEGORY, OTHER_CATEGORY],
    get_category_sessions: CATEGORY_FIXTURE,
  });

  await page.goto("/");
  await page.locator('[data-top-category-link="Work"]').click();
  await expect(page.locator("[data-total-ms]")).toHaveText("3h");

  // Same staleness contract as the app page: Work's sessions must be
  // gone before Personal's request lands, or they render under the
  // wrong header — here indefinitely, because the error gate waits for
  // empty sessions.
  await page.goBack();
  await updateScenario(page, {
    get_category_sessions: { __throws: "personal detail exploded" },
  });

  await page.locator('[data-top-category-link="Personal"]').click();
  await expect(page.locator("h1[data-category-name]")).toHaveAttribute(
    "data-category-name",
    "Personal"
  );
  await expect(page.getByText("personal detail exploded")).toBeVisible();
  await expect(page.locator("[data-total-ms]")).toHaveCount(0);
  await expect(page.locator("[data-top-app]")).toHaveCount(0);
});