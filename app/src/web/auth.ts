// LLMCC Server: cuenta y sesión de la web.
export interface AuthState { configured: boolean; open: boolean; user: string | null }

async function post(url: string, body: unknown): Promise<void> {
  const r = await fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
  if (!r.ok) {
    const t = await r.text();
    let msg = `Error ${r.status}`;
    try { const j = JSON.parse(t); if (typeof j === "string") msg = j; } catch { /* texto plano */ }
    throw msg;
  }
}

export const auth = {
  state: async (): Promise<AuthState> => (await fetch("/api/auth/state")).json(),
  setup: (code: string, user: string, password: string) => post("/api/auth/setup", { code, user, password }),
  login: (user: string, password: string) => post("/api/auth/login", { user, password }),
  logout: () => post("/api/auth/logout", {}),
  changePassword: (current: string, next: string) => post("/api/auth/password", { current, new: next }),
};
