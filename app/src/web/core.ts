// LLMCC Server: `invoke` por HTTP en vez de por Tauri (misma firma).
import { notice } from "./bus";

export async function invoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  // Lo que en escritorio abre algo en el equipo, aquí se hace en el navegador.
  if (cmd === "open_url") {
    window.open(String(args.url), "_blank", "noopener");
    return undefined as T;
  }
  if (cmd === "reveal_path" || cmd === "logs_open_dir") {
    notice(`Está en el servidor: ${args.path ?? "carpeta de registros de LLMCC (logs)"}`);
    return undefined as T;
  }
  if (cmd === "open_chat") {
    window.open(String(args.url).replace("127.0.0.1", location.hostname).replace("localhost", location.hostname), "_blank", "noopener");
    return undefined as T;
  }
  const r = await fetch(`/api/invoke/${encodeURIComponent(cmd)}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(args ?? {}),
  });
  // La sesión caducó o se cerró: vuelve a la pantalla de entrar.
  if (r.status === 401) {
    location.reload();
    throw "Inicia sesión en LLMCC Server";
  }
  const text = await r.text();
  const body = text ? JSON.parse(text) : null;
  // Como Tauri: si falla, se rechaza con el mensaje (texto).
  if (!r.ok) throw typeof body === "string" ? body : `Error ${r.status}`;
  return body as T;
}

export function convertFileSrc(path: string): string {
  return path;
}
