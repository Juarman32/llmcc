// LLMCC Server: en el navegador no hay ventana propia que manejar.
const win = {
  show: async () => {},
  minimize: async () => {},
  toggleMaximize: async () => {},
  close: async () => {},
  setTheme: async (_t?: unknown) => {},
  setTitle: async (t: string) => { document.title = t.replace("Local LLM Control Center", "LLMCC Server"); },
};
export function getCurrentWindow() { return win; }
