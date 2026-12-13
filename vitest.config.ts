import path from "path";
import { defineConfig } from "vitest/config";

// Unit tests for pure TypeScript (services, utilities).
// Component/E2E tests live in tests/e2e and run under Playwright instead.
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