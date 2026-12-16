import { expect, test } from "@playwright/test";
import { EMPTY_DASHBOARD, emitEvent, mockTauriIPC } from "./helpers";

test("dashboard renders aggregated chart data from the backend", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [
      { name: "Code", totalMs: 10 * 60 * 1000 },
      { name: "Firefox", totalMs: 3 * 60 * 1000 },
    ],
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");

  await expect(page.getByText("App Usage")).toBeVisible();
  // Item 41 removed the flex row that stretched the donut card, so its
  // h-full chain now resolves against an auto-height parent. Pin that
  // the chart still gets real dimensions — layerchart's svg must not
  // collapse to zero height in the simplified layout.
  const chartBox = await page.locator('[data-slot="chart"]').boundingBox();
  expect(chartBox).not.toBeNull();
  expect(chartBox!.height).toBeGreaterThan(0);
  // 10 min + 3 min = 13 min total, rendered in the donut center.
  await expect(page.getByText("13m")).toBeVisible();
  // Roadmap item 31: the center label names what the number counts — the
  // donut excludes idle-without-audio rows, so it is "tracked" time — and
  // the old "TODO ?" placeholder is gone.
  await expect(page.getByText("tracked", { exact: true })).toBeVisible();
  await expect(page.getByText("TODO ?")).toHaveCount(0);
  // The loading state must be gone once data arrives.
  await expect(page.getByText("Loading…")).toHaveCount(0);
});

test("dashboard shows the empty-state message when there is no data", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");

  await expect(page.getByText("No activity recorded for selected range.")).toBeVisible();
});

test("activity status card reacts to status-update events", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");
  await expect(page.getByText("Waiting for status updates...")).toBeVisible();

  const statusUpdate = {
    startTime: "2026-12-13T10:00:00Z",
    endTime: "2026-12-13T10:05:00Z",
    title: "Firefox title",
    processPath: "C:\\Program Files\\Mozilla Firefox\\firefox.exe",
    appName: "Firefox",
    isIdle: false,
    isAudioPlaying: true,
  };

  // Re-emit until the status card reacts: the component registers its
  // `listen()` in onMount, so a single emit could land before that.
  await expect
    .poll(async () => {
      await emitEvent(page, "status-update", statusUpdate);
      return (await page.getByText("Waiting for status updates...").count()) === 0;
    })
    .toBe(true);

  await expect(page.getByText("Firefox", { exact: true })).toBeVisible();
  await expect(page.getByText("Is idle: No")).toBeVisible();
});

test("greet form shows the backend response", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: EMPTY_DASHBOARD,
    greet: "Hello, Autopilot! You've been greeted from Rust!",
  });

  await page.goto("/");

  await page.getByPlaceholder("Enter a name...").fill("Autopilot");
  await page.getByRole("button", { name: "Greet" }).click();

  await expect(page.getByText("Hello, Autopilot! You've been greeted from Rust!")).toBeVisible();
});

test("dashboard stats show the total, active/idle split, comparison and top lists", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: {
      totalMs: (3 * 60 + 30) * 60_000, // 3h 30m
      activeMs: 3 * 3600_000, // 3h
      idleMs: 30 * 60_000, // 30m
      prevTotalMs: 2 * 3600_000, // 2h → delta +1h 30m
      topApps: [
        { name: "Code", totalMs: 2 * 3600_000 },
        { name: "Firefox", totalMs: 3600_000 },
        { name: "Chat", totalMs: 50 * 60_000 },
        { name: "Mail", totalMs: 40 * 60_000 },
        // 35m, not 30m: the Idle tile also renders "30m" and duplicate
        // duration strings would break strict-mode locators.
        { name: "Docs", totalMs: 35 * 60_000 },
        // Sixth app: past the component's TOP_N = 5 slice.
        { name: "Notes", totalMs: 20 * 60_000 },
      ],
      topCategories: [
        { name: "Work", totalMs: 2 * 3600_000 },
        { name: "Uncategorized", totalMs: 3600_000 },
      ],
    },
  });

  await page.goto("/");

  // Total tile with the previous-period comparison.
  await expect(page.getByText("3h 30m", { exact: true })).toBeVisible();
  await expect(page.getByText("+1h 30m vs previous period")).toBeVisible();
  // Active / Idle split tiles.
  await expect(page.getByText("3h", { exact: true })).toBeVisible();
  await expect(page.getByText("30m", { exact: true })).toBeVisible();
  // Top lists.
  await expect(page.getByText("Top apps")).toBeVisible();
  await expect(page.getByText("Top categories")).toBeVisible();
  await expect(page.getByText("Code", { exact: true })).toBeVisible();
  await expect(page.getByText("Firefox", { exact: true })).toBeVisible();
  await expect(page.getByText("Chat", { exact: true })).toBeVisible();
  await expect(page.getByText("Mail", { exact: true })).toBeVisible();
  await expect(page.getByText("Docs", { exact: true })).toBeVisible();
  await expect(page.getByText("Work", { exact: true })).toBeVisible();
  await expect(page.getByText("Uncategorized", { exact: true })).toBeVisible();
  // The component slices the lists to its top five.
  await expect(page.getByText("Notes", { exact: true })).toHaveCount(0);
});

test("dashboard stats show an empty state when nothing was recorded today", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");

  await expect(page.getByText("No activity recorded today.")).toBeVisible();
  await expect(page.getByText("Top apps")).toHaveCount(0);
});

test("dashboard stats surface backend failures", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: { __throws: "dashboard exploded" },
  });

  await page.goto("/");

  // The store holds the command's raw rejection string (Tauri rejects with
  // the `Err(String)` payload as-is — no "Error: " prefix) and the branch
  // renders it bare.
  await expect(page.getByText("dashboard exploded")).toBeVisible();
  await expect(page.getByText("No activity recorded today.")).toHaveCount(0);
});

test("the dashboard chart surfaces its own backend failures", async ({
  page,
}) => {
  // The donut has its own error path (refreshData → get_grouped_data),
  // separate from the stats tiles — item 43 requires every defined
  // state to be reachable and tested.
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: { __throws: "grouped exploded" },
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");

  // refreshData stores the raw rejection string and the donut branch renders
  // it bare — same contract as the stats tiles above.
  await expect(page.getByText("grouped exploded")).toBeVisible();
  await expect(
    page.getByText("No activity recorded for selected range.")
  ).toHaveCount(0);
});

test("the sidebar carries no template demo data", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");

  // Positive control: the real navigation is still there.
  await expect(page.getByRole("link", { name: "Timeline" })).toBeVisible();

  // Roadmap item 47: the shadcn template's fake user, teams and footer menu
  // are gone — none of their names or dead items may render.
  for (const fake of [
    "Acme",
    "Evil Corp",
    "m@example.com",
    "shadcn",
    "Upgrade to Pro",
    "Add team",
    "Log out",
    "Billing",
  ]) {
    await expect(page.getByText(fake)).toHaveCount(0);
  }
});
