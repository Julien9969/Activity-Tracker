// Client-only route (roadmap item 29): the search query lives in the URL
// and every search needs the live database, so this page is never
// prerendered. The adapter's `fallback: "200.html"` (svelte.config.js)
// serves the app shell and SvelteKit renders the page in the browser.
export const prerender = false;