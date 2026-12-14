// Tauri doesn't have a Node.js server to do proper SSR
// so we will use adapter-static to prerender the app (SSG)
// See: https://v2.tauri.app/start/frontend/sveltekit/ for more info
import adapter from "@sveltejs/adapter-static";
import { vitePreprocess } from "@sveltejs/vite-plugin-svelte";

/** @type {import('@sveltejs/kit').Config} */
const config = {
  preprocess: vitePreprocess(),
  kit: {
    // `fallback` makes the static build serve a generated shell (200.html)
    // for routes that were not prerendered — the dynamic detail pages
    // (roadmap item 28) declare `prerender = false` because their route
    // params are unknown at build time, and SvelteKit renders them in the
    // browser instead.
    adapter: adapter({ fallback: "200.html" }),
  },
};

export default config;
