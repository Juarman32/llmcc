<script lang="ts">
  import { isWindowsDesktop } from "./platform";
  // Router y modelos en Hermes (dentro del bloque Hermes del Simulador): router,
  // carpeta, modelos que publica (los de LLMCC se pueden quitar) y cambios
  // hechos (con Deshacer).
  import { open } from "@tauri-apps/plugin-dialog";
  import { app } from "./state.svelte";
  import { hermesApi, type HermesInfo, type HermesPlan, type RouterStatus } from "./api";
  import { ago, ctxLabel } from "./format";
  import Icon from "./Icon.svelte";
  import DiffView from "./DiffView.svelte";
  import RouterSetup from "./RouterSetup.svelte";
  import HermesRemote from "./HermesRemote.svelte";
  import { IS_WEB } from "./edition";

  let info = $state<HermesInfo | null>(null);
  let removing = $state<HermesPlan | null>(null);
  let busy = $state(false);

  async function load() {
    try { info = await hermesApi.info(); } catch (e) { app.fail(e); }
    // Primera vez sin router: buscarlo una vez por todos los discos, sin avisar.
    if (info && !info.state && !scanning && !localStorage.getItem("hermesScanDone")) void scanRouter(true);
  }
  $effect(() => { void app.hermesRev; load(); });

  const st = $derived(info?.state ?? null);
  const fileName = (p: string) => p.split(/[\\/]/).pop() ?? p;
  const managed = $derived(st?.models.filter((m) => m.managed) ?? []);
  const engineName = $derived(st?.engine ? fileName(st.engine.replace(/[\\/]llama-server(\.exe)?$/i, "")) : "?");
  const others = $derived(st?.models.filter((m) => !m.managed) ?? []);

  async function askRemove(id: string) {
    try { removing = await hermesApi.planRemove(id); } catch (e) { app.fail(e); }
  }
  async function confirmRemove() {
    if (!removing) return;
    busy = true;
    try { await hermesApi.apply(removing); app.notice = `«${removing.id}» quitado de Hermes.`; removing = null; app.hermesRev++; }
    catch (e) { app.fail(e); }
    busy = false;
  }
  async function pickDir() {
    const d = await open({ directory: true, multiple: false, title: "Carpeta del router de Hermes (con perfiles-ia.json)" });
    if (typeof d !== "string") return;
    try { await hermesApi.setRouterDir(d); app.hermesRev++; app.notice = "Router de Hermes encontrado."; } catch (e) { app.fail(e); }
  }
  let scanning = $state(false);
  let scanned = $state<string[] | null>(null);
  async function scanRouter(quiet = false) {
    scanning = true;
    try {
      scanned = await hermesApi.scanRouter();
      localStorage.setItem("hermesScanDone", "1");
      app.hermesRev++;
      if (!quiet) app.notice = scanned.length ? `Router de Hermes encontrado en ${scanned[0]}.` : "No hay ningún router de Hermes en este PC.";
    } catch (e) { if (!quiet) app.fail(e); }
    scanning = false;
  }
  // Router propio de LLMCC: estado, arrancar/parar, arranque con Windows.
  let rs = $state<RouterStatus | null>(null);
  let rbusy = $state(false);
  $effect(() => { void app.hermesRev; hermesApi.routerStatus().then((r) => (rs = r)).catch(() => {}); });
  async function runRouter(run: boolean) {
    rbusy = true;
    try {
      await hermesApi.routerRun(run);
      await new Promise((r) => setTimeout(r, run ? 1200 : 600));
      app.hermesRev++;
    } catch (e) { app.fail(e); }
    rbusy = false;
  }
  async function setAuto(on: boolean) {
    try { await hermesApi.routerAutostart(on); app.hermesRev++; } catch (e) { app.fail(e); }
  }
  async function useEngine() {
    try { await hermesApi.routerSetEngine(app.serverPath); app.notice = "El router usará ese llama-server la próxima vez que cargue un modelo."; app.hermesRev++; } catch (e) { app.fail(e); }
  }
  async function resetDir() {
    try { await hermesApi.setRouterDir(null); app.hermesRev++; } catch (e) { app.fail(e); }
  }
  async function undo(id: number) {
    busy = true;
    try { await hermesApi.undo(id); app.notice = "Cambio deshecho: archivos restaurados desde la copia."; app.hermesRev++; }
    catch (e) { app.fail(e); }
    busy = false;
  }
</script>

<div class="hermes">
  <div class="sub-title">Router y modelos en Hermes
    {#if st}<span class="muted small">· {info?.running ? `router en marcha (${info.running.length} modelos)` : "router parado"}</span>{/if}
    <span class="grow"></span>
    <button class="btn sm ghost" onclick={pickDir}>{st ? "Cambiar carpeta" : "Elegir la carpeta del router"}</button>
    {#if st}<button class="btn sm ghost" onclick={resetDir} title="Olvidar la carpeta elegida y volver a buscarla en los sitios habituales">Buscar automáticamente</button>{/if}
  </div>
  {#if !info}
    <p class="muted small">Leyendo…</p>
  {:else if !st}
    {#if info.error}<p class="small bad"><Icon name="alert" size={13} /> {info.error}</p>{/if}
    {#if scanning}
      <p class="muted small">Buscando un router de Hermes en todos los discos…</p>
    {:else}
      <p class="muted small">No hay ningún router de Hermes en este PC todavía.</p>
      <RouterSetup compact />
    {/if}
  {:else}
    {#if rs?.llmcc}
      <div class="rrow">
        <span class="dot" class:on={!!rs.pid}></span>
        <span class="small">Router de LLMCC {rs.pid ? "en marcha" : "parado"}</span>
        {#if rs.pid}
          <button class="btn sm ghost" onclick={() => runRouter(false)} disabled={rbusy}>Parar</button>
        {:else}
          <button class="btn sm" onclick={() => runRouter(true)} disabled={rbusy}><Icon name="play" size={13} /> Arrancar</button>
        {/if}
        {#if IS_WEB}
          <span class="small muted">Arranca con el servicio</span>
        {:else}
          <label class="switch small"><input type="checkbox" checked={rs.autostart} onchange={(e) => setAuto(e.currentTarget.checked)} /> {isWindowsDesktop() ? "Arrancar con Windows" : "Arrancar al iniciar sesión"}</label>
        {/if}
        {#if app.serverPath && st.engine && app.serverPath.toLowerCase() !== st.engine.toLowerCase()}
          <button class="btn sm ghost" onclick={useEngine} title="El router usa {st.engine}">Usar el llama-server elegido en LLMCC</button>
        {/if}
      </div>
    {/if}
    <p class="small muted">
      Router <code>{st.paths.router_config}</code> (puerto {st.router_port}) · motor <code>{st.engine ? fileName(st.engine.replace(/[\\/]llama-server(\.exe)?$/i, "")) : "?"}</code>
      · Hermes ocupa <strong>{(st.overhead.tokens / 1000).toFixed(1)}K tokens</strong> por sesión en prompt y tools
      ({st.overhead.source === "measured" ? `medido en ${st.overhead.samples.length} sesiones` : "estimado"}).
      Usa «Enviar a Hermes» en el Simulador o en la Biblioteca para añadir uno.
    </p>
    {#if IS_WEB}<HermesRemote {st} />{/if}
    {#if st.loaded}
      {@const l = st.loaded}
      <p class="small loaded" class:bad={l.spill}>
        <Icon name={l.spill ? "alert" : "check"} size={13} />
        Cargado ahora en el router: <code>{l.profile}</code> · {(l.dedicated / 1024 ** 3).toFixed(1)} GiB de VRAM
        {#if l.spill}
          y <strong>{(l.shared / 1024 ** 3).toFixed(1)} GiB en memoria compartida</strong>: no le cabe en la VRAM y la generación va mucho más lenta.
          {#if managed.some((m) => m.id === l.profile)}Vuelve a mandarlo con «Hermes» en la Biblioteca para corregirlo (menos contexto o KV más pequeña).{/if}
        {:else}
          · {(l.shared / 1024 ** 3).toFixed(1)} GiB compartidos{#if l.gpu_free != null} con {(l.gpu_free / 1024 ** 3).toFixed(1)} GiB de VRAM libre{/if}: cabe, sin desbordar.
        {/if}
      </p>
    {/if}
    {#if managed.length}
      <ul class="rows">
        {#each managed as m (m.id)}
          <li>
            <span class="chip accent">LLMCC</span>
            <code>{m.id}</code>
            <span class="muted small grow">{fileName(m.model)} · {m.ctx ? ctxLabel(m.ctx) : "?"} · útiles {m.ctx ? ((m.ctx - st.overhead.tokens) / 1000).toFixed(1) + "K" : "?"}{#if !m.in_aliases} · no está en el selector{/if}</span>
            <button class="btn sm ghost" onclick={() => askRemove(m.id)}><Icon name="trash" size={13} /> Quitar</button>
            {#if m.last_error}
              <p class="small loaded bad full"><Icon name="alert" size={13} />
                No arranca en el router: <span class="mono">{m.last_error}</span>.
                {#if /pre-tokenizer|architecture/.test(m.last_error)}El motor del router ({engineName}) es anterior a este modelo: no es la VRAM. Hay que actualizar el motor del router.{/if}
              </p>
            {/if}
          </li>
        {/each}
      </ul>
    {:else}
      <p class="small">Todavía no hay modelos de LLMCC en Hermes.</p>
    {/if}
    {#if others.length}
      <details>
        <summary class="small muted">{others.length} modelos propios del router (LLMCC no los toca)</summary>
        <ul class="rows">
          {#each others as m (m.id)}
            <li><code>{m.id}</code><span class="muted small grow">{fileName(m.model)} · {m.ctx ? ctxLabel(m.ctx) : "?"}{#if m.last_error} · <span class="bad-text">no arranca: {m.last_error}</span>{/if}</span></li>
          {/each}
        </ul>
      </details>
    {/if}
    {#if removing}
      <div class="confirm">
        <p class="small"><strong>Quitar «{removing.id}»</strong>: estos son los cambios (con copia y Deshacer).</p>
        <DiffView text={removing.router_diff} />
        {#if removing.yaml_diff}<DiffView text={removing.yaml_diff} />{/if}
        <div class="row">
          <button class="btn sm primary" onclick={confirmRemove} disabled={busy}>Quitar</button>
          <button class="btn sm ghost" onclick={() => (removing = null)}>Cancelar</button>
        </div>
      </div>
    {/if}
  {/if}
  {#if info?.changes.length}
    <details>
      <summary class="small muted">Cambios hechos por LLMCC ({info.changes.length})</summary>
      <ul class="rows">
        {#each info.changes as c (c.id)}
          <li>
            <span class="chip {c.kind.endsWith('remove') ? 'warn' : 'ok'}">{c.kind.startsWith("strata") ? "Strata · " : ""}{c.kind.endsWith("add") ? "Añadido" : c.kind === "update" ? "Actualizado" : "Quitado"}</span>
            <code>{c.model_id}</code>
            <span class="muted small grow">{ago(c.at)}{#if c.undone_at} · deshecho {ago(c.undone_at)}{/if}</span>
            {#if !c.undone_at}<button class="btn sm ghost" onclick={() => undo(c.id)} disabled={busy}><Icon name="refresh" size={13} /> Deshacer</button>{/if}
          </li>
        {/each}
      </ul>
    </details>
  {/if}
</div>

<style>

  .rrow { display: flex; align-items: center; flex-wrap: wrap; gap: 10px; margin: 4px 0 8px; }
  .dot { width: 9px; height: 9px; border-radius: 50%; background: var(--border-strong); }
  .dot.on { background: var(--ok); box-shadow: 0 0 0 3px color-mix(in srgb, var(--ok) 25%, transparent); }
  .hermes { display: flex; flex-direction: column; gap: 8px; padding-top: 10px; border-top: 1px solid var(--border); }
  .sub-title { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; font-weight: 600; }
  .grow { flex: 1; }
  .hermes p { margin: 0; }
  .rows { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 4px; }
  .rows li { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; padding: 4px 6px 4px 8px; border-radius: 8px; background: var(--bg); border: 1px solid var(--border); }
  .grow { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  details summary { cursor: pointer; margin: 2px 0 6px; }
  .confirm { display: flex; flex-direction: column; gap: 6px; padding: 10px; border-radius: 10px; border: 1px solid var(--warn); }
  .row { display: flex; gap: 8px; }
  .loaded { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .loaded.bad { color: var(--bad); }
  .full { flex-basis: 100%; margin: 2px 0 0; }
  .bad-text { color: var(--bad); }
</style>
