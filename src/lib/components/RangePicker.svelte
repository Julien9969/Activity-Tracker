<script lang="ts">
  import { Button } from "$lib/components/ui/button";
  import { CalendarDate, type DateValue } from "@internationalized/date";
  import {
    presetRange,
    selectedRange,
    setRange,
    type RangePreset,
  } from "$lib/services/activityDataService";

  // Roadmap item 26: command-style preset picker. Every preset button
  // applies immediately, anchored on today (matching the app's "now"
  // defaults — the dashboard is fixed to today, the calendar to the current
  // month), so the buttons are order-independent: "Week" always means the
  // current week, whatever the selected range was before. "Custom" reveals
  // two native date inputs; Apply stays disabled until both parse and are
  // ordered. External range changes (sidebar picker, day picker) do not
  // move the highlight — the next preset click re-applies from today.
  const PRESETS: { id: RangePreset; label: string }[] = [
    { id: "day", label: "Day" },
    { id: "week", label: "Week" },
    { id: "month", label: "Month" },
    { id: "year", label: "Year" },
  ];

  let mode = $state<RangePreset | "custom">("day");
  let showCustom = $state(false);
  let customStart = $state("");
  let customEnd = $state("");

  function applyPreset(preset: RangePreset): void {
    mode = preset;
    showCustom = false;
    const { start, end } = presetRange(preset, new Date());
    setRange({ start, end });
  }

  function toInputValue(date: DateValue): string {
    // The range store only ever holds CalendarDate (plain calendar days),
    // whose toString() is exactly the YYYY-MM-DD the date input expects.
    // Another DateValue type would stringify with a time part, which
    // parseInputValue rejects — leaving Apply disabled, not misapplied.
    return date.toString();
  }

  function openCustom(): void {
    mode = "custom";
    showCustom = !showCustom;
    // Pre-fill from the current range so reopening keeps the selection.
    const start = $selectedRange.start;
    if (!start) return;
    const end = $selectedRange.end ?? start;
    customStart = toInputValue(start);
    customEnd = toInputValue(end);
  }

  function parseInputValue(value: string): CalendarDate | null {
    const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
    if (!match) return null;
    const year = Number(match[1]);
    const month = Number(match[2]);
    const day = Number(match[3]);
    // Rejects anything that isn't a full YYYY-MM-DD (an empty or partial
    // field parses to null → Apply stays disabled). The 1-12 / 1-31 check
    // is a cheap sanity floor, NOT calendar validation: CalendarDate
    // silently clamps out-of-range days (Feb 31 → Feb 28) instead of
    // throwing, and a native date input never emits such a value anyway.
    if (month < 1 || month > 12 || day < 1 || day > 31) return null;
    return new CalendarDate(year, month, day);
  }

  const customRange = $derived.by(() => {
    const start = parseInputValue(customStart);
    const end = parseInputValue(customEnd);
    if (!start || !end || start.compare(end) > 0) return null;
    return { start, end };
  });

  function applyCustom(): void {
    if (!customRange) return;
    setRange({ start: customRange.start, end: customRange.end });
  }
</script>

<div class="flex flex-col items-start gap-2">
  <div
    class="inline-flex items-center gap-1 rounded-lg border bg-card p-1 shadow-sm"
    role="group"
    aria-label="Range presets"
  >
    {#each PRESETS as preset (preset.id)}
      <Button
        variant={mode === preset.id ? "secondary" : "ghost"}
        size="sm"
        aria-pressed={mode === preset.id}
        onclick={() => applyPreset(preset.id)}
      >
        {preset.label}
      </Button>
    {/each}
    <Button
      variant={mode === "custom" ? "secondary" : "ghost"}
      size="sm"
      aria-pressed={mode === "custom"}
      aria-expanded={showCustom}
      onclick={openCustom}
    >
      Custom
    </Button>
  </div>

  {#if showCustom}
    <div
      class="flex flex-wrap items-end gap-2 rounded-lg border bg-card p-2 shadow-sm"
    >
      <label class="flex flex-col gap-1 text-xs text-muted-foreground">
        Start
        <input
          type="date"
          class="h-9 rounded-md border bg-background px-2 text-sm text-foreground"
          bind:value={customStart}
          aria-label="Custom range start"
        />
      </label>
      <label class="flex flex-col gap-1 text-xs text-muted-foreground">
        End
        <input
          type="date"
          class="h-9 rounded-md border bg-background px-2 text-sm text-foreground"
          bind:value={customEnd}
          aria-label="Custom range end"
        />
      </label>
      <Button size="sm" disabled={!customRange} onclick={applyCustom}>
        Apply
      </Button>
    </div>
  {/if}
</div>