import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  // Tauri serves the built assets through its own protocol, where the bundle is
  // mounted at the root of the app origin. Without a relative base Vite emits
  // absolute `/assets/...` URLs that resolve outside that origin, so index.html
  // loads but every script and stylesheet 404s and the window stays blank.
  base: "./",
  plugins: [react()],
  build: {
    // esbuild's minifier drops the local `let` backing xterm's in-method
    // const enum in requestMode, producing an undeclared global that only
    // throws when a program sends a DECRQM mode query (Vim does). Terser
    // keeps the declaration, so the production bundle stays correct.
    minify: "terser",
  },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
  },
});
