import type { Page, Route } from "@playwright/test";

export type Scenario = Record<string, unknown>;

/**
 * Zeroed `get_dashboard_summary` response (roadmap item 23): the dashboard
 * card renders its empty state, so scenarios that do not exercise the
 * dashboard stay free of its text — and of the unmocked-command throw.
 */
export const EMPTY_DASHBOARD = {
  totalMs: 0,
  activeMs: 0,
  idleMs: 0,
  prevTotalMs: 0,
  topApps: [],
  topCategories: [],
};

/**
 * Builds the bootstrap injected into every document response:
 *
 * 1. an inline classic script stores the scenario (plain JSON) on `window`;
 * 2. an inline module script imports `mockIPC`/`mockWindows` straight from
 *    `node_modules/@tauri-apps/api/mocks.js` and installs the mocks with
 *    `shouldMockEvents`, so `invoke`, `listen` and `emit` all work offline.
 *
 * Every invoke is also recorded into `window.__E2E_CALLS__` (command name and
 * arguments) *before* the scenario lookup, so tests can assert on exactly what
 * the app sent — including calls whose response is a canned value.
 *
 * A scenario value of the shape `{ __throws: "message" }` makes that command
 * reject with the bare string `"message"` — matching production, where every
 * command returns `Result<T, String>` and Tauri rejects the JS promise with
 * that `Err(String)` payload as-is (no "Error: " prefix). Failure paths
 * (save errors, retry and skip behaviour) are testable instead of only the
 * happy path, and the app's `String(err)` handling sees exactly what it sees
 * in production.
 *
 * Module scripts execute in document order, and this block sits at the top of
 * `<head>`, so the mocks are always in place before the SvelteKit entry module
 * runs — no races, no queuing shims. The path stays inside Vite's serving
 * allow list (SvelteKit only permits `src`, `.svelte-kit` and `node_modules`).
 */
function bootstrapScript(scenario: Scenario): string {
  // Escape `<` so the JSON can never terminate the inline script early.
  const json = JSON.stringify(scenario).replace(/</g, "\\u003c");
  return (
    "<script>window.__E2E_SCENARIO__ = " +
    json +
    ";</script>" +
    '<script type="module">' +
    'import { mockIPC, mockWindows } from "/node_modules/@tauri-apps/api/mocks.js";' +
    'mockWindows("main");' +
    "window.__E2E_CALLS__ = [];" +
    "mockIPC((cmd, args) => {" +
    "  window.__E2E_CALLS__.push({ cmd, args: args ?? null });" +
    "  const scenario = window.__E2E_SCENARIO__ ?? {};" +
    "  if (!(cmd in scenario)) {" +
    '    throw new Error(`[e2e] No mock defined for command "${cmd}" (defined: ${Object.keys(scenario).join(", ") || "none"})`);' +
    "  }" +
    "  const value = scenario[cmd];" +
    "  if (value !== null && typeof value === 'object' && typeof value.__throws === 'string') {" +
    "    return Promise.reject(value.__throws);" +
    "  }" +
    "  return value;" +
    "}, { shouldMockEvents: true });" +
    "window.__E2E__ = {" +
    '  emit: (event, payload) => window.__TAURI_INTERNALS__.invoke("plugin:event|emit", { event, payload }),' +
    "};" +
    "</script>"
  );
}

/**
 * Makes every document response serve the app with the Tauri IPC mocks
 * installed before application code runs, driven by `scenario`
 * (command name → canned response).
 */
export async function mockTauriIPC(page: Page, scenario: Scenario): Promise<void> {
  await page.route("**/*", async (route: Route) => {
    const request = route.request();
    if (request.resourceType() !== "document") {
      await route.fallback();
      return;
    }

    const response = await route.fetch();
    const html = await response.text();
    const bootstrap = bootstrapScript(scenario);

    const body = html.replace("<head>", `<head>${bootstrap}`);
    if (body === html) {
      // Fail loudly instead of serving an unmocked page that would fail
      // later with cryptic invoke errors.
      throw new Error(
        "[e2e] Bootstrap injection failed: document HTML contains no '<head>' tag"
      );
    }

    const headers: Record<string, string> = { ...response.headers() };
    delete headers["content-length"];
    headers["content-type"] = "text/html; charset=utf-8";

    await route.fulfill({
      status: response.status(),
      headers,
      body,
    });
  });
}

/**
 * Updates canned scenario responses mid-session, as if the backend state
 * changed. Keys are merged into the existing scenario (shallow, per command),
 * so a test can prime `set_settings` to return the document it is about to
 * persist before triggering the UI action that saves it.
 */
export async function updateScenario(page: Page, updates: Scenario): Promise<void> {
  await page.evaluate((updates: Scenario) => {
    const w = window as unknown as { __E2E_SCENARIO__?: Scenario };
    if (!w.__E2E_SCENARIO__) {
      throw new Error("E2E mock bootstrap did not run — was mockTauriIPC called?");
    }
    Object.assign(w.__E2E_SCENARIO__, updates);
  }, updates);
}

/**
 * Emits a Tauri event into the page. Dispatched through the mocked event
 * plugin, so components listening via `listen()` receive it.
 */
export async function emitEvent(page: Page, event: string, payload: unknown): Promise<void> {
  await page.evaluate(
    async ({ event, payload }) => {
      const w = window as unknown as {
        __E2E__?: { emit(event: string, payload: unknown): Promise<void> };
      };
      if (!w.__E2E__) {
        throw new Error("E2E mock bootstrap did not run — was mockTauriIPC called?");
      }
      await w.__E2E__.emit(event, payload);
    },
    { event, payload }
  );
}