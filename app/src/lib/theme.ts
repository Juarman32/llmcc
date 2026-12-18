// Tema de la interfaz: "system" sigue a Windows; "dark" y "light" lo fijan.
import { getCurrentWindow } from "@tauri-apps/api/window";

export type ThemePref = "system" | "dark" | "light";

const media = window.matchMedia("(prefers-color-scheme: light)");

const KEY = "theme";

export function loadTheme(): ThemePref {
  const t = localStorage.getItem(KEY);
  if (t === "dark" || t === "light" || t === "system") return t;
  return "system";
}

export function applyTheme(pref: ThemePref) {
  localStorage.setItem(KEY, pref);
  const light = pref === "light" || (pref === "system" && media.matches);
  document.documentElement.dataset.theme = light ? "light" : "dark";
  // Barra de título de Windows a juego (null = la del sistema).
  getCurrentWindow().setTheme(pref === "system" ? null : pref).catch(() => {});
}

// Si el usuario sigue al sistema, reaccionar al cambio de tema de Windows.
media.addEventListener("change", () => {
  if (loadTheme() === "system") applyTheme("system");
});
