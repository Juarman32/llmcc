// LLMCC Server: arrastrar archivos del PC no sirve (los modelos están en el servidor).
export function getCurrentWebview() {
  return { onDragDropEvent: async (_h: unknown) => () => {} };
}
