<script lang="ts">
  import { onMount } from "svelte";
  import { Button } from "$lib/components/ui/button";
  import { Input } from "$lib/components/ui/input";
  import { Badge } from "$lib/components/ui/badge";
  import * as Card from "$lib/components/ui/card";
  import * as Label from "$lib/components/ui/label";
  import {
    categories,
    categoriesLoading,
    categoriesError,
    categorizationRules,
    categorizationRulesLoading,
    categorizationRulesError,
    refreshCategories,
    refreshCategorizationRules,
    createCategory,
    updateCategory,
    deleteCategory,
    createCategorizationRule,
    updateCategorizationRule,
    deleteCategorizationRule,
    backfillCategorization,
    type Category,
    type CategorizationRule,
    type CategorizationRuleInput,
  } from "$lib/services/activityDataService";
  import {
    CirclePlus,
    Pencil,
    Trash2,
    RefreshCw,
    X,
  } from "@lucide/svelte";

  // Roadmap item 49: the custom app groups management page. Users can
  // create, edit, and delete both categories and categorization rules
  // (app-matching patterns that route activity to a category). The
  // "backfill" button re-applies all rules to historical activity.

  let status = $state<{ ok: boolean; text: string } | null>(null);
  // One in-flight flag per form: a single shared flag let a category save in
  // flight disable the rule form's buttons and cross-post status text (item
  // 49 review). Both forms save through the same backend, but the UI state
  // should not leak between them.
  let categorySaving = $state(false);
  let ruleSaving = $state(false);
  let deleting = $state(false);
  let backfilling = $state(false);

  // Category form state
  let categoryForm = $state<Category | null>(null);
  let categoryFormName = $state("");
  let categoryFormColor = $state("#3b82f6");
  let categoryFormProductivity = $state<"productive" | "neutral" | "distracting">(
    "neutral"
  );

  // Rule form state
  let ruleForm = $state<CategorizationRule | null>(null);
  // Bound with explicit value/oninput in the markup, not bind:value: Svelte 5
  // coerces bind:value on type="number" to a number (an empty field binds
  // null), so the .trim() call on ruleFormPriority in saveRule would throw
  // on any typed value. Keeping the state a string avoids the coercion.
  let ruleFormPriority = $state("100");
  let ruleFormAppPattern = $state("");
  let ruleFormProcessPattern = $state("");
  let ruleFormTitlePattern = $state("");
  let ruleFormCategoryId = $state<number | null>(null);

  // Deletion confirmation (two-step, matching the settings page pattern)
  let pendingDelete = $state<
    | { kind: "category"; id: number; name: string }
    | { kind: "rule"; id: number; name: string }
    | null
  >(null);
  // Focus management for the delete dialog (item 42): remember the element
  // that opened it so focus returns there on close, and hold the dialog
  // panel element so opening can move focus inside.
  let deleteModalTrigger = $state<HTMLElement | null>(null);
  let dialogEl = $state<HTMLElement | null>(null);

  const PRODUCTIVITY_LEVELS = [
    { value: "productive", label: "Productive" },
    { value: "neutral", label: "Neutral" },
    { value: "distracting", label: "Distracting" },
  ] as const;

  const PRESET_COLORS = [
    "#3b82f6", // Work (seed)
    "#8b5cf6", // Meetings (seed)
    "#06b6d4", // Communication (seed)
    "#f59e0b", // Learning (seed)
    "#10b981", // Personal (seed)
    "#6b7280", // Other (seed)
    "#e0245e", // extra
    "#16a34a", // extra
    "#f97316", // extra
    "#0ea5e9", // extra
  ];

  function productivityBadgeVariant(level: string): "default" | "secondary" | "destructive" {
    if (level === "productive") return "default";
    if (level === "distracting") return "destructive";
    return "secondary";
  }

  function getCategoryForRule(rule: CategorizationRule): Category | undefined {
    return $categories.find(c => c.id === rule.categoryId);
  }

  async function loadAll() {
    status = null;
    await Promise.all([refreshCategories(), refreshCategorizationRules()]);
  }

  function startCreateCategory() {
    categoryForm = { id: -1, name: "", color: "#3b82f6", productivityLevel: "neutral" };
    categoryFormName = "";
    categoryFormColor = "#3b82f6";
    categoryFormProductivity = "neutral";
    status = null;
  }

  function startEditCategory(cat: Category) {
    categoryForm = cat;
    categoryFormName = cat.name;
    categoryFormColor = cat.color;
    categoryFormProductivity = cat.productivityLevel as "productive" | "neutral" | "distracting";
    status = null;
  }

  function cancelCategoryForm() {
    categoryForm = null;
    status = null;
  }

  async function saveCategory() {
    if (!categoryForm || !categoryFormName.trim()) {
      status = { ok: false, text: "Category name is required." };
      return;
    }

    categorySaving = true;
    status = null;

    try {
      const trimmed = categoryFormName.trim();
      if (categoryForm.id === -1) {
        // Create
        await createCategory(trimmed, categoryFormColor, categoryFormProductivity);
        status = { ok: true, text: `Created category "${trimmed}".` };
      } else {
        // Update
        await updateCategory(
          categoryForm.id,
          trimmed,
          categoryFormColor,
          categoryFormProductivity
        );
        status = { ok: true, text: `Updated category "${trimmed}".` };
      }
      categoryForm = null;
      await refreshCategories();
      await refreshCategorizationRules(); // Rules might reference the changed category
    } catch (err) {
      status = { ok: false, text: String(err) };
    } finally {
      categorySaving = false;
    }
  }

  function startCreateRule() {
    ruleForm = {
      id: -1,
      priority: 100,
      appPattern: "",
      processPattern: "",
      titlePattern: "",
      categoryId: $categories[0]?.id ?? null,
    };
    ruleFormPriority = "100";
    ruleFormAppPattern = "";
    ruleFormProcessPattern = "";
    ruleFormTitlePattern = "";
    ruleFormCategoryId = $categories[0]?.id ?? null;
    status = null;
  }

  function startEditRule(rule: CategorizationRule) {
    ruleForm = rule;
    ruleFormPriority = String(rule.priority);
    ruleFormAppPattern = rule.appPattern;
    ruleFormProcessPattern = rule.processPattern;
    ruleFormTitlePattern = rule.titlePattern;
    ruleFormCategoryId = rule.categoryId;
    status = null;
  }

  function cancelRuleForm() {
    ruleForm = null;
    status = null;
  }

  async function saveRule() {
    // Falsy check, not just === null: category IDs start at 1 (SQLite
    // rowid), and a select binding could yield "" for the placeholder
    // option under some Svelte code paths — reject both rather than send
    // an invalid categoryId to the backend.
    if (!ruleForm || !ruleFormCategoryId) {
      status = { ok: false, text: "Category selection is required." };
      return;
    }

    // `parseInt` would silently truncate "1.5" to 1 and "12abc" to 12, so the
    // rule would save with a priority different from what was typed (item 49
    // review). Require a whole number and say so when it isn't.
    const priorityText = ruleFormPriority.trim();
    const priority = Number(priorityText);
    if (!priorityText || !Number.isInteger(priority)) {
      status = { ok: false, text: "Priority must be a whole number." };
      return;
    }

    const appPat = ruleFormAppPattern.trim();
    const procPat = ruleFormProcessPattern.trim();
    const titlePat = ruleFormTitlePattern.trim();

    if (!appPat && !procPat && !titlePat) {
      status = { ok: false, text: "At least one pattern (app, process, or title) must be non-empty." };
      return;
    }

    ruleSaving = true;
    status = null;

    try {
      const input: CategorizationRuleInput = {
        priority,
        appPattern: appPat,
        processPattern: procPat,
        titlePattern: titlePat,
        categoryId: ruleFormCategoryId,
      };

      if (ruleForm.id === -1) {
        // Create
        await createCategorizationRule(input);
        status = { ok: true, text: "Created categorization rule." };
      } else {
        // Update
        await updateCategorizationRule(ruleForm.id, input);
        status = { ok: true, text: "Updated categorization rule." };
      }
      ruleForm = null;
      await refreshCategorizationRules();
    } catch (err) {
      status = { ok: false, text: String(err) };
    } finally {
      ruleSaving = false;
    }
  }

  function confirmDelete(kind: "category" | "rule", id: number, name: string) {
    // WebKit (macOS WKWebView, Linux webkit2gtk) does not focus buttons on
    // mouse click — document.activeElement stays <body> there — so only a
    // real element is worth remembering; <body>/null routes the close to
    // the fallback button instead.
    const active = document.activeElement;
    deleteModalTrigger =
      active instanceof HTMLElement && active !== document.body ? active : null;
    pendingDelete = { kind, id, name };
    status = null;
  }

  function cancelDelete() {
    pendingDelete = null;
    status = null;
    refocusDeleteTrigger();
  }

  function refocusDeleteTrigger() {
    const trigger = deleteModalTrigger;
    deleteModalTrigger = null;
    // Confirming a delete unmounts the trigger (the deleted category's row
    // leaves the list), so fall back to the New Category button rather than
    // dropping focus to <body>.
    const fallback = document.querySelector<HTMLButtonElement>(
      "button[data-focus-fallback]"
    );
    const target = trigger?.isConnected === true ? trigger : (fallback ?? null);
    // Queue a microtask so the focus call lands after Svelte's flush has
    // unmounted the dialog (the state write schedules its own microtask
    // first).
    if (target) queueMicrotask(() => target.focus());
  }

  function handleGlobalKeydown(e: KeyboardEvent) {
    if (!pendingDelete) return;

    if (e.key === "Escape") {
      // Ignored while a delete is in flight: the dialog cannot unmount
      // mid-request without orphaning the in-flight status update.
      if (!deleting) {
        e.preventDefault();
        cancelDelete();
      }
      return;
    }

    // Tab containment (item 42): the overlay is the last element in the
    // DOM and the background is not inert, so native Tab would walk out
    // of the dialog into the page behind it. Wrap between the dialog's
    // first and last focusable control instead, and pull focus back in
    // if it lands outside (e.g. on <body> after the Delete button is
    // disabled at request start). While a delete is in flight both
    // buttons are disabled, the list comes up empty, and native Tab is
    // left alone — there is nothing focusable inside the dialog.
    if (e.key !== "Tab" || !dialogEl) return;

    const focusables = Array.from(
      dialogEl.querySelectorAll<HTMLElement>(
        "button:not([disabled]), a[href], input:not([disabled])," +
          " select:not([disabled]), textarea:not([disabled])," +
          ' [tabindex]:not([tabindex="-1"])'
      )
    );
    if (focusables.length === 0) return;

    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    const active = document.activeElement;
    const inside = active instanceof HTMLElement && dialogEl.contains(active);

    if (!inside) {
      e.preventDefault();
      first.focus();
      return;
    }
    if (e.shiftKey && active === first) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && active === last) {
      e.preventDefault();
      first.focus();
    }
  }

  // Item 42 (accessibility): move focus to Cancel when the dialog opens so
  // keyboard users land inside the modal, and let Escape dismiss it.
  $effect(() => {
    if (pendingDelete && dialogEl) {
      dialogEl
        .querySelector<HTMLButtonElement>("button[data-modal-cancel]")
        ?.focus();
    }
  });

  async function executeDelete() {
    if (!pendingDelete) return;

    deleting = true;
    status = null;

    try {
      if (pendingDelete.kind === "category") {
        await deleteCategory(pendingDelete.id);
        status = { ok: true, text: `Deleted category "${pendingDelete.name}".` };
      } else {
        await deleteCategorizationRule(pendingDelete.id);
        status = { ok: true, text: `Deleted rule "${pendingDelete.name}".` };
      }
      pendingDelete = null;
      // Category delete drops rules routing to it, so refresh both stores
      await refreshCategories();
      await refreshCategorizationRules();
    } catch (err) {
      status = { ok: false, text: String(err) };
    } finally {
      deleting = false;
      if (!pendingDelete) {
        // Success: the dialog closed and focus returns to the trigger
        // (or the fallback button when the trigger unmounted).
        refocusDeleteTrigger();
      } else {
        // Error: the dialog stays open, but the Delete button that was
        // focused got disabled at request start and focus fell to
        // <body>; pull it back to Cancel. Queued so it lands after the
        // flush that re-enables the buttons.
        queueMicrotask(() => {
          dialogEl
            ?.querySelector<HTMLButtonElement>("button[data-modal-cancel]")
            ?.focus();
        });
      }
    }
  }

  async function runBackfill() {
    backfilling = true;
    status = null;

    try {
      const count = await backfillCategorization();
      if (count === 0) {
        status = { ok: true, text: "No rows needed re-categorization." };
      } else {
        status = { ok: true, text: `Re-categorized ${count} row(s).` };
      }
      // No refresh here: this page's category rows carry id/name/color/level
      // only — no tracked totals that backfill could have shifted (item 49
      // review). The category detail page refetches on its own.
    } catch (err) {
      status = { ok: false, text: String(err) };
    } finally {
      backfilling = false;
    }
  }

  onMount(() => {
    loadAll();
  });
</script>

<main class="min-h-screen bg-background p-4">
  <div class="mx-auto mt-4 w-full max-w-screen-2xl space-y-6">
    <header class="space-y-1">
      <h1 class="text-2xl font-semibold">Categories & Rules</h1>
      <p class="text-sm text-muted-foreground">
        Organize your apps into categories and define matching rules to automatically
        categorize activity.
      </p>
    </header>

    {#if status}
      <div class="rounded-lg border px-4 py-3 text-sm" class:border-green-600={status.ok} class:border-red-600={!status.ok}>
        {status.text}
      </div>
    {/if}

    <!-- Categories Card -->
    <Card.Root>
      <Card.Header>
        <Card.Title class="flex items-center gap-2">
          <CirclePlus class="h-4 w-4" />
          Categories
        </Card.Title>
        <Card.Action>
          <Button
            size="sm"
            onclick={startCreateCategory}
            disabled={$categoriesLoading}
            data-focus-fallback=""
          >
            <CirclePlus class="h-4 w-4" />
            New Category
          </Button>
        </Card.Action>
      </Card.Header>
      <Card.Content class="space-y-4">
        {#if $categoriesLoading}
          <p class="text-sm text-muted-foreground">Loading categories...</p>
        {:else if $categoriesError}
          <p class="text-sm text-red-600">Error: {$categoriesError}</p>
        {:else if $categories.length === 0}
          <p class="text-sm text-muted-foreground">
            No categories yet. Click "New Category" to create one.
          </p>
        {:else}
          <div class="space-y-2">
            {#each $categories as cat (cat.id)}
              <div class="flex items-center justify-between rounded-lg border p-3" data-category-id={cat.id}>
                <div class="flex items-center gap-3">
                  <div
                    class="h-6 w-6 rounded-full"
                    style="background-color: {cat.color}"
                  ></div>
                  <div>
                    <p class="font-medium">{cat.name}</p>
                    <Badge variant={productivityBadgeVariant(cat.productivityLevel)}>
                      {cat.productivityLevel}
                    </Badge>
                  </div>
                </div>
                <div class="flex gap-2">
                  <Button
                    variant="ghost"
                    size="sm"
                    onclick={() => startEditCategory(cat)}
                    aria-label="Edit category {cat.name}"
                  >
                    <Pencil class="h-4 w-4" />
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    onclick={() => confirmDelete("category", cat.id, cat.name)}
                    aria-label="Delete category {cat.name}"
                  >
                    <Trash2 class="h-4 w-4" />
                  </Button>
                </div>
              </div>
            {/each}
          </div>
        {/if}

        {#if categoryForm}
          <div class="space-y-4 rounded-lg border p-4">
            <h3 class="font-medium">
              {categoryForm.id === -1 ? "New Category" : "Edit Category"}
            </h3>
            <div class="space-y-2">
              <Label.Label for="category-name">Name</Label.Label>
              <Input
                id="category-name"
                bind:value={categoryFormName}
                placeholder="e.g., Work"
                maxlength={100}
              />
            </div>
            <div class="space-y-2">
              <Label.Label for="category-color">Color</Label.Label>
              <div class="flex flex-wrap gap-2">
                {#each PRESET_COLORS as color}
                  <button
                    type="button"
                    class="h-8 w-8 rounded-full border-2"
                    style="background-color: {color}"
                    class:border-foreground={categoryFormColor === color}
                    onclick={() => (categoryFormColor = color)}
                    aria-label="Select color {color}"
                  ></button>
                {/each}
              </div>
            </div>
            <div class="space-y-2">
              <Label.Label for="category-productivity">Productivity Level</Label.Label>
              <select
                id="category-productivity"
                bind:value={categoryFormProductivity}
                class="h-9 rounded-lg border bg-card px-3 text-sm shadow-sm"
              >
                {#each PRODUCTIVITY_LEVELS as level}
                  <option value={level.value}>{level.label}</option>
                {/each}
              </select>
            </div>
            <div class="flex gap-2">
              <Button onclick={saveCategory} disabled={categorySaving}>
                {categorySaving ? "Saving..." : "Save"}
              </Button>
              <Button variant="outline" onclick={cancelCategoryForm} disabled={categorySaving}>
                Cancel
              </Button>
            </div>
          </div>
        {/if}
      </Card.Content>
    </Card.Root>

    <!-- Rules Card -->
    <Card.Root>
      <Card.Header>
        <Card.Title class="flex items-center gap-2">
          <RefreshCw class="h-4 w-4" />
          Categorization Rules
        </Card.Title>
        <Card.Action>
          <Button size="sm" onclick={startCreateRule} disabled={$categoriesLoading || $categories.length === 0}>
            <CirclePlus class="h-4 w-4" />
            New Rule
          </Button>
        </Card.Action>
      </Card.Header>
      <Card.Content class="space-y-4">
        {#if $categorizationRulesLoading}
          <p class="text-sm text-muted-foreground">Loading rules...</p>
        {:else if $categorizationRulesError}
          <p class="text-sm text-red-600">Error: {$categorizationRulesError}</p>
        {:else if $categorizationRules.length === 0}
          <p class="text-sm text-muted-foreground">
            No rules yet. Click "New Rule" to create one.
          </p>
        {:else}
          <div class="space-y-2">
            {#each $categorizationRules as rule (rule.id)}
              {@const cat = getCategoryForRule(rule)}
              <div class="rounded-lg border p-3" data-rule-id={rule.id}>
                <div class="flex items-start justify-between">
                  <div class="flex-1 space-y-1">
                    <div class="flex items-center gap-2">
                      <Badge variant="outline">Priority {rule.priority}</Badge>
                      {#if cat}
                        <Badge variant="secondary" style="background-color: {cat.color}20; color: {cat.color}">
                          {cat.name}
                        </Badge>
                      {/if}
                    </div>
                    <div class="space-y-1 text-sm text-muted-foreground">
                      {#if rule.appPattern}
                        <p>App: <code class="rounded bg-muted px-1">{rule.appPattern}</code></p>
                      {/if}
                      {#if rule.processPattern}
                        <p>Process: <code class="rounded bg-muted px-1">{rule.processPattern}</code></p>
                      {/if}
                      {#if rule.titlePattern}
                        <p>Title: <code class="rounded bg-muted px-1">{rule.titlePattern}</code></p>
                      {/if}
                    </div>
                  </div>
                  <div class="flex gap-2">
                    <Button
                      variant="ghost"
                      size="sm"
                      onclick={() => startEditRule(rule)}
                      aria-label="Edit rule"
                    >
                      <Pencil class="h-4 w-4" />
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      onclick={() => confirmDelete("rule", rule.id, `${rule.appPattern || rule.processPattern || rule.titlePattern}`)}
                      aria-label="Delete rule"
                    >
                      <Trash2 class="h-4 w-4" />
                    </Button>
                  </div>
                </div>
              </div>
            {/each}
          </div>
        {/if}

        {#if ruleForm}
          <div class="space-y-4 rounded-lg border p-4">
            <h3 class="font-medium">
              {ruleForm.id === -1 ? "New Rule" : "Edit Rule"}
            </h3>
            <div class="space-y-2">
              <Label.Label for="rule-priority">Priority (lower = higher precedence)</Label.Label>
              <Input
                id="rule-priority"
                value={ruleFormPriority}
                oninput={(e) => (ruleFormPriority = e.currentTarget.value)}
                type="number"
                min="0"
                max="999"
              />
            </div>
            <div class="space-y-2">
              <Label.Label for="rule-category">Category</Label.Label>
              <select
                id="rule-category"
                bind:value={ruleFormCategoryId}
                class="h-9 w-full rounded-lg border bg-card px-3 text-sm shadow-sm"
              >
                <option value={null}>Select a category...</option>
                {#each $categories as cat (cat.id)}
                  <option value={cat.id}>{cat.name}</option>
                {/each}
              </select>
            </div>
            <div class="space-y-2">
              <Label.Label for="rule-app">App Pattern (substring match)</Label.Label>
              <Input
                id="rule-app"
                bind:value={ruleFormAppPattern}
                placeholder="e.g., Chrome"
              />
            </div>
            <div class="space-y-2">
              <Label.Label for="rule-process">Process Pattern (substring match)</Label.Label>
              <Input
                id="rule-process"
                bind:value={ruleFormProcessPattern}
                placeholder="e.g., chrome.exe"
              />
            </div>
            <div class="space-y-2">
              <Label.Label for="rule-title">Window Title Pattern (substring match)</Label.Label>
              <Input
                id="rule-title"
                bind:value={ruleFormTitlePattern}
                placeholder="e.g., Gmail"
              />
            </div>
            <p class="text-xs text-muted-foreground">
              At least one pattern must be non-empty.
            </p>
            <div class="flex gap-2">
              <Button onclick={saveRule} disabled={ruleSaving}>
                {ruleSaving ? "Saving..." : "Save"}
              </Button>
              <Button variant="outline" onclick={cancelRuleForm} disabled={ruleSaving}>
                Cancel
              </Button>
            </div>
          </div>
        {/if}
      </Card.Content>
    </Card.Root>

    <!-- Backfill Card -->
    <Card.Root>
      <Card.Header>
        <Card.Title class="flex items-center gap-2">
          <RefreshCw class="h-4 w-4" />
          Backfill Historical Activity
        </Card.Title>
      </Card.Header>
      <Card.Content class="space-y-3">
        <p class="text-sm text-muted-foreground">
          Re-apply all categorization rules to existing activity rows. This is useful
          after creating new rules or changing existing ones.
        </p>
        <Button onclick={runBackfill} disabled={backfilling} class="w-full sm:w-auto">
          <RefreshCw class="h-4 w-4" />
          {backfilling ? "Running..." : "Run Backfill"}
        </Button>
      </Card.Content>
    </Card.Root>
  </div>
</main>

<svelte:window onkeydown={handleGlobalKeydown} />

{#if pendingDelete}
  <!-- Deletion Confirmation Modal (simple, no dialog component yet) -->
  <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/50">
    <div
      bind:this={dialogEl}
      role="dialog"
      aria-modal="true"
      aria-labelledby="delete-dialog-title"
      aria-describedby="delete-dialog-desc"
      class="w-full max-w-md rounded-lg border bg-background p-6 shadow-lg"
    >
      <h2 id="delete-dialog-title" class="text-lg font-semibold">
        Delete {pendingDelete.kind}?
      </h2>
      <p id="delete-dialog-desc" class="mt-2 text-sm text-muted-foreground">
        Are you sure you want to delete "{pendingDelete.name}"?
        {#if pendingDelete.kind === "category"}
          This will also remove any rules that route to this category, and any
          goals scoped to it (with their notification history). Activity already
          categorized will become "Uncategorized".
        {/if}
      </p>
      <div class="mt-4 flex gap-2">
        <Button variant="destructive" onclick={executeDelete} disabled={deleting}>
          {deleting ? "Deleting..." : "Delete"}
        </Button>
        <Button
          variant="outline"
          onclick={cancelDelete}
          disabled={deleting}
          data-modal-cancel=""
        >
          Cancel
        </Button>
      </div>
    </div>
  </div>
{/if}