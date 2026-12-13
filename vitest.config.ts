import path from "path";
import { defineConfig } from "vitest/config";

// Unit tests for pure TypeScript (services, utilities).
// Component/E2E tests live in tests/e2e and run under Playwright instead.

// Pin the test timezone to a zone that observes DST so day-boundary tests can
// assert real 23h/25h days. Set before any worker/test module loads so the
// runtime picks it up (Node caches the TZ per process on first use).
process.env.TZ = "Europe/Paris";

export default defineConfig({
  resolve: {
    alias: {
      $lib: path.resolve("./src/lib"),
    },
  },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.ts"],
    exclude: ["node_modules/**", ".svelte-kit/**", "src-tauri/**", "tests/**"],
  },
});