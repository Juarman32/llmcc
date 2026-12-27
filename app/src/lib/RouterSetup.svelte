<script lang="ts">
  import { isWindowsDesktop } from "./platform";
  // «Crear/vincular router para exportar a Hermes»: para quien no tiene router.
  // Vincular = elegir o buscar uno que ya existe. Crear = LLMCC monta el suyo
  // (LLMCC.exe --router), que hace lo mismo que el ia-router.py original.
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { app } from "./state.svelte";
  import { hermesApi, logUi } from "./api";
  import Icon from "./Icon.svelte";
  import { IS_WEB } from "./edition";

  let { compact = false }: { compact?: boolean } = $props();

  let opened = $state(false);
  const openBox = $derived(!compact || opened);
  let mode = $state<"create" | "link">("create");
  let dir = $state("");
  let rport = $state(8080);
  let lport = $state(8081);
  // En LLMCC Server el router arranca con el servicio (no hay «arranque con Windows»).
  let autostart = $state(!IS_WEB);
  let busy = $state<string | null>(null);
  let error = $state<string | null>(null);
  let found = $state<string[] | null>(null);
  let hermesYaml = $state<string | null>(null);

  onMount(async () => {
    try {
      const st = await hermesApi.routerStatus();
      dir = st.default_dir;
      [rport, lport] = await hermesApi.routerPorts(app.port);
      hermesYaml = (await hermesApi.info()).hermes_config;
    } catch (e) { error = String(e); }
  });

  async function pickDir() {
    const d = await open({ directory: true, multiple: false, title: "Carpeta para el router de Hermes" });
    if (typeof d === "string") dir = d;
  }
  async function create() {
    error = null;
    if (rport === app.port || lport === app.port) {
      error = `El puerto ${app.port} ya lo usa el Simulador de LLMCC para «Iniciar modelo»: elige otros puertos para el router.`;
      return;
    }
    busy = "create";
    try {
      const warn = await hermesApi.routerCreate(dir, app.serverPath, rport, lport, autostart);
      app.notice = `Router creado y en marcha en el puerto ${rport}. Ya puedes «Enviar a Hermes».` +
        (warn ? (isWindowsDesktop() ? ` No se activó el arranque con Windows (${warn}); el router funciona igual y puedes activarlo luego en la tarjeta de Hermes.` : ` No se activó el arranque al iniciar sesión (${warn}); el router funciona igual y puedes activarlo luego en la tarjeta de Hermes.`) : "");
      app.hermesRev++;
    } catch (e) { error = String(e); logUi("error", `Crear router: ${error}`); }
    busy = null;
  }
  async function link() {
    const d = await open({ directory: true, multiple: false, title: "Carpeta del router de Hermes (con perfiles-ia.json)" });
    if (typeof d !== "string") return;
    error = null;
    try { await hermesApi.setRouterDir(d); app.notice = "Router de Hermes vinculado."; app.hermesRev++; } catch (e) { error = String(e); }
  }
  async function scan() {
    error = null; busy = "scan";
    try {
      found = await hermesApi.scanRouter();
      localStorage.setItem("hermesScanDone", "1");
      if (found.length) { app.notice = `Router de Hermes encontrado en ${found[0]}.`; app.hermesRev++; }
    } catch (e) { error = String(e); }
    busy = null;
  }
  async function use(d: string) {
    try { await hermesApi.setRouterDir(d); app.hermesRev++; } catch (e) { error = String(e); }
  }
</script>

<div class="rs">
  {#if compact && !openBox}
    <button class="btn primary" onclick={() => (opened = true)}><Icon name="plus" size={14} /> Crear/vincular router para exportar a Hermes</button>
  {:else}
    <div class="rs-box">
      <p class="small">
        Para que tus modelos de LLMCC salgan en el <strong>selector de modelos de Hermes</strong> hace falta un router: un pequeño
        servidor en tu PC al que Hermes le pide el modelo por su nombre, y que arranca llama-server con la configuración
        que afinaste aquí. Solo carga un modelo a la vez y lo cambia cuando eliges otro en Hermes.
      </p>
      <div class="seg" role="radiogroup" aria-label="Crear o vincular">
        <button role="radio" aria-checked={mode === "create"} class:on={mode === "create"} onclick={() => (mode = "create")}>Crear uno nuevo</button>
        <button role="radio" aria-checked={mode === "link"} class:on={mode === "link"} onclick={() => (mode = "link")}>Ya tengo uno</button>
      </div>

      {#if mode === "create"}
        <div class="grid2">
          <label class="field"><span>Carpeta</span>
            <div class="inline"><input class="input grow mono" bind:value={dir} /><button class="btn icon" onclick={pickDir} aria-label="Elegir carpeta" title="Elegir…"><Icon name="folder" /></button></div>
          </label>
          <label class="field"><span>llama-server</span>
            <div class="inline">
              <input class="input grow mono" bind:value={app.serverPath} placeholder={isWindowsDesktop() ? "Ruta de llama-server.exe" : "Ruta de llama-server"} />
              <button class="btn icon" onclick={() => app.scanServers()} disabled={app.scanningServers} aria-label="Buscar llama-server en todo el PC" title="Buscar en todo el PC"><Icon name="search" /></button>
            </div>
          </label>
          <label class="field port"><span>Puerto del router (el que usa Hermes)</span><input class="input" type="number" min="1024" max="65535" bind:value={rport} /></label>
          <label class="field port"><span>Puerto interno de llama-server</span><input class="input" type="number" min="1024" max="65535" bind:value={lport} /></label>
        </div>
        {#if IS_WEB}
          <p class="small muted">El router arranca con el servicio de LLMCC y escucha en la red (para Hermes en otro CT o máquina). No ocupa memoria hasta que Hermes pide un modelo. Al crearlo verás el bloque para pegar en el config.yaml de Hermes.</p>
        {:else}
        <label class="switch small"><input type="checkbox" bind:checked={autostart} /> {isWindowsDesktop() ? "Arrancar el router con Windows (no ocupa memoria hasta que Hermes pide un modelo)" : "Arrancar el router al iniciar sesión (no ocupa memoria hasta que Hermes pide un modelo)"}</label>
        {/if}
        {#if !IS_WEB && !hermesYaml}
          <p class="small warn-text"><Icon name="alert" size={13} /> No encuentro el config.yaml de Hermes en este PC. El router funcionará, pero para que Hermes vea los modelos hace falta tener Hermes instalado (o abrirlo una vez).</p>
        {:else if !IS_WEB}
          <p class="small muted">La primera vez que envíes un modelo, LLMCC añadirá a <code>{hermesYaml}</code> el proveedor «ia-llmcc» que apunta a este router. Verás el cambio antes, con copia y «Deshacer».</p>
        {/if}
        <div class="row">
          <button class="btn primary" onclick={create} disabled={!!busy || !dir || !app.serverPath}>
            <Icon name="plus" size={14} /> {busy === "create" ? "Creando…" : "Crear el router y arrancarlo"}
          </button>
          {#if !app.serverPath}<span class="small muted">Primero hace falta un llama-server (Motor → Descargar, o la lupa).</span>{/if}
        </div>
      {:else}
        <p class="small muted">Un router compatible es una carpeta con <code>perfiles-ia.json</code> (y normalmente <code>ia-router.py</code>).</p>
        <div class="row">
          <button class="btn" onclick={scan} disabled={!!busy}><Icon name="search" size={14} /> {busy === "scan" ? "Buscando en todo el PC…" : "Buscar en todo el PC"}</button>
          <button class="btn" onclick={link}><Icon name="folder" size={14} /> Elegir su carpeta</button>
        </div>
        {#if found && found.length === 0}<p class="small muted">No he encontrado ninguno. Puedes crear uno nuevo.</p>{/if}
        {#if found && found.length > 1}
          <ul class="found">{#each found as d}<li><span class="mono small">{d}</span><button class="btn sm" onclick={() => use(d)}>Usar este</button></li>{/each}</ul>
        {/if}
      {/if}
      {#if error}<p class="small bad"><Icon name="alert" size={13} /> {error}</p>{/if}
    </div>
  {/if}
</div>

<style>
  .rs { margin: 8px 0; }
  .rs-box { display: flex; flex-direction: column; gap: 10px; padding: 12px 14px; border: 1px solid var(--border); border-radius: 12px; background: var(--surface); }
  .rs-box p { margin: 0; }
  .seg { align-self: flex-start; }
  .grid2 { display: grid; grid-template-columns: 1fr 1fr; gap: 10px 14px; }
  @media (max-width: 900px) { .grid2 { grid-template-columns: 1fr; } }
  .field { display: flex; flex-direction: column; gap: 4px; font-size: 12.5px; color: var(--muted); }
  .inline { display: flex; gap: 6px; }
  .grow { flex: 1; min-width: 0; }
  .row { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .found { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 4px; }
  .found li { display: flex; align-items: center; gap: 8px; justify-content: space-between; }
  .warn-text { color: var(--warn); }
  .bad { color: var(--bad); }
</style>
