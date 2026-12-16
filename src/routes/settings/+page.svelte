<script lang="ts">
  import { Switch } from "$lib/components/ui/switch";
  import { Slider } from "$lib/components/ui/slider";
  import { Button } from "$lib/components/ui/button";
  import { Input } from "$lib/components/ui/input";
  import { Badge } from "$lib/components/ui/badge";
  import * as Card from "$lib/components/ui/card";
  import {
    Briefcase,
    Flag,
    Gamepad2,
    ListChecks,
    Plus,
    CirclePlus,
    Shield,
    SlidersVertical,
    X,
  } from "@lucide/svelte";
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { save } from "@tauri-apps/plugin-dialog";
  import { fetchSettings, saveSettings } from "$lib/services/settingsService";
  import type { Settings } from "$lib/services/settingsService";

  // Persisted settings (roadmap item 6). These are UI state mirrors of the
  // backend document; every change is saved automatically and rolled back on
  // failure, so there is no Save/Discard flow to get out of sync.
  let activeWindowTracking = $state(true);
  let idleTimeoutMinutes = $state([5]);
  let excludedApps = $state<string[]>([]);
  let excludedTitlePatterns = $state<string[]>([]);
  let recordWindowTitles = $state(true);
  let mediaCountsAsActive = $state(false);
  // Data retention in days (roadmap item 13): mirror of the backend
  // `retentionDays`, kept as a string so an empty input can mean "off"
  // (0 = keep everything). Parsed in currentSettings().
  let retentionInput = $state("0");

  // Inline "add" flows for the exclusion lists (roadmap item 10): clicking
  // the add button reveals a text input; Enter (or the confirm button)
  // trims, ignores blanks and duplicates, and persists through the same
  // auto-save chain as every other setting. Escape cancels.
  let addingApp = $state(false);
  let newAppName = $state("");
  let addingPattern = $state(false);
  let newPatternName = $state("");

  let autostartEnabled = $state(false);

  let autostartLoaded = $state(false);
  let settingsLoaded = $state(false);

  let lastSyncedAutostart = $state<boolean | null>(null);
  let lastSyncedSettings = $state<Settings | null>(null);

  // Visible failure state for the whole page (roadmap item 43): every async
  // operation here used to fail silently into console.error. The banner is
  // a single slot, so when both halves fail the latest failure is the one
  // shown; `domain` scopes clearing, so a success in one half never hides
  // the other half's error. "Try again" re-runs both loads.
  let settingsError = $state<{
    domain: "settings" | "autostart";
    text: string;
  } | null>(null);

  function failSettings(error: unknown, context: string) {
    settingsError = { domain: "settings", text: `${context}: ${String(error)}` };
  }

  function failAutostart(error: unknown, context: string) {
    settingsError = { domain: "autostart", text: `${context}: ${String(error)}` };
  }

  function clearError(domain: "settings" | "autostart") {
    if (settingsError?.domain === domain) {
      settingsError = null;
    }
  }

  function applySettings(settings: Settings) {
    activeWindowTracking = settings.activeWindowTracking;
    idleTimeoutMinutes = [Math.round(settings.idleTimeoutSeconds / 60)];
    excludedApps = [...settings.excludedApps];
    excludedTitlePatterns = [...settings.excludedTitlePatterns];
    recordWindowTitles = settings.recordWindowTitles;
    mediaCountsAsActive = settings.fullscreenAndAudioCountAsActive;
    retentionInput = String(settings.retentionDays);
  }

  function currentSettings(): Settings {
    return {
      activeWindowTracking,
      idleTimeoutSeconds: idleTimeoutMinutes[0] * 60,
      excludedApps: [...excludedApps],
      excludedTitlePatterns: [...excludedTitlePatterns],
      recordWindowTitles,
      fullscreenAndAudioCountAsActive: mediaCountsAsActive,
      // Blank, invalid or negative input means "off" (0 = keep forever).
      // Number() (not parseInt) so "1e5" is 100000, not 1; floor so "3.7"
      // is 3 whole days; || 0 turns NaN (invalid text) into 0.
      retentionDays: Math.max(0, Math.floor(Number(retentionInput) || 0)),
    };
  }

  async function loadSettings() {
    try {
      const settings = await fetchSettings();
      applySettings(settings);
      lastSyncedSettings = settings;
      // Only mark loaded after a successful fetch: on a transient failure the
      // UI keeps placeholder defaults and must NOT write them over the real
      // document on the first effect run.
      settingsLoaded = true;
      clearError("settings");
    } catch (error) {
      console.error("Failed to load settings:", error);
      failSettings(error, "Could not load settings");
    }
  }

  async function loadAutostartStatus() {
    try {
      const status = await invoke<boolean>("get_autostart_status");
      autostartEnabled = status;
      lastSyncedAutostart = status;
      clearError("autostart");
    } catch (error) {
      console.error("Failed to get autostart status:", error);
      // Treat the placeholder `false` as the sync baseline: without it the
      // write effect below would fire `set_autostart(false)` on mount — an
      // unwanted write the user never asked for — and a failed later toggle
      // would have nothing to roll back to.
      lastSyncedAutostart = false;
      failAutostart(error, "Could not read the startup status");
    } finally {
      autostartLoaded = true;
    }
  }

  async function retrySettings() {
    await loadSettings();
    await loadAutostartStatus();
  }

  onMount(async () => {
    await loadSettings();
    await loadAutostartStatus();
  });

  // Writes are serialized on a single promise chain: a slider drag emits many
  // changes, and concurrent unsynchronized `set_settings` calls could land on
  // the backend out of order (an older value persisting last). Chaining keeps
  // write order equal to intent order, so the backend always ends with the
  // newest value and the UI converges to it as each response is applied.
  let saveChain: Promise<void> = Promise.resolve();

  // Auto-persist: any change to the settings state is written through to the
  // backend exactly once per change, and a failed write rolls the UI back to
  // the last known-good document.
  $effect(() => {
    if (!settingsLoaded) {
      return;
    }

    const snapshot = JSON.stringify(currentSettings());
    if (lastSyncedSettings !== null && JSON.stringify(lastSyncedSettings) === snapshot) {
      return;
    }

    const next = currentSettings();
    saveChain = saveChain.then(async () => {
      try {
        const saved = await saveSettings(next);
        applySettings(saved);
        lastSyncedSettings = saved;
        clearError("settings");
      } catch (error) {
        console.error("Failed to save settings:", error);
        failSettings(error, "Could not save settings");
        if (lastSyncedSettings !== null) {
          applySettings(lastSyncedSettings);
        }
      }
    });
  });

  $effect(() => {
    if (!autostartLoaded || autostartEnabled === lastSyncedAutostart) {
      return;
    }

    const nextValue = autostartEnabled;
    void (async () => {
      try {
        const status = await invoke<boolean>("set_autostart", {
          enabled: nextValue,
        });
        autostartEnabled = status;
        lastSyncedAutostart = status;
        clearError("autostart");
      } catch (error) {
        console.error("Failed to update autostart:", error);
        failAutostart(error, "Could not update Launch on Startup");
        if (lastSyncedAutostart !== null) {
          autostartEnabled = lastSyncedAutostart;
        }
      }
    })();
  });

  function removeApp(app: string) {
    excludedApps = excludedApps.filter((a) => a !== app);
  }

  function removePattern(pattern: string) {
    excludedTitlePatterns = excludedTitlePatterns.filter((p) => p !== pattern);
  }

  // Adds `value` to `list` unless it is blank or already present
  // (case-insensitive); returns the updated list.
  function addUnique(list: string[], value: string): string[] {
    const trimmed = value.trim();
    if (
      !trimmed ||
      list.some((entry) => entry.toLowerCase() === trimmed.toLowerCase())
    ) {
      return list;
    }
    return [...list, trimmed];
  }

  function confirmAddApp() {
    excludedApps = addUnique(excludedApps, newAppName);
    addingApp = false;
    newAppName = "";
  }

  function cancelAddApp() {
    addingApp = false;
    newAppName = "";
  }

  function confirmAddPattern() {
    excludedTitlePatterns = addUnique(excludedTitlePatterns, newPatternName);
    addingPattern = false;
    newPatternName = "";
  }

  function cancelAddPattern() {
    addingPattern = false;
    newPatternName = "";
  }

  // Delete-data flows (roadmap item 12). Every mode goes through an
  // explicit confirmation step before any IPC call is made, and the date
  // range is converted to local-midnight epoch milliseconds here — the
  // backend only ever receives plain numbers.
  type PendingDelete =
    | { kind: "everything" }
    | { kind: "range"; from: string; to: string; startMs: number; endMs: number }
    | { kind: "app"; app: string };

  let pendingDelete = $state<PendingDelete | null>(null);
  let deletePanel = $state<"none" | "range" | "app">("none");
  let deleteFrom = $state("");
  let deleteTo = $state("");
  let deleteAppName = $state("");
  let deleteStatus = $state<{ ok: boolean; text: string } | null>(null);
  let deleting = $state(false);

  // Export flow (roadmap item 14): the native save dialog picks the file
  // path, then the backend serializes every recorded row and writes the
  // file. `exporting` is set for the whole flow — including while the
  // dialog is open — so the buttons stay disabled and a re-entrant click
  // is ignored; a cancelled dialog (null) simply resets the status. Any
  // failure (dialog IPC or the write itself) surfaces as an error status.
  let exportStatus = $state<{ ok: boolean; text: string } | null>(null);
  let exporting = $state<"csv" | "json" | null>(null);

  async function exportData(kind: "csv" | "json") {
    if (exporting !== null) return;
    exporting = kind;
    exportStatus = null;
    try {
      const filePath = await save({
        defaultPath: `activity-export-${new Date().toISOString().slice(0, 10)}.${kind}`,
        filters: [{ name: kind.toUpperCase(), extensions: [kind] }],
      });
      if (filePath === null) return; // user cancelled the dialog
      const count = await invoke<number>(
        kind === "csv" ? "export_activity_csv" : "export_activity_json",
        { path: filePath },
      );
      exportStatus = {
        ok: true,
        text: `Exported ${count} ${count === 1 ? "row" : "rows"} to ${filePath}.`,
      };
    } catch (error) {
      exportStatus = { ok: false, text: `Export failed: ${String(error)}` };
    } finally {
      exporting = null;
    }
  }

  function localMidnight(date: string): number {
    return new Date(`${date}T00:00:00`).getTime();
  }

  function nextLocalMidnight(date: string): number {
    const d = new Date(`${date}T00:00:00`);
    d.setDate(d.getDate() + 1);
    return d.getTime();
  }

  function requestRangeDelete() {
    deleteStatus = null;
    if (!deleteFrom || !deleteTo) {
      deleteStatus = { ok: false, text: "Pick both a start and an end date." };
      return;
    }
    const startMs = localMidnight(deleteFrom);
    const endMs = nextLocalMidnight(deleteTo);
    if (!(endMs > startMs)) {
      deleteStatus = {
        ok: false,
        text: "The end date must not be before the start date.",
      };
      return;
    }
    pendingDelete = { kind: "range", from: deleteFrom, to: deleteTo, startMs, endMs };
  }

  function requestAppDelete() {
    deleteStatus = null;
    const app = deleteAppName.trim();
    if (!app) {
      deleteStatus = { ok: false, text: "Type the app name to delete." };
      return;
    }
    pendingDelete = { kind: "app", app };
  }

  function cancelDelete() {
    pendingDelete = null;
  }

  async function confirmDelete() {
    const pending = pendingDelete;
    if (!pending || deleting) return;
    deleting = true;
    deleteStatus = null;
    try {
      let count: number;
      if (pending.kind === "everything") {
        count = await invoke<number>("delete_all_entries");
      } else if (pending.kind === "range") {
        count = await invoke<number>("delete_entries_between", {
          startTimeMs: pending.startMs,
          endTimeMs: pending.endMs,
        });
      } else {
        count = await invoke<number>("delete_entries_for_app", {
          appName: pending.app,
        });
      }
      deleteStatus = {
        ok: true,
        text: `Deleted ${count} ${count === 1 ? "row" : "rows"}.`,
      };
      pendingDelete = null;
      deletePanel = "none";
      deleteFrom = "";
      deleteTo = "";
      deleteAppName = "";
    } catch (error) {
      deleteStatus = { ok: false, text: `Delete failed: ${String(error)}` };
    } finally {
      deleting = false;
    }
  }

  function confirmationText(p: PendingDelete): string {
    switch (p.kind) {
      case "everything":
        return "Delete ALL recorded activity? This cannot be undone.";
      case "range":
        return `Delete all activity from ${p.from} to ${p.to}? This cannot be undone.`;
      case "app":
        return `Delete all activity for "${p.app}"? This cannot be undone.`;
    }
  }
</script>

<main class="min-h-screen bg-background p-4">
  <div
    class="mx-auto mt-4 w-full max-w-screen-2xl flex flex-col gap-6 lg:flex-row"
  >
    <!-- Main Content -->
    <div class="flex-1 space-y-6">
      <header class="space-y-1">
        <h1 class="text-2xl font-semibold">Settings</h1>
        <p class="text-sm text-muted-foreground">
          Configure your tracking preferences, privacy options, and application
          behavior.
        </p>
      </header>

      {#if settingsError}
        <div
          class="flex items-start justify-between gap-3 rounded-md border border-destructive/50 p-3 text-sm text-destructive"
          role="alert"
        >
          <span class="flex-1">{settingsError.text}</span>
          <Button variant="outline" size="sm" onclick={retrySettings}>
            Try again
          </Button>
        </div>
      {/if}

      <div class="grid gap-6 lg:grid-cols-2">
        <!-- Tracking Rules Panel -->
        <Card.Root>
          <Card.Header>
            <Card.Title class="flex items-center gap-2">
              <ListChecks class="h-4 w-4 text-primary" />
              Tracking Rules
            </Card.Title>
          </Card.Header>
          <Card.Content class="space-y-4 text-sm">
            <!-- Setting Item -->
            <div class="flex items-start justify-between gap-4">
              <p class="flex-1">
                <span class="font-semibold block">Active Window Tracking</span>
                <span class="text-muted-foreground block"
                  >Log time only for the application currently in focus.</span
                >
              </p>
              <Switch
                bind:checked={activeWindowTracking}
                aria-label="Active Window Tracking"
              />
            </div>

            <!-- Setting Item -->
            <div class="flex items-start justify-between gap-4">
              <p class="flex-1">
                <span class="font-semibold block"
                  >Audio and Fullscreen Count as Active</span
                >
                <span class="text-muted-foreground block"
                  >Videos, music and calls keep your time active even without
                  mouse or keyboard input.</span
                >
              </p>
              <Switch
                bind:checked={mediaCountsAsActive}
                aria-label="Audio and Fullscreen Count as Active"
              />
            </div>

            <!-- Setting Item -->
            <div class="flex items-start justify-between gap-4">
              <p class="flex-1">
                <span class="font-semibold block">Record Window Titles</span>
                <span class="text-muted-foreground block"
                  >Store the window title with each session. Turn off to record
                  only the app name, without any window title. Sessions already
                  in progress keep their title until they end.</span
                >
              </p>
              <Switch
                bind:checked={recordWindowTitles}
                aria-label="Record Window Titles"
              />
            </div>

            <!-- Setting Item -->
            <div class="space-y-2">
              <div class="flex items-start justify-between gap-4">
                <p class="flex-1">
                  <span class="font-semibold block">Idle Timeout</span>
                  <span class="text-muted-foreground block"
                    >Stop tracking after a period of no mouse or keyboard input.</span
                  >
                </p>
                <Badge variant="secondary">{idleTimeoutMinutes[0]} min</Badge>
              </div>
              <Slider
                type="multiple"
                bind:value={idleTimeoutMinutes}
                max={60}
                min={1}
                step={1}
                thumbLabel="Idle timeout (minutes)"
              />
              <div class="flex justify-between text-xs text-muted-foreground">
                <span>1m</span>
                <span>15m</span>
                <span>30m</span>
                <span>60m</span>
              </div>
            </div>

            <!-- Setting Item -->
            <div class="space-y-2">
              <p>
                <span class="font-semibold block">Excluded Applications</span>
                <span class="text-muted-foreground block"
                  >Applications listed here will not be tracked.</span
                >
              </p>
              <div class="flex flex-wrap gap-2 rounded-md border p-3">
                {#each excludedApps as app}
                  <Badge variant="outline" class="gap-1">
                    {app}
                    <Button
                      variant="ghost"
                      size="icon"
                      aria-label={`Remove ${app}`}
                      onclick={() => removeApp(app)}
                      class="h-4 w-4 text-muted-foreground hover:text-destructive"
                    >
                      <X class="h-3.5 w-3.5" />
                    </Button>
                  </Badge>
                {/each}
                {#if addingApp}
                  <Input
                    class="h-8 w-40"
                    aria-label="New excluded app"
                    placeholder="e.g. Spotify.exe"
                    bind:value={newAppName}
                    onkeydown={(e) => {
                      if (e.key === "Enter") confirmAddApp();
                      if (e.key === "Escape") cancelAddApp();
                    }}
                  />
                  <Button variant="outline" size="sm" onclick={confirmAddApp}>
                    Add
                  </Button>
                {:else}
                  <Button
                    variant="outline"
                    size="sm"
                    onclick={() => {
                      addingApp = true;
                      newAppName = "";
                    }}
                  >
                    <Plus class="h-4 w-4" />
                    Add App
                  </Button>
                {/if}
              </div>
            </div>

            <!-- Setting Item -->
            <div class="space-y-2">
              <p>
                <span class="font-semibold block">Excluded Window Titles</span>
                <span class="text-muted-foreground block"
                  >Windows whose title contains one of these phrases will not
                  be tracked. Matching ignores case.</span
                >
              </p>
              <div class="flex flex-wrap gap-2 rounded-md border p-3">
                {#each excludedTitlePatterns as pattern}
                  <Badge variant="outline" class="gap-1">
                    {pattern}
                    <Button
                      variant="ghost"
                      size="icon"
                      aria-label={`Remove ${pattern}`}
                      onclick={() => removePattern(pattern)}
                      class="h-4 w-4 text-muted-foreground hover:text-destructive"
                    >
                      <X class="h-3.5 w-3.5" />
                    </Button>
                  </Badge>
                {/each}
                {#if addingPattern}
                  <Input
                    class="h-8 w-40"
                    aria-label="New excluded title pattern"
                    placeholder="e.g. Confidential"
                    bind:value={newPatternName}
                    onkeydown={(e) => {
                      if (e.key === "Enter") confirmAddPattern();
                      if (e.key === "Escape") cancelAddPattern();
                    }}
                  />
                  <Button variant="outline" size="sm" onclick={confirmAddPattern}>
                    Add
                  </Button>
                {:else}
                  <Button
                    variant="outline"
                    size="sm"
                    onclick={() => {
                      addingPattern = true;
                      newPatternName = "";
                    }}
                  >
                    <Plus class="h-4 w-4" />
                    Add Pattern
                  </Button>
                {/if}
              </div>
            </div>
          </Card.Content>
        </Card.Root>

        <!-- Privacy Panel -->
        <Card.Root>
          <Card.Header>
            <Card.Title class="flex items-center gap-2">
              <Shield class="h-4 w-4 text-amber-300" />
              Privacy & Data
            </Card.Title>
          </Card.Header>
          <Card.Content class="space-y-4 text-sm">
            <div class="space-y-3 border-t pt-3">
              <h3 class="font-semibold">Data Management</h3>
              <div class="flex gap-2">
                <Button
                  variant="outline"
                  class="flex-1"
                  disabled={exporting !== null}
                  onclick={() => exportData("csv")}
                >
                  Export CSV
                </Button>
                <Button
                  variant="outline"
                  class="flex-1"
                  disabled={exporting !== null}
                  onclick={() => exportData("json")}
                >
                  Export JSON
                </Button>
              </div>
              {#if exportStatus}
                <p
                  class={exportStatus.ok
                    ? "text-sm text-green-600"
                    : "text-sm text-destructive"}
                  role="status"
                >
                  {exportStatus.text}
                </p>
              {/if}
              <div class="space-y-1.5">
                <Input
                  class="h-8 w-24"
                  type="number"
                  min="0"
                  aria-label="Data retention (days)"
                  bind:value={retentionInput}
                />
                <p class="text-muted-foreground">
                  Data retention in days. Activity rows whose session ended
                  more than this many days ago are purged when the app starts
                  and when settings are saved. 0 or empty keeps all data
                  forever.
                </p>
              </div>
              <p class="text-muted-foreground">
                Deleting is permanent. Every mode asks for an explicit
                confirmation before anything is deleted.
              </p>
              {#if pendingDelete}
                <div class="space-y-2 rounded-md border border-destructive/50 p-3">
                  <p class="text-destructive">
                    {confirmationText(pendingDelete)}
                  </p>
                  <div class="flex gap-2">
                    <Button
                      variant="destructive"
                      disabled={deleting}
                      onclick={confirmDelete}
                    >
                      Confirm Delete
                    </Button>
                    <Button
                      variant="outline"
                      disabled={deleting}
                      onclick={cancelDelete}
                    >
                      Cancel
                    </Button>
                  </div>
                </div>
              {:else}
                <div class="flex flex-wrap gap-2">
                  <Button
                    variant="outline"
                    class="text-destructive"
                    onclick={() => {
                      deleteStatus = null;
                      pendingDelete = { kind: "everything" };
                    }}
                  >
                    Delete Everything
                  </Button>
                  <Button
                    variant="outline"
                    onclick={() => {
                      deleteStatus = null;
                      deletePanel = deletePanel === "range" ? "none" : "range";
                    }}
                  >
                    Delete Date Range
                  </Button>
                  <Button
                    variant="outline"
                    onclick={() => {
                      deleteStatus = null;
                      deletePanel = deletePanel === "app" ? "none" : "app";
                    }}
                  >
                    Delete by App
                  </Button>
                </div>
                {#if deletePanel === "range"}
                  <div class="space-y-2 rounded-md border p-3">
                    <div class="flex items-end gap-2">
                      <div class="space-y-1">
                        <span class="text-xs text-muted-foreground block"
                          >From</span
                        >
                        <Input
                          type="date"
                          bind:value={deleteFrom}
                          aria-label="Delete range from"
                        />
                      </div>
                      <div class="space-y-1">
                        <span class="text-xs text-muted-foreground block"
                          >To</span
                        >
                        <Input
                          type="date"
                          bind:value={deleteTo}
                          aria-label="Delete range to"
                        />
                      </div>
                      <Button variant="outline" onclick={requestRangeDelete}>
                        Continue
                      </Button>
                    </div>
                    <p class="text-xs text-muted-foreground">
                      Deletes the sessions that start between those dates (both
                      days included, local time). Sessions that started earlier
                      and continue into the range are kept.
                    </p>
                  </div>
                {/if}
                {#if deletePanel === "app"}
                  <div class="rounded-md border p-3">
                    <div class="flex items-end gap-2">
                      <Input
                        bind:value={deleteAppName}
                        aria-label="App name to delete"
                        placeholder="e.g. Spotify.exe"
                      />
                      <Button variant="outline" onclick={requestAppDelete}>
                        Continue
                      </Button>
                    </div>
                  </div>
                {/if}
              {/if}
              {#if deleteStatus}
                <p
                  class={deleteStatus.ok
                    ? "text-sm text-green-600"
                    : "text-sm text-destructive"}
                  role="status"
                >
                  {deleteStatus.text}
                </p>
              {/if}
            </div>
          </Card.Content>
        </Card.Root>

        <!-- Goals Panel -->
        <Card.Root>
          <Card.Header>
            <Card.Title class="flex items-center gap-2">
              <Flag class="h-4 w-4 text-secondary" />
              Daily Goals & Limits
            </Card.Title>
          </Card.Header>
          <Card.Content class="space-y-3 text-sm">
            <div
              class="flex items-center justify-between gap-4 rounded-md border p-3"
            >
              <div class="flex items-center gap-3">
                <span
                  class="grid h-9 w-9 place-items-center rounded-full bg-primary/20 text-primary"
                >
                  <Briefcase class="h-4 w-4" />
                </span>
                <p>
                  <span class="font-semibold block">Productive Work</span>
                  <span class="text-muted-foreground block"
                    >Target minimum active time</span
                  >
                </p>
              </div>
              <div class="flex items-center gap-2">
                <Input class="w-20 text-center" value="06:00" aria-label="Productive work target time" />
                <span class="text-muted-foreground">hrs</span>
              </div>
            </div>

            <div
              class="flex items-center justify-between gap-4 rounded-md border p-3"
            >
              <div class="flex items-center gap-3">
                <span
                  class="grid h-9 w-9 place-items-center rounded-full bg-destructive/20 text-destructive"
                >
                  <Gamepad2 class="h-4 w-4" />
                </span>
                <p>
                  <span class="font-semibold block">Entertainment Limit</span>
                  <span class="text-muted-foreground block"
                    >Maximum allowed time</span
                  >
                </p>
              </div>
              <div class="flex items-center gap-2">
                <Input class="w-20 text-center" value="02:00" aria-label="Entertainment limit time" />
                <span class="text-muted-foreground">hrs</span>
              </div>
            </div>

            <Button variant="outline">
              <CirclePlus class="h-4 w-4" />
              Create New Goal
            </Button>
          </Card.Content>
        </Card.Root>

        <!-- General Panel -->
        <Card.Root>
          <Card.Header>
            <Card.Title class="flex items-center gap-2">
              <SlidersVertical class="h-4 w-4 text-muted-foreground" />
              General
            </Card.Title>
          </Card.Header>
          <Card.Content class="space-y-4 text-sm">
            <div class="flex items-start justify-between gap-4">
              <p class="flex-1">
                <span class="font-semibold block">Launch on Startup</span>
                <span class="text-muted-foreground block"
                  >Start tracking silently when OS boots.</span
                >
              </p>
              <Switch bind:checked={autostartEnabled} aria-label="Launch on Startup" />
            </div>
          </Card.Content>
        </Card.Root>
      </div>
    </div>
  </div>
</main>
