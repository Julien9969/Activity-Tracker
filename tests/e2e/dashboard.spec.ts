import { expect, test } from "@playwright/test";
import { emitEvent, mockTauriIPC } from "./helpers";

test("dashboard renders aggregated chart data from the backend", async ({ page }) => {
  await mockTauriIPC(page, {
    get_grouped_data: [
      { name: "Code", totalMs: 10 * 60 * 1000 },
      { name: "Firefox", totalMs: 3 * 60 * 1000 },
    ],
  });

  await page.goto("/");

  await expect(page.getByText("App Usage")).toBeVisible();
  // 10 min + 3 min = 13 min total, rendered in the donut center.
  await expect(page.getByText("13m")).toBeVisible();
  // The loading state must be gone once data arrives.
  await expect(page.getByText("Loading…")).toHaveCount(0);
});

test("dashboard shows the empty-state message when there is no data", async ({ page }) => {
  await mockTauriIPC(page, { get_grouped_data: [] });

  await page.goto("/");

  await expect(page.getByText("No activity recorded for selected range.")).toBeVisible();
});

test("activity status card reacts to status-update events", async ({ page }) => {
  await mockTauriIPC(page, { get_grouped_data: [] });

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
    get_grouped_data: [],
    greet: "Hello, Autopilot! You've been greeted from Rust!",
  });

  await page.goto("/");

  await page.getByPlaceholder("Enter a name...").fill("Autopilot");
  await page.getByRole("button", { name: "Greet" }).click();

  await expect(page.getByText("Hello, Autopilot! You've been greeted from Rust!")).toBeVisible();
});