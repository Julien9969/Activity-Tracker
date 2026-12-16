import { expect, test } from "@playwright/test";
import { mockTauriIPC } from "./helpers";

/**
 * E2E tests for the custom app groups management page (roadmap item 49).
 * Covers creating, editing, and deleting both categories and categorization
 * rules, plus the backfill action.
 */

const WORK_CATEGORY = {
  id: 1,
  name: "Work",
  color: "#3b82f6",
  productivityLevel: "productive",
};

const MEETINGS_CATEGORY = {
  id: 2,
  name: "Meetings",
  color: "#8b5cf6",
  productivityLevel: "neutral",
};

const CATEGORIES = [WORK_CATEGORY, MEETINGS_CATEGORY];

const RULE_1 = {
  id: 10,
  priority: 10,
  appPattern: "Slack",
  processPattern: "slack.exe",
  titlePattern: "",
  categoryId: 1,
};

const RULE_2 = {
  id: 20,
  priority: 20,
  appPattern: "",
  processPattern: "zoom.us",
  titlePattern: "Zoom Meeting",
  categoryId: 2,
};

const RULES = [RULE_1, RULE_2];

test.describe("Categories management page", () => {
  test("renders empty state when no categories exist", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: [],
      get_categorization_rules: [],
    });

    await page.goto("/categories");
    await expect(page.locator("h1")).toContainText("Categories & Rules");
    await expect(page.locator("text=No categories yet")).toBeVisible();
    await expect(page.locator("text=No rules yet")).toBeVisible();
  });

  test("renders the error state when a list fails to load", async ({
    page,
  }) => {
    await mockTauriIPC(page, {
      get_categories: { __throws: "list exploded" },
      get_categorization_rules: { __throws: "rules exploded" },
    });

    await page.goto("/categories");

    // The stores hold the command's raw rejection string (Tauri rejects with
    // the `Err(String)` payload as-is) and the branches render it bare — the
    // literal "Error: " prefix these paragraphs used to add is gone, so the
    // exact text carries no doubled prefix (item 43 audit fixed that here).
    await expect(
      page.locator("p.text-red-600", { hasText: "list exploded" })
    ).toHaveText("list exploded");
    await expect(
      page.locator("p.text-red-600", { hasText: "rules exploded" })
    ).toHaveText("rules exploded");
    await expect(page.locator("text=No categories yet")).toHaveCount(0);
    await expect(page.locator("text=No rules yet")).toHaveCount(0);
  });

  test("renders categories and rules when data exists", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: CATEGORIES,
      get_categorization_rules: RULES,
    });

    await page.goto("/categories");
    await expect(page.locator(`[data-category-id="${WORK_CATEGORY.id}"]`)).toBeVisible();
    await expect(page.locator(`[data-category-id="${MEETINGS_CATEGORY.id}"]`)).toBeVisible();
    await expect(page.locator(`[data-rule-id="${RULE_1.id}"]`)).toBeVisible();
    await expect(page.locator(`[data-rule-id="${RULE_2.id}"]`)).toBeVisible();
  });

  test("category name is required when saving", async ({ page }) => {
    let createCalls = 0;
    await mockTauriIPC(page, {
      get_categories: [],
      get_categorization_rules: [],
      create_category: async () => {
        createCalls++;
        return { ...WORK_CATEGORY, id: 99 };
      },
    });

    await page.goto("/categories");
    await page.click("button:has-text('New Category')");
    await page.fill("#category-name", "");
    await page.click("button:has-text('Save')");

    await expect(page.locator("text=Category name is required.")).toBeVisible();
    expect(createCalls).toBe(0);
  });

  test("can create a new category with valid inputs", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: [],
      get_categorization_rules: [],
      create_category: { id: 99, name: "Testing", color: "#e0245e", productivityLevel: "distracting" },
    });

    await page.goto("/categories");
    await page.click("button:has-text('New Category')");
    await page.fill("#category-name", "Testing");
    await page.click("button[aria-label='Select color #e0245e']");
    await page.selectOption("#category-productivity", "distracting");
    await page.click("button:has-text('Save')");

    await expect(page.locator("text=Created category \"Testing\".")).toBeVisible();

    // Check the recorded call
    const calls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    const createCall = calls.find((c: any) => c.cmd === "create_category");
    expect(createCall).toEqual({
      cmd: "create_category",
      args: {
        name: "Testing",
        color: "#e0245e",
        productivityLevel: "distracting",
      },
    });
  });

  test("can edit an existing category", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: [WORK_CATEGORY],
      get_categorization_rules: [],
      update_category: null,
    });

    await page.goto("/categories");
    await page.click(`[data-category-id="${WORK_CATEGORY.id}"] button[aria-label="Edit category Work"]`);
    await page.fill("#category-name", "Work Updated");
    await page.click("button[aria-label='Select color #16a34a']");
    await page.selectOption("#category-productivity", "neutral");
    await page.click("button:has-text('Save')");

    await expect(page.locator("text=Updated category \"Work Updated\".")).toBeVisible();

    const calls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    const updateCalls = calls.filter((c: any) => c.cmd === "update_category");
    expect(updateCalls).toHaveLength(1);
    expect(updateCalls[0]).toEqual({
      cmd: "update_category",
      args: {
        id: 1,
        name: "Work Updated",
        color: "#16a34a",
        productivityLevel: "neutral",
      },
    });
  });

  test("deletes a category after confirmation", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: [WORK_CATEGORY, MEETINGS_CATEGORY],
      get_categorization_rules: RULES,
      delete_category: null,
    });

    await page.goto("/categories");
    await page.click(`[data-category-id="${WORK_CATEGORY.id}"] button[aria-label="Delete category Work"]`);

    // Two-step: confirmation modal appears
    await expect(page.locator("text=Are you sure you want to delete \"Work\"?")).toBeVisible();

    // Check no delete call yet
    let calls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    let deleteCalls = calls.filter((c: any) => c.cmd === "delete_category");
    expect(deleteCalls).toHaveLength(0);

    await page.click("button:has-text('Delete')"); // Confirm button
    await expect(page.locator("text=Deleted category \"Work\".")).toBeVisible();

    calls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    deleteCalls = calls.filter((c: any) => c.cmd === "delete_category");
    expect(deleteCalls).toHaveLength(1);
    expect(deleteCalls[0]).toEqual({ cmd: "delete_category", args: { id: 1 } });
  });

  test("can cancel category deletion", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: [WORK_CATEGORY],
      get_categorization_rules: [],
    });

    await page.goto("/categories");
    await page.click(`[data-category-id="${WORK_CATEGORY.id}"] button[aria-label="Delete category Work"]`);
    await expect(page.locator("text=Are you sure you want to delete \"Work\"?")).toBeVisible();

    await page.click("button:has-text('Cancel')");
    await expect(page.locator("text=Are you sure you want to delete \"Work\"?")).not.toBeVisible();
  });

  test("rule requires at least one pattern", async ({ page }) => {
    let createCalls = 0;
    await mockTauriIPC(page, {
      get_categories: CATEGORIES,
      get_categorization_rules: [],
      create_categorization_rule: async () => {
        createCalls++;
        return { ...RULE_1, id: 99 };
      },
    });

    await page.goto("/categories");
    await page.click("button:has-text('New Rule')");
    await page.fill("#rule-app", "");
    await page.fill("#rule-process", "");
    await page.fill("#rule-title", "");
    await page.click("button:has-text('Save')");

    await expect(
      page.locator("text=At least one pattern (app, process, or title) must be non-empty.")
    ).toBeVisible();
    expect(createCalls).toBe(0);
  });

  test("can create a new rule with valid inputs", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: CATEGORIES,
      get_categorization_rules: [],
      create_categorization_rule: {
        id: 99,
        priority: 50,
        appPattern: "Firefox",
        processPattern: "",
        titlePattern: "Mozilla Firefox",
        categoryId: 2,
      },
    });

    await page.goto("/categories");
    await page.click("button:has-text('New Rule')");
    await page.fill("#rule-priority", "50");
    await page.selectOption("#rule-category", "2"); // Meetings
    await page.fill("#rule-app", "Firefox");
    await page.fill("#rule-title", "Mozilla Firefox");
    await page.click("button:has-text('Save')");

    await expect(page.locator("text=Created categorization rule.")).toBeVisible();

    const calls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    const createCall = calls.find((c: any) => c.cmd === "create_categorization_rule");
    expect(createCall).toEqual({
      cmd: "create_categorization_rule",
      args: {
        priority: 50,
        appPattern: "Firefox",
        processPattern: "",
        titlePattern: "Mozilla Firefox",
        categoryId: 2,
      },
    });
  });

  test("deletes a rule after confirmation", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: CATEGORIES,
      get_categorization_rules: RULES,
      delete_categorization_rule: null,
    });

    await page.goto("/categories");
    await page.click(`[data-rule-id="${RULE_1.id}"] button[aria-label="Delete rule"]`);

    await expect(page.locator("text=Are you sure you want to delete \"Slack\"?")).toBeVisible();

    let calls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    let deleteCalls = calls.filter((c: any) => c.cmd === "delete_categorization_rule");
    expect(deleteCalls).toHaveLength(0);

    await page.click("button:has-text('Delete')");
    await expect(page.locator("text=Deleted rule \"Slack\".")).toBeVisible();

    calls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    deleteCalls = calls.filter((c: any) => c.cmd === "delete_categorization_rule");
    expect(deleteCalls).toHaveLength(1);
    expect(deleteCalls[0]).toEqual({ cmd: "delete_categorization_rule", args: { id: 10 } });
  });

  test("backfill with zero rows shows correct message", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: CATEGORIES,
      get_categorization_rules: RULES,
      backfill_categorization: 0,
    });

    await page.goto("/categories");
    await page.click("button:has-text('Run Backfill')");

    await expect(page.locator("text=No rows needed re-categorization.")).toBeVisible();

    const calls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    const backfillCalls = calls.filter((c: any) => c.cmd === "backfill_categorization");
    expect(backfillCalls).toHaveLength(1);
  });

  test("backfill with rows shows count", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: CATEGORIES,
      get_categorization_rules: RULES,
      backfill_categorization: 42,
    });

    await page.goto("/categories");
    await page.click("button:has-text('Run Backfill')");

    await expect(page.locator("text=Re-categorized 42 row(s).")).toBeVisible();
  });

  test("backfill error is displayed", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: CATEGORIES,
      get_categorization_rules: RULES,
      backfill_categorization: { __throws: "Database connection lost" },
    });

    await page.goto("/categories");
    await page.click("button:has-text('Run Backfill')");

    await expect(page.locator("text=Database connection lost")).toBeVisible();
  });

  test("category delete refreshes both stores", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: CATEGORIES,
      get_categorization_rules: RULES,
      delete_category: null,
    });

    await page.goto("/categories");

    // Wait for initial load to complete
    await expect(page.locator(`[data-category-id="${WORK_CATEGORY.id}"]`)).toBeVisible();

    const initialCalls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    const initialCatCalls = initialCalls.filter((c: any) => c.cmd === "get_categories").length;
    const initialRuleCalls = initialCalls.filter((c: any) => c.cmd === "get_categorization_rules").length;

    await page.click(`[data-category-id="${WORK_CATEGORY.id}"] button[aria-label="Delete category Work"]`);
    await page.click("button:has-text('Delete')");

    // Wait for the delete to complete and refresh to happen
    await expect(page.locator("text=Deleted category \"Work\".")).toBeVisible();

    const finalCalls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    const finalCatCalls = finalCalls.filter((c: any) => c.cmd === "get_categories").length;
    const finalRuleCalls = finalCalls.filter((c: any) => c.cmd === "get_categorization_rules").length;

    // After delete, both stores should have been refreshed
    expect(finalCatCalls).toBeGreaterThan(initialCatCalls);
    expect(finalRuleCalls).toBeGreaterThan(initialRuleCalls);
  });

  test("New Rule is disabled when no categories exist", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: [],
      get_categorization_rules: [],
    });

    await page.goto("/categories");
    // Wait for the empty state first: the button is also disabled while
    // categories are loading, so a bare toBeDisabled could pass during the
    // loading phase and hide a regression in the empty-categories guard.
    await expect(page.locator("text=No categories yet")).toBeVisible();
    // Without any category to route to, the rule form cannot be opened.
    await expect(page.locator("button:has-text('New Rule')")).toBeDisabled();
  });

  test("rule form cannot save without category selection", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: CATEGORIES,
      get_categorization_rules: RULES,
    });

    await page.goto("/categories");
    await page.click("button:has-text('New Rule')");
    // Pick the "Select a category..." option — the one that binds a null
    // categoryId, which is the guard saveRule actually checks.
    await page.selectOption("#rule-category", {
      label: "Select a category...",
    });
    await page.fill("#rule-app", "Slack");
    await page.click("button:has-text('Save')");

    await expect(
      page.locator("text=Category selection is required.")
    ).toBeVisible();
    const calls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    expect(
      calls.filter((c: any) => c.cmd === "create_categorization_rule")
    ).toHaveLength(0);
  });

  test("rule priority must be a whole number", async ({ page }) => {
    await mockTauriIPC(page, {
      get_categories: CATEGORIES,
      get_categorization_rules: RULES,
    });

    await page.goto("/categories");
    await page.click("button:has-text('New Rule')");
    // "1.5" used to be silently truncated to priority 1 by parseInt.
    await page.fill("#rule-priority", "1.5");
    await page.fill("#rule-app", "Slack");
    await page.click("button:has-text('Save')");

    await expect(
      page.locator("text=Priority must be a whole number.")
    ).toBeVisible();
    const calls = await page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
    expect(
      calls.filter((c: any) => c.cmd === "create_categorization_rule")
    ).toHaveLength(0);
  });

  test("category save rejection keeps the form open and shows the error", async ({
    page,
  }) => {
    await mockTauriIPC(page, {
      get_categories: CATEGORIES,
      get_categorization_rules: RULES,
      create_category: { __throws: "A category with that name already exists" },
    });

    await page.goto("/categories");
    await page.click("button:has-text('New Category')");
    await page.fill("#category-name", "Work");
    await page.click("button:has-text('Save')");

    // The backend rejection surfaces and no false success is shown: the
    // form stays open with the typed value intact.
    await expect(
      page.locator("text=A category with that name already exists")
    ).toBeVisible();
    // The rejection path resets the in-flight flag: Save is operable again
    // (a stuck "Saving..." would mean the finally block never ran).
    await expect(page.locator("button:has-text('Save')")).toBeEnabled();
    await expect(page.locator("#category-name")).toBeVisible();
    await expect(page.locator("#category-name")).toHaveValue("Work");
  });
});