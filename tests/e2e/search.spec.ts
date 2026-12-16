import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { mockTauriIPC, updateScenario } from "./helpers";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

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

/** Fixed local timestamps — search asserts durations, never the date part. */
function at(day: number, hour: number, minute = 0): number {
  return new Date(2026, 0, day, hour, minute).getTime();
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

// Two matches for "main": a long Code window (2h 15m) and a 30-second
// Spotify session — the seconds row exercises the sub-minute formatter,
// which minute precision would round to "0m" / "1m".
const SEARCH_FIXTURE: TrendSession[] = [
  session("Code", "main.rs", at(15, 9), 2 * HOUR + 15 * MINUTE),
  session("Spotify", "lo-fi radio", at(15, 8), 30_000),
];

test("a deep link renders matches with app links, titles and durations", async ({
  page,
}) => {
  await mockTauriIPC(page, { search_activity: SEARCH_FIXTURE });

  await page.goto("/search?q=main");

  await expect(page.locator("h1")).toHaveText("Search");

  // The count line uses the plural form and the backend-bound limit.
  await expect(page.locator("[data-search-count]")).toHaveText(
    "2 matching sessions, newest first, up to 50."
  );

  const rows = page.locator("[data-search-result]");
  await expect(rows).toHaveCount(2);

  // Newest first: Code's window, then Spotify's.
  await expect(rows.nth(0).locator("[data-search-app]")).toHaveAttribute(
    "href",
    "/apps/Code"
  );
  await expect(rows.nth(0).locator("[data-search-title]")).toHaveText("main.rs");
  await expect(rows.nth(0)).toContainText("2h 15m");

  await expect(rows.nth(1).locator("[data-search-title]")).toHaveText(
    "lo-fi radio"
  );
  await expect(rows.nth(1)).toContainText("30s");

  // The backend receives the term and the client's bound limit — the
  // term travels as a value, never spliced into SQL.
  expect(await findCall(page, "search_activity")).toEqual({
    cmd: "search_activity",
    args: { term: "main", limit: 50 },
  });
});

test("submitting the form moves the query into the URL and searches", async ({
  page,
}) => {
  await mockTauriIPC(page, { search_activity: SEARCH_FIXTURE });

  await page.goto("/search");
  await expect(page.locator("[data-search-hint]")).toBeVisible();

  await page.locator("[data-search-input]").fill("main");
  await page.getByRole("button", { name: "Search" }).click();

  // The query lives in the URL, so results are linkable and back /
  // forward re-run them.
  await expect(page).toHaveURL(/\/search\?q=main$/);
  await expect(page.locator("[data-search-result]")).toHaveCount(2);
  expect(await findCall(page, "search_activity")).toEqual({
    cmd: "search_activity",
    args: { term: "main", limit: 50 },
  });
});

test("a blank query shows the hint and never reaches the backend", async ({
  page,
}) => {
  await mockTauriIPC(page, { search_activity: SEARCH_FIXTURE });

  await page.goto("/search");
  await expect(page.locator("[data-search-hint]")).toBeVisible();
  expect(await findCall(page, "search_activity")).toBeNull();

  // Typing without submitting must not search either — the URL (and
  // therefore the query) only changes on submit.
  await page.locator("[data-search-input]").fill("typed but not submitted");
  expect(await findCall(page, "search_activity")).toBeNull();

  // An empty submit stays on the hint instead of searching everything.
  await page.locator("[data-search-input]").fill("   ");
  await page.getByRole("button", { name: "Search" }).click();
  await expect(page).toHaveURL(/\/search$/);
  await expect(page.locator("[data-search-hint]")).toBeVisible();
  expect(await findCall(page, "search_activity")).toBeNull();
});

test("a term with no matches shows the empty state", async ({ page }) => {
  await mockTauriIPC(page, { search_activity: [] });

  await page.goto("/search?q=zzzz");

  await expect(
    page.getByText("No matches for “zzzz”.")
  ).toBeVisible();
  await expect(page.locator("[data-search-result]")).toHaveCount(0);
});

test("a percent-encoded query is decoded for both the request and the display", async ({
  page,
}) => {
  await mockTauriIPC(page, { search_activity: [] });

  // "code & co" encoded the way the app-link hrefs encode app names.
  await page.goto("/search?q=code%20%26%20co");

  await expect(
    page.getByText("No matches for “code & co”.")
  ).toBeVisible();
  expect(await findCall(page, "search_activity")).toEqual({
    cmd: "search_activity",
    args: { term: "code & co", limit: 50 },
  });
});

test("back and forward re-run the earlier query", async ({ page }) => {
  await mockTauriIPC(page, { search_activity: SEARCH_FIXTURE });

  await page.goto("/search?q=main");
  await expect(page.locator("[data-search-result]")).toHaveCount(2);

  // A second, different search — submitting navigates to a new URL.
  await page.locator("[data-search-input]").fill("radio");
  await page.getByRole("button", { name: "Search" }).click();
  await expect(page).toHaveURL(/\/search\?q=radio$/);
  await expect(page.locator("[data-search-result]")).toHaveCount(2);

  // Going back reuses the component instance: the input re-seeds from
  // the URL and the earlier query re-runs — the back/forward property
  // DECISIONS.md promises for the URL-driven query.
  await page.goBack();
  await expect(page).toHaveURL(/\/search\?q=main$/);
  await expect(page.locator("[data-search-input]")).toHaveValue("main");
  await expect(page.locator("[data-search-result]")).toHaveCount(2);

  // The backend saw the deep link, the second search, then the re-run.
  const terms = await page.evaluate(() => {
    const w = window as unknown as {
      __E2E_CALLS__?: Array<{ cmd: string; args: { term: string } }>;
    };
    return (w.__E2E_CALLS__ ?? [])
      .filter((c) => c.cmd === "search_activity")
      .map((c) => c.args.term);
  });
  expect(terms).toEqual(["main", "radio", "main"]);
});

test("re-submitting the same term retries after a failure", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    search_activity: { __throws: "search exploded" },
  });

  await page.goto("/search?q=code");
  await expect(page.getByText("search exploded")).toBeVisible();

  // The backend recovers; pressing Search again with the unchanged term
  // targets the identical URL, which goto() would skip — the form must
  // re-run the request itself instead of leaving the error stuck.
  await updateScenario(page, { search_activity: SEARCH_FIXTURE });
  await page.getByRole("button", { name: "Search" }).click();

  await expect(page.locator("[data-search-result]")).toHaveCount(2);
  await expect(page.getByText("search exploded")).toHaveCount(0);
});

test("backend failures surface as the error state", async ({ page }) => {
  await mockTauriIPC(page, {
    search_activity: { __throws: "search exploded" },
  });

  await page.goto("/search?q=code");

  // The store holds the command's raw rejection string (Tauri rejects with
  // the `Err(String)` payload as-is) and the branch renders it bare.
  await expect(page.getByText("search exploded")).toBeVisible();
  await expect(page.locator("[data-search-result]")).toHaveCount(0);
});