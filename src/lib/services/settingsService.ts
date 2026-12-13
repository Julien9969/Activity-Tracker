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
};

/** Matches `Settings::default()` in Rust — the document a fresh database returns. */
export const DEFAULT_SETTINGS: Settings = {
  activeWindowTracking: true,
  idleTimeoutSeconds: 300,
  excludedApps: [],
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