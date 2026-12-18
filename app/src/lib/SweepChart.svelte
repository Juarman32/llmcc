<script lang="ts">
  // Barras pequeñas: memoria total para cada contexto del barrido, coloreadas
  // por veredicto, con la línea de la memoria libre. Pulsar una barra elige ese contexto.
  import type { Estimate, Assessment } from "./api";
  import { verdictText } from "./api";
  import { bytes, ctxLabel } from "./format";

  let { sweep, capacity, current, useVram, onpick }: {
    sweep: [Estimate, Assessment][]; capacity: number | null; current: number; useVram: boolean;
    onpick: (ctx: number) => void;
  } = $props();

  const val = (e: Estimate) => (useVram ? e.total.vram : e.total.ram);
  // Escala de los datos; la línea de memoria libre solo se dibuja si cae dentro,
  // para que un modelo pequeño no quede como barras invisibles.
  const top = $derived(Math.max(...sweep.map(([e]) => val(e)), 1));
  const max = $derived(capacity != null && capacity <= top * 1.6 ? Math.max(top, capacity) * 1.08 : top * 1.12);
  const capInside = $derived(capacity != null && capacity <= max);
  const PLOT = 126; // alto útil del gráfico (150 − 24 de margen superior)
  const tone: Record<string, string> = {
    comfortable: "var(--ok)", tight: "var(--warn)", needs_focus: "var(--warn)",
    vram_overflow: "var(--bad)", not_recommended: "var(--bad)",
  };
</script>

<div class="chart">
  <div class="plot">
    {#if capacity != null && capInside}
      <div class="cap" style="bottom:{(capacity / max) * PLOT}px">
        <span>{useVram ? "VRAM" : "RAM"} libre {bytes(capacity)}</span>
      </div>
    {/if}
    {#each sweep as [e, a]}
      <button class="col" class:current={e.n_ctx === current} onclick={() => onpick(e.n_ctx)}
        title="{ctxLabel(e.n_ctx)}: {bytes(val(e))} · {verdictText[a.verdict]}"
        aria-label="Contexto {ctxLabel(e.n_ctx)}, {bytes(val(e))}, {verdictText[a.verdict]}">
        <span class="amount">{bytes(val(e))}</span>
        <span class="bar" style="height:{(val(e) / max) * PLOT}px;background:{tone[a.verdict]}"></span>
      </button>
    {/each}
  </div>
  <div class="labels">
    {#each sweep as [e]}<span class:current={e.n_ctx === current}>{ctxLabel(e.n_ctx)}</span>{/each}
  </div>
  {#if capacity != null && !capInside}
    <p class="all-fit">Todos los contextos quedan muy por debajo de la {useVram ? "VRAM" : "RAM"} libre ({bytes(capacity)}).</p>
  {/if}
</div>

<style>
  .chart { display: flex; flex-direction: column; gap: 6px; }
  .plot { position: relative; height: 150px; display: flex; align-items: flex-end; gap: 10px; padding-top: 24px; border-bottom: 1px solid var(--border); }
  .col { flex: 1; height: 100%; display: flex; flex-direction: column; justify-content: flex-end; align-items: center; gap: 4px; border: 0; background: none; padding: 0; cursor: pointer; color: var(--muted); border-radius: 6px 6px 0 0; }
  .bar { width: 100%; max-width: 54px; border-radius: 6px 6px 2px 2px; opacity: .55; transition: opacity var(--t), height 300ms ease; min-height: 3px; }
  .col:hover .bar, .col.current .bar { opacity: 1; }
  .amount { font-size: 11px; font-variant-numeric: tabular-nums; white-space: nowrap; }
  .col.current .amount { color: var(--text); font-weight: 600; }
  .cap { position: absolute; left: 0; right: 0; border-top: 1.5px dashed var(--text-2); pointer-events: none; z-index: 1; opacity: .7; }
  .cap span { position: absolute; right: 0; top: -19px; font-size: 11px; color: var(--text-2); background: var(--surface); padding: 0 4px; }
  .all-fit { font-size: 12px; color: var(--muted); margin-top: 4px; }
  .labels { display: flex; gap: 10px; }
  .labels span { flex: 1; text-align: center; font-size: 12px; color: var(--muted); font-variant-numeric: tabular-nums; }
  .labels span.current { color: var(--accent-strong); font-weight: 600; }
</style>
