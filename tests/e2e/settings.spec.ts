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
  retentionDays: 0,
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

test("the idle timeout slider persists through set_settings", async ({ page }) => {
  await openSettings(page);

  // The persisted document says 600 s; the badge shows it as 10 min and
  // the thumb carries the accessible name (bits-ui puts aria-label on the
  // thumb, not the root).
  await expect(page.getByText("10 min")).toBeVisible();
  const thumb = page.getByRole("slider", { name: "Idle timeout (minutes)" });
  await expect(thumb).toBeVisible();

  // Prime set_settings like the real backend: it persists the document and
  // returns it. Without this the call rejects ("No mock defined") and the
  // save chain rolls the slider back — the poll below would still see the
  // 660 s attempt, but the badge would snap back to 10 min.
  await updateScenario(page, {
    set_settings: { ...PERSISTED, idleTimeoutSeconds: 660 },
  });

  // One step right → 11 min → the auto-save chain writes 660 s back.
  await thumb.press("ArrowRight");
  await expect
    .poll(async () => (await settingsSaves(page)).some((s) => s.idleTimeoutSeconds === 660))
    .toBe(true);
  await expect(page.getByText("11 min")).toBeVisible();
  await expect(page.getByText("10 min")).toHaveCount(0);
});

test("the settings page carries no dead template controls", async ({ page }) => {
  await openSettings(page);

  // Positive control: the page rendered.
  await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();

  // Roadmap item 47: the template's "Daily Goals & Limits" card was dead
  // scaffold — two static inputs with no binding and a "Create New Goal"
  // button with no handler. It is gone; the real goals API is backend-side
  // (roadmap items 32–34, temp-DB tested).
  await expect(page.getByLabel("Productive work target time")).toHaveCount(0);
  await expect(page.getByLabel("Entertainment limit time")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Create New Goal" })).toHaveCount(0);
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
    retentionDays: 0,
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
    retentionDays: 0,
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
    retentionDays: 0,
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

test("the data retention period persists through set_settings", async ({ page }) => {
  await openSettings(page);
  const input = page.getByLabel("Data retention (days)");
  // The persisted document keeps everything (0 = off), and the field shows it.
  await expect(input).toHaveValue("0");

  await updateScenario(page, { set_settings: { ...PERSISTED, retentionDays: 30 } });

  await input.fill("30");
  await expect
    .poll(async () => (await settingsSaves(page)).some((s) => s.retentionDays === 30))
    .toBe(true);
  // The rest of the document travels unchanged alongside the new period.
  expect((await settingsSaves(page)).at(-1)).toEqual({ ...PERSISTED, retentionDays: 30 });
  await expect(input).toHaveValue("30");

  // Clearing the field means "off" (0) — never NaN, null or a skipped save.
  await input.fill("");
  await expect
    .poll(async () => (await settingsSaves(page)).some((s) => s.retentionDays === 0))
    .toBe(true);
});

test("deleting everything requires an explicit confirmation", async ({ page }) => {
  await openSettings(page);
  await updateScenario(page, { delete_all_entries: 3 });

  await page.getByRole("button", { name: "Delete Everything" }).click();

  // The confirmation is shown …
  await expect(page.getByText("Delete ALL recorded activity?")).toBeVisible();
  // … but nothing has been deleted yet.
  expect((await ipcCalls(page)).filter((c) => c.cmd === "delete_all_entries")).toHaveLength(0);

  // Cancel dismisses the confirmation without any IPC call.
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByText("Delete ALL recorded activity?")).toHaveCount(0);
  expect((await ipcCalls(page)).filter((c) => c.cmd === "delete_all_entries")).toHaveLength(0);

  // Confirming runs the delete exactly once and reports the count.
  await page.getByRole("button", { name: "Delete Everything" }).click();
  await page.getByRole("button", { name: "Confirm Delete" }).click();
  await expect
    .poll(async () => {
      return (await ipcCalls(page)).filter((c) => c.cmd === "delete_all_entries").length;
    })
    .toBe(1);
  await expect(page.getByText("Deleted 3 rows.")).toBeVisible();
});

test("deleting a date range sends local midnight boundaries after confirmation", async ({
  page,
}) => {
  await openSettings(page);
  await updateScenario(page, { delete_entries_between: 2 });

  await page.getByRole("button", { name: "Delete Date Range" }).click();

  // An incomplete range is rejected before any confirmation or IPC call.
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByText("Pick both a start and an end date.")).toBeVisible();
  expect(
    (await ipcCalls(page)).filter((c) => c.cmd === "delete_entries_between")
  ).toHaveLength(0);

  // An inverted range is rejected too.
  await page.getByLabel("Delete range from").fill("2026-01-07");
  await page.getByLabel("Delete range to").fill("2026-01-05");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByText("The end date must not be before the start date.")).toBeVisible();
  expect(
    (await ipcCalls(page)).filter((c) => c.cmd === "delete_entries_between")
  ).toHaveLength(0);

  // A valid range leads to the confirmation step.
  await page.getByLabel("Delete range from").fill("2026-01-05");
  await page.getByLabel("Delete range to").fill("2026-01-07");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByText("Delete all activity from 2026-01-05 to 2026-01-07?")).toBeVisible();
  expect(
    (await ipcCalls(page)).filter((c) => c.cmd === "delete_entries_between")
  ).toHaveLength(0);

  await page.getByRole("button", { name: "Confirm Delete" }).click();

  // The command carries local midnight of `from` and of the day after `to`
  // (computed in the page's own timezone), and nothing else is deleted.
  await expect
    .poll(async () => {
      const calls = (await ipcCalls(page)).filter((c) => c.cmd === "delete_entries_between");
      if (calls.length !== 1) return false;
      const args = calls[0].args as { startTimeMs: number; endTimeMs: number };
      const expected = await page.evaluate(() => ({
        start: new Date("2026-01-05T00:00:00").getTime(),
        end: new Date("2026-01-08T00:00:00").getTime(),
      }));
      return args.startTimeMs === expected.start && args.endTimeMs === expected.end;
    })
    .toBe(true);
  await expect(page.getByText("Deleted 2 rows.")).toBeVisible();
});

test("deleting by app requires an explicit confirmation", async ({ page }) => {
  await openSettings(page);
  await updateScenario(page, { delete_entries_for_app: 1 });

  await page.getByRole("button", { name: "Delete by App" }).click();

  // An empty app name is rejected before any confirmation or IPC call.
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByText("Type the app name to delete.")).toBeVisible();
  expect(
    (await ipcCalls(page)).filter((c) => c.cmd === "delete_entries_for_app")
  ).toHaveLength(0);

  // A named app leads to the confirmation step …
  await page.getByLabel("App name to delete").fill("Spotify.exe");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByText('Delete all activity for "Spotify.exe"?')).toBeVisible();

  // … and confirming deletes exactly that app, reported in the singular.
  await page.getByRole("button", { name: "Confirm Delete" }).click();
  await expect
    .poll(async () => {
      const calls = (await ipcCalls(page)).filter((c) => c.cmd === "delete_entries_for_app");
      return (
        calls.length === 1 &&
        (calls[0].args as { appName: string }).appName === "Spotify.exe"
      );
    })
    .toBe(true);
  await expect(page.getByText("Deleted 1 row.")).toBeVisible();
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

// --- Roadmap item 43: the settings failures are visible, not console-only ---

test("a failed load shows a visible error banner and retry recovers", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_settings: { __throws: "settings exploded" },
    get_autostart_status: false,
  });
  await page.goto("/settings");

  // The failure is on the page, not just in the console.
  const banner = page.getByRole("alert");
  await expect(banner).toContainText("Could not load settings: settings exploded");

  // The placeholder guard still holds while the banner is up: nothing was
  // written over the (unknown) real document.
  expect((await ipcCalls(page)).filter((c) => c.cmd === "set_settings")).toHaveLength(0);

  // The backend recovers: "Try again" re-runs the loads, the document
  // renders, and the banner clears.
  await updateScenario(page, { get_settings: PERSISTED });
  await page.getByRole("button", { name: "Try again" }).click();

  await expect(banner).toHaveCount(0);
  await expect(page.getByText("10 min")).toBeVisible();
  // The recovered UI mirrors the loaded document exactly, so the auto-save
  // effect has nothing to write — no placeholder document is persisted.
  expect((await ipcCalls(page)).filter((c) => c.cmd === "set_settings")).toHaveLength(0);
});

test("a failed save shows a visible error banner next to the rollback", async ({
  page,
}) => {
  await openSettings(page);
  await updateScenario(page, { set_settings: { __throws: "disk full" } });

  await page.getByRole("switch", { name: "Active Window Tracking" }).click();

  await expect(page.getByRole("alert")).toContainText("Could not save settings: disk full");
  // The rollback contract is unchanged: the switch returns to the persisted
  // document while the banner explains the failure.
  await expect(page.getByRole("switch", { name: "Active Window Tracking" })).toHaveAttribute(
    "aria-checked",
    "true"
  );

  // A later successful save clears the banner.
  await updateScenario(page, {
    set_settings: { ...PERSISTED, activeWindowTracking: false },
  });
  await page.getByRole("switch", { name: "Active Window Tracking" }).click();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(page.getByRole("switch", { name: "Active Window Tracking" })).toHaveAttribute(
    "aria-checked",
    "false"
  );
});

test("a failed autostart status read is visible and writes nothing on mount", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_settings: PERSISTED,
    get_autostart_status: { __throws: "registry read failed" },
  });
  await page.goto("/settings");

  // The settings half loaded fine; the banner is about the autostart read.
  await expect(page.getByRole("alert")).toContainText(
    "Could not read the startup status: registry read failed"
  );
  await expect(page.getByText("10 min")).toBeVisible();

  // The placeholder must not be written back as a "fix": the write effect
  // treats the placeholder as the sync baseline, so no set_autostart call
  // fires on mount.
  await page.waitForTimeout(300);
  const calls = await ipcCalls(page);
  expect(calls.filter((c) => c.cmd === "set_autostart")).toHaveLength(0);
  expect(calls.filter((c) => c.cmd === "set_settings")).toHaveLength(0);
});

test("a failed autostart toggle is visible and rolls the switch back", async ({
  page,
}) => {
  await openSettings(page);
  await updateScenario(page, { set_autostart: { __throws: "registry denied" } });

  const toggle = page.getByRole("switch", { name: "Launch on Startup" });
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await toggle.click();

  await expect(page.getByRole("alert")).toContainText(
    "Could not update Launch on Startup: registry denied"
  );
  // The write was actually attempted with the optimistic value — without
  // this the test could not tell a rollback from "no write ever happened".
  const calls = await ipcCalls(page);
  const autostartWrites = calls.filter((c) => c.cmd === "set_autostart");
  expect(autostartWrites).toHaveLength(1);
  expect(autostartWrites[0].args).toEqual({ enabled: true });
  // The switch returns to the last known state while the banner is up.
  await expect(toggle).toHaveAttribute("aria-checked", "false");
});
// --- Roadmap item 14: CSV/JSON export through the native save dialog ---

test("exporting CSV goes through the save dialog and reports the row count", async ({
  page,
}) => {
  await openSettings(page);
  await updateScenario(page, {
    "plugin:dialog|save": "C:\\exports\\activity-export.csv",
    export_activity_csv: 42,
  });

  await page.getByRole("button", { name: "Export CSV" }).click();

  // The dialog was asked for a dated .csv file …
  await expect
    .poll(async () => (await ipcCalls(page)).some((c) => c.cmd === "plugin:dialog|save"))
    .toBe(true);
  const saveCall = (await ipcCalls(page)).find((c) => c.cmd === "plugin:dialog|save");
  const options = (saveCall?.args as { options: Record<string, unknown> })?.options;
  expect(options?.defaultPath).toMatch(/^activity-export-\d{4}-\d{2}-\d{2}\.csv$/);
  expect(options?.filters).toEqual([{ name: "CSV", extensions: ["csv"] }]);

  // … and the export command ran with exactly the chosen path, once.
  await expect
    .poll(async () => (await ipcCalls(page)).filter((c) => c.cmd === "export_activity_csv").length)
    .toBe(1);
  const exportCall = (await ipcCalls(page)).find((c) => c.cmd === "export_activity_csv");
  expect(exportCall?.args).toEqual({ path: "C:\\exports\\activity-export.csv" });
  await expect(
    page.getByText("Exported 42 rows to C:\\exports\\activity-export.csv.")
  ).toBeVisible();
});

test("exporting JSON calls the JSON command with the picked path", async ({ page }) => {
  await openSettings(page);
  await updateScenario(page, {
    "plugin:dialog|save": "C:\\exports\\activity-export.json",
    export_activity_json: 1,
  });

  await page.getByRole("button", { name: "Export JSON" }).click();

  await expect
    .poll(async () => (await ipcCalls(page)).filter((c) => c.cmd === "export_activity_json").length)
    .toBe(1);
  const exportCall = (await ipcCalls(page)).find((c) => c.cmd === "export_activity_json");
  expect(exportCall?.args).toEqual({ path: "C:\\exports\\activity-export.json" });
  expect(
    (await ipcCalls(page)).filter((c) => c.cmd === "export_activity_csv")
  ).toHaveLength(0);
  // Singular count keeps its grammar.
  await expect(page.getByText("Exported 1 row to C:\\exports\\activity-export.json.")).toBeVisible();
});

test("cancelling the save dialog performs no export", async ({ page }) => {
  await openSettings(page);
  await updateScenario(page, { "plugin:dialog|save": null });

  await page.getByRole("button", { name: "Export CSV" }).click();

  // The dialog really opened (and was cancelled by the null answer) …
  await expect
    .poll(async () => (await ipcCalls(page)).some((c) => c.cmd === "plugin:dialog|save"))
    .toBe(true);

  // … so nothing was exported and no status is shown.
  expect((await ipcCalls(page)).filter((c) => c.cmd.startsWith("export_activity"))).toHaveLength(0);
  await expect(page.getByText(/^Exported/)).toHaveCount(0);
});
