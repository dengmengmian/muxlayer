import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import path from "path";

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(async () => ({
  define: {
    __SCREENSHOT_ENABLED__: JSON.stringify(process.env.VITE_SCREENSHOT !== "0"),
    __CLIPBOARD_HISTORY_ENABLED__: JSON.stringify(
      process.env.VITE_CLIPBOARD_HISTORY !== "0",
    ),
  },
  plugins: [react(), tailwindcss()],
  build: {
    rollupOptions: {
      input: process.env.VITE_CLIPBOARD_HISTORY === "0"
        ? ["index.html"]
        : ["index.html", "clipboard.html"],
    },
  },
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
}));
