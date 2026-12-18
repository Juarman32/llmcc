<script lang="ts">
  // Precisión del estimador en este PC: error histórico por backend (VRAM real
  // del proceso frente a lo estimado) y el ajuste automático de la sobrecarga.
  import { app } from "./state.svelte";
  import { api, type CalStatus } from "./api";
  import { bytes } from "./format";
  import Icon from "./Icon.svelte";

  let st = $state<CalStatus | null>(null);
  let busy = $state(false);

  const backend = $derived(app.hw?.recommended_backend ?? null);
  async function load() {
    if (!backend) return;
    try { st = await api.calibrationStatus(backend); } catch (e) { app.fail(e); }
  }
  $effect(() => {
    backend; app.engine?.state.state; app.calRev;
    load();
  });

  async function toggle(on: boolean) {
    busy = true;
    try { await api.setCalibration(on); app.calRev++; } catch (e) { app.fail(e); }
    busy = false;
  }

  const pctS = (x: number) => `${x >= 0 ? "+" : "−"}${Math.abs(x * 100).toFixed(1)} %`;
  const cls = (x: number) => (Math.abs(x) <= 0.05 ? "ok" : Math.abs(x) <= 0.1 ? "warn" : "bad");
  const BACKENDS: Record<string, string> = { vulkan: "Vulkan", cuda: "CUDA", hip: "ROCm/HIP", metal: "Metal" };
</script>

<section class="card">
  <div class="card-title">
    <Icon name="sim" /> Precisión del estimador en este PC
    <span class="muted small">· VRAM real del proceso frente a lo estimado</span>
    <span class="spacer"></span>
    {#if st}
      <label class="switch small" title="Usa la mediana de lo medido como sobrecarga del backend (mín. 3 ejecuciones, con límites)">
        <input type="checkbox" checked={st.enabled} disabled={busy} onchange={(e) => toggle(e.currentTarget.checked)} />
        Ajustar automáticamente
      </label>
    {/if}
  </div>
  {#if !st}
    <p class="muted small">Cargando…</p>
  {:else if !st.stats.length}
    <p class="muted small">Aún no hay ejecuciones medidas. Cada vez que lances un modelo con capas en la GPU, LLMCC compara su VRAM real con la estimada y lo guarda aquí.</p>
  {:else}
    <table class="tbl">
      <thead><tr><th>Backend</th><th>Ejecuciones</th><th>Error típico</th><th>Peor</th><th>Sobrecarga medida</th></tr></thead>
      <tbody>
        {#each st.stats as s}
          <tr>
            <td><strong>{BACKENDS[s.backend] ?? s.backend}</strong></td>
            <td>{s.runs}</td>
            <td><span class="chip {cls(s.median_error)}">{pctS(s.median_error)}</span></td>
            <td><span class="chip {cls(s.worst_error)}">{pctS(s.worst_error)}</span></td>
            <td>{bytes(s.median_overhead, true)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
    {#if st.recent.length}
      <div class="recent">
        <span class="muted small">Últimas:</span>
        {#each st.recent.slice(0, 12) as r}
          <span class="chip {cls((r.real - r.estimated) / r.estimated)}" title="Ejecución {r.run_id}: {bytes(r.real)} reales, {bytes(r.estimated)} estimados">
            {pctS((r.real - r.estimated) / r.estimated)}
          </span>
        {/each}
      </div>
    {/if}
    <p class="small applied">
      {#if st.applied}
        <Icon name="check" size={13} />
        Ajuste aplicado: sobrecarga de {BACKENDS[st.applied.backend] ?? st.applied.backend} {bytes(st.applied.overhead, true)}
        en vez de {bytes(st.applied.default_overhead, true)}, mediana de {st.applied.runs} ejecuciones{st.applied.clamped ? " (limitada al rango permitido)" : ""}.
      {:else if !st.enabled}
        <Icon name="info" size={13} /> Ajuste desactivado: se usan los supuestos por defecto.
      {:else}
        <Icon name="info" size={13} /> Se ajustará al tener al menos 3 ejecuciones medidas con {BACKENDS[backend ?? ""] ?? backend}.
      {/if}
    </p>
  {/if}
</section>

<style>
  .tbl { width: 100%; border-collapse: collapse; font-size: 13px; margin-top: 4px; }
  .tbl th:first-child, .tbl td:first-child { text-align: left; }
  .tbl th { font-weight: 500; color: var(--muted); font-size: 12px; padding: 6px 8px; border-bottom: 1px solid var(--border); }
  .tbl td { padding: 7px 8px; border-bottom: 1px solid var(--border); font-variant-numeric: tabular-nums; }
  .tbl tr:last-child td { border-bottom: 0; }
  .recent { display: flex; flex-wrap: wrap; align-items: center; gap: 5px; margin-top: 10px; }
  .recent .chip { font-size: 11px; font-variant-numeric: tabular-nums; }
  .applied { display: flex; align-items: center; gap: 6px; margin-top: 10px; color: var(--text-2); }
</style>
