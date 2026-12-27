// Extrae los textos de la interfaz (Svelte/TS) y los mensajes del núcleo (Rust)
// a app/src/i18n/fuente.json: { "texto en español": ["archivo", ...] }.
// Los textos con partes variables salen como plantillas: "{0} modelos".
//   node scripts/i18n-extract.mjs
import { parse } from "svelte/compiler";
import ts from "typescript";
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "..", "..");
const out = new Map(); // texto -> Set(archivos)
const add = (t, file) => {
  t = t.replace(/\s+/g, " ").trim();
  if (!isHuman(t)) return;
  if (!out.has(t)) out.set(t, new Set());
  out.get(t).add(path.relative(root, file).replaceAll("\\", "/"));
};
// ¿Es texto para personas (y en español)? Fuera rutas, código, CSS, claves.
function isHuman(t) {
  if (t.length < 2) return false;
  const bare = t.replace(/\{\d+\}/g, "").trim();
  if (!/[A-Za-zÁÉÍÓÚáéíóúÑñ¿¡]{2,}/.test(bare)) return false;
  if (/^[a-z0-9_.:-]+$/.test(bare) && !/[áéíóúñ]/.test(bare)) return false; // claves, ids, clases
  if (/^(https?:|\/|\.\/|[A-Z]:\\)/.test(bare)) return false;
  if (/^--?[a-z]/.test(bare)) return false; // flags
  if (/^[\w-]+(\s[\w-]+)*$/.test(bare) && !/[áéíóúñ¿¡]/i.test(bare) && !/\s/.test(bare) && bare === bare.toLowerCase()) return false;
  if (/^[\w.-]+\.(gguf|json|yaml|yml|exe|log|py|sh|md|txt|png|svg)$/i.test(bare)) return false;
  if (/^(var\(|#[0-9a-f]{3,8}$|\d)/i.test(bare)) return false;
  // SQL, PowerShell, plantillas de YAML/JSON y Markdown para el modelo: no son interfaz.
  if (/^(SELECT|INSERT|UPDATE|DELETE|CREATE|PRAGMA|WITH|ALTER)\b/.test(bare)) return false;
  if (/\[Console\]|\$_|\$Progress|^\{ "|^[a-z_]+: [a-z]|^#/.test(bare)) return false;
  return true;
}

// --- Svelte ---------------------------------------------------------------
const ATTRS = new Set(["title", "placeholder", "aria-label", "alt", "label", "hint", "text", "confirmLabel", "subtitle", "description", "empty"]);
function svelteFile(file) {
  const src = fs.readFileSync(file, "utf8");
  const ast = parse(src, { modern: true });
  const seqText = (nodes) => {
    // Une Text + {expr} contiguos en una plantilla; corta en elementos.
    let cur = [], n = 0;
    const flush = () => {
      const s = cur.join("");
      if (/[^\s{}0-9]/.test(s.replace(/\{\d+\}/g, ""))) add(s, file);
      cur = []; n = 0;
    };
    for (const node of nodes) {
      if (node.type === "Text") cur.push(node.data.replace(/[{}]/g, ""));
      else if (node.type === "ExpressionTag") { cur.push(`{${n++}}`); scriptExpr(node.expression, src, file); }
      else { flush(); walk(node); }
    }
    flush();
  };
  const walk = (node) => {
    if (!node || typeof node !== "object") return;
    if (node.type === "Fragment") return seqText(node.nodes);
    if (node.type === "StyleSheet" || node.type === "Script") return;
    if (node.attributes) for (const a of node.attributes) {
      if (a.type === "Attribute" && Array.isArray(a.value) && ATTRS.has(a.name)) {
        let s = "", n = 0;
        for (const v of a.value) s += v.type === "Text" ? v.data : `{${n++}}`;
        add(s, file);
      }
      if (a.type === "Attribute" && a.value && !Array.isArray(a.value) && a.value.expression) scriptExpr(a.value.expression, src, file);
      if (a.type === "Attribute" && Array.isArray(a.value)) for (const v of a.value) if (v.expression) scriptExpr(v.expression, src, file);
      if ((a.type === "OnDirective" || a.type === "BindDirective") && a.expression) scriptExpr(a.expression, src, file);
    }
    for (const k of ["fragment", "consequent", "alternate", "body", "fallback", "pending", "then", "catch"]) if (node[k]) walk(node[k]);
    for (const k of ["expression", "test"]) if (node[k] && node[k].type) scriptExpr(node[k], src, file);
  };
  walk(ast.fragment);
  for (const s of [ast.instance, ast.module]) if (s) tsSource(src.slice(s.content.start, s.content.end), file);
}
function scriptExpr(expr, src, file) {
  if (expr && typeof expr.start === "number") tsSource("(" + src.slice(expr.start, expr.end) + ")", file);
}

// --- TypeScript: literales y plantillas de cadena ----------------------------
function tsSource(code, file) {
  const sf = ts.createSourceFile("x.ts", code, ts.ScriptTarget.Latest, true);
  const visit = (n) => {
    if (ts.isImportDeclaration(n) || ts.isExportDeclaration(n)) return;
    // invoke("comando", …), import("…"), claves de objeto y comparaciones con ===: no son textos.
    if (ts.isCallExpression(n) && ["invoke", "import", "listen", "emit", "localStorage.getItem", "localStorage.setItem", "classList.toggle", "querySelector", "addEventListener"].some((f) => n.expression.getText(sf).endsWith(f))) {
      n.arguments.slice(1).forEach(visit);
      return;
    }
    if (ts.isBinaryExpression(n) && [ts.SyntaxKind.EqualsEqualsEqualsToken, ts.SyntaxKind.ExclamationEqualsEqualsToken].includes(n.operatorToken.kind)) return;
    if (ts.isCaseClause(n)) { n.statements.forEach(visit); return; }
    if (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n)) {
      if (ts.isPropertyAssignment(n.parent) && n.parent.name === n) return;
      if (ts.isLiteralTypeNode(n.parent)) return;
      if (ts.isElementAccessExpression(n.parent)) return;
      add(n.text, file);
    } else if (ts.isTemplateExpression(n)) {
      let s = n.head.text, i = 0;
      for (const sp of n.templateSpans) { s += `{${i++}}` + sp.literal.text; visit(sp.expression); }
      add(s, file);
      return;
    }
    ts.forEachChild(n, visit);
  };
  visit(sf);
}

// --- Rust: literales del núcleo y de los comandos ----------------------------
function rustFile(file) {
  let src = fs.readFileSync(file, "utf8");
  const t = src.search(/#\[cfg\(test\)\]\s*\n\s*mod tests/);
  if (t > 0) src = src.slice(0, t);
  src = src.replace(/^\s*\/\/.*$/gm, "");
  // Mensajes que solo van al registro: no se traducen (los registros se comparten tal cual).
  src = src.replace(/applog::write\([^;]*;/gs, "");
  for (let { raw, s } of rustStrings(src)) {
    if (raw) continue; // cadenas crudas: rutas, YAML, regex
    if (s.length < 3) continue;
    s = s.replace(/\\n/g, " ").replace(/\\"/g, '"').replace(/\\\\/g, "\\").replace(/\\t/g, " ").replace(/\\\s*/g, "");
    let i = 0;
    s = s.replace(/\{\{/g, "\u0001").replace(/\}\}/g, "\u0002").replace(/\{[^{}]*\}/g, () => `{${i++}}`).replace(/\u0001/g, "{").replace(/\u0002/g, "}");
    if (!/ /.test(s.trim()) && !/[áéíóúñ¿¡]/i.test(s)) continue; // una palabra sin acentos: casi siempre una clave
    add(s, file);
  }
}

// Lexer mínimo de Rust: cadenas normales y crudas, saltando comentarios,
// caracteres ('"', '\'') y lifetimes.
function* rustStrings(src) {
  let i = 0;
  const n = src.length;
  while (i < n) {
    const c = src[i];
    if (c === "/" && src[i + 1] === "/") { i = src.indexOf("\n", i); if (i < 0) break; continue; }
    if (c === "/" && src[i + 1] === "*") { i = src.indexOf("*/", i + 2); if (i < 0) break; i += 2; continue; }
    if (c === "'") {
      const m = /^'(\\(x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]+\}|.)|[^\\'])'/u.exec(src.slice(i, i + 14));
      i += m ? m[0].length : 1;
      continue;
    }
    if ((c === "r" || c === "b") && /[^\w]/.test(src[i - 1] ?? " ")) {
      const m = /^b?r(#*)"/.exec(src.slice(i, i + 12));
      if (m) {
        const end = '"' + m[1];
        const j = src.indexOf(end, i + m[0].length);
        yield { raw: true, s: src.slice(i + m[0].length, j) };
        i = j + end.length;
        continue;
      }
    }
    if (c === '"') {
      let j = i + 1;
      while (j < n && src[j] !== '"') j += src[j] === "\\" ? 2 : 1;
      yield { raw: src[i - 1] === "b", s: src.slice(i + 1, j) };
      i = j + 1;
      continue;
    }
    i++;
  }
}

const walkDir = (d, exts, skip = []) =>
  fs.readdirSync(d, { withFileTypes: true }).flatMap((e) => {
    const p = path.join(d, e.name);
    if (skip.some((s) => p.replaceAll("\\", "/").includes(s))) return [];
    return e.isDirectory() ? walkDir(p, exts, skip) : exts.some((x) => p.endsWith(x)) ? [p] : [];
  });

for (const f of walkDir(path.join(root, "app/src"), [".svelte"], ["/u2/"])) svelteFile(f);
for (const f of walkDir(path.join(root, "app/src"), [".ts"], ["/u2/", "/i18n/", "vite-env"])) tsSource(fs.readFileSync(f, "utf8"), f);
for (const f of [...walkDir(path.join(root, "crates/llmcc-core/src"), [".rs"]), path.join(root, "app/src-tauri/src/lib.rs")]) if (!/agent[\\/]probe\.rs$/.test(f)) rustFile(f);

const obj = Object.fromEntries([...out].sort((a, b) => a[0].localeCompare(b[0], "es")).map(([k, v]) => [k, [...v].sort()]));
fs.mkdirSync(path.join(root, "app/src/i18n"), { recursive: true });
fs.writeFileSync(path.join(root, "app/src/i18n/fuente.json"), JSON.stringify(obj, null, 1) + "\n");
const chars = Object.keys(obj).reduce((a, k) => a + k.length, 0);
console.log(`${Object.keys(obj).length} textos, ${chars} caracteres`);
