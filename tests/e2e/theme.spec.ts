import { expect, test } from "@playwright/test";
import { mockTauriIPC } from "./helpers";

/**
 * E2E tests for the theme toggle (roadmap item 39).
 * The ModeWatcher from mode-watcher handles persistence and application;
 * these tests verify the toggle button is present and functional.
 */

test.describe("Theme toggle", () => {
  test("theme toggle button is visible in the title bar", async ({ page }) => {
    await mockTauriIPC(page, {
      get_dashboard_summary: {
        totalMs: 0,
        activeMs: 0,
        idleMs: 0,
        prevTotalMs: 0,
        topApps: [],
        topCategories: [],
      },
    });

    await page.goto("/");
    await expect(page.locator("button:has-text('Toggle theme')")).toBeVisible();
  });

  test("clicking theme toggle changes the theme", async ({ page }) => {
    await mockTauriIPC(page, {
      get_dashboard_summary: {
        totalMs: 0,
        activeMs: 0,
        idleMs: 0,
        prevTotalMs: 0,
        topApps: [],
        topCategories: [],
      },
    });

    await page.goto("/");
    await page.waitForTimeout(100);

    // Get initial theme (mode-watcher adds "dark" class to html)
    const initialHasDarkClass = await page.evaluate(() => {
      return document.documentElement.classList.contains("dark");
    });

    // Click the toggle
    await page.click("button:has-text('Toggle theme')");

    // Wait a moment for mode-watcher to apply the change
    await page.waitForTimeout(100);

    // Check that the class changed
    const newHasDarkClass = await page.evaluate(() => {
      return document.documentElement.classList.contains("dark");
    });

    expect(newHasDarkClass).not.toBe(initialHasDarkClass);
  });
});