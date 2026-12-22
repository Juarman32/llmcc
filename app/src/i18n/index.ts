// Idiomas de la interfaz: español (el del código), inglés y chino.
//
// Los textos se escriben en español en los componentes y en el núcleo (los
// mensajes de Rust llegan tal cual). Aquí se traducen en el DOM: cada nodo de
// texto y los atributos visibles se buscan en un diccionario (`en.json`,
// `zh.json`), con plantillas para las partes variables ("{0} modelos"). Así no
// hay que tocar cada componente, y lo que no está traducido sigue en español.
//
// No se traduce lo que va dentro de `translate="no"`, <code>, <pre>, campos de
// texto ni lo editable: contenido del usuario, del modelo y registros.
//
// Diccionarios: `node scripts/i18n-extract.mjs` saca los textos a
// `fuente.json`; `node scripts/i18n-missing.mjs` lista los que faltan en
// `en.json` / `zh.json` (se añaden a mano, con la clave en español).

export type Lang = "es" | "en" | "zh";
export const LANGS: { id: Lang; name: string }[] = [
  { id: "es", name: "Español" },
  { id: "en", name: "English" },
  { id: "zh", name: "中文" },
];
const KEY = "lang";

export function savedLang(): Lang | null {
  const s = localStorage.getItem(KEY);
  return s === "es" || s === "en" || s === "zh" ? s : null;
}

/** Idioma en uso: el elegido en Configuración o, si no, el del sistema. */
export function getLang(): Lang {
  const s = savedLang();
  if (s) return s;
  const n = (navigator.languages?.[0] ?? navigator.language ?? "").toLowerCase();
  if (n.startsWith("es")) return "es";
  if (n.startsWith("zh")) return "zh";
  return "en";
}

/** Cambia el idioma (null = el del sistema). Recarga la interfaz. */
export function setLang(l: Lang | null) {
  if (l) localStorage.setItem(KEY, l);
  else localStorage.removeItem(KEY);
  location.reload();
}

export const lang: Lang = getLang();

/** Para fechas y números: "es-ES", "en-US", "zh-CN". */
export const locale = lang === "es" ? "es-ES" : lang === "zh" ? "zh-CN" : "en-US";

// --- Diccionario -------------------------------------------------------------

interface Pattern {
  re: RegExp;
  out: string;
}
const exact = new Map<string, string>();
const prefix = new Map<string, Pattern[]>(); // por los 2 primeros caracteres
const suffix = new Map<string, Pattern[]>(); // por los 2 últimos
const loose: Pattern[] = []; // sin texto fijo al principio ni al final
const cache = new Map<string, string | null>();
let active = false;

const norm = (s: string) => s.replace(/\s+/g, " ").trim();
const esc = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

function load(dict: Record<string, string>) {
  for (const [src, out] of Object.entries(dict)) {
    if (!out) continue;
    const k = norm(src);
    if (!/\{\d+\}/.test(k)) {
      exact.set(k, out);
      continue;
    }
    const parts = k.split(/\{(\d+)\}/);
    // parts: literal, n, literal, n, …, literal
    let re = "^";
    const order: number[] = [];
    for (let i = 0; i < parts.length; i++) {
      if (i % 2 === 0) re += esc(parts[i]);
      else {
        order.push(Number(parts[i]));
        re += "(.*?)";
      }
    }
    re += "$";
    // Las capturas van en el orden del texto; la salida usa los números.
    const outMapped = out.replace(/\{(\d+)\}/g, (_, n) => `{${order.indexOf(Number(n))}}`);
    const p: Pattern = { re: new RegExp(re, "s"), out: outMapped };
    const head = parts[0];
    const tail = parts[parts.length - 1];
    if (head.length >= 2) push(prefix, head.slice(0, 2), p);
    else if (tail.length >= 2) push(suffix, tail.slice(-2), p);
    else loose.push(p);
  }
}
// Las plantillas más largas primero: "Hay {0} modelos" antes que "Hay {0}".
function sortPatterns() {
  const len = (p: Pattern) => p.re.source.replace(/\(\.\*\?\)/g, "").length;
  for (const a of [...prefix.values(), ...suffix.values(), loose]) a.sort((x, y) => len(y) - len(x));
}
function push(m: Map<string, Pattern[]>, k: string, p: Pattern) {
  const a = m.get(k);
  if (a) a.push(p);
  else m.set(k, [p]);
}

function tryPatterns(list: Pattern[] | undefined, s: string, depth: number): string | null {
  if (!list) return null;
  for (const p of list) {
    const m = p.re.exec(s);
    if (m) return p.out.replace(/\{(\d+)\}/g, (_, i) => translate(m[Number(i) + 1], depth + 1));
  }
  return null;
}

function lookup(s: string, depth: number): string | null {
  const e = exact.get(s);
  if (e !== undefined) return e;
  if (depth > 8 || s.length < 2) return null;
  const r = tryPatterns(prefix.get(s.slice(0, 2)), s, depth) ?? tryPatterns(suffix.get(s.slice(-2)), s, depth);
  if (r != null) return r;
  // "A · B", "A: B": se parte por el primer separador y cada lado por su cuenta.
  // Antes que las plantillas sin texto fijo en los extremos ("{0} de {1}"),
  // que si no se comerían frases enteras.
  for (const sep of [" · ", " — ", ": "]) {
    const i = s.indexOf(sep);
    if (i > 0) {
      const a = lookup(s.slice(0, i), depth + 1);
      const b = lookup(s.slice(i + sep.length), depth + 1);
      if (a != null || b != null) return (a ?? s.slice(0, i)) + sep + (b ?? s.slice(i + sep.length));
    }
  }
  return tryPatterns(loose, s, depth);
}

/** Traduce un texto en español al idioma en uso (o lo deja igual). */
export function translate(s: string, depth = 0): string {
  if (!active) return s;
  const k = norm(s);
  if (!k) return s;
  let r = cache.get(k);
  if (r === undefined) {
    r = lookup(k, depth);
    if (cache.size > 5000) cache.clear();
    cache.set(k, r);
    if (r == null) noteMiss(k);
  }
  if (r == null) return s;
  // Conserva los espacios de los bordes (separan nodos vecinos).
  const lead = /^\s*/.exec(s)![0];
  const trail = /\s*$/.exec(s)![0];
  return lead + r + trail;
}

/** Atajo para textos que no pasan por el DOM (diálogos, notificaciones). */
export const tr = (s: string) => translate(s);

// Textos sin traducir que parecen español: para completar el diccionario
// (`__i18nMisses()` en la consola de desarrollo).
const misses = new Set<string>();
function noteMiss(k: string) {
  if (misses.size < 3000 && /[a-záéíóúñ]{3,}/i.test(k)) misses.add(k);
}
(globalThis as unknown as { __i18nMisses: () => string[] }).__i18nMisses = () => [...misses];

// --- DOM ---------------------------------------------------------------------

const ATTRS = ["title", "placeholder", "aria-label", "alt"];
const SKIP = "code, pre, textarea, script, style, [translate='no'], [contenteditable], .no-i18n";

function skip(el: Element | null): boolean {
  return !el || !!el.closest(SKIP);
}

function textNode(n: Text) {
  if (skip(n.parentElement)) return;
  const v = n.nodeValue ?? "";
  if (!/[A-Za-zÁÉÍÓÚáéíóúÑñ]/.test(v)) return;
  const t = translate(v);
  if (t !== v) n.nodeValue = t;
}

function element(el: Element) {
  if (skip(el)) return;
  for (const a of ATTRS) {
    const v = el.getAttribute(a);
    if (v) {
      const t = translate(v);
      if (t !== v) el.setAttribute(a, t);
    }
  }
  if (el instanceof HTMLInputElement && (el.type === "button" || el.type === "submit") && el.value) {
    const t = translate(el.value);
    if (t !== el.value) el.value = t;
  }
}

function subtree(root: Node) {
  if (root.nodeType === Node.TEXT_NODE) return textNode(root as Text);
  if (root.nodeType !== Node.ELEMENT_NODE) return;
  if (skip(root as Element)) return;
  element(root as Element);
  const w = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
    acceptNode: (n) =>
      n.nodeType === Node.ELEMENT_NODE && (n as Element).matches(SKIP) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT,
  });
  let n: Node | null;
  while ((n = w.nextNode())) {
    if (n.nodeType === Node.TEXT_NODE) textNode(n as Text);
    else element(n as Element);
  }
}

/** Carga el diccionario del idioma y traduce la página según cambia. */
export async function startI18n() {
  document.documentElement.lang = lang === "zh" ? "zh-CN" : lang;
  if (lang === "es") return;
  const dict = (lang === "en" ? await import("./en.json") : await import("./zh.json")).default as Record<string, string>;
  load(dict);
  sortPatterns();
  active = true;
  subtree(document.body);
  document.title = translate(document.title);
  new MutationObserver((ms) => {
    for (const m of ms) {
      if (m.type === "characterData") textNode(m.target as Text);
      else if (m.type === "attributes") element(m.target as Element);
      else m.addedNodes.forEach(subtree);
    }
  }).observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ATTRS });
}
