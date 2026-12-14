// Client-only dynamic route (roadmap item 28): the route param is unknown
// at build time, so this page is never prerendered. The adapter's
// `fallback: "200.html"` (svelte.config.js) serves the app shell for it
// and SvelteKit renders the page in the browser.
export const prerender = false;