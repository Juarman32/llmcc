<script lang="ts">
  import { isWindowsDesktop } from "./platform";
  // Memoria y velocidad del llama-server en marcha, prueba de velocidad y
  // benchmarks guardados del modelo.
  import { onDestroy, onMount } from "svelte";
  import { app } from "./state.svelte";
  import { api, GIB, type Benchmark, type MonitorView } from "./api";
  import { ago, bytes, ctxLabel } from "./format";
  import Icon from "./Icon.svelte";
  import LiveChart from "./LiveChart.svelte";

  let mon = $state<MonitorView | null>(null);
  let benches = $state<Benchmark[]>([]);
  let benching = $state(false);
  let notes = $state("");
  let msg = $state<{ ok: boolean; text: string } | null>(null);
  let timer: ReturnType<typeof setInterval> | undefined;
  let loadedFor: number | null | undefined;

  async function refresh() {
    mon = await api.engineMonitor().catch(() => null);
    if (mon && mon.model_id !== loadedFor) {
      loadedFor = mon.model_id;
      loadBenches();
    }
  }
  async function loadBenches() {
    if (mon?.model_id == null) return;
    benches = (await api.benchmarks(mon.model_id).catch(() => [])).slice(0, 5);
  }
  onMount(() => { refresh(); timer = setInterval(refresh, 2000); });
  onDestroy(() => clearInterval(timer));

  const t = $derived(mon?.samples.map((s) => s.t) ?? []);
  const memSeries = $derived([
    { label: "VRAM del proceso", color: "var(--c-weights)", values: mon?.samples.map((s) => s.vram) ?? [] },
    { label: "RAM del proceso", color: "var(--c-ram)", values: mon?.samples.map((s) => s.ram) ?? [] },
  ]);
  const genSeries = $derived([{ label: "Generación", color: "var(--c-weights)", values: mon?.samples.map((s) => s.gen_tps) ?? [] }]);
  const gibFmt = (v: number) => `${(v / GIB).toFixed(1)} GiB`;
  const tps = (v: number | null | undefined) => (v == null ? "—" : v >= 100 ? v.toFixed(0) : v.toFixed(1));
  const build = (v: string | null) => { const m = v?.match(/build (\d+)/); return m ? `b${m[1]}` : (v ?? "—"); };
  const ready = $derived(app.engine?.state.state === "ready");

  async function bench() {
    benching = true; msg = null;
    try { await api.engineBench(); await refresh(); }
    catch (e) { msg = { ok: false, text: String(e) }; }
    finally { benching = false; }
  }
  async function save() {
    msg = null;
    try {
      await api.saveBenchmark(app.hw, notes.trim() || null);
      notes = "";
      msg = { ok: true, text: "Guardado en la base de datos de LLMCC." };
      await refresh(); await loadBenches();
    } catch (e) { msg = { ok: false, text: String(e) }; }
  }
  const canSave = $derived(!!mon && (mon.bench != null || mon.avg_gen_tps != null || mon.avg_prompt_tps != null) && mon.saved == null);
</script>

{#if mon}
  <section class="grid live">
    <article class="card">
      <div class="card-title"><Icon name="ram" /> Memoria del proceso
        <span class="spacer"></span>
        <span class="muted small">pico {bytes(mon.peak_vram)} VRAM · {bytes(mon.peak_ram)} RAM</span>
      </div>
      <LiveChart {t} series={memSeries} fmt={gibFmt} empty="Esperando la primera muestra…" />
      {#if isWindowsDesktop()}
        <p class="hint small">RAM física (working set) y VRAM dedicada que Windows asigna a llama-server, cada 2 s.</p>
      {:else}
        <p class="hint small">RAM física (residente) y VRAM de llama-server según el driver (fdinfo o nvidia-smi), cada 2 s.</p>
      {/if}
    </article>

    <article class="card">
      <div class="card-title"><Icon name="engine" /> Velocidad</div>
      <div class="figs">
        <div><p class="eyebrow">Prefill</p><p class="figure">{tps(mon.bench?.prompt_tps ?? mon.avg_prompt_tps)} <span class="unit">tok/s</span></p></div>
        <div><p class="eyebrow">Generación</p><p class="figure">{tps(mon.bench?.gen_tps ?? mon.avg_gen_tps)} <span class="unit">tok/s</span></p></div>
      </div>
      <p class="muted small src">
        {#if mon.bench}Prueba: {mon.bench.prompt_tokens} tokens de prompt y {mon.bench.gen_tokens} generados.
        {:else if mon.avg_gen_tps != null}Media desde el arranque, según /metrics.
        {:else if !mon.metrics}Sin datos: esta versión no da /metrics o aún no ha respondido. Usa «Probar velocidad».
        {:else}Aún no ha procesado nada. Escribe en el chat o pulsa «Probar velocidad».{/if}
      </p>
      <LiveChart {t} series={genSeries} fmt={(v) => `${tps(v)}`} height={92} empty="Sin generación todavía" />
    </article>
  </section>

  <section class="card bench">
    <div class="card-title"><Icon name="sim" /> Benchmark
      <span class="spacer"></span>
      <button class="btn sm" onclick={bench} disabled={!ready || benching}>
        <Icon name="play" size={14} /> {benching ? "Midiendo…" : "Probar velocidad"}
      </button>
    </div>
    <div class="row">
      <input class="input" placeholder="Nota (opcional), p. ej. «con el navegador abierto»" bind:value={notes} spellcheck="false" aria-label="Nota del benchmark" />
      <button class="btn primary" onclick={save} disabled={!canSave}
        title={mon.saved != null ? "Ya guardado; repite la prueba para guardar otro" : ""}><Icon name="save" size={14} /> Guardar como benchmark</button>
    </div>
    <p class="muted small">Guarda los parámetros, la estimación, la memoria medida (con los picos) y la velocidad. La prueba usa siempre el mismo texto (unos 450 tokens sin caché y 128 generados) para comparar versiones y ajustes.</p>
    {#if msg}<p class="small" class:ok={msg.ok} class:bad={!msg.ok}><Icon name={msg.ok ? "ok" : "alert"} size={13} /> {msg.text}</p>{/if}
    {#if benches.length}
      <table>
        <thead><tr><th>Cuándo</th><th class="num">Contexto</th><th class="num">Prefill</th><th class="num">Generación</th><th class="num">VRAM pico</th><th>Versión</th><th>Nota</th></tr></thead>
        <tbody>
          {#each benches as b (b.id)}
            <tr>
              <td>{ago(b.created_at)}</td>
              <td class="num">{b.params?.n_ctx ? ctxLabel(b.params.n_ctx) : "—"}</td>
              <td class="num">{tps(b.prompt_tps)}</td>
              <td class="num">{tps(b.gen_tps)}</td>
              <td class="num">{bytes(b.proc_vram)}</td>
              <td title={b.engine_version ?? ""}>{build(b.engine_version)}</td>
              <td class="note" title={b.notes ?? ""}>{b.notes ?? ""}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  </section>
{/if}

<style>
  .live { grid-template-columns: minmax(0, 1.6fr) minmax(260px, 1fr); margin-top: 14px; }
  .live .card { display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  .spacer { flex: 1; }
  .hint { color: var(--muted); }
  .figs { display: flex; gap: 24px; }
  .eyebrow { font-size: 11.5px; text-transform: uppercase; letter-spacing: .07em; color: var(--muted); font-weight: 600; }
  .figure { font-size: 24px; font-weight: 650; font-variant-numeric: tabular-nums; }
  .unit { font-size: 13px; color: var(--muted); font-weight: 500; }
  .src { min-height: 2.6em; }
  .bench { margin-top: 14px; display: flex; flex-direction: column; gap: 10px; }
  .bench .card-title { margin-bottom: 0; }
  .card-title :global(.btn) { margin: -6px -8px -6px 0; }
  .row { display: flex; gap: 8px; }
  .row .input { flex: 1; }
  table { width: 100%; border-collapse: collapse; font-size: 12.5px; }
  th { text-align: left; font-weight: 600; color: var(--muted); padding: 6px 8px; border-bottom: 1px solid var(--border); }
  td { padding: 6px 8px; border-bottom: 1px solid var(--border); font-variant-numeric: tabular-nums; }
  th.num, td.num { text-align: right; }
  .note { max-width: 220px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: var(--text-2); }
  .ok { color: var(--ok); display: flex; align-items: center; gap: 6px; }
  .bad { color: var(--bad); display: flex; align-items: center; gap: 6px; }
</style>
