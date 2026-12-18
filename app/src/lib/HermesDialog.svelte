<script lang="ts">
  // «Enviar a Hermes»: prepara la entrada del router de Hermes para un modelo
  // (con su perfil), enseña contexto útil, VRAM, avisos y el diff exacto, y solo
  // escribe al pulsar «Añadir» (con copia y Deshacer).
  import { app } from "./state.svelte";
  import { hermesApi, logUi, verdictText, type HermesChange, type HermesPrepared } from "./api";
  import { bytes, ctxLabel } from "./format";
  import Icon from "./Icon.svelte";
  import DiffView from "./DiffView.svelte";
  import RouterSetup from "./RouterSetup.svelte";

  const t = $derived(app.hermesTarget);
  let ctx = $state<number | null>(null);
  let prep = $state<HermesPrepared | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let force = $state(false);
  let done = $state<HermesChange | null>(null);

  const startCtx = (n: number | undefined | null) => (n && n >= 65536 ? n : 65536);
  // Al abrir con otro modelo, se empieza de cero.
  let openedFor = "";
  $effect(() => {
    const key = t ? `${t.path}|${t.profileId}` : "";
    if (key === openedFor) return;
    openedFor = key;
    prep = null; error = null; done = null; force = false;
    ctx = t ? startCtx(t.params?.n_ctx) : null;
  });

  // ¿Hay router? Si no, primero «Crear/vincular router».
  let hasRouter = $state<boolean | null>(null);
  $effect(() => {
    void app.hermesRev;
    if (!t) return;
    hermesApi.info().then((i) => (hasRouter = !!i.state)).catch(() => (hasRouter = false));
  });

  $effect(() => {
    if (!t || ctx == null || done || !app.hw || !hasRouter) return;
    void app.hermesRev;
    const c = ctx;
    busy = true;
    hermesApi.prepare(t.path, t.params, t.options, t.profileId, c, app.hw, app.gpuIndex)
      .then((p) => { if (ctx === c) { prep = p; error = null; } })
      .catch((e) => { prep = null; error = String(e); logUi("error", `Enviar a Hermes: ${error}`); })
      .finally(() => (busy = false));
  });

  const errors = $derived(prep ? prep.notes.filter((n) => n.severity === "error").length : 0);
  const canAdd = $derived(!!prep && !busy && (errors === 0 || force));
  const usablePct = $derived(prep ? Math.max(0, Math.min(100, (prep.usable_ctx / prep.ctx) * 100)) : 0);

  function close() { app.hermesTarget = null; }
  async function add() {
    if (!prep) return;
    busy = true;
    try { done = await hermesApi.apply(prep.plan); app.hermesRev++; } catch (e) { error = String(e); logUi("error", `Enviar a Hermes: ${error}`); }
    busy = false;
  }
  async function undo() {
    if (!done) return;
    busy = true;
    try { await hermesApi.undo(done.id); app.notice = done.kind === "update" ? `Deshecho: «${done.model_id}» vuelve a su configuración anterior.` : `Deshecho: «${done.model_id}» ya no está en Hermes.`; app.hermesRev++; close(); }
    catch (e) { error = String(e); }
    busy = false;
  }
  const sevIcon = { error: "alert", warning: "alert", info: "info" } as const;
</script>

{#if t}
  <div class="h-back" role="presentation" onclick={close}></div>
  <div class="h-dlg" role="dialog" aria-modal="true" aria-labelledby="h-title">
    <header>
      <h2 id="h-title">Enviar a Hermes</h2>
      <button class="btn icon sm ghost" onclick={close} aria-label="Cerrar"><Icon name="x" size={14} /></button>
    </header>
    <p class="muted small">
      <strong class="name">{t.name}</strong>{#if t.profileName} · perfil «{t.profileName}»{/if}.
      Se añade al router de Hermes y a su selector de modelos con la configuración verificada por la malla.
    </p>

    {#if hasRouter === false}
      <p class="small">Aún no hay router de Hermes en este PC, así que no hay dónde exportar el modelo.</p>
      <RouterSetup />
    {:else if hasRouter === null}
      <p class="muted small">Leyendo…</p>
    {:else if done}
      <div class="ok-box">
        <p><Icon name="ok" size={15} /> {done.kind === "update" ? "Actualizado" : "Añadido como"} <code>{done.model_id}</code>.{#if done.kind === "update"} El router usará la nueva configuración la próxima vez que cargue el modelo.{/if}</p>
        <p class="small muted">
          El router de LLMCC lo publica en <code>/v1/models</code> al momento (el <code>ia-router.py</code> original, la próxima vez que arranque o cambie de modelo), y Hermes lee
          su <code>config.yaml</code> al abrirse: ciérralo y vuelve a abrirlo si estaba abierto.
          Copias guardadas junto a los originales (<code>*.bak-llmcc-{done.at}</code>).
        </p>
      </div>
      <div class="actions">
        <button class="btn primary" onclick={close}>Hecho</button>
        <button class="btn" onclick={undo} disabled={busy}><Icon name="refresh" size={14} /> Deshacer</button>
      </div>
    {:else}
      <div class="ctxrow" role="radiogroup" aria-label="Contexto">
        <span class="small muted">Contexto</span>
        <div class="seg">
          {#each [65536, 98304, 131072] as c}
            <button role="radio" aria-checked={ctx === c} class:on={ctx === c} onclick={() => (ctx = c)}>{ctxLabel(c)}</button>
          {/each}
          {#if t.params?.n_ctx && ![65536, 98304, 131072].includes(t.params.n_ctx)}
            <button role="radio" aria-checked={ctx === t.params.n_ctx} class:on={ctx === t.params.n_ctx}
              onclick={() => (ctx = t.params!.n_ctx)}>{ctxLabel(t.params.n_ctx)} (perfil)</button>
          {/if}
        </div>
      </div>

      {#if error}<p class="bad small"><Icon name="alert" size={14} /> {error}</p>{/if}
      {#if !prep && busy}<p class="muted small">Preparando…</p>{/if}

      {#if prep}
        <div class="facts">
          <div>
            <span class="small muted">Nombre en Hermes</span>
            <code class="big">{prep.entry.id}</code>
          </div>
          <div>
            <span class="small muted">Contexto útil</span>
            <div class="bar" title="{prep.overhead} tokens de prompt de sistema y tools de Hermes en cada sesión">
              <span class="used" style="width: {100 - usablePct}%"></span>
            </div>
            <span class="small">{ctxLabel(prep.ctx)} − {(prep.overhead / 1000).toFixed(1)}K de Hermes = <strong>{(prep.usable_ctx / 1000).toFixed(1)}K</strong> para la conversación</span>
          </div>
          <div>
            <span class="small muted">VRAM con lo que lanza el router</span>
            <span><span class="chip {prep.fits ? 'ok' : 'bad'}">{verdictText[prep.assessment.verdict]}</span> {bytes(prep.estimate.total.vram)}</span>
          </div>
        </div>
        <p class="small mono args" title="Argumentos del perfil del router (el router añade después los suyos comunes)">{prep.entry.args.join(" ")}</p>

        {#if prep.notes.length}
          <ul class="notes">
            {#each prep.notes as n}<li class={n.severity}><Icon name={sevIcon[n.severity]} size={14} /> <span>{n.text}</span></li>{/each}
          </ul>
        {/if}
        {#if prep.suggestions.length}
          <div class="sugg small">
            <strong>Para que quepa:</strong>
            <ul>{#each prep.suggestions as s}<li>{s}</li>{/each}</ul>
          </div>
        {/if}

        <details open>
          <summary class="small">Cambios exactos (se valida el resultado antes de escribir)</summary>
          <DiffView text={prep.plan.router_diff} />
          {#if prep.plan.yaml_diff}<DiffView text={prep.plan.yaml_diff} />{/if}
        </details>

        <div class="actions">
          <button class="btn hermes" onclick={add} disabled={!canAdd}>{busy ? "…" : prep?.plan.kind === "update" ? "Actualizar en Hermes" : "Añadir a Hermes"}</button>
          <button class="btn ghost" onclick={close}>Cancelar</button>
          {#if errors}
            <label class="switch small"><input type="checkbox" bind:checked={force} /> Añadir igualmente</label>
          {/if}
        </div>
      {/if}
    {/if}
  </div>
{/if}

<style>
  .h-back { position: fixed; inset: 0; z-index: 60; background: #0007; animation: fade-in 120ms ease; }
  .h-dlg {
    position: fixed; z-index: 61; left: 50%; top: 50%; transform: translate(-50%, -50%);
    width: min(760px, calc(100vw - 40px)); max-height: calc(100vh - 40px); overflow: auto;
    padding: 18px 22px; border-radius: 14px; background: var(--surface); border: 1px solid var(--border); box-shadow: var(--shadow);
    display: flex; flex-direction: column; gap: 12px; animation: fade-in 150ms ease;
  }
  header { display: flex; align-items: center; justify-content: space-between; }
  h2 { display: flex; align-items: center; gap: 8px; font-size: 16px; margin: 0; }
  .name { color: var(--text); }
  .ctxrow { display: flex; align-items: center; gap: 10px; }
  .facts { display: grid; grid-template-columns: auto 1fr auto; gap: 18px; align-items: start; }
  .facts > div { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .big { font-size: 13.5px; font-weight: 600; }
  .bar { height: 8px; border-radius: 4px; background: var(--ok-soft); overflow: hidden; }
  .bar .used { display: block; height: 100%; background: var(--warn); border-right: 2px solid var(--surface); }
  .args { margin: 0; color: var(--muted); word-break: break-all; }
  .notes { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 5px; font-size: 12.5px; }
  .notes li { display: flex; gap: 7px; align-items: flex-start; }
  .notes li :global(svg) { flex: none; margin-top: 2px; }
  .notes .error :global(svg) { color: var(--bad); }
  .notes .warning :global(svg) { color: var(--warn); }
  .notes .info :global(svg) { color: var(--muted); }
  .sugg ul { margin: 4px 0 0; padding-left: 18px; }
  details summary { cursor: pointer; color: var(--muted); margin-bottom: 6px; }
  .actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .ok-box { padding: 12px 14px; border-radius: 10px; background: var(--ok-soft); display: flex; flex-direction: column; gap: 6px; }
  .ok-box p { margin: 0; display: flex; gap: 6px; align-items: center; flex-wrap: wrap; }
  .bad { color: var(--bad); }
  @media (max-width: 720px) { .facts { grid-template-columns: 1fr; } }
</style>
