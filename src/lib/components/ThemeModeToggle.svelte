<script lang="ts">
 import { Sun, Moon, Monitor } from "@lucide/svelte";
 import { setMode, userPrefersMode } from "mode-watcher";
 import { Button } from "$lib/components/ui/button/index.js";

 let { class: className = "" } = $props();

 // Cycle light → dark → system (item 39 review). `toggleMode` only ever
 // writes "light"/"dark", so a two-state toggle makes the system preference
 // — mode-watcher's default and the roadmap's third theme — unreachable once
 // the user toggles. `userPrefersMode.current` is the persisted preference
 // itself; `mode.current` is only the resolved light/dark and cannot tell
 // "system" apart from a manual choice.
 const ORDER = ["light", "dark", "system"] as const;

 const label = $derived(
   ORDER.find((mode) => mode === userPrefersMode.current) ?? "system",
 );
 const nextLabel = $derived(
   ORDER[(ORDER.indexOf(label) + 1) % ORDER.length],
 );

 const nameOf = (mode: (typeof ORDER)[number]) =>
   mode.charAt(0).toUpperCase() + mode.slice(1);

 function cycleMode() {
   setMode(nextLabel);
 }
</script>

<Button
 onclick={cycleMode}
 class={`hover:bg-transparent hover:text-current ${className}`}
 variant="ghost"
 size="icon"
 aria-label={`Theme: ${nameOf(label)}. Switch to ${nameOf(nextLabel)}.`}
>
 {#if label === "light"}
   <Sun class="h-[1.1rem] w-[1.1rem]" />
 {:else if label === "dark"}
   <Moon class="h-[1.1rem] w-[1.1rem]" />
 {:else}
   <Monitor class="h-[1.1rem] w-[1.1rem]" />
 {/if}
</Button>
