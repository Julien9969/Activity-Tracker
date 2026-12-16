import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { EMPTY_DASHBOARD, mockTauriIPC } from "./helpers";

/**
 * E2E tests for roadmap item 42 (accessibility).
 *
 * Two automated guarantees per the acceptance criteria:
 *  1. Every visible interactive element on every route has an accessible
 *     name (aria-label, aria-labelledby, an associated <label>, a wrapping
 *     <label>, or — for links and buttons — non-empty text).
 *  2. Keyboard navigation: the main actions on the categories page are
 *     reachable by Tab and can be activated with Enter, the search form
 *     runs its query from the keyboard, and the delete confirmation
 *     behaves like a proper modal dialog (role, aria-modal, labelled
 *     title/description, initial focus on the safe action, Tab wrapped
 *     inside the dialog, Escape cancels, focus returns to the trigger or
 *     its fallback).
 *
 * The visual/contrast audit cannot be asserted meaningfully in the mocked
 * environment and lives in MANUAL_CHECKS.md instead.
 */

const WORK_CATEGORY = {
  id: 1,
  name: "Work",
  color: "#3b82f6",
  productivityLevel: "productive",
};

const RULE_1 = {
  id: 10,
  priority: 10,
  appPattern: "Slack",
  processPattern: "slack.exe",
  titlePattern: "",
  categoryId: 1,
};

const PERSISTED_SETTINGS = {
  activeWindowTracking: true,
  idleTimeoutSeconds: 600,
  excludedApps: [],
  excludedTitlePatterns: [],
  recordWindowTitles: true,
  fullscreenAndAudioCountAsActive: false,
  retentionDays: 0,
};

/** Every route, with the minimal IPC scenario that renders its content. */
const ROUTES: Array<{
  path: string;
  ready: string;
  scenario: Record<string, unknown>;
}> = [
  {
    path: "/",
    // The dashboard has no h1; its App Usage card is the stable landmark.
    ready: "App Usage",
    scenario: {
      get_daily_totals: [],
      get_grouped_data: [{ name: "Code", totalMs: 600_000 }],
      get_dashboard_summary: EMPTY_DASHBOARD,
    },
  },
  {
    path: "/timeline",
    ready: "Timeline",
    scenario: { get_timeline_sessions: [], get_grouped_data: [] },
  },
  {
    path: "/trends",
    ready: "Trends",
    scenario: { get_trends_sessions: [] },
  },
  {
    path: "/weekly",
    ready: "Weekly report",
    scenario: {
      get_weekly_report: {
        days: [],
        totalMs: 0,
        activeMs: 0,
        idleMs: 0,
        prevTotalMs: 0,
        topApps: [],
        topCategories: [],
      },
    },
  },
  {
    path: "/categories",
    ready: "Categories & Rules",
    scenario: {
      get_categories: [WORK_CATEGORY],
      get_categorization_rules: [RULE_1],
    },
  },
  {
    path: "/categories/Work",
    // The detail page resolves the route name against get_categories,
    // then loads this category's sessions. The ready marker is the empty
    // state, which only renders once both loads have finished — the h1
    // name would be satisfiable while the page is still loading.
    ready: "No tracked activity for this category",
    scenario: {
      get_categories: [WORK_CATEGORY],
      get_category_sessions: [],
    },
  },
  {
    path: "/apps/Code",
    ready: "No tracked activity for this app",
    scenario: { get_app_sessions: [] },
  },
  {
    path: "/focus",
    ready: "Focus",
    scenario: { get_current_activity: null },
  },
  {
    path: "/search",
    ready: "Search",
    scenario: { search_activity: [] },
  },
  {
    path: "/settings",
    ready: "Settings",
    scenario: {
      get_settings: PERSISTED_SETTINGS,
      get_autostart_status: false,
    },
  },
];

/**
 * Describes every visible interactive element that has no accessible name.
 * Resolution order mirrors the accessible-name computation closely enough
 * for this app: aria-label, aria-labelledby, <label for>, wrapping <label>,
 * then text content for links/buttons/role=button.
 */
async function unlabeledInteractive(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const describe = (el: Element): string => {
      const tag = el.tagName.toLowerCase();
      const id = el.id ? `#${el.id}` : "";
      const cls = (el.getAttribute("class") ?? "").split(/\s+/).slice(0, 3).join(".");
      return `${tag}${id}${cls ? `.${cls}` : ""}`;
    };

    const isVisible = (el: Element): boolean => {
      const he = el as HTMLElement;
      if (he.closest('[aria-hidden="true"], [inert]')) return false;
      const style = getComputedStyle(he);
      if (style.display === "none" || style.visibility === "hidden") return false;
      return he.getClientRects().length > 0;
    };

    const textOf = (el: Element | null | undefined): string =>
      (el?.textContent ?? "").replace(/\s+/g, " ").trim();

    const accessibleName = (el: Element): string => {
      const ariaLabel = (el.getAttribute("aria-label") ?? "").trim();
      if (ariaLabel) return ariaLabel;

      const labelledBy = el.getAttribute("aria-labelledby");
      if (labelledBy) {
        const joined = labelledBy
          .split(/\s+/)
          .map((id) => textOf(document.getElementById(id)))
          .filter(Boolean)
          .join(" ");
        if (joined) return joined;
      }

      const id = el.id;
      if (id) {
        const label = document.querySelector(`label[for="${CSS.escape(id)}"]`);
        if (textOf(label)) return textOf(label);
      }

      if (textOf(el.closest("label"))) return textOf(el.closest("label"));

      const tag = el.tagName.toLowerCase();
      if (
        tag === "button" ||
        tag === "a" ||
        tag === "summary" ||
        el.getAttribute("role") === "button" ||
        el.getAttribute("role") === "link"
      ) {
        const own = textOf(el);
        if (own) return own;
      }
      return "";
    };

    const selector = [
      "a",
      "button",
      "input",
      "select",
      "textarea",
      "[role='button']",
      "[role='link']",
      "[role='menuitem']",
      "[role='tab']",
      "[role='checkbox']",
      "[role='switch']",
      "[role='combobox']",
      "[role='slider']",
      "[role='spinbutton']",
      "[role='textbox']",
      "[role='searchbox']",
      // Anything else made focusable by hand still needs a name.
      "[tabindex]:not([tabindex='-1'])",
    ].join(",");

    const problems: string[] = [];
    for (const el of Array.from(document.querySelectorAll(selector))) {
      if (!isVisible(el)) continue;
      if (!accessibleName(el)) problems.push(describe(el));
    }
    return problems;
  });
}

for (const route of ROUTES) {
  test(`${route.path}: every interactive element has an accessible name`, async ({
    page,
  }) => {
    await mockTauriIPC(page, route.scenario);
    await page.goto(route.path);
    // Scope the ready wait to the page's <main>: the same words appear in
    // the sidebar nav (e.g. "Timeline", "Focus"), and matching those
    // would let the sweep run before the route content has rendered.
    await expect(
      page.locator("main").getByText(route.ready).first()
    ).toBeVisible();
    expect(await unlabeledInteractive(page)).toEqual([]);
  });
}

test.describe("keyboard navigation and the delete dialog", () => {
  async function openCategories(
    page: Page,
    overrides: Record<string, unknown> = {}
  ): Promise<void> {
    await mockTauriIPC(page, {
      get_categories: [WORK_CATEGORY],
      get_categorization_rules: [RULE_1],
      delete_category: null,
      ...overrides,
    });
    await page.goto("/categories");
    await expect(page.locator("h1")).toHaveText("Categories & Rules");
  }

  /** Reads the IPC calls recorded by the mock helper. */
  async function ipcCalls(
    page: Page
  ): Promise<Array<{ cmd: string; args: unknown }>> {
    return page.evaluate(() => {
      const w = window as unknown as {
        __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
      };
      return w.__E2E_CALLS__ ?? [];
    });
  }

  /** Presses Tab n times and collects the accessible-ish name of each stop. */
  async function tabThrough(page: Page, n: number): Promise<string[]> {
    const names: string[] = [];
    for (let i = 0; i < n; i++) {
      await page.keyboard.press("Tab");
      const name = await page.evaluate(() => {
        const el = document.activeElement;
        if (!el || el === document.body) return "";
        const labelled =
          el.getAttribute("aria-label") ??
          (el.textContent ?? "").replace(/\s+/g, " ").trim();
        return labelled;
      });
      if (name) names.push(name);
    }
    return names;
  }

  test("main actions are reachable by Tab and activate with Enter", async ({
    page,
  }) => {
    await openCategories(page);

    // The categories page has far fewer than 120 stops (sidebar, title
    // bar, main content; the bits-ui calendar keeps a roving tabindex, so
    // its closed popup contributes none). The generous bound just proves
    // Tab never dead-ends before reaching the main actions.
    const names = await tabThrough(page, 120);
    expect(names).toContain("New Category");
    expect(names).toContain("New Rule");
    expect(names).toContain("Run Backfill");

    // Keyboard activation: Enter on the focused "New Rule" button opens the
    // rule form (which also proves the priority input renders focusably).
    await page.locator("button:has-text('New Rule')").focus();
    await page.keyboard.press("Enter");
    await expect(page.locator("#rule-priority")).toBeVisible();
  });

  test("search form runs its query from the keyboard", async ({ page }) => {
    await mockTauriIPC(page, { search_activity: [] });
    await page.goto("/search");
    const input = page.locator("[data-search-input]");
    await expect(input).toBeVisible();

    // Type the term and submit with Enter — no pointer involved.
    await input.focus();
    await page.keyboard.type("slack");
    await page.keyboard.press("Enter");

    // Submitting navigates to ?q=…, and the URL effect runs the search.
    await expect(page).toHaveURL(/\/search\?q=slack$/);
    await expect(page.locator("[data-search-empty]")).toContainText(
      "No matches"
    );

    const calls = await ipcCalls(page);
    expect(
      calls
        .filter((c) => c.cmd === "search_activity")
        .map((c) => c.args)
    ).toEqual([expect.objectContaining({ term: "slack" })]);
  });

  test("delete dialog is a labelled modal; Escape cancels and restores focus", async ({
    page,
  }) => {
    await openCategories(page);

    const trigger = page.locator(
      '[data-category-id="1"] button[aria-label="Delete category Work"]'
    );
    await trigger.focus();
    await page.keyboard.press("Enter");

    const dialog = page.getByRole("dialog");
    await expect(dialog).toBeVisible();
    await expect(dialog).toHaveAttribute("aria-modal", "true");
    await expect(dialog).toHaveAccessibleName("Delete category?");
    await expect(page.locator("#delete-dialog-desc")).toContainText('delete "Work"');

    // Initial focus lands on the safe action, not the destructive one.
    await expect(page.locator("button[data-modal-cancel]")).toBeFocused();

    // Escape cancels; the dialog unmounts and focus returns to the trigger.
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(trigger).toBeFocused();
  });

  test("delete dialog: Tab wraps inside the dialog and Enter confirms", async ({
    page,
  }) => {
    await openCategories(page);

    const trigger = page.locator(
      '[data-category-id="1"] button[aria-label="Delete category Work"]'
    );
    await trigger.focus();
    await page.keyboard.press("Enter");
    await expect(page.getByRole("dialog")).toBeVisible();
    await expect(page.locator("button[data-modal-cancel]")).toBeFocused();

    const deleteButton = page
      .getByRole("dialog")
      .getByRole("button", { name: "Delete", exact: true });

    // Shift+Tab from Cancel (the last control) reaches Delete (the
    // first) — and Shift+Tab again wraps back to Cancel instead of
    // escaping the dialog into the page behind.
    await page.keyboard.press("Shift+Tab");
    await expect(deleteButton).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(page.locator("button[data-modal-cancel]")).toBeFocused();

    // Tab from Cancel (the last control) wraps back to Delete rather
    // than walking out of the dialog.
    await page.keyboard.press("Tab");
    await expect(deleteButton).toBeFocused();

    await page.keyboard.press("Enter");

    await expect(page.locator("text=Deleted category \"Work\".")).toBeVisible();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    // The deleted category's row (and its delete button) leaves the list,
    // so focus cannot return to the trigger; it falls back to the New
    // Category button rather than dropping to <body>.
    await expect(
      page.locator("button:has-text('New Category')")
    ).toBeFocused();

    const calls = await ipcCalls(page);
    expect(
      calls.filter((c) => c.cmd === "delete_category")
    ).toEqual([{ cmd: "delete_category", args: { id: 1 } }]);
  });

  test("delete dialog: a rejected delete keeps the dialog open and refocuses Cancel", async ({
    page,
  }) => {
    await openCategories(page, {
      delete_category: { __throws: "database is locked" },
    });

    const trigger = page.locator(
      '[data-category-id="1"] button[aria-label="Delete category Work"]'
    );
    await trigger.focus();
    await page.keyboard.press("Enter");
    await expect(page.locator("button[data-modal-cancel]")).toBeFocused();

    const deleteButton = page
      .getByRole("dialog")
      .getByRole("button", { name: "Delete", exact: true });
    await deleteButton.focus();
    await page.keyboard.press("Enter");

    // The failure surfaces, the dialog stays open, and focus returns to
    // Cancel — disabling the focused Delete button at request start had
    // dropped it to <body>.
    await expect(page.getByText("Error: database is locked")).toBeVisible();
    await expect(page.getByRole("dialog")).toBeVisible();
    await expect(page.locator("button[data-modal-cancel]")).toBeFocused();

    const calls = await ipcCalls(page);
    expect(
      calls.filter((c) => c.cmd === "delete_category")
    ).toEqual([{ cmd: "delete_category", args: { id: 1 } }]);
  });
});