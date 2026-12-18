// LLMCC Server: elegir rutas *del servidor* (no del PC del navegador).
import { mount, unmount } from "svelte";
import PathPicker from "./PathPicker.svelte";
import { notice, serverInfo } from "./bus";

export interface DialogFilter { name: string; extensions: string[] }
export interface OpenDialogOptions { directory?: boolean; multiple?: boolean; title?: string; filters?: DialogFilter[]; defaultPath?: string }
export interface SaveDialogOptions { title?: string; filters?: DialogFilter[]; defaultPath?: string }

export function open(opts: OpenDialogOptions = {}): Promise<string | null> {
  return new Promise((resolve) => {
    const target = document.createElement("div");
    document.body.appendChild(target);
    const c = mount(PathPicker, {
      target,
      props: {
        directory: !!opts.directory,
        title: opts.title ?? (opts.directory ? "Elige una carpeta del servidor" : "Elige un archivo del servidor"),
        extensions: (opts.filters ?? []).flatMap((f) => f.extensions).filter((e) => e && e !== "exe"),
        start: opts.defaultPath ?? null,
        done: (p: string | null) => {
          unmount(c);
          target.remove();
          resolve(p);
        },
      },
    });
  });
}

/** Guarda en `<datos>/exportados/<nombre>` y, cuando el archivo exista, lo descarga el navegador. */
export async function save(opts: SaveDialogOptions = {}): Promise<string | null> {
  const info = await serverInfo();
  const sep = info.os === "windows" ? "\\" : "/";
  const name = (opts.defaultPath ?? "llmcc-export").split(/[\\/]/).pop()!;
  const path = `${info.home}${sep}exportados${sep}${name}`;
  void fetchWhenReady(path, name);
  return path;
}

async function fetchWhenReady(path: string, name: string) {
  const start = Date.now();
  let lastSize = -1;
  while (Date.now() - start < 5 * 60_000) {
    await new Promise((r) => setTimeout(r, 1000));
    const r = await fetch(`/api/download?path=${encodeURIComponent(path)}`, { method: "GET" }).catch(() => null);
    if (!r || !r.ok) continue;
    const blob = await r.blob();
    if (blob.size !== lastSize) { lastSize = blob.size; continue; } // aún escribiéndose
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = name;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
    notice(`Descargado ${name} (también queda en el servidor: ${path})`);
    return;
  }
}
