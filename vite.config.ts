import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import process from "node:process";
import { fileURLToPath } from "node:url";

const host = process.env["TAURI_DEV_HOST"];
// Development only: `MOSS_MOCK_IPC=1 pnpm dev` runs the interface in a plain
// browser against src/dev/mockTauri.ts instead of the Rust core.
const mockIpc = process.env["MOSS_MOCK_IPC"] === "1";

export default defineConfig({
  plugins: [react()],
  resolve: mockIpc
    ? {
        alias: [
          {
            find: /^@tauri-apps\/api\/(core|event)$/,
            replacement: fileURLToPath(new URL("./src/dev/mockTauri.ts", import.meta.url)),
          },
        ],
      }
    : undefined,
  // Keep Vite from hiding Rust compile errors.
  clearScreen: false,
  build: {
    // One desktop bundle loaded from disk; the code highlighter is split out.
    chunkSizeWarningLimit: 600,
  },
  server: {
    // Tauri expects a fixed port.
    port: 1420,
    strictPort: true,
    host: host ?? false,
    ws: host ? { protocol: "ws", host, port: 1421 } : undefined,
    watch: { ignored: ["**/src-tauri/**"] },
  },
});
