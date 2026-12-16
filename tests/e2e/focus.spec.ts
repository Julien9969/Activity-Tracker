import { expect, test, type Page } from "@playwright/test";
import { mockTauriIPC, updateScenario, type Scenario } from "./helpers";

const MINUTE = 60_000;
const FOCUS_MS = 25 * MINUTE;
const SHORT_BREAK_MS = 5 * MINUTE;

/**
 * The phase label lives in the card title. The sidebar nav item is also
 * called "Focus", so page-wide getByText would hit both — everything
 * phase-related is read from this scoped locator instead.
 */
function phaseTitle(page: Page) {
  return page.locator('[data-slot="card-title"]');
}

function countdown(page: Page) {
  return page.getByLabel("Time remaining");
}

/** Number of `get_current_activity` invokes recorded so far. */
async function activityCalls(page: Page): Promise<number> {
  return page.evaluate(() => {
    const w = window as unknown as {
      __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
    };
    return (w.__E2E_CALLS__ ?? []).filter(
      (c) => c.cmd === "get_current_activity"
    ).length;
  });
}

const DISTRACTING = {
  appName: "Twitter",
  isIdle: false,
  categoryName: "Social",
  productivityLevel: "distracting",
};

const PRODUCTIVE = {
  appName: "Code",
  isIdle: false,
  categoryName: "Development",
  productivityLevel: "productive",
};

/**
 * Installs the IPC mocks and the Playwright clock, then opens /focus.
 * The clock must be installed before navigation so the page's very
 * first `Date.now()` reads run against fake time. `install()` alone
 * keeps the clock ticking with real time, so it is paused once the app
 * has mounted — every assertion below then reads exact frozen time, and
 * `fastForward` drives heartbeats and phase transitions deterministically
 * (each jump fires due timers at most once, which the state machine's
 * one-transition-per-tick rule is designed for).
 */
async function gotoFocus(page: Page, scenario: Scenario): Promise<void> {
  await mockTauriIPC(page, scenario);
  await page.clock.install({ time: new Date("2026-12-15T09:00:00") });
  await page.goto("/focus");
  await page.waitForSelector('[data-slot="card-title"]');
  // pauseAt refuses to go backward, and the fake clock keeps ticking
  // between the read and the call — pause a few seconds ahead instead.
  // The forward jump only fires the idle heartbeat once, which is a no-op.
  const fakeNow = await page.evaluate(() => Date.now());
  await page.clock.pauseAt(fakeNow + 5_000);
}

test("starting a session counts down 25 minutes and rolls into a short break", async ({
  page,
}) => {
  await gotoFocus(page, { get_current_activity: null });

  // Idle: the DB is not polled at all before a run starts.
  expect(await activityCalls(page)).toBe(0);
  await expect(phaseTitle(page)).toHaveText(/Not focusing/);
  await expect(countdown(page)).toHaveText("0:00");

  await page.getByRole("button", { name: "Start focus session" }).click();

  // The first poll fires immediately when the run starts.
  await expect.poll(() => activityCalls(page)).toBeGreaterThanOrEqual(1);

  await expect(phaseTitle(page)).toHaveText(/Focus/);
  await expect(countdown(page)).toHaveText("25:00");
  await expect(page.getByText("Sessions completed this run: 0")).toBeVisible();
  await expect(page.getByRole("button", { name: "Skip focus" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Stop" })).toBeVisible();

  // One minute before the boundary: still the focus phase.
  await page.clock.fastForward(FOCUS_MS - MINUTE);
  await expect(countdown(page)).toHaveText("1:00");
  await expect(phaseTitle(page)).toHaveText(/Focus/);

  // Crossing the boundary rolls into a short break, one session done.
  await page.clock.fastForward(MINUTE);
  await expect(phaseTitle(page)).toHaveText(/Short break/);
  await expect(countdown(page)).toHaveText("5:00");
  await expect(page.getByText("Sessions completed this run: 1")).toBeVisible();
  await expect(page.getByRole("button", { name: "Skip break" })).toBeVisible();
});

test("the fourth completed focus earns a long break", async ({ page }) => {
  await gotoFocus(page, { get_current_activity: null });
  await page.getByRole("button", { name: "Start focus session" }).click();

  // Three full focus → short-break cycles.
  for (let i = 1; i <= 3; i++) {
    await page.clock.fastForward(FOCUS_MS);
    await expect(phaseTitle(page)).toHaveText(/Short break/);
    await expect(page.getByText(`Sessions completed this run: ${i}`)).toBeVisible();

    await page.clock.fastForward(SHORT_BREAK_MS);
    await expect(phaseTitle(page)).toHaveText(/Focus/);
    await expect(page.getByText(`Sessions completed this run: ${i}`)).toBeVisible();
  }

  // The fourth focus completes: a long break instead of a short one.
  await page.clock.fastForward(FOCUS_MS);
  await expect(phaseTitle(page)).toHaveText(/Long break/);
  await expect(countdown(page)).toHaveText("15:00");
  await expect(page.getByText("Sessions completed this run: 4")).toBeVisible();
});

test("Stop ends the run and resets the counter", async ({ page }) => {
  await gotoFocus(page, { get_current_activity: null });
  await page.getByRole("button", { name: "Start focus session" }).click();
  await page.clock.fastForward(FOCUS_MS);
  await expect(phaseTitle(page)).toHaveText(/Short break/);
  await expect(page.getByText("Sessions completed this run: 1")).toBeVisible();

  const callsBeforeStop = await activityCalls(page);
  await page.getByRole("button", { name: "Stop" }).click();

  await expect(phaseTitle(page)).toHaveText(/Not focusing/);
  await expect(countdown(page)).toHaveText("0:00");
  await expect(
    page.getByText("Start a session to begin a focus run.")
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Start focus session" })
  ).toBeVisible();
  await expect(page.getByRole("button", { name: "Skip break" })).toHaveCount(0);

  // No polling once idle again.
  await page.clock.fastForward(10_000);
  expect(await activityCalls(page)).toBe(callsBeforeStop);
});

test("skipping a focus moves to a break without counting the session", async ({
  page,
}) => {
  await gotoFocus(page, { get_current_activity: null });
  await page.getByRole("button", { name: "Start focus session" }).click();

  await page.getByRole("button", { name: "Skip focus" }).click();
  await expect(phaseTitle(page)).toHaveText(/Short break/);
  await expect(countdown(page)).toHaveText("5:00");
  await expect(page.getByText("Sessions completed this run: 0")).toBeVisible();

  await page.getByRole("button", { name: "Skip break" }).click();
  await expect(phaseTitle(page)).toHaveText(/Focus/);
  await expect(countdown(page)).toHaveText("25:00");
  await expect(page.getByText("Sessions completed this run: 0")).toBeVisible();
});

test("the distracting-app warning fires only during focus phases", async ({
  page,
}) => {
  await gotoFocus(page, { get_current_activity: DISTRACTING });

  // Idle: a distracting app must not nag before a session starts.
  expect(await activityCalls(page)).toBe(0);
  await expect(page.getByRole("alert")).toHaveCount(0);

  await page.getByRole("button", { name: "Start focus session" }).click();
  await expect.poll(() => activityCalls(page)).toBeGreaterThanOrEqual(1);

  // The first poll already sees Twitter in a "distracting" category.
  const alert = page.getByRole("alert");
  await expect(alert).toBeVisible();
  await expect(alert).toContainText("Twitter");
  await expect(alert).toContainText("Social");

  // Recategorised as productive: the warning disappears.
  await updateScenario(page, { get_current_activity: PRODUCTIVE });
  await page.clock.fastForward(5_000);
  await expect(alert).toHaveCount(0);

  // Five seconds of the focus phase are gone; roll into the break, where
  // the same poll keeps running but the warning stays hidden — breaks
  // are for stepping away.
  await page.clock.fastForward(FOCUS_MS - 5_000);
  await expect(phaseTitle(page)).toHaveText(/Short break/);

  await updateScenario(page, { get_current_activity: DISTRACTING });
  await page.clock.fastForward(5_000);
  await expect(alert).toHaveCount(0);
  expect(await activityCalls(page)).toBeGreaterThan(1);
});

test("a failing activity check is surfaced without stopping the timer", async ({
  page,
}) => {
  await gotoFocus(page, {
    get_current_activity: { __throws: "db exploded" },
  });
  await page.getByRole("button", { name: "Start focus session" }).click();

  // The store holds the raw rejection string; /focus is the one site that
  // adds its own context in front ("Could not check the current app: …").
  await expect(page.getByText("db exploded")).toBeVisible();
  await expect(countdown(page)).toHaveText("25:00");

  // The run keeps counting even while the check fails.
  await page.clock.fastForward(MINUTE);
  await expect(countdown(page)).toHaveText("24:00");
  await expect(page.getByText("db exploded")).toBeVisible();
});