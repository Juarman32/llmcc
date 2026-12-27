// Qué hace la X de la ventana (app de escritorio): minimizar a la bandeja o
// cerrar LLMCC. Hasta que el usuario elige, se pregunta la primera vez.
export type CloseAction = "ask" | "tray" | "quit";
const KEY = "closeAction";

import { platform } from "./platform";

export function getCloseAction(): CloseAction {
  // Sin icono de bandeja visible (GNOME sin la extensión AppIndicator…), la X
  // cierra: nunca se deja la ventana oculta sin forma de volver a ella.
  if (!platform.tray) return "quit";
  const v = localStorage.getItem(KEY);
  return v === "tray" || v === "quit" ? v : "ask";
}
export function setCloseAction(v: CloseAction) {
  if (v === "ask") localStorage.removeItem(KEY);
  else localStorage.setItem(KEY, v);
}
