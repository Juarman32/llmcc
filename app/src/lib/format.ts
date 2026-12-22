import { locale } from "../i18n";
export const GIB = 1024 ** 3;
export const MIB = 1024 ** 2;

/** Bytes en GiB con un decimal (o MiB si es menos de 1 GiB y `fine`). */
export function bytes(b: number | null | undefined, fine = false): string {
  if (b == null) return "—";
  if (fine && Math.abs(b) < GIB) return `${Math.round(b / MIB)} MiB`;
  return `${(b / GIB).toFixed(1)} GiB`;
}

/** 8192 → "8K", 131072 → "128K". */
export function ctxLabel(n: number): string {
  if (n >= 1048576 && n % 1048576 === 0) return `${n / 1048576}M`;
  return n >= 1024 && n % 1024 === 0 ? `${n / 1024}K` : String(n);
}

/** Diferencia relativa de `measured` frente a `estimated`, con signo. */
export function diffPct(measured: number | null | undefined, estimated: number | null | undefined): string | null {
  if (measured == null || estimated == null || estimated <= 0) return null;
  const d = ((measured - estimated) / estimated) * 100;
  return `${d >= 0 ? "+" : "−"}${Math.abs(d).toFixed(Math.abs(d) < 10 ? 1 : 0)} %`;
}

export const pct = (part: number, total: number) => (total > 0 ? Math.max(0, Math.min(100, (part / total) * 100)) : 0);

/** Segundos Unix → "hace 5 min", "ayer", "12 nov". */
export function ago(ts: number | null | undefined): string {
  if (!ts) return "—";
  const s = Date.now() / 1000 - ts;
  if (s < 60) return "ahora";
  if (s < 3600) return `hace ${Math.floor(s / 60)} min`;
  if (s < 86400) return `hace ${Math.floor(s / 3600)} h`;
  if (s < 2 * 86400) return "ayer";
  if (s < 7 * 86400) return `hace ${Math.floor(s / 86400)} días`;
  const opts: Intl.DateTimeFormatOptions = s < 300 * 86400 ? { day: "numeric", month: "short" } : { day: "numeric", month: "short", year: "numeric" };
  return new Date(ts * 1000).toLocaleDateString(locale, opts);
}

/** 7.6e9 → "7.6B", 494e6 → "494M". */
export function paramsLabel(n: number): string {
  return n >= 1e9 ? `${(n / 1e9).toFixed(n >= 1e11 ? 0 : 1)}B` : `${Math.round(n / 1e6)}M`;
}

/** Tramo de velocidad de generación: ≤14 rojo · >14 amarillo · ≥30 verde pálido · >60 verde vivo.
 *  Clases CSS: slow / mid / pale / vivid (colores --bad, --warn, --tps-pale, --tps-vivid). */
export function tpsTier(t: number | null | undefined): "" | "slow" | "mid" | "pale" | "vivid" {
  if (t == null) return "";
  if (t > 60) return "vivid";
  if (t >= 30) return "pale";
  if (t > 14) return "mid";
  return "slow";
}
