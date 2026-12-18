<script lang="ts">
  // «Por qué esta cifra / cómo reducirla»: origen y rango de cada componente,
  // lo que dice llama.cpp en seco, el error de la última ejecución medida y
  // recomendaciones con lo que ahorran.
  import { app } from "./state.svelte";
  import { api, type Advice, type LastRunError, type Precision, type PrecisionSource } from "./api";
  import { ago, bytes, tpsTier } from "./format";
  import Icon from "./Icon.svelte";
  import { Tween } from "svelte/motion";
  import { cubicOut } from "svelte/easing";

  // Velocidad en vivo de «Medir de verdad»: cifra animada y color por tramos.
  const live = $derived(app.liveBench && app.liveBench.path === app.modelPath ? app.liveBench : null);
  const shownTps = new Tween(0, { duration: 260, easing: cubicOut });
  $effect(() => { shownTps.target = live?.tps ?? 0; });

  let prec = $state<Precision | null>(null);
  let last = $state<LastRunError | null>(null);
  let loading = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let seq = 0;

  // La precisión llama a llama-fit-params (≈1 s): se pide con un pequeño retardo.
  $effect(() => {
    const sim = app.sim;
    const hw = app.hw;
    const path = app.modelPath;
    const params = $state.snapshot(app.params);
    const server = app.serverPath || null;
    if (!sim || !hw || !path) return;
    clearTimeout(timer);
    const id = ++seq;
    timer = setTimeout(async () => {
      loading = true;
      try {
        const p = await api.precision(path, params, hw, app.gpuIndex, server);
        if (id === seq) prec = p;
      } catch { if (id === seq) prec = null; }
      if (id === seq) loading = false;
    }, 450);
  });

  $effect(() => {
    const path = app.modelPath;
    void app.measureTick;
    if (!path) { last = null; return; }
    api.lastRunError(path).then((r) => (last = r)).catch(() => (last = null));
  });

  const srcText: Record<PrecisionSource, string> = {
    exact: "exacto (llama.cpp)", file: "del archivo", formula: "fórmula", calibrated: "calibrado",
  };
  const srcHelp: Record<PrecisionSource, string> = {
    exact: "llama-fit-params construyó el modelo con estos parámetros sin cargar los pesos y reserva exactamente esto.",
    file: "Sale tensor a tensor del GGUF con la misma regla que llama.cpp.",
    formula: "Aproximación de LLMCC: depende del driver y de la versión de llama.cpp.",
    calibrated: "Ajustado con lo medido en este PC.",
  };
  const mib = (b: number) => `${Math.round(b / 1048576)} MiB`;
  const signed = (b: number) => (b >= 0 ? "+" : "−") + bytes(Math.abs(b));
  const advice = $derived<Advice[]>(app.sim?.advice ?? []);
  const fitGpu = $derived(prec?.fit?.devices.reduce((a, d) => ({ model: a.model + d.model, context: a.context + d.context, compute: a.compute + d.compute }), { model: 0, context: 0, compute: 0 }) ?? null);

  function apply(a: Advice) {
    if (!a.params) { app.page = "discover"; return; }
    app.applyParams(a.params);
  }
</script>

<section class="card why" aria-labelledby="why-title">
  <div class="card-title" id="why-title"><Icon name="info" /> Por qué esta cifra
    {#if prec}<span class="muted small">· VRAM probable {bytes(prec.vram_low)}–{bytes(prec.vram_high)}</span>{/if}
    {#if loading}<span class="muted small">· comprobando con llama.cpp…</span>{/if}
  </div>

  {#if prec}
    <table class="comp">
      <thead><tr><th>Componente</th><th class="num">Estimado</th><th class="num">Rango</th><th class="num">Origen</th></tr></thead>
      <tbody>
        {#each prec.components as c (c.id)}
          <tr>
            <td>{c.label}{#if c.note}<div class="small muted">{c.note}</div>{/if}</td>
            <td class="num">{bytes(c.vram)}</td>
            <td class="num muted">{c.low === c.high ? "—" : `${bytes(c.low)}–${bytes(c.high)}`}</td>
            <td class="num"><span class="chip src {c.source}" title={srcHelp[c.source]}>{srcText[c.source]}</span></td>
          </tr>
        {/each}
      </tbody>
    </table>
    {#if prec.moe}
      {@const x = prec.moe}
      <div class="moe">
        <strong class="small">Reparto MoE</strong>
        <span class="small">Expertos: <b>{bytes(x.experts_vram)}</b> en GPU · <b>{bytes(x.experts_ram)}</b> en CPU
          ({x.layers_experts_cpu} de {x.layers} capas con los expertos en la CPU)</span>
        <span class="small muted">Atención, normas y expertos compartidos (shexp): {bytes(x.dense_vram)} en GPU · {bytes(x.dense_ram)} en CPU.
          Con --n-cpu-moe solo salen los expertos; con -ngl sale la capa entera.</span>
      </div>
    {/if}
    {#if fitGpu}
      <p class="small muted">
        llama.cpp en seco (llama-fit-params): pesos {mib(fitGpu.model)}, contexto {mib(fitGpu.context)}, cómputo {mib(fitGpu.compute)}.
        Su cómputo es el peor caso (logits de todo el lote); llama-server suele reservar menos.
      </p>
    {:else if app.serverPath}
      <p class="small muted">No se pudo consultar a llama.cpp (llama-fit-params no está junto al motor o no admite este modelo).</p>
    {/if}

    {#if prec.measure}
      <div class="measure">
        <Icon name="alert" size={16} />
        <div>
          <strong>Recomendado: medir de verdad</strong>
          <ul class="small">{#each prec.reasons as r}<li>{r}</li>{/each}</ul>
        </div>
      </div>
    {/if}
  {/if}

  <div class="row">
    <button class="btn" onclick={() => app.measure()} disabled={!!app.measuring || !app.serverPath}
      title="Carga el modelo con estos parámetros, prueba la velocidad, mide la memoria real y lo descarga">
      <Icon name="engine" size={14} /> {app.measuring ?? "Medir de verdad (≈30 s)"}
    </button>
    <label class="small check">
      <input type="checkbox" checked={app.silentMeasure} onchange={(e) => app.setSilentMeasure(e.currentTarget.checked)} />
      Medir en silencio la primera ejecución de cada modelo
    </label>
    {#if live}
      <div class="live {tpsTier(live.tps)}" class:running={!live.done} aria-live="polite"
        title="Velocidad de generación medida token a token (≤14 rojo · >14 amarillo · ≥30 verde · >60 verde vivo)">
        {#if live.phase === "prompt" || live.tps == null}
          <span class="pulse"></span>
          <span class="small muted">{live.phase === "prompt" ? "Procesando el prompt…" : "Primeros tokens…"}</span>
        {:else}
          <span class="num">{shownTps.current.toFixed(1)}</span>
          <span class="unit">tok/s</span>
          <span class="meta">
            <span class="small muted">{live.done ? "generación medida" : `${live.tokens}/${live.total} tokens`}</span>
            <span class="track"><span class="fill" style:width="{live.total ? Math.min(100, (live.tokens / live.total) * 100) : 100}%"></span></span>
          </span>
        {/if}
      </div>
    {/if}
  </div>

  {#if last}
    {@const e = last.error}
    <div class="sep"></div>
    <div class="card-title sub"><Icon name="gpu" size={15} /> Última ejecución medida de este modelo
      <span class="muted small">· {ago(last.started_at)} · con los parámetros de aquella ejecución</span></div>
    {#if e.incomplete}
      <p class="small warn-text">La carga no terminó (se cerró antes de reservar la caché y el cómputo): sus cifras no sirven para comparar.</p>
    {:else}
      <table class="comp">
        <thead><tr><th>Componente</th><th class="num">Estimado</th><th class="num">Medido</th><th class="num">Diferencia</th></tr></thead>
        <tbody>
          {#each e.components as c (c.id)}
            <tr class:worst={e.worst === c.id && Math.abs(c.measured - c.estimated) > 64 * 1048576}>
              <td>{c.label}</td>
              <td class="num">{bytes(c.estimated)}</td>
              <td class="num">{bytes(c.measured)}</td>
              <td class="num">{signed(c.measured - c.estimated)}</td>
            </tr>
          {/each}
        </tbody>
        {#if e.measured_total}
          <tfoot><tr><td>VRAM real del proceso</td><td class="num">{bytes(e.estimated_total)}</td><td class="num">{bytes(e.measured_total)}</td>
            <td class="num">{signed(e.measured_total - e.estimated_total)}</td></tr></tfoot>
        {/if}
      </table>
      {#if app.measuredBench && app.measuredBench.path === app.modelPath}
        <p class="small muted">Velocidad: prompt {app.measuredBench.prompt?.toFixed(0) ?? "—"} tok/s · generación {app.measuredBench.gen?.toFixed(1) ?? "—"} tok/s.</p>
      {/if}
    {/if}
  {/if}

  {#if advice.length}
    <div class="sep"></div>
    <div class="card-title sub"><Icon name="sim" size={15} /> Cómo reducirla <span class="muted small">· de más a menos VRAM ahorrada</span></div>
    <ul class="advice">
      {#each advice as a (a.id + a.title)}
        <li>
          <div class="grow">
            <strong>{a.title}</strong>
            <span class="small muted">{a.cost}</span>
          </div>
          <span class="save" class:neg={a.saves_vram < 0}>{a.saves_vram >= 0 ? "−" : "+"}{bytes(Math.abs(a.saves_vram))} VRAM</span>
          {#if a.fits}<span class="chip ok">cabe</span>{/if}
          <button class="btn sm" onclick={() => apply(a)}>{a.params ? "Aplicar" : "Buscar"}</button>
        </li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .why { display: flex; flex-direction: column; gap: 10px; }
  .comp { width: 100%; border-collapse: collapse; font-size: 13px; }
  .comp th { text-align: left; font-weight: 500; color: var(--muted); font-size: 12px; padding: 4px 6px; border-bottom: 1px solid var(--border); }
  .comp td { padding: 5px 6px; border-bottom: 1px solid var(--border); vertical-align: top; }
  .comp .num { text-align: right; font-variant-numeric: tabular-nums; white-space: nowrap; }
  .comp tfoot td { font-weight: 600; border-bottom: 0; }
  .comp tr.worst td { background: color-mix(in srgb, var(--warn) 12%, transparent); }
  .src.exact { color: var(--ok); }
  .src.calibrated { color: var(--accent); }
  .src.formula { color: var(--warn); }
  .measure { display: flex; gap: 8px; align-items: flex-start; padding: 8px 10px; border-radius: 10px; background: color-mix(in srgb, var(--warn) 10%, transparent); color: var(--text); }
  .measure ul { margin: 4px 0 0; padding-left: 18px; }
  .row { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; }
  .check { display: flex; align-items: center; gap: 6px; }
  .live { --c: var(--muted); display: flex; align-items: center; gap: 8px; margin-left: auto; padding: 4px 12px; border-radius: 10px;
    border: 1px solid color-mix(in srgb, var(--c) 45%, var(--border)); background: color-mix(in srgb, var(--c) 10%, transparent);
    transition: border-color 0.4s, background-color 0.4s; min-height: 40px; }
  .live.slow { --c: var(--bad); }
  .live.mid { --c: var(--warn); }
  .live.pale { --c: var(--tps-pale); }
  .live.vivid { --c: var(--tps-vivid); }
  .live .num { font-size: 26px; font-weight: 700; line-height: 1; color: var(--c); font-variant-numeric: tabular-nums; min-width: 3.2ch; text-align: right; transition: color 0.4s; }
  .live .unit { font-size: 12px; color: var(--c); font-weight: 600; }
  .live .meta { display: flex; flex-direction: column; gap: 3px; min-width: 110px; }
  .live .track { height: 4px; border-radius: 2px; background: var(--border); overflow: hidden; }
  .live .fill { display: block; height: 100%; background: var(--c); border-radius: 2px; transition: width 0.12s linear; }
  .live.running .num { animation: glow 1.2s ease-in-out infinite; }
  .live .pulse { width: 8px; height: 8px; border-radius: 50%; background: var(--accent); animation: blink 0.9s ease-in-out infinite; }
  @keyframes blink { 50% { opacity: 0.25; } }
  @keyframes glow { 50% { opacity: 0.8; } }
  @media (prefers-reduced-motion: reduce) { .live.running .num, .live .pulse { animation: none; } }
  .moe { display: flex; flex-direction: column; gap: 2px; padding: 8px 10px; border-radius: 10px; background: var(--surface-2); border: 1px solid var(--border); }
  .sep { height: 1px; background: var(--border); }
  .sub { font-size: 13px; }
  .warn-text { color: var(--warn); }
  .advice { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
  .advice li { display: flex; align-items: center; gap: 10px; padding: 6px 0; border-bottom: 1px solid var(--border); }
  .advice li:last-child { border-bottom: 0; }
  .advice .grow { flex: 1; display: flex; flex-direction: column; gap: 1px; min-width: 0; }
  .save { font-variant-numeric: tabular-nums; font-size: 13px; color: var(--ok); white-space: nowrap; }
  .save.neg { color: var(--warn); }
</style>
