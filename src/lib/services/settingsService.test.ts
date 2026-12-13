import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it } from "vitest";
import { DEFAULT_SETTINGS, fetchSettings, saveSettings } from "./settingsService";
import type { Settings } from "./settingsService";

afterEach(() => {
  clearMocks();
});

describe("fetchSettings", () => {
  it("calls get_settings and returns the persisted document unchanged", async () => {
    const persisted: Settings = {
      activeWindowTracking: false,
      idleTimeoutSeconds: 900,
      excludedApps: ["Spotify.exe"],
      excludedTitlePatterns: ["confidential"],
      recordWindowTitles: false,
      fullscreenAndAudioCountAsActive: true,
      retentionDays: 30,
    };
    const calls: Array<{ cmd: string; args: unknown }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      return persisted;
    });

    const result = await fetchSettings();

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("get_settings");
    expect(result).toEqual(persisted);
  });

  it("propagates backend errors instead of silently returning defaults", async () => {
    mockIPC(() => {
      throw new Error("Error fetching settings: corrupt document");
    });

    await expect(fetchSettings()).rejects.toThrow("corrupt document");
  });
});

describe("saveSettings", () => {
  it("calls set_settings with the exact document and returns what was persisted", async () => {
    const settings: Settings = {
      activeWindowTracking: true,
      idleTimeoutSeconds: 600,
      excludedApps: ["Spotify.exe", "Calculator.exe"],
      excludedTitlePatterns: [],
      recordWindowTitles: true,
      fullscreenAndAudioCountAsActive: true,
      retentionDays: 14,
    };
    // What the backend returns (e.g. after normalizing) may differ from input.
    const persisted: Settings = { ...settings, idleTimeoutSeconds: 600 };
    const calls: Array<{ cmd: string; args: unknown }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      return persisted;
    });

    const result = await saveSettings(settings);

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("set_settings");
    // The whole document travels under the `settings` argument.
    expect(calls[0].args).toEqual({ settings });
    expect(result).toEqual(persisted);
  });

  it("propagates save failures so callers can roll back", async () => {
    mockIPC(() => {
      throw new Error("Error saving settings: disk full");
    });

    await expect(saveSettings(DEFAULT_SETTINGS)).rejects.toThrow("disk full");
  });
});