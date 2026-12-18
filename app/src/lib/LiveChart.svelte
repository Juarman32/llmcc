<script lang="ts">
  // Gráfica de líneas en vivo: una escala, rejilla tenue, etiqueta directa al
  // final de cada serie y cursor con los valores al pasar el ratón.
  export type Series = { label: string; color: string; values: (number | null)[] };

  let { t, series, fmt, height = 150, empty = "Sin datos todavía" }: {
    t: number[]; series: Series[]; fmt: (v: number) => string; height?: number; empty?: string;
  } = $props();

  let w = $state(0);
  let hover = $state<number | null>(null);
  const PAD = { l: 4, r: 64, t: 10, b: 18 };
  const W = $derived(Math.max(w, 120));
  const plotW = $derived(W - PAD.l - PAD.r);
  const plotH = $derived(height - PAD.t - PAD.b);

  const vals = $derived(series.flatMap((s) => s.values.filter((v): v is number => v != null)));
  const max = $derived(vals.length ? Math.max(...vals) * 1.15 || 1 : 1);
  // Ventana fija mínima de 60 s para que las primeras muestras no ocupen todo el ancho.
  const t0 = $derived(t.length ? t[0] : 0);
  const span = $derived(Math.max(t.length ? t[t.length - 1] - t0 : 0, 60));
  const x = (ti: number) => PAD.l + ((ti - t0) / span) * plotW;
  const y = (v: number) => PAD.t + plotH - (v / max) * plotH;

  function path(values: (number | null)[]) {
    let d = "", pen = false;
    values.forEach((v, i) => {
      if (v == null) { pen = false; return; }
      d += `${pen ? "L" : "M"}${x(t[i]).toFixed(1)},${y(v).toFixed(1)}`;
      pen = true;
    });
    return d;
  }
  const lastIdx = (values: (number | null)[]) => {
    for (let i = values.length - 1; i >= 0; i--) if (values[i] != null) return i;
    return -1;
  };
  // Puntos sin vecinos: una ráfaga corta entre dos muestras vacías no dibuja línea.
  const isolated = (values: (number | null)[]) =>
    values.map((v, i) => (v != null && values[i - 1] == null && values[i + 1] == null ? i : -1)).filter((i) => i >= 0);
  const grid = $derived([0.5, 1].map((f) => (max / 1.15) * f));

  function move(ev: PointerEvent) {
    if (!t.length) return;
    const r = (ev.currentTarget as SVGElement).getBoundingClientRect();
    const ti = t0 + ((ev.clientX - r.left - PAD.l) / plotW) * span;
    let best = 0;
    t.forEach((v, i) => { if (Math.abs(v - ti) < Math.abs(t[best] - ti)) best = i; });
    hover = best;
  }
  const clock = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
</script>

<div class="live" bind:clientWidth={w}>
  {#if series.length > 1}
    <div class="legend">
      {#each series as s}<span><i style="background:{s.color}"></i>{s.label}</span>{/each}
    </div>
  {/if}
  {#if !vals.length}
    <p class="none muted small" style="height:{height}px">{empty}</p>
  {:else}
    <svg width={W} {height} role="img" aria-label={series.map((s) => s.label).join(", ")}
      onpointermove={move} onpointerleave={() => (hover = null)}>
      {#each grid as g}
        <line class="grid" x1={PAD.l} x2={PAD.l + plotW} y1={y(g)} y2={y(g)} />
        <text class="axis" x={PAD.l + plotW + 6} y={y(g) + 4}>{fmt(g)}</text>
      {/each}
      <line class="base" x1={PAD.l} x2={PAD.l + plotW} y1={y(0)} y2={y(0)} />
      <text class="axis" x={PAD.l} y={height - 4}>{clock(t0)}</text>
      <text class="axis" x={PAD.l + plotW} y={height - 4} text-anchor="end">{clock(t0 + span)}</text>
      {#each series as s}
        <path d={path(s.values)} stroke={s.color} />
        {#each isolated(s.values) as i}<circle cx={x(t[i])} cy={y(s.values[i]!)} r="2.5" fill={s.color} />{/each}
        {@const li = lastIdx(s.values)}
        {#if li >= 0 && hover == null}
          <circle cx={x(t[li])} cy={y(s.values[li]!)} r="3.5" fill={s.color} />
        {/if}
      {/each}
      {#if hover != null}
        <line class="cursor" x1={x(t[hover])} x2={x(t[hover])} y1={PAD.t} y2={PAD.t + plotH} />
        {#each series as s}
          {#if s.values[hover] != null}<circle cx={x(t[hover])} cy={y(s.values[hover]!)} r="4" fill={s.color} />{/if}
        {/each}
      {/if}
    </svg>
    {#if hover != null}
      <div class="tip" style="left:{Math.min(x(t[hover]) + 10, W - 150)}px">
        <span class="muted">{clock(t[hover])}</span>
        {#each series as s}
          <span><i style="background:{s.color}"></i>{s.label}: <strong>{s.values[hover] != null ? fmt(s.values[hover]!) : "—"}</strong></span>
        {/each}
      </div>
    {/if}
  {/if}
</div>

<style>
  .live { position: relative; width: 100%; }
  .legend { display: flex; gap: 14px; font-size: 12px; color: var(--text-2); margin-bottom: 6px; }
  .legend span, .tip span { display: inline-flex; align-items: center; gap: 6px; }
  i { width: 10px; height: 3px; border-radius: 2px; display: inline-block; }
  svg { display: block; overflow: visible; }
  path { fill: none; stroke-width: 2; stroke-linejoin: round; stroke-linecap: round; }
  .grid { stroke: var(--border); stroke-dasharray: 2 4; }
  .base { stroke: var(--border-strong); }
  .cursor { stroke: var(--muted); stroke-width: 1; }
  circle { stroke: var(--surface); stroke-width: 2; }
  .axis { font-size: 10.5px; fill: var(--muted); font-variant-numeric: tabular-nums; }
  .tip { position: absolute; top: 24px; display: flex; flex-direction: column; gap: 3px; padding: 7px 10px; font-size: 12px;
    background: var(--surface-2); border: 1px solid var(--border-strong); border-radius: var(--radius-sm); box-shadow: var(--shadow); pointer-events: none; white-space: nowrap; }
  .none { display: grid; place-items: center; margin: 0; }
</style>
