// Avisos y datos del servidor para los módulos web.
export interface ServerInfo { version: string; os: string; home: string; commands: number; hostname: string | null }

let info: Promise<ServerInfo> | null = null;
export function serverInfo(): Promise<ServerInfo> {
  info ??= fetch("/api/info").then((r) => r.json());
  return info;
}

export function notice(msg: string) {
  window.dispatchEvent(new CustomEvent("llmcc-notice", { detail: msg }));
}
