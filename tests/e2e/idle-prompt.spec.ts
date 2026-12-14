import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { EMPTY_DASHBOARD, emitEvent, mockTauriIPC } from "./helpers";

// The runtime payload carries RFC3339 strings despite the `Date` type in
// `ActivityEntry` — exactly what the collector's serde serialization sends.
const IDLE_EVENT = {
  startTime: "2026-12-13T10:00:00Z",
  endTime: "2026-12-13T10:05:00Z",
  title: "Some window",
  processPath: "C:\\Program Files\\Code\\code.exe",
  appName: "Code",
  isIdle: true,
  isAudioPlaying: false,
};

const RETURN_EVENT = {
  startTime: "2026-12-13T10:30:00Z",
  endTime: "2026-12-13T10:30:00Z",
  title: "Other window",
  processPath: "C:\\Program Files\\Mozilla Firefox\\firefox.exe",
  appName: "Firefox",
  isIdle: false,
  isAudioPlaying: false,
};

// A second absence with different bounds (11:00→11:20, 20 minutes) — used
// to prove prompts queue instead of replacing each other.
const IDLE2_EVENT = {
  ...IDLE_EVENT,
  startTime: "2026-12-13T11:00:00Z",
  endTime: "2026-12-13T11:05:00Z",
};

const RETURN2_EVENT = {
  ...RETURN_EVENT,
  startTime: "2026-12-13T11:20:00Z",
  endTime: "2026-12-13T11:20:00Z",
};

function bannerCount(page: Page): Promise<number> {
  return page.getByRole("region", { name: "Label your away time" }).count();
}

/**
 * Emits an idle event followed by the active event that ends the run,
 * re-emitting until the prompt is on screen: the component registers its
 * `listen()` in onMount, so a single emission could land before that. The
 * state machine is idempotent under re-emission — a repeated idle starts a
 * fresh run, the repeated active prompts with the same bounds.
 */
async function emitIdleThenReturn(page: Page): Promise<void> {
  await expect
    .poll(async () => {
      await emitEvent(page, "status-update", IDLE_EVENT);
      await emitEvent(page, "status-update", RETURN_EVENT);
      return (await bannerCount(page)) === 1;
    })
    .toBe(true);
}

async function findCall(page: Page, cmd: string): Promise<{ cmd: string; args: unknown } | null> {
  return page.evaluate((cmd: string) => {
    const w = window as unknown as {
      __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
    };
    return (w.__E2E_CALLS__ ?? []).find((c) => c.cmd === cmd) ?? null;
  }, cmd);
}

test("offers a label prompt on idle→active, never blocks input, and saves the away time", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    create_manual_entry: 7,
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");
  await emitIdleThenReturn(page);
  await expect(page.getByText(/You were away for/)).toBeVisible();

  // The prompt must never block input: the greet form stays fully usable
  // while the banner is open.
  const greet = page.getByPlaceholder("Enter a name...");
  await greet.fill("Autopilot");
  await expect(greet).toHaveValue("Autopilot");

  // Save waits for a non-empty label; Skip is always available.
  const save = page.getByRole("button", { name: "Save" });
  await expect(save).toBeDisabled();
  await expect(page.getByRole("button", { name: "Skip" })).toBeEnabled();

  await page.getByLabel("Away activity label").fill("Lunch break");
  await expect(save).toBeEnabled();
  await save.click();

  // The banner closes and the manual entry is created with the run's
  // bounds and the app the user returned to.
  await expect(page.getByRole("region", { name: "Label your away time" })).toHaveCount(0);
  expect(await findCall(page, "create_manual_entry")).toEqual({
    cmd: "create_manual_entry",
    args: {
      startTimeMs: Date.parse("2026-12-13T10:00:00Z"),
      endTimeMs: Date.parse("2026-12-13T10:30:00Z"),
      title: "Lunch break",
      appName: "Firefox",
    },
  });
});

test("skipping is always possible and creates no entry", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    create_manual_entry: 7,
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");
  await emitIdleThenReturn(page);

  await page.getByRole("button", { name: "Skip" }).click();

  await expect(page.getByRole("region", { name: "Label your away time" })).toHaveCount(0);
  expect(await findCall(page, "create_manual_entry")).toBeNull();
});

test("never prompts when no idle segment was observed", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");

  // Re-emit active events until the status card reacts — that proves the
  // event pipeline delivers. An active event with no idle run in progress
  // (the first event the app ever sees) has nothing to label.
  await expect
    .poll(async () => {
      await emitEvent(page, "status-update", RETURN_EVENT);
      return (await page.getByText("Waiting for status updates...").count()) === 0;
    })
    .toBe(true);

  // A few more active events, in case the prompt's listener registered a
  // beat later than the card's: still no prompt, ever.
  for (let i = 0; i < 3; i++) {
    await emitEvent(page, "status-update", RETURN_EVENT);
  }
  await expect(page.getByRole("region", { name: "Label your away time" })).toHaveCount(0);
});

test("queues a second away segment behind the first instead of replacing it", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    create_manual_entry: 7,
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");
  await emitIdleThenReturn(page);
  await expect(page.getByText(/You were away for 30m 0s/)).toBeVisible();

  // A second absence is observed while the first prompt is unanswered.
  // The pair is emitted repeatedly: dedupe on the way into the queue makes
  // redelivery harmless, so even a lost emission cannot duplicate or drop
  // the second prompt.
  for (let i = 0; i < 3; i++) {
    await emitEvent(page, "status-update", IDLE2_EVENT);
    await emitEvent(page, "status-update", RETURN2_EVENT);
  }

  // The first prompt is still on screen and exactly one banner is open —
  // the second sits behind it in the queue.
  await expect(page.getByText(/You were away for 30m 0s/)).toBeVisible();
  await expect(
    page.getByRole("region", { name: "Label your away time" }),
  ).toHaveCount(1);

  // Resolving the first reveals the second with its own bounds: dismissal
  // is by object identity, so the first prompt's resolution can never
  // close the newer one, and the queued segment is not discarded.
  await page.getByRole("button", { name: "Skip" }).click();
  await expect(page.getByText(/You were away for 20m 0s/)).toBeVisible();

  await page.getByLabel("Away activity label").fill("Meeting");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(
    page.getByRole("region", { name: "Label your away time" }),
  ).toHaveCount(0);
  expect(await findCall(page, "create_manual_entry")).toEqual({
    cmd: "create_manual_entry",
    args: {
      startTimeMs: Date.parse("2026-12-13T11:00:00Z"),
      endTimeMs: Date.parse("2026-12-13T11:20:00Z"),
      title: "Meeting",
      appName: "Firefox",
    },
  });
});

test("a failed save keeps the banner open, shows the error, and Skip still works", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    // Failure injection: the command rejects instead of returning a
    // canned value, exercising the save-error path.
    create_manual_entry: { __throws: "database is locked" },
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");
  await emitIdleThenReturn(page);

  await page.getByLabel("Away activity label").fill("Lunch");
  await page.getByRole("button", { name: "Save" }).click();

  // The error is surfaced and the banner stays open for retry or skip.
  await expect(page.getByRole("alert")).toContainText("database is locked");
  await expect(
    page.getByRole("region", { name: "Label your away time" }),
  ).toHaveCount(1);

  await page.getByRole("button", { name: "Skip" }).click();
  await expect(
    page.getByRole("region", { name: "Label your away time" }),
  ).toHaveCount(0);
});