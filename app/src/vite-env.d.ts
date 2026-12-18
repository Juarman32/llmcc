/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** "web" en la interfaz de LLMCC Server (`npm run build:web`). */
  readonly VITE_TARGET?: string;
}

