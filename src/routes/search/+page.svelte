<script lang="ts">
  import { page } from "$app/state";
  import { goto } from "$app/navigation";
  import { Badge } from "$lib/components/ui/badge";
  import { Button } from "$lib/components/ui/button";
  import { Input } from "$lib/components/ui/input";
  import {
    refreshSearch,
    SEARCH_RESULT_LIMIT,
    searchError,
    searchLoading,
    searchResults,
  } from "$lib/services/activityDataService";

  // Roadmap item 29: search across app names and window titles. The
  // query lives in the URL (?q=...) so results are linkable and back /
  // forward re-run them. The backend matches the term literally and
  // case-insensitively, over tracked time only, newest first, capped at
  // SEARCH_RESULT_LIMIT rows.

  /** The current query — SvelteKit percent-decodes the search param. */
  const query = $derived(page.url.searchParams.get("q") ?? "");

  const results = $derived($searchResults);

  // The input holds what is being typed; submitting navigates (which
  // updates `query`), the URL never changes while typing. The effect
  // below seeds it from the URL on mount (deep links) and keeps it in
  // sync when the URL changes without a submit — back / forward between
  // two searches reuses this component instance.
  let draft = $state("");

  $effect(() => {
    draft = query;
  });

  // Run the search whenever a non-blank query lands in the URL. The
  // term travels trimmed, exactly like the submit path sends it, so a
  // deep link like /search?q=%20code%20 behaves like /search?q=code. A
  // blank query shows the hint below and never reaches the backend:
  // there is no "match everything" search.
  $effect(() => {
    const q = query.trim();
    if (!q) return;
    void refreshSearch(q);
  });

  function handleSubmit(event: Event) {
    event.preventDefault();
    const term = draft.trim();
    const target = term ? `/search?q=${encodeURIComponent(term)}` : "/search";
    if (target === `${page.url.pathname}${page.url.search}`) {
      // goto() to the identical URL is a no-op, so re-submitting the
      // same term — e.g. retrying after a transient backend failure —
      // has to re-run the search itself.
      if (term) void refreshSearch(term);
      return;
    }
    goto(target);
  }

  /**
   * Minute-precision duration for anything at or above a minute, and
   * seconds below it: search rows can be a 30-second window, which
   * minute precision would round to "0m" or "1m".
   */
  function formatDuration(ms: number): string {
    const totalSeconds = Math.max(0, Math.round(ms / 1000));
    if (totalSeconds < 60) return `${totalSeconds}s`;
    const totalMinutes = Math.floor(totalSeconds / 60);
    const hours = Math.floor(totalMinutes / 60);
    const minutes = totalMinutes % 60;
    if (hours > 0) {
      return minutes === 0 ? `${hours}h` : `${hours}h ${minutes}m`;
    }
    return `${minutes}m`;
  }

  function sessionTime(startMs: number): string {
    const date = new Date(startMs);
    // Search has no time window, so rows from an earlier year would
    // otherwise look indistinguishable from this year's — the year is
    // shown whenever it differs from the current one.
    const sameYear = date.getFullYear() === new Date().getFullYear();
    return date.toLocaleString(undefined, {
      ...(sameYear ? {} : { year: "numeric" }),
      month: "short",
      day: "numeric",
      hour: "numeric",
      minute: "2-digit",
    });
  }
</script>

<main class="flex-1 bg-background">
  <div class="mx-auto flex w-full max-w-4xl flex-col gap-6 px-6 py-6">
    <header class="space-y-1">
      <h1 class="text-2xl font-semibold tracking-tight">Search</h1>
      <p class="text-sm text-muted-foreground">
        Find recorded activity by app name or window title.
      </p>
    </header>

    <form role="search" class="flex items-center gap-2" onsubmit={handleSubmit}>
      <Input
        type="text"
        bind:value={draft}
        placeholder="Apps or window titles…"
        aria-label="Search apps and window titles"
        data-search-input
      />
      <Button type="submit">Search</Button>
    </form>

    {#if !query.trim()}
      <p
        class="py-12 text-center text-sm text-muted-foreground"
        data-search-hint
      >
        Type a term to search recorded activity.
      </p>
    {:else if $searchLoading && results.length === 0}
      <p
        class="py-12 text-center text-sm text-muted-foreground"
        data-search-loading
      >
        Loading…
      </p>
    {:else if $searchError && results.length === 0}
      <p
        class="py-12 text-center text-sm text-destructive"
        data-search-error
      >
        {$searchError}
      </p>
    {:else if results.length === 0}
      <p
        class="py-12 text-center text-sm text-muted-foreground"
        data-search-empty
      >
        No matches for “{query}”.
      </p>
    {:else}
      <p class="text-sm text-muted-foreground" data-search-count>
        {results.length} matching
        {results.length === 1 ? "session" : "sessions"}, newest first, up to
        {SEARCH_RESULT_LIMIT}.
      </p>
      <ul class="space-y-2">
        {#each results as session, i (i)}
          <li
            class="flex items-center justify-between gap-3 rounded-md border p-3"
            data-search-result
          >
            <div class="flex min-w-0 flex-col gap-0.5">
              <a
                href="/apps/{encodeURIComponent(session.appName)}"
                class="truncate text-sm font-semibold hover:underline"
                data-search-app={session.appName}
              >
                {session.appName}
              </a>
              <span
                class="truncate text-sm text-muted-foreground"
                data-search-title={session.title}
              >
                {session.title || "(no title)"}
              </span>
              <span class="text-xs tabular-nums text-muted-foreground">
                {sessionTime(session.startMs)}
              </span>
            </div>
            <Badge
              variant="secondary"
              class="min-w-18 shrink-0 justify-center font-mono text-xs"
            >
              {formatDuration(session.durationMs)}
            </Badge>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</main>