// Sistema en el que corre la app de escritorio (lo dice el backend) y lo que
// allí se puede hacer. Se carga antes de montar la interfaz (main.ts), así que
// los componentes pueden leerlo al iniciarse.
import { IS_WEB } from "./edition";

export type Platform = {
  os: "windows" | "linux" | "macos";
  /** Se puede dejar LLMCC en la bandeja y volver desde su icono. */
  tray: boolean;
  /** Linux: ejecutándose como AppImage. */
  appimage: boolean;
  /** Linux: escritorio (GNOME, KDE…). */
  desktop: string | null;
};

export const platform: Platform = { os: IS_WEB ? "linux" : "windows", tray: !IS_WEB, appimage: false, desktop: null };

/** App de escritorio en Windows: Focus, Strata, plan de energía, registro… */
export const isWindowsDesktop = () => !IS_WEB && platform.os === "windows";
/** App de escritorio en Linux. */
export const isLinuxDesktop = () => !IS_WEB && platform.os === "linux";

export async function loadPlatform() {
  if (IS_WEB) return;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    Object.assign(platform, await invoke<Platform>("platform"));
  } catch (e) {
    console.error("platform", e);
  }
}
