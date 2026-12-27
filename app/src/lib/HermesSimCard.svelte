<script lang="ts">
  import { locale } from "../i18n";
  // Bloque Hermes del Simulador: lo que ocupa una sesión de Hermes (prompt de
  // sistema, skills, memorias y tools) frente al contexto, si el motor del
  // router carga el modelo, sus entradas en Hermes, el router y sus modelos.
  import { app } from "./state.svelte";
  import { hermesApi, type HermesSim } from "./api";
  import { bytes, ctxLabel } from "./format";
  import Icon from "./Icon.svelte";
  import HermesPanel from "./HermesPanel.svelte";

  let info = $state<HermesSim | null>(null);
  /** Hermes instalado (config.yaml) aunque no se encuentre su router. */
  let hermesFound = $state(false);
  $effect(() => { void app.hermesRev; hermesApi.info().then((i) => (hermesFound = !!i.hermes_config || !!i.state)).catch(() => {}); });
  let forKey = "";
  let showAll = $state(false);

  $effect(() => {
    const path = app.modelPath;
    const key = `${path}|${app.hermesRev}`;
    if (key === forKey) return;
    forKey = key;
    hermesApi.sim(path || null).then((r) => { if (forKey === key) info = r; }).catch(() => (info = null));
  });

  const overhead = $derived(info?.session?.total_tokens ?? info?.overhead.tokens ?? 0);
  const useful = $derived(app.ctx - overhead);
  const pct = $derived(Math.min(100, (overhead / Math.max(1, app.ctx)) * 100));
  const parts = $derived(info?.session?.parts ?? []);
  const sysTokens = $derived(parts.filter((p) => p.kind === "system").reduce((a, p) => a + p.tokens, 0));
  const toolTokens = $derived(parts.filter((p) => p.kind === "tools").reduce((a, p) => a + p.tokens, 0));
  const maxPart = $derived(Math.max(1, ...parts.map((p) => p.tokens)));
  const shown = $derived(showAll ? parts : parts.filter((p) => p.kind === "system").concat(parts.filter((p) => p.kind === "tools").slice(0, 5)));
  const engineName = $derived(info?.engine ? info.engine.replace(/[\\/]llama-server(\.exe)?$/i, "").split(/[\\/]/).pop() : null);
  const bad = $derived(!!info?.engine_explained || info?.entries.some((e) => e.last_error));
  const k = (n: number) => (n / 1000).toFixed(1) + "K";
  const day = (iso: string) => (iso ? new Date(iso).toLocaleDateString(locale) : "");
</script>

{#snippet breakdown()}
  {#if info?.session}
    <div class="parts">
      <div class="small sub">
        Primer turno: prompt de sistema <strong>{k(sysTokens)}</strong> + {info.session.tools} tools <strong>{k(toolTokens)}</strong>
        <span class="muted">· {info.overhead.source === "measured" ? "medido en los registros del router" : "valor por defecto"}, repartido por tamaño según la última petición que guardó Hermes ({day(info.session.at)})</span>
      </div>
      {#each shown as p (p.name)}
        <div class="part">
          <span class="name small" title="{p.chars.toLocaleString(locale)} caracteres">{p.name}</span>
          <div class="bar"><div class={p.kind} style="width:{(p.tokens / maxPart) * 100}%"></div></div>
          <span class="tok small mono">{k(p.tokens)}</span>
        </div>
      {/each}
      {#if parts.length > shown.length || showAll}
        <button class="btn sm ghost more" onclick={() => (showAll = !showAll)}>{showAll ? "Ver menos" : `Ver las ${parts.filter((p) => p.kind === "tools").length} herramientas`}</button>
      {/if}
    </div>
  {:else if info}
    <p class="small muted">Primer turno de Hermes: {k(info.overhead.tokens)} ({info.overhead.source === "measured" ? "medido en los registros del router" : "valor por defecto"}). Para desglosarlo hace falta una petición guardada por Hermes (sessions/request_dump_*.json).</p>
  {/if}
{/snippet}

{#if !info && hermesFound}
  <section class="card hermes-card" id="hermes">
    <div class="head">
      <span class="hermes-mark"><Icon name="send" size={15} /></span>
      <div class="grow"><div class="title">Hermes</div></div>
    </div>
    <HermesPanel />
  </section>
{:else if info}
  <section class="card hermes-card" id="hermes">
    <div class="head">
      <span class="hermes-mark"><Icon name="send" size={15} /></span>
      <div class="grow">
        <div class="title">Hermes con este modelo</div>
        <div class="small muted">Lo que deja una sesión de Hermes, si el router lo arranca y cómo se añade a su selector.</div>
      </div>
      {#if app.model}
        <button class="btn hermes" onclick={() => app.sendSimToHermes()} title="Añadir este modelo, con esta configuración, al router y al selector de Hermes (con copia, diff y deshacer)">
          Enviar a Hermes
        </button>
      {/if}
    </div>

    <div class="stats">
        <div class="stat">
          <span class="small muted">Para la conversación</span>
          <strong class:bad={useful < 16384}>{k(Math.max(0, useful))}</strong>
          <span class="small muted">de {ctxLabel(app.ctx)} ({k(overhead)} de Hermes)</span>
        </div>
        <div class="stat">
          <span class="small muted">Motor del router</span>
          {#if info.engine_explained}<strong class="bad"><Icon name="x" size={14} /> No lo carga</strong>
          {:else if engineName && app.modelPath}<strong class="ok"><Icon name="check" size={14} /> Lo carga</strong>
          {:else}<strong>—</strong>{/if}
          <span class="small muted">{engineName ?? "sin router"}</span>
        </div>
        <div class="stat">
          <span class="small muted">En el selector de Hermes</span>
          {#if info.entries.length}
            <strong class:bad={info.entries.some((e) => e.last_error)}>{info.entries.length} {info.entries.length === 1 ? "entrada" : "entradas"}</strong>
            <span class="small muted mono ell">{info.entries.map((e) => e.id).join(", ")}</span>
          {:else}
            <strong>Todavía no</strong><span class="small muted">pulsa «Enviar a Hermes»</span>
          {/if}
        </div>
      </div>
      <div class="ctxbar" title="{k(overhead)} de Hermes · {k(Math.max(0, useful))} para la conversación"><div class="used" style="width:{pct}%"></div></div>
      {#if app.ctx < 65536}
        <p class="small warn"><Icon name="alert" size={13} /> Hermes pide al menos 64K de contexto; con {ctxLabel(app.ctx)} quedan {k(Math.max(0, useful))} para hablar.</p>
      {/if}

    {#if bad || info.loaded?.spill}
      <div class="router small">
        {#if info.engine_explained}<p class="bad"><Icon name="x" size={13} /> {info.engine_explained}</p>{/if}
        {#each info.entries.filter((e) => e.last_error) as e (e.id)}
          <p class="bad"><Icon name="alert" size={13} /> <code>{e.id}</code> no arranca en el router: <span class="mono">{e.last_error}</span></p>
        {/each}
        {#if info.loaded?.spill}<p class="bad"><Icon name="alert" size={13} /> El router tiene <code>{info.loaded.profile}</code> desbordando {bytes(info.loaded.shared)} a memoria compartida: va lento.</p>{/if}
      </div>
    {/if}

      <details>
        <summary class="small">Qué ocupa una sesión de Hermes ({k(overhead)}) y estado del router</summary>
        <p class="small muted note">Es contexto, no VRAM aparte: la caché KV{#if app.sim}&nbsp;({bytes(app.sim.estimate.kv_cache.vram + app.sim.estimate.kv_cache.ram)}){/if} se reserva entera al arrancar, para todo el contexto, la llene Hermes o la conversación.</p>
        {@render breakdown()}
        {#if info.loaded}
          <p class="small muted note"><Icon name="pc" size={13} /> Ahora en el router: <code>{info.loaded.profile}</code> · {bytes(info.loaded.dedicated)} de VRAM. Mientras esté cargado, esa VRAM no está libre para LLMCC.</p>
        {/if}
      </details>

    <HermesPanel />
  </section>
{/if}

<style>
  .hermes-card { display: flex; flex-direction: column; gap: 10px; }
  .head { display: flex; align-items: center; gap: 10px 12px; flex-wrap: wrap; }
  .head .grow { flex: 1 1 220px; min-width: 0; }
  .title { font-weight: 600; font-size: 15px; }
  .stats { display: grid; grid-template-columns: repeat(auto-fit, minmax(130px, 1fr)); gap: 8px; }
  .stat { display: flex; flex-direction: column; gap: 1px; padding: 8px 10px; border-radius: var(--radius-sm); background: var(--surface-2); border: 1px solid var(--border); min-width: 0; }
  .stat strong { font-size: 16px; display: flex; align-items: center; gap: 4px; }
  .ell { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .ctxbar { height: 8px; border-radius: 4px; background: color-mix(in srgb, var(--hermes-b) 30%, transparent); overflow: hidden; }
  .ctxbar .used { height: 100%; background: var(--hermes-a); }
  details summary { cursor: pointer; color: var(--text-2); }
  details[open] { display: flex; flex-direction: column; gap: 8px; }
  .note { margin: 6px 0 0; }
  .parts { display: flex; flex-direction: column; gap: 3px; }
  .sub { margin-bottom: 2px; }
  .part { display: grid; grid-template-columns: minmax(0, 1.5fr) minmax(60px, 1fr) 44px; align-items: center; gap: 8px; }
  .part .name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .part .bar { height: 8px; border-radius: 4px; background: var(--bg); overflow: hidden; }
  .part .bar div { height: 100%; border-radius: 4px; }
  .part .bar .system { background: var(--hermes-a); }
  .part .bar .tools { background: var(--hermes-b); }
  .tok { text-align: right; }
  .more { align-self: flex-start; }
  .router p { margin: 3px 0; }
  .router :global(svg), .note :global(svg) { vertical-align: -2px; margin-right: 4px; }
  .bad { color: var(--bad); }
  .ok { color: var(--ok); }
  .warn { color: var(--warn); margin: 0; }
  p { margin: 0; }
</style>
