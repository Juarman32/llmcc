<script lang="ts">
  import { app, type NglMode } from "../lib/state.svelte";
  import { verdictText, rulesBadge, type CacheType } from "../lib/api";
  import { bytes, ctxLabel } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import MemoryBar from "../lib/MemoryBar.svelte";
  import SweepChart from "../lib/SweepChart.svelte";
  import CopyButton from "../lib/CopyButton.svelte";
  import Scenarios from "../lib/Scenarios.svelte";
  import Configurator from "../lib/Configurator.svelte";
  import ProfileTools from "../lib/ProfileTools.svelte";
  import WhyPanel from "../lib/WhyPanel.svelte";
  import HermesSimCard from "../lib/HermesSimCard.svelte";
  import StrataSimCard from "../lib/StrataSimCard.svelte";
  import { IS_WEB } from "../lib/edition";
  import { isWindowsDesktop } from "../lib/platform";
  import RulesPanel from "../lib/RulesPanel.svelte";
  let tool = $state<"tasks" | "import" | "export" | null>(null);
  import { api, type Scenario, type ScenarioSet } from "../lib/api";
  import { untrack } from "svelte";

  const m = $derived(app.model);
  const sim = $derived(app.sim);
  const maxCtx = $derived(m?.context_length ?? 131072);
  const presets = $derived([4096, 8192, 16384, 32768, 65536, 131072, 262144, 524288, 1048576].filter((c) => c <= maxCtx));
  // La barra va en escala logarítmica (de 1K al máximo del modelo, hasta 1M o
  // más): en lineal, 4K–64K quedaban apretados en el primer 6 % de la barra.
  const HERMES_CTX = 65536;
  const MIN_CTX = 1024;
  const ctxPos = (c: number) => Math.round((Math.log2(Math.max(MIN_CTX, Math.min(maxCtx, c)) / MIN_CTX) / Math.max(1e-9, Math.log2(maxCtx / MIN_CTX))) * 1000);
  function ctxAt(pos: number) {
    const v = MIN_CTX * 2 ** ((pos / 1000) * Math.log2(maxCtx / MIN_CTX));
    const step = v >= 65536 ? 4096 : 1024;
    return Math.max(MIN_CTX, Math.min(maxCtx, Math.round(v / step) * step));
  }
  const ctxSlider = $derived(ctxPos(app.ctx));
  const hermesMark = $derived(maxCtx >= HERMES_CTX ? ctxPos(HERMES_CTX) / 10 : null);
  // Tipos de caché KV: los que admite el llama-server elegido (su --help), en el
  // orden de LLMCC; sin motor, la lista conocida.
  const knownKv: CacheType[] = ["f16", "q8_0", "q5_1", "q5_0", "q4_1", "q4_0", "iq4_nl", "bf16", "f32", "f8_e4m3"];
  const engineKv = $derived(app.catalog?.params.find((p) => p.flags.includes("--cache-type-k"))?.choices ?? []);
  const cacheTypes = $derived(engineKv.length ? knownKv.filter((t) => engineKv.includes(t)) : knownKv.filter((t) => t !== "f8_e4m3"));
  const vulkan = $derived((app.hw?.recommended_backend ?? "").toLowerCase().includes("vulkan") || /vulkan/i.test(app.serverPath ?? ""));
  // Recomendado: f16 si sobra memoria; q8_0 (pérdida casi nula) con contexto grande o memoria justa.
  const kvRecommended = $derived<CacheType>(app.ctx >= 65536 || (sim && sim.assessment.verdict !== "comfortable") ? "q8_0" : "f16");
  // Solo marcas cortas dentro del desplegable (el texto largo descuadraba el
  // formulario); la leyenda va debajo.
  const kvLabel = (t: CacheType) => t + (t === kvRecommended ? " *" : "") + (t === "f8_e4m3" && vulkan ? " ✕" : "");
  const nglModes: [NglMode, string][] = [["auto", "Auto"], ["all", "Todas"], ["count", "Manual"]];
  const verdictIcon = { comfortable: "ok", tight: "alert", needs_focus: "alert", vram_overflow: "x", not_recommended: "x" } as const;
  const hasGpu = $derived(sim?.budget.vram_available != null);
  const fill = (v: number, min: number, max: number) => `--fill:${((v - min) / Math.max(1, max - min)) * 100}%`;

  function setCtx(v: number) {
    if (!Number.isFinite(v)) return;
    app.ctx = Math.max(512, Math.min(maxCtx, Math.round(v)));
  }
  let profileName = $state("");
  const suggested = $derived(`Chat ${ctxLabel(app.ctx)}`);
  const activeProfile = $derived(app.profiles.find((p) => p.id === app.profileId && !app.profileDirty()) ?? null);
  async function save() {
    await app.saveProfile(profileName.trim() || suggested);
    profileName = "";
  }
  // Escenarios: se recalculan al cambiar de modelo o de GPU, no con cada ajuste.
  let scen = $state<ScenarioSet | null>(null);
  let scenFor = "";
  $effect(() => {
    const key = `${app.modelPath}|${app.gpuIndex}|${app.hw ? 1 : 0}|${app.model ? 1 : 0}`;
    if (!app.model || !app.hw || key === scenFor) return;
    scenFor = key;
    scen = null;
    const [path, hw, gpu, params] = untrack(() => [app.modelPath, app.hw!, app.gpuIndex, app.params] as const);
    api.modelScenarios(path, params, hw, gpu).then((r) => { if (scenFor === key) scen = r; }).catch(() => {});
  });
  const currentScenario = $derived.by(() => {
    if (!scen || !sim) return null;
    const ngl = app.nglMode === "count" ? app.nglCount : sim.estimate.gpu_layers;
    return scen.scenarios.find((x) => x.params.n_ctx === app.ctx && x.params.cache_type_k === app.ctk && x.params.cache_type_v === app.ctv
      && x.params.n_cpu_moe === app.ncmoe && x.estimate.gpu_layers === ngl)?.id ?? null;
  });
  function applyScenario(x: Scenario) {
    app.applyParams(x.params);
  }
  let pathDraft = $state(app.modelPath);
  $effect(() => { pathDraft = app.modelPath; });
</script>

<header class="page-head">
  <div>
    <h1>Simulador</h1>
    <p class="muted">Calcula cuánta memoria necesita un modelo en este equipo antes de cargarlo.</p>
  </div>
  {#if m}
    <div class="seg mode" role="radiogroup" aria-label="Modo">
      <button role="radio" aria-checked={app.simMode === "simple"} class:on={app.simMode === "simple"} onclick={() => app.setSimMode("simple")}>Sencillo</button>
      <button role="radio" aria-checked={app.simMode === "advanced"} class:on={app.simMode === "advanced"} onclick={() => app.setSimMode("advanced")}>
        Avanzado{#if Object.keys(app.options).length} · {Object.keys(app.options).length}{/if}
      </button>
    </div>
  {/if}
</header>

{#if !m}
  <button class="drop" class:active={app.dragging} onclick={() => app.pickModel()} disabled={app.loadingModel}>
    <span class="drop-icon"><Icon name="upload" size={26} /></span>
    <strong>{app.loadingModel ? "Leyendo el modelo…" : "Arrastra aquí un archivo .gguf"}</strong>
    <span class="muted">o pulsa para elegirlo. No hace falta cargarlo: solo se leen sus metadatos.</span>
  </button>
  <form class="path-row" onsubmit={(e) => { e.preventDefault(); app.loadModel(pathDraft); }}>
    <input class="input grow" placeholder="…o pega la ruta del modelo" bind:value={pathDraft} aria-label="Ruta del modelo" />
    <button class="btn" type="submit" disabled={!pathDraft.trim()}>Abrir</button>
  </form>
{:else if app.simMode === "advanced"}
  <section class="strip card">
    <div class="file-icon"><Icon name="file" size={18} /></div>
    <div class="grow">
      <h2>{m.name ?? "Modelo"} <span class="muted small">{m.quantization ?? ""} · ctx {ctxLabel(app.ctx)} · {(m.n_params / 1e9).toFixed(1)} B</span></h2>
      {#if sim}<p class="small {sim.assessment.verdict}">{verdictText[sim.assessment.verdict]}: {sim.assessment.summary}
        <span class="chip {rulesBadge(sim.rules).cls}" title="Malla de reglas">{rulesBadge(sim.rules).text}</span></p>{/if}
    </div>
    {#if app.profiles.length}
      <select class="input pselect" aria-label="Perfil guardado" value={activeProfile?.id ?? ""}
        onchange={(e) => { const p = app.profiles.find((x) => x.id === Number(e.currentTarget.value)); if (p) app.applyProfile(p); }}>
        <option value="" disabled>{app.profileId != null ? "Perfil con cambios" : "Perfiles guardados…"}</option>
        {#each app.profiles as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
      </select>
    {/if}
    <button class="btn sm" onclick={() => (tool = "tasks")}><Icon name="sim" size={13} /> Plantillas</button>
    <button class="btn sm hermes" onclick={() => app.sendSimToHermes()} title="Añadir este modelo, con esta configuración, al router y al selector de Hermes">Enviar a Hermes</button>
    <button class="btn sm ghost" onclick={() => (tool = "import")}><Icon name="download" size={13} /> Importar</button>
    <button class="btn sm ghost" onclick={() => (tool = "export")} disabled={!activeProfile}><Icon name="upload" size={13} /> Exportar</button>
    <form class="psave" onsubmit={(e) => { e.preventDefault(); save(); }}>
      <input class="input" placeholder={suggested} bind:value={profileName} aria-label="Nombre del perfil" maxlength="40" />
      <button class="btn" type="submit" disabled={app.modelId == null}>Guardar perfil</button>
    </form>
  </section>
  <Configurator />
{/if}
{#if m && app.simMode === "simple"}
  <div class="layout">
    <!-- Columna izquierda: modelo y parámetros -->
    <div class="side">
      <section class="card model" class:active={app.dragging}>
        <div class="model-head">
          <div class="file-icon"><Icon name="file" size={20} /></div>
          <div class="grow">
            <h2>{m.name ?? "Modelo"}</h2>
            <p class="muted small path" title={app.modelPath}>{app.modelPath}</p>
          </div>
          <button class="btn sm" onclick={() => app.pickModel()}>Cambiar</button>
        </div>
        <div class="chips">
          <span class="chip accent">{m.architecture}</span>
          <span class="chip">{(m.n_params / 1e9).toFixed(1)} B</span>
          {#if m.quantization}<span class="chip">{m.quantization}</span>{/if}
          <span class="chip">{bytes(m.file_size_bytes)}</span>
          <span class="chip">{m.n_layer} capas</span>
          <span class="chip">ctx {m.context_length ? ctxLabel(m.context_length) : "?"}</span>
          {#if m.expert_count}<span class="chip warn">MoE · {m.expert_count} expertos</span>{/if}
          {#if m.files.length > 1}<span class="chip">{m.files.length} partes</span>{/if}
        </div>
        {#each m.warnings as w}<p class="warn small"><Icon name="alert" size={13} /> {w}</p>{/each}
      </section>

      <section class="card profiles">
        <div class="card-title"><Icon name="save" /> Perfiles
          {#if activeProfile}<span class="muted small">· usando «{activeProfile.name}»</span>{:else if app.profileId != null}<span class="muted small">· con cambios sin guardar</span>{/if}
        </div>
        {#if app.profiles.length}
          <div class="plist">
            {#each app.profiles as p (p.id)}
              <span class="pchip" class:on={activeProfile?.id === p.id}>
                <button class="papply" onclick={() => app.applyProfile(p)} title="Aplicar: {ctxLabel(p.params.n_ctx)}, puerto {p.port}">{p.name}</button>
                <button class="pdel" onclick={() => app.deleteProfile(p.id)} aria-label="Borrar el perfil {p.name}" title="Borrar"><Icon name="x" size={12} /></button>
              </span>
            {/each}
          </div>
        {/if}
        <form class="psave" onsubmit={(e) => { e.preventDefault(); save(); }}>
          <input class="input grow" placeholder={suggested} bind:value={profileName} aria-label="Nombre del perfil" maxlength="40" />
          <button class="btn" type="submit" disabled={app.modelId == null}
            title={app.modelId == null ? "No se pudo registrar el modelo en la biblioteca" : "Guarda la carga, el puerto y las opciones avanzadas"}>Guardar</button>
        </form>
        <div class="ptools">
          <button class="btn sm" onclick={() => (tool = "tasks")}><Icon name="sim" size={13} /> Plantillas por tarea</button>
          <button class="btn sm hermes" onclick={() => app.sendSimToHermes()} title="Añadir este modelo, con esta configuración, al router y al selector de Hermes">Enviar a Hermes</button>
          <button class="btn sm ghost" onclick={() => (tool = "import")}><Icon name="download" size={13} /> Importar</button>
          <button class="btn sm ghost" onclick={() => (tool = "export")} disabled={!activeProfile}
            title={activeProfile ? "" : "Aplica un perfil guardado para exportarlo"}><Icon name="upload" size={13} /> Exportar</button>
        </div>
      </section>

      <section class="card controls">
        <div class="ctrl">
          <div class="ctrl-head">
            <label for="ctx">Contexto</label>
            <input class="input num" type="number" min="512" max={maxCtx} step="1024" value={app.ctx}
              onchange={(e) => setCtx(+e.currentTarget.value)} aria-label="Contexto en tokens" />
          </div>
          <div class="ctx-track">
            <input id="ctx" type="range" min="0" max="1000" step="1" value={ctxSlider}
              oninput={(e) => (app.ctx = ctxAt(+e.currentTarget.value))} style={fill(ctxSlider, 0, 1000)}
              aria-valuetext={ctxLabel(app.ctx)} />
            {#if hermesMark != null}
              <span class="hmark" class:reached={app.ctx >= HERMES_CTX} style="--at:{hermesMark}"
                title="Hermes pide al menos 64K de contexto">
                <i></i><b>64K · Hermes</b>
              </span>
            {/if}
          </div>
          {#if m}
            <p class="ctx-note">
              {#if maxCtx < HERMES_CTX}
                Este modelo llega como máximo a {ctxLabel(maxCtx)} (lo dice su GGUF): no alcanza los 64K que pide Hermes.
              {:else if maxCtx < 1048576}
                Este modelo llega como máximo a {ctxLabel(maxCtx)} (lo dice su GGUF), así que la barra no pasa de ahí.
              {:else}
                Hasta {ctxLabel(maxCtx)}, el máximo de este modelo.
              {/if}
            </p>
          {/if}
          <div class="presets">
            {#each presets as p}
              <button class="chip outline preset" class:on={app.ctx === p} onclick={() => (app.ctx = p)}>{ctxLabel(p)}</button>
            {/each}
          </div>
        </div>

        <div class="ctrl">
          <div class="ctrl-head">
            <span id="ngl-label">Capas en GPU</span>
            <div class="seg" role="radiogroup" aria-labelledby="ngl-label">
              {#each nglModes as [v, t]}
                <button role="radio" aria-checked={app.nglMode === v} class:on={app.nglMode === v} onclick={() => (app.nglMode = v)}>{t}</button>
              {/each}
            </div>
          </div>
          {#if app.nglMode === "count"}
            <div class="inline">
              <input type="range" min="0" max={m.n_layer + 1} bind:value={app.nglCount} style={fill(app.nglCount, 0, m.n_layer + 1)} aria-label="Capas en GPU" />
              <input class="input num sm" type="number" min="0" max={m.n_layer + 1} bind:value={app.nglCount} aria-label="Número de capas en GPU" />
            </div>
          {:else}
            <p class="muted small">{app.nglMode === "auto" ? "Las que quepan en la VRAM libre, con margen." : "Todo el modelo en la GPU."}</p>
          {/if}
        </div>

        <div class="two">
          <label class="field"><span>Caché K</span>
            <select class="input" bind:value={app.ctk}>{#each cacheTypes as t}<option value={t} disabled={t === "f8_e4m3" && vulkan}>{kvLabel(t)}</option>{/each}</select>
          </label>
          <label class="field"><span>Caché V</span>
            <select class="input" bind:value={app.ctv}>{#each cacheTypes as t}<option value={t} disabled={t === "f8_e4m3" && vulkan}>{kvLabel(t)}</option>{/each}</select>
          </label>
        </div>
        <p class="muted small kvlegend">* recomendado para este modelo y equipo{#if vulkan && cacheTypes.includes("f8_e4m3")}&nbsp;· ✕ no funciona en Vulkan{/if}</p>
        <p class="muted small kvnote">
          Pesos del modelo: <b>{m.quantization ?? "?"}</b> (vienen así en el archivo).
          La caché KV es otra cosa: se crea al cargar para guardar la conversación y su tipo lo eliges aquí
          (llama.cpp no admite tipos IQ3/IQ4_XS para la caché; el más pequeño es q4_0/iq4_nl).
        </p>

        <label class="switch"><input type="checkbox" bind:checked={app.flashAttn} /> Flash Attention</label>
        <div class="ctrl">
          <label class="switch"><input type="checkbox" bind:checked={app.mmap} /> Cargar con mmap</label>
          <p class="muted small">
            {app.mmap
              ? (isWindowsDesktop() ? "Windows mantiene el archivo en RAM aunque los pesos estén en la GPU." : "El sistema mantiene el archivo en la caché de RAM aunque los pesos estén en la GPU.")
              : "Sin mmap (--load-mode none): la parte en GPU no ocupa RAM. En las pruebas cargó igual o más rápido."}
          </p>
        </div>

        {#if m.expert_count}
          <div class="ctrl">
            <div class="ctrl-head">
              <label for="ncmoe">Expertos MoE en CPU</label>
              <input class="input num sm" type="number" min="0" max={m.n_layer} bind:value={app.ncmoe} aria-label="Capas con expertos en CPU" />
            </div>
            <input id="ncmoe" type="range" min="0" max={m.n_layer} bind:value={app.ncmoe} style={fill(app.ncmoe, 0, m.n_layer)} />
            <p class="muted small">Capas cuyos expertos se quedan en RAM (--n-cpu-moe). Ahorra VRAM a costa de velocidad.</p>
          </div>
        {/if}
      </section>
    </div>

    <!-- Columna derecha: resultado -->
    <div class="main">
      {#if sim}
        <section class="verdict {sim.assessment.verdict}" role="status">
          <span class="v-icon"><Icon name={verdictIcon[sim.assessment.verdict]} size={22} /></span>
          <div>
            <h2>{verdictText[sim.assessment.verdict]}</h2>
            <p>{sim.assessment.summary}</p>
          </div>
        </section>

        <RulesPanel report={sim.rules} />

        <section class="card bars">
          {#if hasGpu}
            <MemoryBar title="VRAM dedicada" available={sim.budget.vram_available} margin={sim.assumptions.vram_margin}
              segments={[
                { label: "Pesos", value: sim.estimate.weights.vram, color: "var(--c-weights)" },
                { label: "KV cache", value: sim.estimate.kv_cache.vram, color: "var(--c-kv)" },
                { label: "Cómputo", value: sim.estimate.compute.vram, color: "var(--c-compute)" },
                { label: "Sobrecarga", value: sim.estimate.overhead.vram, color: "var(--c-overhead)" },
              ]} />
          {/if}
          <MemoryBar title="RAM" available={sim.budget.ram_available} margin={sim.assumptions.ram_margin}
            segments={[
              { label: "Pesos", value: sim.estimate.weights.ram, color: "var(--c-weights)" },
              { label: "KV cache", value: sim.estimate.kv_cache.ram, color: "var(--c-kv)" },
              { label: "Cómputo", value: sim.estimate.compute.ram, color: "var(--c-compute)" },
              { label: "Sobrecarga", value: sim.estimate.overhead.ram, color: "var(--c-overhead)" },
            ]} />
          <p class="muted small meta">
            <span class="chip">-ngl {sim.estimate.gpu_layers}/{sim.estimate.n_layer + 1}</span>
            <span class="chip" class:ok={sim.estimate.confidence === "high"} class:warn={sim.estimate.confidence !== "high"}>
              confianza {sim.estimate.confidence === "high" ? "alta" : sim.estimate.confidence === "medium" ? "media" : "baja"}
            </span>
            {#if sim.calibration}
              {@const c = sim.calibration}
              <span class="chip accent" title="Sobrecarga del backend {c.backend}: {Math.round(c.overhead / 1048576)} MiB en vez de {Math.round(c.default_overhead / 1048576)} MiB, mediana de {c.runs} ejecuciones medidas en este PC{c.clamped ? ' (limitada)' : ''}. Se desactiva en Motor.">
                ajustado con lo medido
              </span>
            {/if}
            La línea discontinua marca el margen que se deja libre. El origen y el rango de cada parte están en «Por qué esta cifra».
          </p>
          {#each sim.estimate.notes as n}<p class="note small"><Icon name="info" size={13} /> {n}</p>{/each}
        </section>

        <HermesSimCard />
        {#if isWindowsDesktop()}<StrataSimCard />{/if}

        <WhyPanel />

        <section class="card" id="scenarios">
          <div class="card-title"><Icon name="pc" /> Escenarios para este PC <span class="muted small">· aplica uno y ajústalo a tu gusto</span></div>
          {#if scen}
            <Scenarios set={scen} current={currentScenario} onapply={applyScenario} />
          {:else}
            <p class="muted small">Calculando escenarios…</p>
          {/if}
        </section>

        <section class="card">
          <div class="card-title"><Icon name="sim" /> Con otros contextos <span class="muted small">· pulsa una barra para usarlo</span></div>
          <SweepChart sweep={sim.sweep} capacity={hasGpu ? sim.budget.vram_available : sim.budget.ram_available}
            current={app.ctx} useVram={hasGpu} onpick={(c) => setCtx(c)} />
        </section>

        <section class="card">
          <div class="card-title"><Icon name="terminal" /> Comando equivalente <span class="spacer"></span><CopyButton text={sim.command_line} /></div>
          <pre class="cmd">{sim.command_line}</pre>
        </section>
      {:else}
        <div class="card muted">Calculando…</div>
      {/if}
    </div>
  </div>

{/if}
{#if m}
  {#if app.preflight && (app.preflight.warnings.length || app.preflight.gpu_processes.length)}
    {@const pf = app.preflight}
    <details class="card preflight" class:warn={pf.warnings.length > 0}>
      <summary>
        <Icon name={pf.warnings.length ? "alert" : "gpu"} size={15} />
        {#if pf.warnings.length}{pf.warnings[0]}{#if pf.warnings.length > 1} <span class="muted">(+{pf.warnings.length - 1})</span>{/if}
        {:else}Quién usa la GPU ahora mismo{/if}
      </summary>
      {#each pf.warnings.slice(1) as w}<p class="small">{w}</p>{/each}
      {#each pf.notes ?? [] as n}<p class="small muted"><Icon name="info" size={13} /> {n}</p>{/each}
      <table class="procs">
        <thead><tr><th>Proceso</th><th>PID</th><th class="r">VRAM</th></tr></thead>
        <tbody>
          {#each pf.gpu_processes as p}
            <tr>
              <td>{p.name}{#if p.managed} <span class="chip ok">LLMCC</span>{:else if p.llama_server} <span class="chip warn">llama-server{p.port ? ` :${p.port}` : ""}</span>{:else if p.system} <span class="chip">Windows</span>{/if}</td>
              <td class="muted">{p.pid}</td>
              <td class="r">{bytes(p.dedicated, true)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      <p class="muted small">La VRAM libre del cálculo ya descuenta lo que usan estos procesos.</p>
    </details>
  {/if}

  <ProfileTools bind:mode={tool} />
  <!-- Barra de acción fija -->
  <footer class="actionbar">
    <label class="field server"><span>llama-server</span>
      <div class="inline">
        <input class="input grow" placeholder={isWindowsDesktop() ? "Ruta de llama-server.exe" : "Ruta de llama-server"} bind:value={app.serverPath} />
        <button class="btn icon" onclick={() => app.pickServer()} aria-label="Elegir llama-server" title="Elegir…"><Icon name="folder" /></button>
        <button class="btn icon" onclick={() => app.scanServers()} disabled={app.scanningServers} aria-label="Buscar llama-server en todo el PC" title="Buscar en todo el PC"><Icon name={app.scanningServers ? "refresh" : "search"} /></button>
      </div>
    </label>
    <label class="field port"><span>Puerto</span>
      <input class="input" type="number" min="1024" max="65535" bind:value={app.port} />
    </label>
    <button class="btn primary lg" onclick={() => app.start()}
      disabled={!app.serverPath || app.busy || app.running || !sim || sim.assessment.verdict === "not_recommended"
        || sim.issues.some((i) => i.level === "error")}
      title={app.running ? "Ya hay un modelo en marcha: detenlo primero" : sim?.issues.some((i) => i.level === "error") ? "Hay errores en la configuración avanzada" : ""}>
      <Icon name="play" /> {app.busy ? "Iniciando…" : app.running ? "Ya hay un modelo en marcha" : "Iniciar modelo"}
    </button>
  </footer>
{/if}

<style>
  .kvlegend { margin: -6px 0 0; font-size: 11.5px; }
  .kvnote { margin: -4px 0 4px; }
  .page-head .mode { align-self: center; }
  .strip { display: flex; gap: 12px; align-items: center; margin-bottom: 14px; padding: 12px 16px; flex-wrap: wrap; }
  .strip .grow { min-width: 280px; }
  .strip .pselect { width: auto; max-width: 200px; }
  .strip h2 { font-size: 14.5px; }
  .strip .file-icon { width: 34px; height: 34px; }
  .strip p.comfortable { color: var(--ok); }
  .strip p.tight, .strip p.needs_focus { color: var(--warn); }
  .strip p.vram_overflow, .strip p.not_recommended { color: var(--bad); }
  .strip .psave .input { width: 180px; }
  .drop {
    width: 100%; min-height: 260px; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 8px;
    border: 2px dashed var(--border-strong); border-radius: 16px; background: var(--surface); color: var(--text); cursor: pointer;
    transition: border-color var(--t), background var(--t); font: inherit;
  }
  .drop:hover, .drop.active { border-color: var(--accent); background: linear-gradient(var(--accent-soft), var(--accent-soft)), var(--surface); }
  .drop strong { font-size: 16px; }
  .drop-icon { width: 54px; height: 54px; border-radius: 14px; display: grid; place-items: center; background: var(--accent-soft); color: var(--accent-strong); margin-bottom: 6px; }
  .path-row { display: flex; gap: 8px; margin-top: 12px; max-width: 760px; }

  .layout { flex: 1; display: grid; grid-template-columns: minmax(320px, 400px) minmax(0, 1fr); gap: 16px; align-items: start; align-content: start; }
  @media (max-width: 980px) { .layout { grid-template-columns: 1fr; } }
  .side, .main { display: flex; flex-direction: column; gap: 14px; min-width: 0; }

  .model { display: flex; flex-direction: column; gap: 12px; transition: border-color var(--t); }
  .model.active { border-color: var(--accent); }
  .model-head { display: flex; gap: 12px; align-items: center; }
  .file-icon { width: 40px; height: 40px; border-radius: 10px; display: grid; place-items: center; background: var(--surface-3); color: var(--text-2); flex: none; }
  .path { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; direction: rtl; text-align: left; }
  .grow { flex: 1; min-width: 0; }
  .warn { color: var(--warn); display: flex; gap: 6px; align-items: flex-start; }

  .profiles { display: flex; flex-direction: column; gap: 10px; }
  .profiles .card-title { margin-bottom: 0; }
  .plist { display: flex; flex-wrap: wrap; gap: 6px; }
  .pchip { display: inline-flex; align-items: center; border: 1px solid var(--border); border-radius: 999px; background: var(--surface-2); overflow: hidden; transition: border-color var(--t), background var(--t); }
  .pchip.on { border-color: transparent; background: var(--accent-soft); }
  .pchip.on .papply { color: var(--accent-strong); }
  .papply, .pdel { border: 0; background: transparent; color: var(--text-2); cursor: pointer; font: inherit; font-size: 12.5px; }
  .papply { padding: 4px 4px 4px 11px; font-weight: 500; }
  .papply:hover { color: var(--text); }
  .pdel { padding: 4px 8px 4px 4px; color: var(--muted); display: grid; place-items: center; }
  .pdel:hover { color: var(--bad); }
  .psave { display: flex; gap: 8px; }
  .ptools { display: flex; flex-wrap: wrap; gap: 6px; }
  .controls { display: flex; flex-direction: column; gap: 18px; }
  .ctrl { display: flex; flex-direction: column; gap: 8px; }
  .ctrl-head { display: flex; justify-content: space-between; align-items: center; gap: 10px; }
  .ctrl-head label, .ctrl-head > span { font-weight: 500; }
  .num { width: 96px; text-align: right; font-variant-numeric: tabular-nums; }
  .num.sm { width: 70px; }
  .presets { display: flex; flex-wrap: wrap; gap: 6px; }
  .ctx-track { position: relative; padding-bottom: 18px; }
  .ctx-track input { position: relative; z-index: 1; }
  /* El centro del pulgar (16 px) va de 8 px a ancho − 8 px. */
  .hmark { position: absolute; top: 3px; left: calc(8px + (100% - 16px) * var(--at) / 100); transform: translateX(-50%); display: flex; flex-direction: column; align-items: center; pointer-events: none; }
  .hmark i { width: 2px; height: 14px; border-radius: 2px; background: var(--hermes-a); box-shadow: 0 0 6px color-mix(in srgb, var(--hermes-a) 70%, transparent); }
  .hmark b { margin-top: 2px; font-size: 11px; font-weight: 600; color: var(--hermes-a); white-space: nowrap; opacity: .8; }
  .hmark.reached b { opacity: 1; }
  .ctx-note { margin: 0; font-size: 12px; color: var(--muted); }
  .preset { cursor: pointer; font: inherit; font-size: 12px; transition: background var(--t), color var(--t), border-color var(--t); }
  .preset:hover { color: var(--text); }
  .preset.on { background: var(--accent-soft); color: var(--accent-strong); border-color: transparent; }
  .inline { display: flex; gap: 8px; align-items: center; }
  .two { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); gap: 12px; }
  .two .input { width: 100%; min-width: 0; }

  .verdict { display: flex; gap: 14px; align-items: flex-start; padding: 14px 18px; border-radius: var(--radius); border: 1px solid; animation: fade-in 200ms ease; }
  .verdict h2 { font-size: 16px; margin-bottom: 2px; }
  .verdict p { color: var(--text-2); }
  .v-icon { margin-top: 1px; }
  .verdict.comfortable { background: var(--ok-soft); border-color: color-mix(in srgb, var(--ok) 35%, transparent); color: var(--ok); }
  .verdict.tight, .verdict.needs_focus { background: var(--warn-soft); border-color: color-mix(in srgb, var(--warn) 35%, transparent); color: var(--warn); }
  .verdict.vram_overflow, .verdict.not_recommended { background: var(--bad-soft); border-color: color-mix(in srgb, var(--bad) 35%, transparent); color: var(--bad); }

  .bars { display: flex; flex-direction: column; gap: 22px; }
  .meta { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
  .note { color: var(--text-2); display: flex; gap: 6px; align-items: flex-start; margin-top: -12px; }
  .note :global(svg), .warn :global(svg) { flex: none; margin-top: 3px; }
  .spacer { flex: 1; }
  .card-title :global(.btn) { margin: -6px -8px -6px 0; }
  .cmd { margin: 0; padding: 12px 14px; background: var(--bg); border: 1px solid var(--border); border-radius: var(--radius-sm); white-space: pre-wrap; overflow-wrap: anywhere; color: var(--text-2); line-height: 1.6; }

  .preflight { margin-top: 16px; padding: 10px 14px; }
  .preflight.warn { border-color: color-mix(in srgb, var(--warn) 40%, var(--border)); }
  .preflight summary { cursor: pointer; display: flex; align-items: center; gap: 8px; font-weight: 500; list-style: none; }
  .preflight.warn summary { color: var(--warn); }
  .preflight summary :global(svg) { flex: none; }
  .preflight[open] summary { margin-bottom: 8px; }
  .preflight p { margin: 4px 0; }
  .procs { width: 100%; max-width: 640px; margin: 6px 0; font-size: 12.5px; }
  .procs .r { text-align: right; font-variant-numeric: tabular-nums; }
  .procs .chip { font-size: 10.5px; }
  .actionbar {
    position: sticky; bottom: 0; margin: 18px -28px -24px; padding: 12px 28px 14px;
    display: flex; align-items: flex-end; gap: 12px; z-index: 5;
    background: color-mix(in srgb, var(--bg) 82%, transparent); backdrop-filter: blur(12px);
    border-top: 1px solid var(--border);
  }
  .server { flex: 1; min-width: 0; }
  .port { width: 110px; }
</style>
