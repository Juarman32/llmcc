<script lang="ts">
  import { isWindowsDesktop } from "../lib/platform";
  import { tick } from "svelte";
  import { app, dotClass, stateLabel } from "../lib/state.svelte";
  import { api } from "../lib/api";
  import { bytes, diffPct } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import CopyButton from "../lib/CopyButton.svelte";
  import EngineVersions from "../lib/EngineVersions.svelte";
  import EngineLive from "../lib/EngineLive.svelte";
  import Calibration from "../lib/Calibration.svelte";

  const e = $derived(app.engine);
  const est = $derived(app.launchedSim?.estimate ?? null);
  const meas = $derived(app.measured);
  const hasBuffers = $derived(e != null && Object.keys(e.measured.by_buffer).length > 0);

  let filter = $state("");
  const shown = $derived(
    filter.trim() ? app.logs.filter((l) => l.toLowerCase().includes(filter.trim().toLowerCase())) : app.logs,
  );

  // Log pegado al final salvo que el usuario haya subido a leer.
  let box = $state<HTMLPreElement | null>(null);
  let stick = true;
  $effect(() => {
    shown;
    tick().then(() => { if (box && stick) box.scrollTop = box.scrollHeight; });
  });
  function onScroll() {
    if (box) stick = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  }

  type Tile = { title: string; hint: string; ram?: number | null; vram: number | null; ref?: number | null; refLabel?: string };
  const tiles = $derived.by<Tile[]>(() => {
    if (!est) return [];
    const noOverhead = { ram: est.total.ram - est.overhead.ram, vram: est.total.vram - est.overhead.vram };
    const t: Tile[] = [
      { title: "Estimado", hint: "Pesos, KV cache y cómputo, sin la sobrecarga del driver", ram: noOverhead.ram, vram: noOverhead.vram },
    ];
    if (hasBuffers && meas) {
      t.push({ title: "Medido", hint: "Buffers que anota llama.cpp en su log", ram: meas.ram, vram: meas.vram, ref: noOverhead.vram, refLabel: "frente al estimado" });
    }
    if (app.procVram != null) {
      t.push({ title: "VRAM real del proceso", hint: isWindowsDesktop() ? "Lo que Windows asigna a llama-server, con el contexto del driver" : "Lo que el driver asigna a llama-server", vram: app.procVram, ref: est.total.vram, refLabel: `frente a ${bytes(est.total.vram)} estimados en total` });
    }
    return t;
  });

  // Desviación de la VRAM real frente a la estimada, con el modelo ya cargado.
  const deviation = $derived(
    e?.state.state === "ready" && app.procVram != null && est && est.total.vram > 0
      ? (app.procVram - est.total.vram) / est.total.vram : null,
  );
</script>

<header class="page-head">
  <div>
    <h1>Motor</h1>
    <p class="muted">El llama-server que lanza LLMCC: estado, memoria real, registro y versiones instaladas.</p>
  </div>
</header>

{#if !e}
  <section class="empty card">
    <span class="empty-icon"><Icon name="engine" size={26} /></span>
    <h2>No hay ningún modelo en marcha</h2>
    <p class="muted">Elige un modelo en el Simulador, revisa la memoria y pulsa «Iniciar modelo».</p>
    <button class="btn primary" onclick={() => (app.page = "sim")}><Icon name="sim" /> Ir al Simulador</button>
  </section>
{:else}
  <section class="card status">
    <span class="dot big {dotClass(e.state)}"></span>
    <div class="grow">
      <h2>{stateLabel(e.state)}</h2>
      <p class="muted small">
        {app.launchedModel ?? "Modelo"} ·
        <a href={e.base_url} onclick={(ev) => { ev.preventDefault(); api.openChat(e.base_url); }}>{e.base_url}</a>
        · PID {e.pid ?? "?"}
        {#if e.measured.offloaded_layers} · {e.measured.offloaded_layers[0]}/{e.measured.offloaded_layers[1]} capas en GPU{/if}
      </p>
    </div>
    {#if e.state.state === "ready"}
      <button class="btn primary" onclick={() => api.openChat(e.base_url)}><Icon name="chat" /> Abrir chat</button>
    {/if}
    {#if app.running}
      <button class="btn danger" disabled={app.busy} onclick={() => app.stop()}><Icon name="stop" size={14} /> Detener</button>
    {:else}
{#if dotClass(e.state) === "crashed"}<button class="btn" onclick={() => (app.page = "diag")}><Icon name="alert" size={14} /> Ver diagnóstico</button>{/if}
            <button class="btn" onclick={() => (app.page = "sim")}><Icon name="play" size={14} /> Volver a lanzar…</button>
    {/if}
  </section>

  {#if tiles.length}
    <section class="grid tiles">
      {#each tiles as t}
        <article class="card tile">
          <p class="eyebrow">{t.title}</p>
          <p class="figure">{bytes(t.vram)} <span class="unit">VRAM</span></p>
          {#if t.ram != null}<p class="muted small">{bytes(t.ram)} de RAM</p>{/if}
          {#if t.ref != null}
            {@const d = diffPct(t.vram, t.ref)}
            {#if d}<p class="delta small"><span class="chip">{d}</span> {t.refLabel}</p>{/if}
          {/if}
          <p class="hint small">{t.hint}</p>
        </article>
      {/each}
    </section>
  {/if}

  {#if deviation != null && Math.abs(deviation) > 0.1}
    <section class="card devwarn" role="status">
      <Icon name="alert" />
      <p>
        <strong>La VRAM real se desvía un {diffPct(app.procVram, est?.total.vram)} de lo estimado.</strong>
        Queda registrado en esta ejecución y cuenta para la precisión del estimador (abajo). Con el ajuste automático
        activado, las próximas estimaciones usarán lo medido.
      </p>
    </section>
  {/if}

  <EngineLive />

  <section class="card">
    <div class="card-title"><Icon name="terminal" /> Comando <span class="spacer"></span><CopyButton text={e.command_line} /></div>
    <pre class="cmd">{e.command_line}</pre>
  </section>

  <section class="card logcard">
    <div class="card-title">
      <Icon name="file" /> Registro <span class="muted small">· últimas {app.logs.length} líneas</span>
      <span class="spacer"></span>
      <label class="search">
        <Icon name="search" size={14} />
        <input placeholder="Filtrar" bind:value={filter} aria-label="Filtrar el registro" />
      </label>
      <CopyButton text={shown.join("\n")} />
    </div>
    <pre class="logs" bind:this={box} onscroll={onScroll}>{shown.join("\n")}</pre>
  </section>
{/if}

<div class="versions-wrap"><Calibration /></div>
<div class="versions-wrap"><EngineVersions /></div>


<style>
  .versions-wrap { margin-top: 16px; }
  .devwarn { display: flex; gap: 10px; align-items: flex-start; margin-top: 14px; color: var(--warn);
    border-color: color-mix(in srgb, var(--warn) 40%, var(--border)); background: var(--warn-soft); }
  .devwarn p { color: var(--text); font-size: 13px; }
  .devwarn :global(svg) { flex: none; margin-top: 2px; }
  .empty { display: flex; flex-direction: column; align-items: center; text-align: center; gap: 8px; padding: 48px 20px; }
  .empty-icon { width: 54px; height: 54px; border-radius: 14px; display: grid; place-items: center; background: var(--accent-soft); color: var(--accent-strong); margin-bottom: 6px; }
  .empty .btn { margin-top: 10px; }

  .status { display: flex; align-items: center; gap: 14px; }
  .dot.big { width: 12px; height: 12px; }
  .grow { flex: 1; min-width: 0; }
  .status h2 { font-size: 17px; }
  a { color: var(--accent-strong); text-decoration: none; }
  a:hover { text-decoration: underline; }

  .tiles { grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); margin-top: 14px; }
  .tile { display: flex; flex-direction: column; gap: 4px; }
  .eyebrow { font-size: 11.5px; text-transform: uppercase; letter-spacing: .07em; color: var(--muted); font-weight: 600; }
  .figure { font-size: 26px; font-weight: 650; font-variant-numeric: tabular-nums; letter-spacing: -0.01em; }
  .unit { font-size: 13px; color: var(--muted); font-weight: 500; }
  .delta { display: flex; align-items: center; gap: 6px; color: var(--text-2); }
  .hint { color: var(--muted); margin-top: auto; padding-top: 8px; }

  section + section { margin-top: 14px; }
  .spacer { flex: 1; }
  .card-title :global(.btn) { margin: -6px -8px -6px 0; }
  .cmd { margin: 0; padding: 12px 14px; background: var(--bg); border: 1px solid var(--border); border-radius: var(--radius-sm); white-space: pre-wrap; overflow-wrap: anywhere; color: var(--text-2); line-height: 1.6; }

  .search { display: inline-flex; align-items: center; gap: 6px; height: 28px; padding: 0 8px; border-radius: 7px; border: 1px solid var(--border-strong); background: var(--surface-2); color: var(--muted); font-weight: 400; }
  .search:focus-within { border-color: var(--accent); }
  .search input { border: 0; outline: none; background: none; width: 140px; font-size: 12.5px; color: var(--text); }
  .logs {
    margin: 0; height: clamp(220px, calc(100vh - 560px), 640px); overflow: auto; padding: 12px 14px;
    background: var(--bg); border: 1px solid var(--border); border-radius: var(--radius-sm);
    font-size: 12px; line-height: 1.55; color: var(--text-2); white-space: pre-wrap; word-break: break-all;
  }
</style>
