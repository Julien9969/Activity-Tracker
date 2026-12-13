import { invoke } from "@tauri-apps/api/core";

/**
 * Application settings, persisted by the backend as a single JSON document
 * (roadmap item 6). Field names match the Rust `Settings` struct via serde
 * camelCase, so values round-trip unchanged through `get_settings`/`set_settings`.
 */
export type Settings = {
  activeWindowTracking: boolean;
  idleTimeoutSeconds: number;
  excludedApps: string[];
  /**
   * Window-title patterns (case-insensitive substrings) whose windows are
   * never recorded — roadmap item 10.
   */
  excludedTitlePatterns: string[];
  /**
   * Whether new session rows store the window title — roadmap item 11.
   * Off, only the app name is recorded; the title column stays empty.
   */
  recordWindowTitles: boolean;
  /**
   * When on, audio playback or a fullscreen window makes an otherwise-idle
   * tick count as active (videos, calls) — roadmap item 8.
   */
  fullscreenAndAudioCountAsActive: boolean;
  /**
   * Data retention in days — roadmap item 13. Rows whose session ended more
   * than this many days ago are purged when the app starts and when settings
   * are saved. 0 keeps everything forever (the default).
   */
  retentionDays: number;
};

/** Matches `Settings::default()` in Rust — the document a fresh database returns. */
export const DEFAULT_SETTINGS: Settings = {
  activeWindowTracking: true,
  idleTimeoutSeconds: 300,
  excludedApps: [],
  excludedTitlePatterns: [],
  recordWindowTitles: true,
  fullscreenAndAudioCountAsActive: false,
  retentionDays: 0,
};

/** Reads the persisted settings (defaults on a database that never saved). */
export async function fetchSettings(): Promise<Settings> {
  return invoke<Settings>("get_settings");
}

/**
 * Saves the settings and returns the document as persisted by the backend,
 * so callers can reconcile their state with what was actually stored.
 */
export async function saveSettings(settings: Settings): Promise<Settings> {
  return invoke<Settings>("set_settings", { settings });
}