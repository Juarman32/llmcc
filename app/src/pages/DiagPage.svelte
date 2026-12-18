<script lang="ts">
  // Diagnóstico: por qué falló (o fue mal) la última carga, comprobaciones del
  // equipo con un clic y un informe para copiar sin rutas privadas.
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { app } from "../lib/state.svelte";
  import { api, type DiagCheck, type DiagFinding, type LoadDiagnosis, type LoadCheck } from "../lib/api";
  import { ago, bytes } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import LogViewer from "../lib/LogViewer.svelte";

  let last = $state<LoadDiagnosis | null>(null);
  let checks = $state<DiagCheck[] | null>(null);
  let checking = $state(false);
  let logFindings = $state<DiagFinding[] | null>(null);
  let logName = $state("");
  let copied = $state(false);
  let showLog = $state(false);
  let loadCheck = $state<LoadCheck | null>(null);

  onMount(async () => {
    try { last = await api.diagnoseLast(); } catch (e) { app.fail(e); }
    loadCheck = await api.rulesLastLoad().catch(() => null);
    runChecks();
  });

  async function runChecks() {
    checking = true;
    try { checks = await api.diagnoseChecks(app.serverPath || null, app.modelPath || null, app.port); } catch (e) { app.fail(e); }
    checking = false;
  }

  async function explainLog() {
    const p = await open({ multiple: false, filters: [{ name: "Registro", extensions: ["log", "txt"] }] });
    if (typeof p !== "string") return;
    try {
      logFindings = await api.diagnoseLog(p);
      logName = p.split(/[\\/]/).pop() ?? "";
    } catch (e) { app.fail(e); }
  }

  async function copyReport() {
    try {
      const text = await api.diagnoseReport(checks ?? [], logFindings ?? null);
      await navigator.clipboard.writeText(text);
      copied = true;
      setTimeout(() => (copied = false), 2500);
    } catch (e) { app.fail(e); }
  }

  const sevText = { error: "Error", warning: "Aviso", info: "Info" } as const;
  const stIcon = { ok: "ok", warn: "alert", fail: "x", skip: "info" } as const;
</script>

<header class="page-head">
  <div>
    <h1>Diagnóstico</h1>
    <p class="muted">Qué falló al cargar un modelo y cómo arreglarlo, y comprobaciones del equipo con un clic.</p>
  </div>
  <button class="btn" onclick={copyReport} disabled={checking}>
    <Icon name={copied ? "check" : "copy"} size={14} /> {copied ? "Copiado" : "Copiar informe"}
  </button>
</header>

{#snippet finding(f: DiagFinding)}
  <article class="finding {f.severity}">
    <header>
      <span class="chip {f.severity === 'error' ? 'bad' : f.severity === 'warning' ? 'warn' : ''}">{sevText[f.severity]}</span>
      <h3>{f.title}</h3>
    </header>
    <p>{f.explanation}</p>
    {#if f.fixes.length}
      <ol class="fixes">{#each f.fixes as x}<li>{x}</li>{/each}</ol>
    {/if}
    {#if f.evidence}<code class="evidence">{f.evidence}</code>{/if}
  </article>
{/snippet}

<div class="layout">
  <section class="card">
    <div class="card-title"><Icon name="engine" /> Última carga
      {#if last}<span class="muted small">· {last.model} · {ago(last.at)}</span>{/if}
    </div>
    {#if !last}
      <p class="muted small">No hay ninguna carga con problemas en esta sesión. Si un modelo falla al arrancar o va mal (memoria compartida, carga lenta…), aquí verás qué pasó y qué hacer.</p>
    {:else}
      {#if last.failed}<p class="small bad-text">{last.message ?? "La carga falló."}</p>{/if}
      {#if !last.findings.length}
        <p class="small muted">No se reconoce el fallo. Revisa las últimas líneas del registro.</p>
      {/if}
      {#each last.findings as f}{@render finding(f)}{/each}
      {#if last.log_tail.length}
        <button class="btn ghost sm" onclick={() => (showLog = !showLog)}><Icon name="terminal" size={14} /> {showLog ? "Ocultar" : "Ver"} registro ({last.log_tail.length} líneas)</button>
        {#if showLog}<pre class="log">{last.log_tail.join("\n")}</pre>{/if}
      {/if}
    {/if}

    <div class="sep"></div>
    <div class="card-title"><Icon name="check" /> Verificación tras la carga
      {#if loadCheck}<span class="muted small">· {loadCheck.model.split(/[\\/]/).pop()} · {ago(loadCheck.at)}</span>{/if}
    </div>
    {#if !loadCheck}
      <p class="muted small">Cuando un modelo termina de cargar, LLMCC lee el registro de llama-server y comprueba que las capas en GPU, el contexto, la caché y los slots son los que se pidieron.</p>
    {:else}
      <div class="chips">
        {#if loadCheck.facts.offloaded}<span class="chip">{loadCheck.facts.offloaded[0]}/{loadCheck.facts.offloaded[1]} capas en GPU</span>{/if}
        {#if loadCheck.facts.ctx}<span class="chip">ctx {loadCheck.facts.ctx}</span>{/if}
        {#if loadCheck.facts.slots}<span class="chip">{loadCheck.facts.slots} slot(s)</span>{/if}
        {#if loadCheck.facts.cache_k}<span class="chip">caché {loadCheck.facts.cache_k}</span>{/if}
        {#if loadCheck.facts.gpu_buffers}<span class="chip">búferes GPU {bytes(loadCheck.facts.gpu_buffers)}</span>{/if}
        <span class="chip {loadCheck.findings.some((f) => f.severity !== 'info') ? 'warn' : 'ok'}">{loadCheck.findings.some((f) => f.severity !== "info") ? "No coincide" : "Coincide con lo pedido"}</span>
      </div>
      {#each loadCheck.findings as f}
        <p class="small"><strong>{f.title}</strong>: {f.detail}</p>
      {/each}
    {/if}

    <div class="sep"></div>
    <div class="card-title"><Icon name="file" /> Explicar un registro <span class="muted small">· de llama-server, guardado en un archivo</span></div>
    <button class="btn sm" onclick={explainLog}><Icon name="folder" size={14} /> Abrir registro…</button>
    {#if logFindings}
      <p class="small muted">{logName}: {logFindings.length ? `${logFindings.length} problema(s)` : "ningún fallo conocido"}</p>
      {#each logFindings as f}{@render finding(f)}{/each}
    {/if}
  </section>

  <aside class="card checks">
    <div class="card-title"><Icon name="check" /> Comprobaciones
      <button class="btn sm right" onclick={runChecks} disabled={checking}><Icon name="refresh" size={13} /> {checking ? "Comprobando…" : "Comprobar"}</button>
    </div>
    {#if !checks}
      <p class="muted small">{checking ? "Comprobando motor, drivers, disco y VRAM…" : "—"}</p>
    {:else}
      <ul>
        {#each checks as c (c.id)}
          <li class={c.status}>
            <span class="st"><Icon name={stIcon[c.status]} size={16} /></span>
            <div>
              <strong>{c.label}</strong>
              <p class="small">{c.detail}</p>
              {#if c.fix}<p class="small fix">{c.fix}</p>{/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}
    <p class="small muted">El informe copiado no incluye rutas completas, tu nombre de usuario ni tokens.</p>
  </aside>
</div>

<LogViewer />

<style>
  .layout { display: grid; grid-template-columns: minmax(0, 1fr) 360px; gap: 14px; align-items: start; }
  @media (max-width: 1100px) { .layout { grid-template-columns: 1fr; } }
  .card { display: flex; flex-direction: column; gap: 10px; }
  .right { margin-left: auto; }
  .sep { height: 1px; background: var(--border); margin: 6px 0; }
  .finding { border: 1px solid var(--border); border-left-width: 3px; border-radius: 10px; padding: 10px 12px; display: flex; flex-direction: column; gap: 6px; }
  .finding.error { border-left-color: var(--bad); }
  .finding.warning { border-left-color: var(--warn); }
  .finding header { display: flex; align-items: center; gap: 8px; }
  .finding h3 { font-size: 14px; }
  .finding p { font-size: 13px; }
  .fixes { margin: 0; padding-left: 20px; font-size: 13px; display: flex; flex-direction: column; gap: 3px; }
  .evidence { display: block; font-family: var(--mono, ui-monospace, monospace); font-size: 11.5px; color: var(--muted); background: var(--surface-2); padding: 6px 8px; border-radius: 7px; overflow-wrap: anywhere; }
  .log { max-height: 280px; overflow: auto; font-size: 11.5px; background: var(--surface-2); padding: 8px; border-radius: 8px; white-space: pre-wrap; overflow-wrap: anywhere; }
  .bad-text { color: var(--bad); }
  .checks ul { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 10px; }
  .checks li { display: flex; gap: 10px; align-items: flex-start; }
  .checks li p { overflow-wrap: anywhere; }
  .st { flex: none; margin-top: 1px; }
  .ok .st { color: var(--ok); }
  .warn .st { color: var(--warn); }
  .fail .st { color: var(--bad); }
  .skip .st { color: var(--muted); }
  .fix { color: var(--warn); }
</style>
