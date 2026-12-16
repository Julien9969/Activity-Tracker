import { expect, test, type Page } from "@playwright/test";
import { EMPTY_DASHBOARD, mockTauriIPC } from "./helpers";

/**
 * E2E tests for the theme toggle (roadmap item 39).
 *
 * mode-watcher owns persistence (localStorage `mode-watcher-mode`, written by
 * `setMode` and read back on load) and applies the `dark` class to `<html>`.
 * The title-bar button cycles light → dark → system; these tests pin the
 * cycle, the persistence ROADMAP.md and MANUAL_CHECKS.md claim, the state
 * announcement for assistive tech, and that the title bar keeps its three
 * children on a single row.
 */

// The tests pin "system" to a concrete result: the browser prefers light,
// so system mode must not carry the dark class.
test.use({ colorScheme: "light" });

/** Reads everything the tests assert about the applied theme in one go. */
async function themeState(page: Page) {
  return page.evaluate(() => ({
    stored: localStorage.getItem("mode-watcher-mode"),
    dark: document.documentElement.classList.contains("dark"),
  }));
}

/** The title-bar toggle; the only button whose name starts with "Theme:". */
function themeButton(page: Page) {
  return page.getByRole("button", { name: /^Theme: / });
}

test.describe("Theme toggle", () => {
  test("the toggle is visible and the title bar stays one row", async ({
    page,
  }) => {
    await mockTauriIPC(page, { get_dashboard_summary: EMPTY_DASHBOARD });

    await page.goto("/");
    await expect(themeButton(page)).toBeVisible();

    // Regression pin (item 39 review): the title bar is a fixed-height grid.
    // With two column definitions its three children pushed the window
    // controls onto an implicit second row that overflowed the header.
    const bar = await page.locator(".titlebar").boundingBox();
    const close = await page.locator('button[aria-label="Close"]').boundingBox();
    expect(bar).not.toBeNull();
    expect(close).not.toBeNull();
    expect(close!.y + close!.height).toBeLessThanOrEqual(
      bar!.y + bar!.height + 1
    );
  });

  test("a fresh visitor starts on system mode", async ({ page }) => {
    await mockTauriIPC(page, { get_dashboard_summary: EMPTY_DASHBOARD });

    await page.goto("/");

    // No stored preference: mode-watcher defaults to "system", which resolves
    // to light under the colorScheme pinned above.
    await expect(themeButton(page)).toHaveAccessibleName(/^Theme: System/);
    await expect
      .poll(() => themeState(page).then((s) => s.dark))
      .toBe(false);
  });

  test("the toggle cycles light, dark and system, and the choice persists", async ({
    page,
  }) => {
    await mockTauriIPC(page, { get_dashboard_summary: EMPTY_DASHBOARD });

    // Seed a known preference before the app boots: write to localStorage on
    // a first load, then reload so mode-watcher initializes from it.
    await page.goto("/");
    await page.evaluate(() =>
      localStorage.setItem("mode-watcher-mode", "dark")
    );
    await page.reload();

    await expect(themeButton(page)).toHaveAccessibleName(/^Theme: Dark/);
    await expect.poll(() => themeState(page)).toEqual({
      stored: "dark",
      dark: true,
    });

    // dark → system: the OS (pinned to light) wins, so no dark class.
    await themeButton(page).click();
    await expect(themeButton(page)).toHaveAccessibleName(/^Theme: System/);
    await expect.poll(() => themeState(page)).toEqual({
      stored: "system",
      dark: false,
    });

    // system → light.
    await themeButton(page).click();
    await expect(themeButton(page)).toHaveAccessibleName(/^Theme: Light/);
    await expect.poll(() => themeState(page)).toEqual({
      stored: "light",
      dark: false,
    });

    // light → dark, then a reload: the persisted choice survives (the
    // claim ROADMAP.md marks [x] and MANUAL_CHECKS.md no longer disputes).
    await themeButton(page).click();
    await expect(themeButton(page)).toHaveAccessibleName(/^Theme: Dark/);
    await expect.poll(() => themeState(page)).toEqual({
      stored: "dark",
      dark: true,
    });
    await page.reload();
    await expect(themeButton(page)).toHaveAccessibleName(/^Theme: Dark/);
    await expect.poll(() => themeState(page)).toEqual({
      stored: "dark",
      dark: true,
    });
  });
});
