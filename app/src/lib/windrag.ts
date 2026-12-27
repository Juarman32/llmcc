// Zonas para arrastrar la ventana sin marco. En Windows se usa
// `data-tauri-drag-region` (incluye el doble clic para maximizar). En Linux,
// arrastrar desde el primer clic entrega el ratón al gestor de ventanas y el
// doble clic nunca llega: aquí se arrastra solo al mover y el doble clic
// maximiza o restaura.
import { getCurrentWindow } from "@tauri-apps/api/window";
import { isLinuxDesktop } from "./platform";

export const nativeDrag = () => !isLinuxDesktop();

export function winDrag(node: HTMLElement) {
  if (!isLinuxDesktop()) return;
  let down: { x: number; y: number } | null = null;
  const onDown = (e: MouseEvent) => {
    if (e.button === 0 && e.target === node && e.detail < 2) down = { x: e.clientX, y: e.clientY };
  };
  const onMove = (e: MouseEvent) => {
    if (down && Math.hypot(e.clientX - down.x, e.clientY - down.y) > 3) {
      down = null;
      getCurrentWindow().startDragging().catch(() => {});
    }
  };
  const onUp = () => (down = null);
  const onDbl = (e: MouseEvent) => {
    if (e.target === node) { down = null; getCurrentWindow().toggleMaximize().catch(() => {}); }
  };
  node.addEventListener("mousedown", onDown);
  node.addEventListener("dblclick", onDbl);
  window.addEventListener("mousemove", onMove);
  window.addEventListener("mouseup", onUp);
  return {
    destroy() {
      node.removeEventListener("mousedown", onDown);
      node.removeEventListener("dblclick", onDbl);
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    },
  };
}
