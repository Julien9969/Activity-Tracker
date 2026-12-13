<script lang="ts">
  import { onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import { invoke } from '@tauri-apps/api/core';
  import type { ActivityEntry } from '$lib/shared/structs';
  import {
    initialIdleRunState,
    nextIdleRunState,
    type AwayPrompt,
    type IdleRunState,
  } from '$lib/services/idlePrompt';

  // Roadmap item 21: a non-blocking banner offering to label the away time
  // when an observed idle run ends. Fixed position, no overlay, no focus
  // trap, no autofocus — input elsewhere keeps working while it is open.
  //
  // Prompts queue instead of replacing: a second absence observed while
  // the first prompt is still unanswered is offered after it, so no away
  // segment is ever silently dropped. Redelivered events (the E2E harness
  // re-emits to beat the listen() registration race) must not duplicate
  // the queue, so identical prompts are deduped on the way in.
  let runState = $state<IdleRunState>(initialIdleRunState);
  let promptQueue = $state<AwayPrompt[]>([]);
  let prompt = $derived(promptQueue[0] ?? null);
  let label = $state('');
  let saving = $state(false);
  let saveError = $state('');

  onMount(() => {
    const unlisten = listen<ActivityEntry>('status-update', (event) => {
      const result = nextIdleRunState(runState, event.payload);
      runState = result.state;
      const incoming = result.prompt;
      if (!incoming) return;
      const duplicate = promptQueue.some(
        (queued) =>
          queued.awayStart.getTime() === incoming.awayStart.getTime() &&
          queued.returnedAt.getTime() === incoming.returnedAt.getTime() &&
          queued.appName === incoming.appName,
      );
      if (duplicate) return;
      const queueWasEmpty = promptQueue.length === 0;
      promptQueue = [...promptQueue, incoming];
      if (queueWasEmpty) {
        label = '';
        saveError = '';
      }
    });

    return () => {
      unlisten.then((fn) => fn());
    };
  });

  function formatAwayTime(ms: number): string {
    const totalSeconds = Math.max(0, Math.floor(ms / 1000));
    const hours = Math.floor(totalSeconds / 3600);
    const minutes = Math.floor((totalSeconds % 3600) / 60);
    const seconds = totalSeconds % 60;

    if (hours > 0) {
      return `${hours}h ${minutes}m`;
    } else if (minutes > 0) {
      return `${minutes}m ${seconds}s`;
    }
    return `${seconds}s`;
  }

  /**
   * Removes one resolved prompt from the queue. Dismissal is by object
   * identity, so a late-arriving event can never close a newer prompt;
   * when the next queued prompt becomes visible, its fields start fresh.
   */
  function dismiss(resolved: AwayPrompt): void {
    promptQueue = promptQueue.filter((queued) => queued !== resolved);
    label = '';
    saveError = '';
  }

  async function save(): Promise<void> {
    const resolved = prompt;
    if (!resolved || saving) return;
    saving = true;
    saveError = '';
    try {
      // Epoch milliseconds — the item-20 command convention. The away
      // time is not double-counted: the state machine only offers runs
      // without audio-playing rows, and grouped queries already exclude
      // the pure idle rows this manual entry covers.
      await invoke('create_manual_entry', {
        startTimeMs: resolved.awayStart.getTime(),
        endTimeMs: resolved.returnedAt.getTime(),
        title: label.trim(),
        appName: resolved.appName,
      });
      dismiss(resolved);
    } catch (err) {
      saveError = String(err);
    } finally {
      saving = false;
    }
  }

  function skip(): void {
    // Skip is disabled while a save is in flight (the entry is being
    // created regardless of what the button says); the guard keeps any
    // programmatic click from racing the invoke.
    if (saving) return;
    const resolved = prompt;
    if (!resolved) return;
    dismiss(resolved);
  }
</script>

{#if prompt}
  <div
    class="fixed bottom-4 right-4 z-50 flex w-80 flex-col gap-2 rounded-lg border bg-card p-4 text-card-foreground shadow-lg"
    role="region"
    aria-label="Label your away time"
  >
    <p class="text-sm font-medium">
      You were away for {formatAwayTime(prompt.returnedAt.getTime() - prompt.awayStart.getTime())}.
    </p>
    <p class="text-xs text-muted-foreground">
      What were you doing? It will be tracked under {prompt.appName}.
    </p>
    <input
      type="text"
      aria-label="Away activity label"
      placeholder="e.g. Lunch, meeting, commute..."
      bind:value={label}
      class="w-full rounded-md border bg-background px-2 py-1 text-sm"
    />
    {#if saveError}
      <p class="text-xs text-destructive" role="alert">{saveError}</p>
    {/if}
    <div class="flex justify-end gap-2">
      <button
        type="button"
        onclick={skip}
        disabled={saving}
        class="rounded-md border px-3 py-1 text-sm hover:bg-muted disabled:pointer-events-none disabled:opacity-50"
      >
        Skip
      </button>
      <button
        type="button"
        onclick={save}
        disabled={label.trim() === '' || saving}
        class="rounded-md bg-primary px-3 py-1 text-sm text-primary-foreground hover:bg-primary/90 disabled:pointer-events-none disabled:opacity-50"
      >
        Save
      </button>
    </div>
  </div>
{/if}