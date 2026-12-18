<script lang="ts">
  // Barra apilada: qué ocupa el modelo frente a la memoria disponible, con la
  // marca del margen que el estimador deja libre.
  import { bytes, pct } from "./format";

  type Seg = { label: string; value: number; color: string };
  let { title, segments, available, margin }:
    { title: string; segments: Seg[]; available: number | null; margin: number } = $props();

  const used = $derived(segments.reduce((a, s) => a + s.value, 0));
  // Escala: la capacidad, o lo que se pide si no cabe.
  const scale = $derived(Math.max(available ?? used, used, 1));
  const marginAt = $derived(available != null ? pct(Math.max(0, available - margin), scale) : null);
  const capAt = $derived(available != null ? pct(available, scale) : null);
  const over = $derived(available != null && used > available);
</script>

<div class="mb">
  <div class="head">
    <span class="title">{title}</span>
    <span class="nums">
      <strong class:over>{bytes(used)}</strong>
      {#if available != null}<span class="muted"> de {bytes(available)} libres</span>{/if}
    </span>
  </div>
  <div class="bar" role="img" aria-label="{title}: {bytes(used)} de {bytes(available)}">
    <div class="fill">
      {#each segments as s}
        {#if s.value > 0}
          <div class="seg" style="width:{pct(s.value, scale)}%;background:{s.color}" title="{s.label}: {bytes(s.value, true)}"></div>
        {/if}
      {/each}
    </div>
    {#if marginAt != null}
      <div class="mark margin" style="left:{marginAt}%" title="Margen que se deja libre: {bytes(margin, true)}"></div>
    {/if}
    {#if over && capAt != null}
      <div class="mark cap" style="left:{capAt}%" title="Memoria libre"></div>
    {/if}
  </div>
  <div class="legend">
    {#each segments as s}
      <span><i style="background:{s.color}"></i>{s.label} <b>{bytes(s.value, true)}</b></span>
    {/each}
  </div>
</div>

<style>
  .mb { display: flex; flex-direction: column; gap: 8px; }
  .head { display: flex; justify-content: space-between; align-items: baseline; gap: 12px; }
  .title { font-weight: 600; }
  .nums { font-variant-numeric: tabular-nums; }
  strong { font-size: 16px; }
  strong.over { color: var(--bad); }
  .bar { position: relative; height: 14px; }
  .fill { display: flex; gap: 2px; height: 100%; border-radius: 7px; overflow: hidden; background: var(--surface-3); }
  .seg { height: 100%; transition: width 300ms ease; min-width: 3px; }
  .mark { position: absolute; top: -4px; bottom: -4px; width: 2px; border-radius: 1px; transform: translateX(-1px); }
  .mark.margin { background: repeating-linear-gradient(to bottom, var(--text-2) 0 3px, transparent 3px 5px); }
  .mark.cap { background: var(--bad); }
  .legend { display: flex; flex-wrap: wrap; gap: 4px 14px; font-size: 12px; color: var(--muted); }
  .legend span { display: inline-flex; align-items: center; gap: 6px; }
  .legend i { width: 8px; height: 8px; border-radius: 2px; display: inline-block; }
  .legend b { color: var(--text-2); font-weight: 500; font-variant-numeric: tabular-nums; }
</style>
