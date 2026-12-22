// Textos de `fuente.json` que faltan en `en.json` / `zh.json`.
//   node scripts/i18n-extract.mjs && node scripts/i18n-missing.mjs [en|zh]
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const dir = path.join(path.dirname(fileURLToPath(import.meta.url)), "../src/i18n");
const read = (f) => JSON.parse(fs.readFileSync(path.join(dir, f), "utf8"));
const src = read("fuente.json");
const langs = process.argv[2] ? [process.argv[2]] : ["en", "zh"];
let total = 0;
for (const l of langs) {
  const d = read(`${l}.json`);
  const miss = Object.keys(src).filter((k) => !(k in d));
  total += miss.length;
  console.log(`${l}: ${miss.length} sin traducir de ${Object.keys(src).length}`);
  for (const k of miss) console.log(`  ${JSON.stringify(k)}  (${src[k].join(", ")})`);
}
process.exitCode = total ? 1 : 0;
