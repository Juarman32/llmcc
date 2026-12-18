import { mount } from "svelte";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App.svelte";
import { applyTheme, loadTheme } from "./lib/theme";
import { IS_WEB } from "./lib/edition";
import "./app.css";

applyTheme(loadTheme());

const target = document.getElementById("app")!;

async function start() {
  // LLMCC Server: antes de la app, crear la cuenta (primer inicio) o entrar.
  if (IS_WEB) {
    const { auth } = await import("./web/auth");
    const st = await auth.state().catch(() => null);
    if (st && !st.open && !st.user) {
      const Gate = (await import("./web/AuthGate.svelte")).default;
      return mount(Gate, { target, props: { configured: st.configured } });
    }
  }
  return mount(App, { target });
}

const app = start();

// La ventana nace oculta (tauri.conf.json) para no enseñar un lienzo vacío:
// se muestra tras el primer pintado de la interfaz.
if (!IS_WEB) requestAnimationFrame(() => requestAnimationFrame(() => { getCurrentWindow().show(); }));

export default app;
