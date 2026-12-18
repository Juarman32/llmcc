import { defineConfig, loadEnv } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { fileURLToPath } from "node:url";

// Puerto fijo que espera tauri.conf.json (devUrl).
// `--mode web` (npm run build:web) compila la interfaz de LLMCC Server: las
// APIs de Tauri se sustituyen por las de `src/web` (HTTP + SSE) y sale a dist-web.
export default defineConfig(({ mode }) => {
  const web = mode === "web";
  const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));
  const tauriWeb = web
    ? {
        "@tauri-apps/api/core": here("./src/web/core.ts"),
        "@tauri-apps/api/event": here("./src/web/event.ts"),
        "@tauri-apps/api/window": here("./src/web/window.ts"),
        "@tauri-apps/api/webview": here("./src/web/webview.ts"),
        "@tauri-apps/plugin-dialog": here("./src/web/dialog.ts"),
      }
    : {};
  return {
    plugins: [svelte()],
    clearScreen: false,
    define: { "import.meta.env.VITE_TARGET": JSON.stringify(web ? "web" : "desktop") },
    resolve: {
      alias: { ...tauriWeb },
    },
    server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
    build: { target: "es2022", outDir: web ? "dist-web" : "dist" },
  };
});
