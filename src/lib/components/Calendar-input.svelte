<script lang="ts">
  import { CalendarIcon, ChevronLeft, ChevronRight } from "@lucide/svelte";
  import { getLocalTimeZone, today, type DateValue } from "@internationalized/date";
  import { untrack } from "svelte";
  import { get } from "svelte/store";
  import Calendar from "$lib/components/ui/calendar/calendar.svelte";
  import * as Popover from "$lib/components/ui/popover/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import { selectedRange, setRange } from "$lib/services/activityDataService";

  function formatDate(date: DateValue | undefined) {
    if (!date) return "";
    return date.toDate(getLocalTimeZone()).toLocaleDateString("en-US", {
      day: "2-digit",
      month: "long",
      year: "numeric",
    });
  }

  // Every interaction funnels through the shared range (roadmap item 24),
  // so the timeline page reloads and the sidebar picker stays in sync.
  function dayStep(step: number) {
    if (!value) return;
    value = value.add({ days: step });
    inputValue = formatDate(value);
    setRange({ start: value, end: value });
  }

  const id = $props.id();

  let value = $state<DateValue | undefined>(
    get(selectedRange).start ?? today(getLocalTimeZone())
  );
  let open = $state(false);
  let inputValue = $state(untrack(() => formatDate(value)));

  // One-way sync with the shared range: store changes (from the sidebar or
  // another page) land here, so this picker never shows a day the timeline
  // isn't rendering. The sidebar's Calendar-range keeps its own local state
  // and does not mirror the store back — it re-syncs on remount. A multi-day
  // range displays its start day; the next interaction narrows to that day.
  $effect(() => {
    const start = $selectedRange.start;
    if (!start) return;
    value = start;
    inputValue = untrack(() => formatDate(value));
  });
</script>

<div
  class="inline-flex items-center gap-2 rounded-lg border bg-card p-1 shadow-sm"
>
  <Button
    variant="ghost"
    size="icon-sm"
    aria-label="Previous day"
    onclick={() => {
      dayStep(-1);
    }}
  >
    <ChevronLeft class="size-4" />
  </Button>

  <div class="flex flex-1 justify-center min-w-0">
    <Popover.Root bind:open>
      <Popover.Trigger id="{id}-date-picker">
        {#snippet child({ props })}
          <Button
            {...props}
            variant="ghost"
            class="inline-flex items-center gap-3 max-w-full min-w-0 px-2 text-sm font-normal bg-transparent hover:bg-transparent focus-visible:ring-0 shadow-none"
            onkeydown={(e) => {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                open = true;
              }
            }}
          >
            <span class="truncate">{inputValue || "Select date"}</span>
            <CalendarIcon class="size-4 shrink-0" />
          </Button>
        {/snippet}
      </Popover.Trigger>
        <Popover.Content
          class="w-auto overflow-hidden p-0"
          align="end"
          alignOffset={-8}
          sideOffset={10}
        >
          <Calendar
            type="single"
            bind:value
            captionLayout="dropdown"
            onValueChange={(v) => {
              inputValue = formatDate(v);
              open = false;
              if (v) setRange({ start: v, end: v });
            }}
          />
        </Popover.Content>
    </Popover.Root>
  </div>
  <Button
    variant="ghost"
    size="icon-sm"
    aria-label="Next day"
    onclick={() => {
      dayStep(1);
    }}
  >
    <ChevronRight class="size-4" />
  </Button>
</div>
