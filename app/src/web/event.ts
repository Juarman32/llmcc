// LLMCC Server: eventos por SSE (`/api/events`) con la firma de `@tauri-apps/api/event`.
export type UnlistenFn = () => void;
export interface Event<T> { event: string; id: number; payload: T }
type Handler = (e: Event<unknown>) => void;

const handlers = new Map<string, Set<Handler>>();
let es: EventSource | null = null;

function connect() {
  if (es) return;
  es = new EventSource("/api/events");
  es.onmessage = (m) => {
    try {
      const { event, payload } = JSON.parse(m.data);
      for (const h of handlers.get(event) ?? []) h({ event, id: 0, payload });
    } catch { /* evento raro: se ignora */ }
  };
}

export async function listen<T>(event: string, handler: (e: Event<T>) => void): Promise<UnlistenFn> {
  connect();
  let set = handlers.get(event);
  if (!set) handlers.set(event, (set = new Set()));
  set.add(handler as Handler);
  return () => set!.delete(handler as Handler);
}

export async function emit(): Promise<void> {}
