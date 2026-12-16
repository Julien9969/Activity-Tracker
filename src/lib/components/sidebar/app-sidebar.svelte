<script lang="ts">
	import ActivityIcon from "@lucide/svelte/icons/activity";
	import CalendarDaysIcon from "@lucide/svelte/icons/calendar-days";
	import ChartLineIcon from "@lucide/svelte/icons/chart-line";
	import HouseIcon from "@lucide/svelte/icons/house";
	import SearchIcon from "@lucide/svelte/icons/search";
	import Settings2Icon from "@lucide/svelte/icons/settings-2";
	import ShapesIcon from "@lucide/svelte/icons/shapes";
	import TimelineIcon from "@lucide/svelte/icons/timeline";
	import TimerIcon from "@lucide/svelte/icons/timer";
	import { page } from "$app/state";
	import NavMain from "./nav-main.svelte";
	import * as Sidebar from "$lib/components/ui/sidebar/index.js";
	import { useSidebar } from "$lib/components/ui/sidebar/index.js";
	import type { ComponentProps } from "svelte";
	import CalendarRange from "$lib/components/Calendar-range.svelte";
	import { Calendar1Icon } from "@lucide/svelte";

	const sidebar = useSidebar();

	// Real navigation only — the template's fake user, teams and footer menu
	// were removed (roadmap item 47); the theme toggle lives in the title bar.
	const navPages = [
		{
			title: "Dashboard",
			url: "/",
			icon: HouseIcon,
		},
		{
			title: "Timeline",
			url: "/timeline",
			icon: TimelineIcon,
		},
		{
			title: "Trends",
			url: "/trends",
			icon: ChartLineIcon,
		},
		{
			title: "Weekly",
			url: "/weekly",
			icon: CalendarDaysIcon,
		},
		{
			title: "Categories",
			url: "/categories",
			icon: ShapesIcon,
		},
		{
			title: "Focus",
			url: "/focus",
			icon: TimerIcon,
		},
		{
			title: "Search",
			url: "/search",
			icon: SearchIcon,
		},
		{
			title: "Settings",
			url: "/settings",
			icon: Settings2Icon,
		},
	];

	const pages = $derived(
		navPages.map((item) => ({
			...item,
			isActive: item.url !== "#" && page.url.pathname === item.url,
		}))
	);

	let {
		ref = $bindable(null),
		collapsible = "icon",
		...restProps
	}: ComponentProps<typeof Sidebar.Root> = $props();
</script>

<Sidebar.Root bind:ref {collapsible} {...restProps}>
	<Sidebar.Header>
		{#if sidebar.state === "expanded"}
			<div class="flex h-8 items-center gap-2 px-2">
				<ActivityIcon class="size-5 shrink-0 text-primary" aria-hidden="true" />
				<span class="truncate text-sm font-semibold">Activity Tracker</span>
			</div>
		{:else}
			<div class="flex h-8 items-center justify-center">
				<ActivityIcon class="size-5 text-primary" aria-hidden="true" />
			</div>
		{/if}
	</Sidebar.Header>
	<Sidebar.Content>
		<NavMain items={pages} />
		<Sidebar.Separator />
		{#if sidebar.state === "expanded"}
			<CalendarRange />
		{:else}
			<Sidebar.Group>
				<Sidebar.Menu>
					<Sidebar.MenuItem>
						<Sidebar.MenuButton tooltipContent="Calendar">
							<Calendar1Icon />
							<span>Calendar</span>
						</Sidebar.MenuButton>
					</Sidebar.MenuItem>
				</Sidebar.Menu>
			</Sidebar.Group>
		{/if}
	</Sidebar.Content>
	<Sidebar.Rail />
</Sidebar.Root>
