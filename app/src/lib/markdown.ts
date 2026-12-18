// Markdown mínimo y seguro para las respuestas del chat.
//
// Todo el texto se escapa antes de dar formato: el HTML que escriba el modelo se
// ve como texto, nunca se interpreta. Solo salen las etiquetas que genera este
// archivo. Los enlaces solo pueden ser http(s) y se abren fuera de la app.
//
// Cubre lo que usan los modelos en la práctica: bloques de código (con botón de
// copiar), código en línea, títulos, negrita, cursiva, tachado, listas (también
// anidadas por sangría), citas, tablas, reglas y enlaces.

const esc = (s: string) =>
  s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;").replace(/'/g, "&#39;");

/** Formato en línea sobre texto YA escapado. */
function inline(t: string): string {
  // El código en línea se aparta para que nada de dentro se formatee.
  const codes: string[] = [];
  t = t.replace(/`([^`\n]+)`/g, (_, c) => `\u0000${codes.push(c) - 1}\u0000`);
  t = t
    .replace(/\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)/g, (_, txt, url) => `<a href="${url}" data-ext title="${url}">${txt}</a>`)
    .replace(/(^|[\s(])(https?:\/\/[^\s<)]+[^\s<).,;:!?])/g, (_, pre, url) => `${pre}<a href="${url}" data-ext title="${url}">${url}</a>`)
    .replace(/\*\*([^*\n]+)\*\*/g, "<strong>$1</strong>")
    .replace(/__([^_\n]+)__/g, "<strong>$1</strong>")
    .replace(/(^|[^*\w])\*([^*\n]+)\*(?!\w)/g, "$1<em>$2</em>")
    .replace(/(^|[^_\w])_([^_\n]+)_(?!\w)/g, "$1<em>$2</em>")
    .replace(/~~([^~\n]+)~~/g, "<del>$1</del>");
  return t.replace(/\u0000(\d+)\u0000/g, (_, i) => `<code>${codes[+i]}</code>`);
}

const isTableSep = (l: string) => /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/.test(l);
const cells = (l: string) => l.trim().replace(/^\||\|$/g, "").split("|").map((c) => c.trim());
const listItem = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/;

export function renderMarkdown(src: string): string {
  const lines = esc(src.replace(/\r\n?/g, "\n")).split("\n");
  const out: string[] = [];
  let para: string[] = [];
  const flush = () => {
    if (para.length) out.push(`<p>${inline(para.join("\n")).replace(/\n/g, "<br>")}</p>`);
    para = [];
  };

  for (let i = 0; i < lines.length; i++) {
    const l = lines[i];

    // Bloque de código (``` o ~~~). Si no se cierra (streaming), llega hasta el final.
    const fence = l.match(/^\s*(```|~~~)\s*([\w+#.-]*)\s*$/);
    if (fence) {
      flush();
      const body: string[] = [];
      i++;
      while (i < lines.length && !lines[i].trim().startsWith(fence[1])) body.push(lines[i++]);
      const lang = fence[2] ? `<span class="lang">${fence[2]}</span>` : "";
      out.push(`<div class="code">${lang}<button class="copy" type="button" title="Copiar">Copiar</button><pre><code>${body.join("\n")}</code></pre></div>`);
      continue;
    }

    if (!l.trim()) { flush(); continue; }

    const h = l.match(/^(#{1,6})\s+(.*?)\s*#*\s*$/);
    if (h) { flush(); const n = Math.min(6, h[1].length + 2); out.push(`<h${n}>${inline(h[2])}</h${n}>`); continue; }

    if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(l)) { flush(); out.push("<hr>"); continue; }

    // Tabla: cabecera + separador + filas.
    if (l.includes("|") && i + 1 < lines.length && isTableSep(lines[i + 1])) {
      flush();
      const head = cells(l);
      const align = cells(lines[i + 1]).map((c) => (c.startsWith(":") && c.endsWith(":") ? "center" : c.endsWith(":") ? "right" : ""));
      const td = (c: string, j: number, tag: string) => `<${tag}${align[j] ? ` style="text-align:${align[j]}"` : ""}>${inline(c)}</${tag}>`;
      const rows: string[] = [];
      i += 2;
      while (i < lines.length && lines[i].includes("|") && lines[i].trim()) rows.push(`<tr>${cells(lines[i++]).map((c, j) => td(c, j, "td")).join("")}</tr>`);
      i--;
      out.push(`<div class="table"><table><thead><tr>${head.map((c, j) => td(c, j, "th")).join("")}</tr></thead><tbody>${rows.join("")}</tbody></table></div>`);
      continue;
    }

    if (/^\s*&gt;\s?/.test(l)) {
      flush();
      const q: string[] = [];
      while (i < lines.length && /^\s*&gt;\s?/.test(lines[i])) q.push(lines[i++].replace(/^\s*&gt;\s?/, ""));
      i--;
      out.push(`<blockquote>${renderInner(q)}</blockquote>`);
      continue;
    }

    if (listItem.test(l)) {
      flush();
      const items: string[] = [];
      while (i < lines.length && (listItem.test(lines[i]) || (/^\s{2,}\S/.test(lines[i]) && items.length))) items.push(lines[i++]);
      i--;
      out.push(list(items));
      continue;
    }

    para.push(l);
  }
  flush();
  return out.join("");
}

/** Contenido de una cita: se vuelve a pasar sin escapar otra vez. */
function renderInner(lines: string[]): string {
  return lines.map((l) => (l.trim() ? inline(l) : "")).join("<br>");
}

/** Lista (con sublistas por sangría) a partir de líneas ya escapadas. */
function list(lines: string[]): string {
  type Node = { ordered: boolean; indent: number; items: { text: string; sub: string[] }[] };
  const first = lines[0].match(listItem)!;
  const root: Node = { ordered: /\d/.test(first[2]), indent: first[1].length, items: [] };
  for (const l of lines) {
    const m = l.match(listItem);
    if (m && m[1].length <= root.indent) root.items.push({ text: m[3], sub: [] });
    else if (root.items.length) root.items[root.items.length - 1].sub.push(l);
  }
  const tag = root.ordered ? "ol" : "ul";
  return `<${tag}>${root.items
    .map((it) => {
      const sub = it.sub.filter((s) => listItem.test(s));
      const extra = it.sub.filter((s) => !listItem.test(s)).map((s) => " " + s.trim()).join("");
      return `<li>${inline(it.text + extra)}${sub.length ? list(sub) : ""}</li>`;
    })
    .join("")}</${tag}>`;
}
