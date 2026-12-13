import { expect, test, type Page } from "@playwright/test";
import { mockTauriIPC, updateScenario } from "./helpers";

/**
 * The document the mocked backend persists (roadmap item 6). `set_settings`
 * answers with the same value, so tests assert on the recorded call
 * arguments — what the page actually sent — via `window.__E2E_CALLS__`.
 */
const PERSISTED = {
  activeWindowTracking: true,
  idleTimeoutSeconds: 600,
  excludedApps: ["Spotify.exe"],
  excludedTitlePatterns: [],
  recordWindowTitles: true,
  fullscreenAndAudioCountAsActive: false,
};

type IpcCall = { cmd: string; args: unknown };

async function ipcCalls(page: Page): Promise<IpcCall[]> {
  return page.evaluate(
    () => (window as unknown as { __E2E_CALLS__?: IpcCall[] }).__E2E_CALLS__ ?? []
  );
}

async function settingsSaves(page: Page): Promise<Array<Record<string, unknown>>> {
  const calls = await ipcCalls(page);
  return calls
    .filter((c) => c.cmd === "set_settings")
    .map((c) => (c.args as { settings: Record<string, unknown> }).settings);
}

async function openSettings(page: Page): Promise<void> {
  await mockTauriIPC(page, {
    get_settings: PERSISTED,
    get_autostart_status: false,
  });
  await page.goto("/settings");
}

test("settings page renders the persisted document, not placeholders", async ({ page }) => {
  await openSettings(page);

  // The backend said 600 s and one excluded app: the page must show exactly
  // that (a fake/localStorage-only page would show 5 min and two apps).
  await expect(page.getByText("10 min")).toBeVisible();
  await expect(page.getByText("Spotify.exe", { exact: true })).toBeVisible();
  await expect(page.getByText("Calculator.exe")).toHaveCount(0);
  await expect(page.getByRole("switch", { name: "Active Window Tracking" })).toHaveAttribute(
    "aria-checked",
    "true"
  );

  // The document was fetched through the real command path.
  await expect
    .poll(async () => (await ipcCalls(page)).some((c) => c.cmd === "get_settings"))
    .toBe(true);
});

test("toggling active window tracking writes the change through set_settings", async ({
  page,
}) => {
  await openSettings(page);
  await expect(page.getByRole("switch", { name: "Active Window Tracking" })).toBeVisible();

  // The mocked backend persists the toggle and returns the updated document,
  // like the real `set_settings` does.
  await updateScenario(page, {
    set_settings: { ...PERSISTED, activeWindowTracking: false },
  });

  await page.getByRole("switch", { name: "Active Window Tracking" }).click();

  // The toggle must produce a set_settings call with tracking off.
  await expect
    .poll(async () => {
      const saves = await settingsSaves(page);
      return saves.some((s) => s.activeWindowTracking === false);
    })
    .toBe(true);

  // The rest of the document travels unchanged alongside the toggle.
  const saves = await settingsSaves(page);
  expect(saves.at(-1)).toEqual({
    activeWindowTracking: false,
    idleTimeoutSeconds: 600,
    excludedApps: ["Spotify.exe"],
    excludedTitlePatterns: [],
    recordWindowTitles: true,
    fullscreenAndAudioCountAsActive: false,
  });

  // The persisted response keeps the UI in the off position.
  await expect(page.getByRole("switch", { name: "Active Window Tracking" })).toHaveAttribute(
    "aria-checked",
    "false"
  );
});

test("toggling audio and fullscreen as active writes the change through set_settings", async ({
  page,
}) => {
  await openSettings(page);
  const toggle = page.getByRole("switch", {
    name: "Audio and Fullscreen Count as Active",
  });
  await expect(toggle).toBeVisible();
  await expect(toggle).toHaveAttribute("aria-checked", "false");

  // The mocked backend persists the toggle and returns the updated document,
  // like the real `set_settings` does.
  await updateScenario(page, {
    set_settings: { ...PERSISTED, fullscreenAndAudioCountAsActive: true },
  });

  await toggle.click();

  // The toggle must produce a set_settings call with the media flag on.
  await expect
    .poll(async () => {
      const saves = await settingsSaves(page);
      return saves.some((s) => s.fullscreenAndAudioCountAsActive === true);
    })
    .toBe(true);

  // The rest of the document travels unchanged alongside the toggle.
  const saves = await settingsSaves(page);
  expect(saves.at(-1)).toEqual({
    activeWindowTracking: true,
    idleTimeoutSeconds: 600,
    excludedApps: ["Spotify.exe"],
    excludedTitlePatterns: [],
    recordWindowTitles: true,
    fullscreenAndAudioCountAsActive: true,
  });

  // The persisted response keeps the UI in the on position.
  await expect(toggle).toHaveAttribute("aria-checked", "true");
});

test("turning off window-title recording writes the change through set_settings", async ({
  page,
}) => {
  await openSettings(page);
  const toggle = page.getByRole("switch", { name: "Record Window Titles" });
  await expect(toggle).toBeVisible();
  // The toggle starts on: titles are recorded by default.
  await expect(toggle).toHaveAttribute("aria-checked", "true");

  // The mocked backend persists the toggle and returns the updated document,
  // like the real `set_settings` does.
  await updateScenario(page, {
    set_settings: { ...PERSISTED, recordWindowTitles: false },
  });

  await toggle.click();

  // The toggle must produce a set_settings call with the flag off.
  await expect
    .poll(async () => {
      const saves = await settingsSaves(page);
      return saves.some((s) => s.recordWindowTitles === false);
    })
    .toBe(true);

  // The rest of the document travels unchanged alongside the toggle.
  const saves = await settingsSaves(page);
  expect(saves.at(-1)).toEqual({
    activeWindowTracking: true,
    idleTimeoutSeconds: 600,
    excludedApps: ["Spotify.exe"],
    excludedTitlePatterns: [],
    recordWindowTitles: false,
    fullscreenAndAudioCountAsActive: false,
  });

  // The persisted response keeps the UI in the off position.
  await expect(toggle).toHaveAttribute("aria-checked", "false");
});

test("a persisted off document renders the window-title switch off", async ({ page }) => {
  // The backend already has titles off. The switch must render the persisted
  // value — not the placeholder default — and the page must not write the
  // placeholder `true` back over the user's off state just by loading.
  await mockTauriIPC(page, {
    get_settings: { ...PERSISTED, recordWindowTitles: false },
    get_autostart_status: false,
  });
  await page.goto("/settings");

  const toggle = page.getByRole("switch", { name: "Record Window Titles" });
  await expect(toggle).toHaveAttribute("aria-checked", "false");

  // Give the auto-save effect a chance to fire: nothing may be saved while
  // the UI merely mirrors the loaded document.
  await page.waitForTimeout(500);
  const saves = (await ipcCalls(page)).filter((c) => c.cmd === "set_settings");
  expect(saves).toHaveLength(0);
});

test("removing an excluded app persists the reduced list", async ({ page }) => {
  await openSettings(page);

  // The mocked backend persists the reduced list and returns it, like the
  // real `set_settings` does.
  await updateScenario(page, {
    set_settings: { ...PERSISTED, excludedApps: [] },
  });

  const removeButton = page.getByRole("button", { name: "Remove Spotify.exe" });
  await expect(removeButton).toBeVisible();
  await removeButton.click();

  // Removing the last excluded app must persist an empty list.
  await expect
    .poll(async () => {
      const saves = await settingsSaves(page);
      return saves.some((s) => Array.isArray(s.excludedApps) && s.excludedApps.length === 0);
    })
    .toBe(true);

  // The badge disappears from the UI as well.
  await expect(page.getByText("Spotify.exe", { exact: true })).toHaveCount(0);
});

test("adding an excluded app persists the extended list", async ({ page }) => {
  await openSettings(page);

  // The mocked backend persists the extended list and returns it, like the
  // real `set_settings` does.
  await updateScenario(page, {
    set_settings: { ...PERSISTED, excludedApps: ["Spotify.exe", "Chrome.exe"] },
  });

  await page.getByRole("button", { name: "Add App" }).click();
  const input = page.getByLabel("New excluded app");
  await expect(input).toBeVisible();
  await input.fill("Chrome.exe");
  await input.press("Enter");

  // The new app must travel through set_settings alongside the document.
  await expect
    .poll(async () => {
      const saves = await settingsSaves(page);
      return saves.some(
        (s) =>
          Array.isArray(s.excludedApps) &&
          s.excludedApps.length === 2 &&
          s.excludedApps.includes("Chrome.exe")
      );
    })
    .toBe(true);

  // The badge shows up, and re-adding the same app in a different case is
  // a no-op: no further set_settings call may ever fire (a broken dedupe
  // would produce a 3-entry save, however late it lands).
  await expect(page.getByText("Chrome.exe", { exact: true })).toBeVisible();
  const savesBefore = (await settingsSaves(page)).length;
  await page.getByRole("button", { name: "Add App" }).click();
  const inputAgain = page.getByLabel("New excluded app");
  await inputAgain.fill("spotify.exe");
  await inputAgain.press("Enter");
  await page.waitForTimeout(300);
  const savesAfter = await settingsSaves(page);
  expect(savesAfter).toHaveLength(savesBefore);
  expect(savesAfter.at(-1)?.excludedApps).toEqual(["Spotify.exe", "Chrome.exe"]);
  await expect(page.getByText("Chrome.exe", { exact: true })).toHaveCount(1);
  await expect(page.getByText("Spotify.exe", { exact: true })).toHaveCount(1);
});

test("adding an excluded title pattern persists the extended list", async ({
  page,
}) => {
  await openSettings(page);

  await updateScenario(page, {
    set_settings: {
      ...PERSISTED,
      excludedTitlePatterns: ["Confidential"],
    },
  });

  await page.getByRole("button", { name: "Add Pattern" }).click();
  const input = page.getByLabel("New excluded title pattern");
  await expect(input).toBeVisible();
  await input.fill("Confidential");
  await input.press("Enter");

  // The pattern must travel through set_settings alongside the document.
  await expect
    .poll(async () => {
      const saves = await settingsSaves(page);
      return saves.some(
        (s) =>
          Array.isArray(s.excludedTitlePatterns) &&
          s.excludedTitlePatterns.includes("Confidential")
      );
    })
    .toBe(true);

  // The badge shows up and can be removed again.
  await expect(page.getByText("Confidential", { exact: true })).toBeVisible();
  await updateScenario(page, {
    set_settings: { ...PERSISTED, excludedTitlePatterns: [] },
  });
  await page.getByRole("button", { name: "Remove Confidential" }).click();
  await expect
    .poll(async () => {
      const saves = await settingsSaves(page);
      return saves.some(
        (s) =>
          Array.isArray(s.excludedTitlePatterns) &&
          s.excludedTitlePatterns.length === 0
      );
    })
    .toBe(true);
  await expect(page.getByText("Confidential", { exact: true })).toHaveCount(0);
});

test("a failed settings load never writes placeholder defaults over the real document", async ({
  page,
}) => {
  // `get_settings` is deliberately absent from the scenario, so the mock
  // throws — a transient backend failure on mount.
  await mockTauriIPC(page, { get_autostart_status: false });
  await page.goto("/settings");

  // The failed attempt was made (and recorded) …
  await expect
    .poll(async () => (await ipcCalls(page)).some((c) => c.cmd === "get_settings"))
    .toBe(true);

  // … and the UI now sits on placeholder defaults. Toggling must NOT persist
  // them over the (unknown) real document: no `set_settings` may be sent.
  await page.getByRole("switch", { name: "Active Window Tracking" }).click();
  await expect(page.getByRole("switch", { name: "Active Window Tracking" })).toHaveAttribute(
    "aria-checked",
    "false"
  );
  await page.waitForTimeout(500);
  const saves = (await ipcCalls(page)).filter((c) => c.cmd === "set_settings");
  // Placeholder defaults must not be written when the initial load failed.
  expect(saves).toHaveLength(0);
});

test("a failed save rolls the UI back to the last known-good document", async ({ page }) => {
  await openSettings(page);
  // `set_settings` is absent from the scenario (openSettings defines only
  // get_settings/get_autostart_status), so the save attempt throws like a
  // failing backend.

  await page.getByRole("switch", { name: "Active Window Tracking" }).click();

  // The save was attempted …
  await expect
    .poll(async () => (await ipcCalls(page)).some((c) => c.cmd === "set_settings"))
    .toBe(true);

  // … and the UI rolled back to the persisted document (tracking back on).
  await expect(page.getByRole("switch", { name: "Active Window Tracking" })).toHaveAttribute(
    "aria-checked",
    "true"
  );
});