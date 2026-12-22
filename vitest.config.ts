import { defineConfig } from "vitest/config";
import path from "path";

export default defineConfig({
  define: {
    __SCREENSHOT_ENABLED__: JSON.stringify(process.env.VITE_SCREENSHOT !== "0"),
    __CLIPBOARD_HISTORY_ENABLED__: JSON.stringify(
      process.env.VITE_CLIPBOARD_HISTORY !== "0",
    ),
  },
  test: {
    globals: true,
    environment: "jsdom",
    include: ["src/**/*.test.{ts,tsx}"],
    setupFiles: ["./vitest.setup.ts"],
    pool: "forks",
  },
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },
});
