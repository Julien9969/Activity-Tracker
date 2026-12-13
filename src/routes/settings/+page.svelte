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

  function applySettings(settings: Settings) {
    activeWindowTracking = settings.activeWindowTracking;
    idleTimeoutMinutes = [Math.round(settings.idleTimeoutSeconds / 60)];
    excludedApps = [...settings.excludedApps];
    excludedTitlePatterns = [...settings.excludedTitlePatterns];
    recordWindowTitles = settings.recordWindowTitles;
    mediaCountsAsActive = settings.fullscreenAndAudioCountAsActive;
  }

  function currentSettings(): Settings {
    return {
      activeWindowTracking,
      idleTimeoutSeconds: idleTimeoutMinutes[0] * 60,
      excludedApps: [...excludedApps],
      excludedTitlePatterns: [...excludedTitlePatterns],
      recordWindowTitles,
      fullscreenAndAudioCountAsActive: mediaCountsAsActive,
    };
  }

  onMount(async () => {
    try {
      const settings = await fetchSettings();
      applySettings(settings);
      lastSyncedSettings = settings;
      // Only mark loaded after a successful fetch: on a transient failure the
      // UI keeps placeholder defaults and must NOT write them over the real
      // document on the first effect run.
      settingsLoaded = true;
    } catch (error) {
      console.error("Failed to load settings:", error);
    }

    try {
      const status = await invoke<boolean>("get_autostart_status");
      autostartEnabled = status;
      lastSyncedAutostart = status;
    } catch (error) {
      console.error("Failed to get autostart status:", error);
    } finally {
      autostartLoaded = true;
    }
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
      } catch (error) {
        console.error("Failed to save settings:", error);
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
      } catch (error) {
        console.error("Failed to update autostart:", error);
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
            <div class="space-y-2 border-t pt-3">
              <h3 class="font-semibold">Data Management</h3>
              <div class="flex gap-2">
                <Button variant="outline" class="flex-1">Export Data</Button>
                <Button variant="outline" class="flex-1 text-destructive"
                  >Clear History</Button
                >
              </div>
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
                <Input class="w-20 text-center" value="06:00" />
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
                <Input class="w-20 text-center" value="02:00" />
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
