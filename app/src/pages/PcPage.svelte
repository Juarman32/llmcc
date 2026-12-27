<script lang="ts">
  import { onMount } from "svelte";
  import { app } from "../lib/state.svelte";
  import { api, hermesApi, strataApi, type Benchmark, type HermesInfo, type StrataInfo, type StrataInstalledModel, type StrataAlias } from "../lib/api";
  import { bytes, ago, tpsTier } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import Ring from "../lib/Ring.svelte";
  import { IS_WEB } from "../lib/edition";
  import { isWindowsDesktop } from "../lib/platform";

  const hw = $derived(app.hw);
  const ramUsed = $derived(hw ? hw.memory.total - hw.memory.available : 0);
  const sel = $derived(hw && app.gpuIndex != null ? hw.gpus[app.gpuIndex] : null);
  // ---- Tu IA local: lo que LLMCC sabe del resto de piezas (todo de solo lectura) ----
  let benches = $state<Benchmark[]>([]);
  let hermes = $state<HermesInfo | null>(null);
  let strata = $state<StrataInfo | null>(null);
  let strataModels = $state<StrataInstalledModel[]>([]);
  let strataAliases = $state<StrataAlias[]>([]);
  onMount(() => {
    if (!app.library) app.loadLibrary();
    api.benchmarks(null).then((b) => (benches = b)).catch(() => {});
    hermesApi.info().then((h) => (hermes = h)).catch(() => {});
    if (isWindowsDesktop()) strataApi.info(false).then((i) => {
      strata = i;
      if (i.installed) {
        strataApi.installed().then((m) => (strataModels = m)).catch(() => {});
        strataApi.hermesAliases().then((a) => (strataAliases = a)).catch(() => {});
      }
    }).catch(() => {});
  });
  // La biblioteca necesita el hardware: si aún no estaba al abrir la página, se carga al llegar.
  let libTried = false;
  $effect(() => { if (app.hw && !app.library && !libTried) { libTried = true; void app.loadLibrary(); } });
  const lib = $derived((app.library ?? []).filter((e) => !e.model.draft && !e.model.missing));
  const libBytes = $derived(lib.reduce((a, e) => a + e.model.size_bytes, 0));
  const verdicts = $derived.by(() => {
    const c = { ok: 0, tight: 0, no: 0 };
    for (const e of lib) {
      const v = e.fit?.assessment.verdict;
      if (v === "comfortable") c.ok++;
      else if (v === "tight" || v === "needs_focus") c.tight++;
      else if (v) c.no++;
    }
    return c;
  });
  // Discos donde están los modelos: libre y lo que ocupan ahí.
  const modelDisks = $derived.by(() => {
    if (!hw) return [];
    const roots = [...hw.disks].sort((a, b) => b.mount_point.length - a.mount_point.length);
    const by = new Map<string, { mount: string; total: number; available: number; models: number; n: number }>();
    const add = (path: string, size: number) => {
      const d = roots.find((d) => path.toLowerCase().startsWith(d.mount_point.toLowerCase()));
      if (!d) return;
      const x = by.get(d.mount_point) ?? { mount: d.mount_point, total: d.total, available: d.available, models: 0, n: 0 };
      x.models += size; x.n++;
      by.set(d.mount_point, x);
    };
    for (const e of lib) add(e.model.path, e.model.size_bytes);
    // Lo de Strata que no esté ya en la Biblioteca (no contarlo dos veces).
    const libPaths = lib.flatMap((e) => e.model.parts.length ? e.model.parts : [e.model.path]).map((p) => p.toLowerCase());
    for (const m of strataModels) for (const it of m.items) {
      const ip = it.path.toLowerCase();
      if (!libPaths.some((p) => p === ip || p.startsWith(ip + "\\") || p.startsWith(ip + "/"))) add(it.path, it.bytes);
    }
    return [...by.values()];
  });
  // Mejor velocidad medida de cada modelo («Medir de verdad» / guardar resultado).
  const fastest = $derived.by(() => {
    const best = new Map<number, Benchmark>();
    for (const b of benches) {
      if (b.model_id == null || b.gen_tps == null) continue;
      const cur = best.get(b.model_id);
      if (!cur || (cur.gen_tps ?? 0) < b.gen_tps) best.set(b.model_id, b);
    }
    const name = (id: number) => {
      const e = (app.library ?? []).find((e) => e.model.id === id);
      return e ? e.model.name ?? e.model.path.split(/[\\/]/).pop() ?? "" : `modelo ${id}`;
    };
    return [...best.values()].sort((a, b) => (b.gen_tps ?? 0) - (a.gen_tps ?? 0)).slice(0, 5)
      .map((b) => ({ name: name(b.model_id!), gen: b.gen_tps!, prompt: b.prompt_tps, at: b.created_at }));
  });
  const hModels = $derived(hermes?.state?.models ?? []);
  const strataBytes = $derived(strataModels.reduce((a, m) => a + m.total_bytes, 0));
  const strataServer = $derived(strata?.running.find((r) => r.state === "ready") ?? strata?.running[0] ?? null);
  const engineState: Record<string, string> = { starting: "Arrancando", loading: "Cargando modelo", ready: "Listo", stopping: "Deteniendo", exited: "Detenido" };
  const fileName = (p: string | null | undefined) => p ? p.split(/[\\/]/).pop() : null;

  const backendName: Record<string, string> = { cuda: "CUDA", vulkan: "Vulkan", hip: "HIP/ROCm", metal: "Metal", sycl: "SYCL", cpu: "CPU" };
</script>

<header class="page-head">
  <div>
    <h1>{IS_WEB ? "Servidor" : "Mi PC"}</h1>
    <p class="muted">Lo que hay en {IS_WEB ? "este servidor" : "este equipo"} y cuánto queda libre para un modelo.</p>
  </div>
  <button class="btn" onclick={() => app.loadHardware()} disabled={app.scanning}>
    <Icon name="refresh" /> {app.scanning ? "Analizando…" : "Volver a analizar"}
  </button>
</header>

{#if !hw}
  <div class="grid tiles">
    {#each [0, 1, 2] as _}<div class="card skeleton"></div>{/each}
  </div>
{:else}
  <section class="grid tiles">
    <article class="card tile">
      <div class="card-title"><Icon name="ram" /> Memoria RAM</div>
      <div class="tile-body">
        <Ring used={ramUsed} total={hw.memory.total} label={bytes(hw.memory.available)} sub="libres" />
        <dl>
          <div><dt>Total</dt><dd>{bytes(hw.memory.total)}</dd></div>
          <div><dt>En uso</dt><dd>{bytes(ramUsed)}</dd></div>
          {#if hw.memory.swap_total > 0}
            <div><dt>{isWindowsDesktop() ? "Paginación" : "Intercambio (swap)"}</dt><dd>{bytes(hw.memory.swap_used)} / {bytes(hw.memory.swap_total)}</dd></div>
          {/if}
        </dl>
      </div>
    </article>

    <article class="card tile">
      <div class="card-title"><Icon name="gpu" /> VRAM dedicada {#if sel}<span class="muted">· {sel.name}</span>{/if}</div>
      {#if sel && sel.dedicated_used != null}
        <div class="tile-body">
          <Ring used={sel.dedicated_used} total={sel.dedicated_vram}
            label={bytes(sel.dedicated_vram - sel.dedicated_used)} sub="libres" color="var(--c-kv)" />
          <dl>
            <div><dt>Total</dt><dd>{bytes(sel.dedicated_vram)}</dd></div>
            <div><dt>En uso</dt><dd>{bytes(sel.dedicated_used)}</dd></div>
            <div><dt>Compartida</dt><dd>{bytes(sel.shared_memory)}</dd></div>
          </dl>
        </div>
      {:else if sel}
        <p class="big">{bytes(sel.dedicated_vram)}</p>
        <p class="muted small">El controlador no informa del uso actual.</p>
      {:else}
        <p class="muted">No hay ninguna GPU utilizable: el modelo irá en CPU.</p>
      {/if}
    </article>

    <article class="card tile">
      <div class="card-title"><Icon name="cpu" /> Procesador</div>
      <p class="cpu-name">{hw.cpu.brand}</p>
      <p class="cores"><strong>{hw.cpu.physical_cores ?? "?"}</strong> núcleos · <strong>{hw.cpu.logical_cores}</strong> hilos</p>
      <div class="chips">{#each hw.cpu.features as f}<span class="chip outline mono">{f}</span>{/each}</div>
    </article>

    <article class="card tile backend">
      <div class="card-title"><Icon name="engine" /> Motor recomendado</div>
      <div class="backend-body">
        <div class="grow">
          <p class="be-name"><strong>llama.cpp</strong> <span class="chip accent">{backendName[hw.recommended_backend] ?? hw.recommended_backend}</span></p>
          <p class="muted small">{hw.backend_reason}</p>
        </div>
      </div>
    </article>
  </section>



  {#each hw.warnings as w}
    <div class="callout warn"><Icon name="alert" /> {w}</div>
  {/each}

  <h3 class="section">Tu IA local</h3>
  <section class="grid tiles ai">
    <article class="card tile">
      <div class="card-title"><Icon name="library" /> Biblioteca</div>
      {#if app.library}
        <p class="big">{lib.length} <span class="unit">modelos · {bytes(libBytes)}</span></p>
        <div class="vbar" title="Según la memoria libre de ahora">
          {#if lib.length}
            <div class="ok" style="flex:{verdicts.ok}"></div><div class="warn" style="flex:{verdicts.tight}"></div><div class="bad" style="flex:{verdicts.no}"></div>
          {/if}
        </div>
        <p class="small muted"><span class="ok-text">{verdicts.ok} {verdicts.ok === 1 ? "cabe holgado" : "caben holgados"}</span> · <span class="warn-text">{verdicts.tight} {verdicts.tight === 1 ? "justo" : "justos"}</span> · <span class="bad-text">{verdicts.no} no caben</span></p>
        <button class="btn sm ghost link" onclick={() => (app.page = "library")}>Abrir la Biblioteca →</button>
      {:else}<p class="muted small">Cargando…</p>{/if}
    </article>

    <article class="card tile">
      <div class="card-title"><Icon name="disk" /> Disco de los modelos</div>
      {#each modelDisks as d}
        <div class="disk">
          <div class="drow"><strong>{d.mount}</strong><span class="muted small">{bytes(d.available)} libres de {bytes(d.total)}</span></div>
          <div class="dbar"><div class="m" style="width:{(d.models / d.total) * 100}%"></div><div class="o" style="width:{((d.total - d.available - d.models) / d.total) * 100}%"></div></div>
          <p class="small muted"><span class="sw m"></span>Modelos {bytes(d.models)} · <span class="sw o"></span>Otros {bytes(Math.max(0, d.total - d.available - d.models))}</p>
        </div>
      {:else}<p class="muted small">Sin modelos en la Biblioteca todavía.</p>{/each}
    </article>

    <article class="card tile">
      <div class="card-title"><Icon name="engine" /> Velocidad medida</div>
      {#if fastest.length}
        <ul class="fast">
          {#each fastest as f}
            <li><span class="fname" title={f.name}>{f.name}</span><span class="tps {tpsTier(f.gen)}">{f.gen.toFixed(0)} tok/s</span><span class="muted small">{ago(f.at)}</span></li>
          {/each}
        </ul>
        <p class="small muted">Generación, la mejor medida de cada modelo con llama.cpp.</p>
      {:else}
        <p class="muted small">Aún no has medido ningún modelo: en el Simulador, «Medir de verdad».</p>
      {/if}
    </article>

    <article class="card tile">
      <div class="card-title"><Icon name="play" /> Motor llama.cpp</div>
      {#if app.engine && app.engine.state.state !== "exited"}
        <p class="big"><span class="dot on"></span>{engineState[app.engine.state.state] ?? app.engine.state.state}</p>
        <p class="small muted">{fileName(app.launchedModel) ?? ""}{app.procVram ? ` · ${bytes(app.procVram)} de VRAM real` : ""}</p>
      {:else}
        <p class="big"><span class="dot"></span>Parado</p>
      {/if}
      <p class="small muted">{app.serverPath ? `llama-server: ${app.serverPath}` : "Sin llama-server elegido (Simulador o Motor)."}</p>
    </article>

    <article class="card tile">
      <div class="card-title"><Icon name="link" /> Hermes</div>
      {#if hermes?.state}
        <p class="big"><span class="dot" class:on={!!hermes.running}></span>Router {hermes.running ? "en marcha" : "parado"} <span class="unit">· puerto {hermes.state.router_port}</span></p>
        {#if hermes.state.loaded}
          <p class="small">Cargado: <strong>{hermes.state.loaded.profile}</strong> · {bytes(hermes.state.loaded.dedicated)} VRAM{hermes.state.loaded.spill ? " · se sale a RAM" : ""}</p>
        {/if}
        <p class="small muted">{hModels.length} modelos en el router ({hModels.filter((m) => m.managed).length} de LLMCC){strataAliases.length ? ` · ${strataAliases.length} de Strata` : ""} · su prompt y tools ocupan {(hermes.state.overhead.tokens / 1000).toFixed(1)}K tokens por sesión</p>
      {:else if hermes}
        <p class="muted small">No se encuentra el router de Hermes en este PC.</p>
      {:else}<p class="muted small">Leyendo…</p>{/if}
    </article>

{#if isWindowsDesktop()}
    <article class="card tile">
      <div class="card-title"><Icon name="server" /> Strata</div>
      {#if strata?.installed}
        <p class="big"><span class="dot" class:on={!!strataServer}></span>{strataServer ? "Sirviendo" : "Parado"} <span class="unit">· {strata.installed.version}</span></p>
        {#if strataServer}<p class="small">{strataServer.url}</p>{/if}
        <p class="small muted">{strataModels.length} modelos instalados · {bytes(strataBytes)}</p>
        <button class="btn sm ghost link" onclick={() => (app.page = "strata")}>Abrir Strata →</button>
      {:else if strata}
        <p class="muted small">No está instalado. Se instala desde la pestaña Strata.</p>
      {:else}<p class="muted small">Leyendo…</p>{/if}
    </article>
    {/if}
  </section>

  <h3 class="section">Tarjetas gráficas</h3>
  <div class="grid gpus" role="radiogroup" aria-label="GPU para estimar">
    {#each hw.gpus as g, i}
      <button class="card gpu" class:selected={app.gpuIndex === i} role="radio" aria-checked={app.gpuIndex === i}
        onclick={() => (app.gpuIndex = i)}>
        <div class="gpu-head">
          <span class="radio" aria-hidden="true"></span>
          <strong>{g.name}</strong>
          <span class="chip" class:accent={!g.integrated}>{g.integrated ? "Integrada" : "Dedicada"}</span>
        </div>
        <div class="gpu-mem">
          <div>
            <span class="muted small">VRAM dedicada</span>
            <span class="v">{g.dedicated_used != null ? `${bytes(g.dedicated_vram - g.dedicated_used)} libres de ` : ""}{bytes(g.dedicated_vram)}</span>
            {#if g.dedicated_used != null}
              <div class="mini"><div style="width:{Math.min(100, (g.dedicated_used / g.dedicated_vram) * 100)}%"></div></div>
            {/if}
          </div>
          <div>
            <span class="muted small">Memoria compartida</span>
            <span class="v">{bytes(g.shared_memory)}</span>
          </div>
        </div>
        {#if app.gpuIndex === i}<span class="using">Se usa para estimar</span>{/if}
      </button>
    {:else}
      <div class="card muted">No se detectó ninguna GPU utilizable.</div>
    {/each}
  </div>
  <p class="muted small note">
    <Icon name="info" size={14} />
    La memoria compartida es RAM del sistema que la GPU puede tomar prestada. Es mucho más lenta que la VRAM y no
    cuenta como tal: LLMCC no la suma a la VRAM al estimar.
  </p>
{/if}

<style>
  .tiles { grid-template-columns: repeat(auto-fit, minmax(290px, 1fr)); }
  .tile { display: flex; flex-direction: column; min-height: 176px; }
  .tile-body { display: flex; align-items: center; gap: 22px; }
  dl { margin: 0; display: grid; gap: 6px; font-size: 13px; flex: 1; }
  dl div { display: flex; justify-content: space-between; gap: 12px; }
  dt { color: var(--muted); }
  dd { margin: 0; font-variant-numeric: tabular-nums; font-weight: 500; }
  .big { font-size: 22px; font-weight: 650; }
  .cpu-name { font-size: 15px; font-weight: 600; }
  .cores { color: var(--text-2); margin: 4px 0 12px; }
  .skeleton { height: 176px; background: linear-gradient(90deg, var(--surface) 0%, var(--surface-2) 50%, var(--surface) 100%); background-size: 200% 100%; animation: shimmer 1.2s linear infinite; }
  @keyframes shimmer { to { background-position: -200% 0; } }

  .backend-body { display: flex; gap: 14px; align-items: flex-start; }
  .be-name { font-size: 15px; margin-bottom: 4px; display: flex; gap: 8px; align-items: center; }
  .grow { flex: 1; min-width: 0; }

  .callout { display: flex; gap: 10px; align-items: flex-start; padding: 10px 14px; border-radius: var(--radius-sm); margin-top: 10px; }
  .callout.warn { background: var(--warn-soft); color: var(--warn); }

  .section { margin: 24px 0 10px; }
  .ai .tile { min-height: 150px; gap: 6px; }
  .ai .big { font-size: 19px; }
  .unit { font-size: 13px; font-weight: 500; color: var(--muted); }
  .vbar { display: flex; height: 7px; border-radius: 4px; overflow: hidden; background: var(--surface-3); gap: 2px; margin: 4px 0; }
  .vbar .ok { background: var(--ok); } .vbar .warn { background: var(--warn); } .vbar .bad { background: var(--bad); }
  .ok-text { color: var(--ok); } .warn-text { color: var(--warn); } .bad-text { color: var(--bad); }
  .link { align-self: flex-start; margin-top: auto; padding-left: 0; }
  .disk + .disk { margin-top: 8px; }
  .drow { display: flex; justify-content: space-between; align-items: baseline; gap: 8px; }
  .dbar { display: flex; height: 7px; border-radius: 4px; overflow: hidden; background: var(--surface-3); margin: 5px 0 3px; }
  .dbar .m { background: var(--accent); } .dbar .o { background: var(--border-strong); }
  .dbar div + div { margin-left: 2px; }
  .sw { display: inline-block; width: 9px; height: 9px; border-radius: 2px; margin-right: 5px; vertical-align: -1px; }
  .sw.m { background: var(--accent); } .sw.o { background: var(--border-strong); }
  .fast { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 5px; font-size: 13px; }
  .fast li { display: grid; grid-template-columns: minmax(0, 1fr) auto 70px; gap: 10px; align-items: baseline; }
  .fname { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .fast .muted { text-align: right; }
  .tps { font-weight: 650; font-variant-numeric: tabular-nums; }
  .tps.slow { color: var(--bad); } .tps.mid { color: var(--warn); } .tps.pale { color: var(--tps-pale); } .tps.vivid { color: var(--tps-vivid); }
  .dot { display: inline-block; width: 9px; height: 9px; border-radius: 50%; background: var(--border-strong); margin-right: 8px; vertical-align: 2px; }
  .dot.on { background: var(--ok); box-shadow: 0 0 0 3px color-mix(in srgb, var(--ok) 25%, transparent); }
  .gpus { grid-template-columns: repeat(auto-fit, minmax(300px, 1fr)); }
  .gpu { text-align: left; cursor: pointer; color: inherit; font: inherit; display: flex; flex-direction: column; gap: 12px; transition: border-color var(--t), background var(--t); }
  .gpu:hover { border-color: var(--border-strong); }
  .gpu.selected { border-color: var(--accent); background: linear-gradient(var(--accent-soft), var(--accent-soft)), var(--surface); }
  .gpu-head { display: flex; align-items: center; gap: 10px; }
  .gpu-head strong { flex: 1; }
  .radio { width: 16px; height: 16px; border-radius: 50%; border: 2px solid var(--border-strong); flex: none; transition: border var(--t); }
  .gpu.selected .radio { border: 5px solid var(--accent); }
  .gpu-mem { display: grid; grid-template-columns: 1.4fr 1fr; gap: 16px; }
  .gpu-mem > div { display: flex; flex-direction: column; gap: 4px; }
  .v { font-weight: 600; font-variant-numeric: tabular-nums; }
  .mini { height: 5px; border-radius: 3px; background: var(--surface-3); overflow: hidden; }
  .mini div { height: 100%; background: var(--c-kv); }
  .using { font-size: 12px; color: var(--accent-strong); font-weight: 500; }
  .note { display: flex; gap: 8px; align-items: flex-start; margin-top: 12px; max-width: 760px; }
  .note :global(svg) { margin-top: 3px; flex: none; }
</style>
