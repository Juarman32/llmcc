<script lang="ts">
  // Tarjetas de escenarios (priorizar GPU, equilibrio, RAM/CPU, contexto
  // reducido, agente) con sus compromisos y el botón para aplicarlos.
  import { verdictText, type Scenario, type ScenarioSet, type Verdict } from "./api";
  import { bytes, ctxLabel } from "./format";
  import Icon from "./Icon.svelte";

  let { set, current = null, onapply = null, applyHint = "" }: {
    set: ScenarioSet; current?: string | null;
    onapply?: ((s: Scenario) => void) | null; applyHint?: string;
  } = $props();

  const verdictClass: Record<Verdict, string> = { comfortable: "ok", tight: "warn", needs_focus: "warn", vram_overflow: "bad", not_recommended: "bad" };
  const speedText = { fast: "rápido", medium: "velocidad media", slow: "lento" } as const;
  const lim = $derived(set.limits);
  const c = (v: number | null) => (v == null ? "no cabe" : ctxLabel(v));
</script>

<div class="scen">
  {#each set.scenarios as s (s.id)}
    <article class="sc" class:off={!s.feasible} class:on={current === s.id}>
      <div class="head">
        <strong>{s.name}</strong>
        <span class="spacer"></span>
        <span class="chip {verdictClass[s.assessment.verdict]}" title={s.assessment.summary}>{verdictText[s.assessment.verdict]}</span>
      </div>
      <p class="sum">{s.summary}</p>
      <p class="facts muted small">
        {ctxLabel(s.params.n_ctx)} · {s.estimate.gpu_layers}/{s.estimate.n_layer + 1} capas en GPU · KV {s.params.cache_type_k}{#if s.params.n_cpu_moe} · --n-cpu-moe {s.params.n_cpu_moe}{/if}
        <br /><span class="nw">VRAM {bytes(s.estimate.total.vram)}</span> · <span class="nw">RAM {bytes(s.estimate.total.ram)}</span> · {speedText[s.speed]}
      </p>
      <ul class="small">{#each s.tradeoffs as t}<li>{t}</li>{/each}</ul>
      {#if onapply}
        <button class="btn sm" class:primary={s.feasible && current !== s.id} disabled={current === s.id} onclick={() => onapply?.(s)}
          title={current === s.id ? "Es la configuración actual" : ""}>
          {#if current === s.id}<Icon name="check" size={13} /> Aplicado{:else}Aplicar escenario{/if}
        </button>
      {:else if applyHint}
        <p class="muted small">{applyHint}</p>
      {/if}
    </article>
  {/each}
</div>
<p class="muted small limits">
  <Icon name="info" size={13} /> Contexto máximo con todo en GPU: KV f16 <strong>{c(lim.max_ctx_gpu[0]?.ctx ?? null)}</strong>
  · q8_0 <strong>{c(lim.max_ctx_gpu[1]?.ctx ?? null)}</strong> · q4_0 <strong>{c(lim.max_ctx_gpu[2]?.ctx ?? null)}</strong>;
  repartiendo capas con la CPU: <strong>{c(lim.max_ctx_any)}</strong>.
</p>

<style>
  .scen { display: grid; grid-template-columns: repeat(auto-fill, minmax(230px, 1fr)); gap: 10px; }
  .sc { display: flex; flex-direction: column; gap: 6px; padding: 12px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--bg); }
  .sc.on { border-color: color-mix(in srgb, var(--accent) 55%, var(--border)); }
  .sc.off { opacity: .8; }
  .head { display: flex; align-items: center; gap: 6px; }
  .head .chip { font-size: 11px; }
  .spacer { flex: 1; }
  .sum { font-size: 13px; color: var(--text); }
  .facts { line-height: 1.5; }
  .nw { white-space: nowrap; }
  ul { margin: 0; padding-left: 16px; color: var(--text-2); display: flex; flex-direction: column; gap: 2px; }
  .sc .btn { align-self: flex-start; margin-top: auto; }
  .limits { margin-top: 10px; display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
</style>
