<script lang="ts">
  import { onMount } from "svelte";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { api, focusLevelText, type FocusSession } from "./lib/api";
  import { app, dotClass, stateLabel, type Page } from "./lib/state.svelte";
  import Icon, { type IconName } from "./lib/Icon.svelte";
  import HermesDialog from "./lib/HermesDialog.svelte";
  import type { Component } from "svelte";
  import { IS_WEB } from "./lib/edition";
  import { isWindowsDesktop, platform } from "./lib/platform";
  import { winDrag, nativeDrag } from "./lib/windrag";
  import { invoke } from "@tauri-apps/api/core";
  import { getCloseAction, setCloseAction } from "./lib/closeAction";

  const themes: [string, string][] = [["system", "Sistema"], ["dark", "Oscuro"], ["light", "Claro"]];

  // Cada página se carga al visitarla (y el resto en segundo plano cuando la
  // ventana está quieta), para que el arranque no tenga que analizar todo el JS.
  const loaders: Record<Page, () => Promise<{ default: Component }>> = {
    pc: () => import("./pages/PcPage.svelte"),
    sim: () => import("./pages/SimPage.svelte"),
    engine: () => import("./pages/EnginePage.svelte"),
    library: () => import("./pages/LibraryPage.svelte"),
    discover: () => import("./pages/DiscoverPage.svelte"),
    focus: () => import("./pages/FocusPage.svelte"),
    diag: () => import("./pages/DiagPage.svelte"),
    chat: () => import("./pages/ChatPage.svelte"),
    strata: () => import("./pages/StrataPage.svelte"),
    settings: () => import("./pages/SettingsPage.svelte"),
  };
  let pages = $state<Partial<Record<Page, Component>>>({});
  function loadPage(p: Page) {
    if (pages[p]) return;
    loaders[p]().then((m) => (pages[p] = m.default)).catch((e) => app.fail(e));
  }
  $effect(() => loadPage(app.page));

  const allNav: { id: Page | null; label: string; icon: IconName }[] = [
    { id: "pc", label: IS_WEB ? "Servidor" : "Mi PC", icon: "pc" },
    { id: "library", label: "Biblioteca", icon: "library" },
    { id: "discover", label: "Descubrir", icon: "search" },
    { id: "sim", label: "Simulador", icon: "sim" },
    { id: "engine", label: "Motor", icon: "engine" },
    { id: "strata", label: "Strata", icon: "server" },
    { id: "chat", label: "Chat", icon: "chat" },
    { id: "focus", label: "Focus", icon: "focus" },
    { id: "diag", label: "Diagnóstico", icon: "alert" },
    { id: "settings", label: "Configuración", icon: "gear" },
  ];
  // Focus y Strata son de Windows: fuera (LLMCC Server y escritorio de Linux).
  const nav = isWindowsDesktop() ? allNav : allNav.filter((n) => n.id !== "focus" && n.id !== "strata");
  if (IS_WEB) {
    document.title = "LLMCC Server";
    window.addEventListener("llmcc-notice", (e) => (app.notice = (e as CustomEvent<string>).detail));
  }

  app.loadHardware();

  // Si LLMCC se cerró o cayó con Focus activo, ofrecer deshacerlo al arrancar.
  let stale = $state<FocusSession | null>(null);
  let restoring = $state(false);
  if (isWindowsDesktop()) api.focusStale().then((s) => { if (s && s.origin === "app") stale = s; }).catch(() => {});
  async function restoreStale() {
    restoring = true;
    try {
      const r = await api.focusRestore();
      const errs = [...r.reopened, ...r.services].filter((x) => x.error).length;
      app.notice = `Focus restaurado: ${r.reopened.length} programa(s), ${r.services.length} servicio(s)${r.power ? ", plan de energía" : ""}${errs ? ` · ${errs} con error (ver Focus)` : ""}.`;
      stale = null;
    } catch (e) { app.fail(e); }
    restoring = false;
  }

  onMount(() => {
    const idle = (cb: () => void) => ("requestIdleCallback" in window ? requestIdleCallback(cb) : setTimeout(cb, 1500));
    idle(() => (Object.keys(loaders) as Page[]).forEach(loadPage));
    if (app.modelPath) app.loadModel(app.modelPath, true);
    void app.autoFindServer();

    // Arrastrar y soltar un .gguf en cualquier parte de la ventana.
    const off = getCurrentWebview().onDragDropEvent((ev) => {
      const p = ev.payload;
      if (p.type === "enter" || p.type === "over") app.dragging = true;
      else if (p.type === "leave") app.dragging = false;
      else if (p.type === "drop") {
        app.dragging = false;
        const gguf = p.paths.find((x) => x.toLowerCase().endsWith(".gguf"));
        if (gguf) { app.page = "sim"; app.loadModel(gguf); }
        else app.error = "Suelta un archivo .gguf";
      }
    });
    // La X (y Alt+F4): minimizar a la bandeja o cerrar, según Configuración.
    const offClose = IS_WEB ? null : getCurrentWindow().onCloseRequested((ev) => {
      ev.preventDefault();
      const a = getCloseAction();
      // Sin bandeja la X cierra del todo: con un modelo en marcha, se confirma.
      if (!platform.tray && app.running) askQuitRunning = true;
      else if (a === "ask") askClose = true;
      else doClose(a);
    });
    return () => { off.then((f) => f()); offClose?.then((f) => f()); };
  });

  let askClose = $state(false);
  let askQuitRunning = $state(false);
  function doClose(a: "tray" | "quit") {
    if (a === "tray") getCurrentWindow().hide().catch((e) => app.fail(e));
    else invoke("app_quit").catch(() => getCurrentWindow().destroy());
  }
  function chooseClose(a: "tray" | "quit") {
    setCloseAction(a);
    askClose = false;
    doClose(a);
  }

  // Atajos: Ctrl+1…4 cambian de sección, en el orden del menú.
  function onKey(ev: KeyboardEvent) {
    if (!ev.ctrlKey || ev.altKey || ev.shiftKey) return;
    const page = nav[Number(ev.key) - 1]?.id;
    if (page) { ev.preventDefault(); app.page = page; }
  }

  // Recalcular al cambiar cualquier parámetro (la respuesta más reciente gana).
  let seq = 0;
  $effect(() => {
    const p = app.params;
    const { model, hw, modelPath, gpuIndex, serverPath, port } = app;
    app.calRev;
    if (!model || !hw) return;
    const n = ++seq;
    const options = app.options;
    api.simulate(modelPath, p, hw, gpuIndex, serverPath || null, port, options)
      .then((s) => { if (n === seq) app.sim = s; })
      .catch((e) => app.fail(e));
  });

  // Catálogo de parámetros del llama-server elegido.
  $effect(() => { app.serverPath; app.loadCatalog(); });

  // Comprobaciones previas mientras se prepara un lanzamiento.
  $effect(() => {
    const { hw, gpuIndex, port, page } = app;
    app.running;
    if (!hw || page !== "sim") return;
    let alive = true;
    const run = () => api.preflight(hw, gpuIndex, port).then((p) => { if (alive) app.preflight = p; }).catch(() => {});
    run();
    const id = setInterval(run, 5000);
    return () => { alive = false; clearInterval(id); };
  });

  // Sondeo del motor.
  $effect(() => {
    const id = setInterval(async () => {
      try {
        app.engine = await api.engineStatus();
        if (app.page === "engine" && app.engine) {
          app.logs = await api.engineLogs(400);
          app.procVram = app.running ? await api.engineGpuMemory() : null;
        }
      } catch (e) { app.fail(e); }
    }, 1000);
    return () => clearInterval(id);
  });
</script>

<svelte:window onkeydown={onKey} />

<div class="shell" class:web={IS_WEB}>
  <!-- Barra de título propia: la ventana no lleva marco de Windows, así que el
       color del tema llega hasta arriba sin salto. Se arrastra desde aquí. -->
  {#if !IS_WEB}
  <div class="titlebar" data-tauri-drag-region={nativeDrag() ? "" : undefined} use:winDrag>
    <div class="winbtns">
      <button aria-label="Minimizar" title="Minimizar" onclick={() => getCurrentWindow().minimize()}>
        <svg width="10" height="10" viewBox="0 0 10 10"><path d="M0 5.5h10" stroke="currentColor" /></svg>
      </button>
      <button aria-label="Maximizar" title="Maximizar" onclick={() => getCurrentWindow().toggleMaximize()}>
        <svg width="10" height="10" viewBox="0 0 10 10"><rect x=".5" y=".5" width="9" height="9" fill="none" stroke="currentColor" /></svg>
      </button>
      <button class="close" aria-label="Cerrar" title="Cerrar" onclick={() => getCurrentWindow().close()}>
        <svg width="10" height="10" viewBox="0 0 10 10"><path d="M0 0l10 10M10 0L0 10" stroke="currentColor" stroke-width="1.1" /></svg>
      </button>
    </div>
  </div>
  {/if}
  <aside class="sidebar">
    <div class="drag-top" data-tauri-drag-region={nativeDrag() ? "" : undefined} use:winDrag></div>
    <div class="brand">
      <span class="logo" aria-hidden="true">
        <svg viewBox="140 220 760 560" width="30" height="24">
          <defs>
            <linearGradient id="lg-neon" x1="140" y1="260" x2="900" y2="780" gradientUnits="userSpaceOnUse">
              <stop offset="0" stop-color="#1ff0ff" /><stop offset=".45" stop-color="#3b9dff" /><stop offset=".78" stop-color="#a24dff" /><stop offset="1" stop-color="#ff4fd8" />
            </linearGradient>
          </defs>
          <rect x="150" y="300" width="560" height="440" rx="44" fill="none" stroke="url(#lg-neon)" stroke-width="30" opacity=".5" />
          <rect x="300" y="240" width="574" height="452" rx="46" fill="var(--sidebar)" stroke="url(#lg-neon)" stroke-width="40" />
          <path d="M587 380 L727 448 L587 516 L447 448 Z" fill="url(#lg-neon)" />
          <path d="M447 530 L587 598 L727 530" fill="none" stroke="url(#lg-neon)" stroke-width="40" stroke-linejoin="round" stroke-linecap="round" />
        </svg>
      </span>
      <div>
        <strong class="wordmark"><em>Local</em><span class="neon-text">LLMCC</span></strong>
        {#if IS_WEB}<span class="web-sub">Server</span>{:else}<span>LLM Control Center</span>{/if}
      </div>
    </div>

    <nav aria-label="Secciones">
      {#each nav as item}
        {#if item.id}
          {@const id = item.id}
          <button class="nav-item" class:active={app.page === id} aria-current={app.page === id ? "page" : undefined}
            onclick={() => (app.page = id)} title="Ctrl+{nav.findIndex((n) => n.id === id) + 1}">
            <Icon name={item.icon} size={17} />
            <span>{item.label}</span>
            {#if id === "engine" && app.engine}<span class="dot {dotClass(app.engine.state)}"></span>{/if}
          </button>
        {:else}
          <button class="nav-item" disabled title="Disponible en una próxima versión">
            <Icon name={item.icon} size={17} />
            <span>{item.label}</span>
            <span class="soon">pronto</span>
          </button>
        {/if}
      {/each}
    </nav>

    <div class="spacer"></div>

    <div class="theme" role="radiogroup" aria-label="Tema">
      {#each themes as [v, t]}
        <button role="radio" aria-checked={app.theme === v} class:on={app.theme === v}
          onclick={() => app.setTheme(v as "system" | "dark" | "light")}>{t}</button>
      {/each}
    </div>

    <button class="engine-pill" onclick={() => (app.page = "engine")} aria-label="Estado del motor">
      {#if app.engine}
        <span class="dot {dotClass(app.engine.state)}"></span>
        <span class="pill-text">
          <strong>{stateLabel(app.engine.state)}</strong>
          <span>{app.launchedModel ?? "Modelo"} · :{app.engine.base_url.split(":").pop()}</span>
        </span>
      {:else}
        <span class="dot"></span>
        <span class="pill-text"><strong>Motor parado</strong><span>Ningún modelo cargado</span></span>
      {/if}
    </button>
  </aside>

  <main class="content">
    <div class="page" class:drag={app.dragging}>
      {#key app.page}
        <div class="page-inner">
          {#if pages[app.page]}
            {@const P = pages[app.page]!}
            <P />
          {/if}
        </div>
      {/key}
    </div>
  </main>

  {#if app.error}
    <div class="toast" role="alert">
      <Icon name="alert" />
      <p>{app.error}</p>
      {#if app.errorDiag}<button class="btn sm" onclick={() => { app.error = null; app.page = "diag"; }}>Ver diagnóstico</button>{/if}
      <button class="btn icon sm ghost" onclick={() => (app.error = null)} aria-label="Cerrar aviso"><Icon name="x" size={14} /></button>
    </div>
  {:else if app.notice}
    <div class="toast notice" role="status">
      <Icon name="ok" />
      <p>{app.notice}</p>
      <button class="btn icon sm ghost" onclick={() => (app.notice = null)} aria-label="Cerrar aviso"><Icon name="x" size={14} /></button>
    </div>
  {/if}

  <HermesDialog />

  {#if app.focusPrompt && app.sim}
    <div class="modal-back" role="presentation" onclick={() => (app.focusPrompt = false)}></div>
    <div class="modal" role="dialog" aria-modal="true" aria-labelledby="fp-title">
      <h2 id="fp-title"><Icon name="alert" /> Este modelo necesita liberar RAM</h2>
      <p class="muted">{app.sim.assessment.summary}</p>
      {#if isWindowsDesktop()}
        <p class="small">Puedes cerrar aplicaciones con Focus, elegir otra configuración que quepa o iniciarlo igualmente (Windows tirará del archivo de paginación y irá lento).</p>
      {:else}
        <p class="small">Puedes cerrar aplicaciones, elegir otra configuración que quepa o iniciarlo igualmente (el sistema tirará de la memoria de intercambio y irá lento).</p>
      {/if}
      <div class="modal-actions">
        {#if isWindowsDesktop()}<button class="btn primary" onclick={() => { app.focusPrompt = false; app.page = "focus"; }}><Icon name="focus" size={15} /> Abrir Focus</button>{/if}
        <button class="btn" onclick={() => app.showAlternatives()}><Icon name="sim" size={15} /> Ver alternativas</button>
        <button class="btn" onclick={() => app.start(true)}><Icon name="play" size={13} /> Iniciar igualmente</button>
        <button class="btn ghost" onclick={() => (app.focusPrompt = false)}>Cancelar</button>
      </div>
    </div>
  {/if}

  {#if app.rulesPrompt && app.sim}
    {@const errs = app.sim.rules.findings.filter((f) => f.severity === "error")}
    {@const fixes = errs.flatMap((f) => f.fixes)}
    <div class="modal-back" role="presentation" onclick={() => (app.rulesPrompt = false)}></div>
    <div class="modal" role="dialog" aria-modal="true" aria-labelledby="rp-title">
      <h2 id="rp-title"><Icon name="alert" /> La configuración tiene {errs.length === 1 ? "un error" : `${errs.length} errores`}</h2>
      <ul class="small">
        {#each errs as f (f.id)}<li><strong>{f.title}</strong>: {f.detail}</li>{/each}
      </ul>
      <p class="small muted">Lanzado así, lo más probable es que no cargue o no funcione bien.</p>
      <div class="modal-actions">
        {#if fixes.length}
          <button class="btn primary" onclick={async () => { app.rulesPrompt = false; await app.applyFixes(fixes); }}><Icon name="check" size={15} /> Aplicar correcciones</button>
        {/if}
        <button class="btn" onclick={() => app.start(true, true)}><Icon name="play" size={13} /> Iniciar igualmente</button>
        <button class="btn ghost" onclick={() => (app.rulesPrompt = false)}>Cancelar</button>
      </div>
    </div>
  {/if}

  {#if stale}
    {@const apps = stale.closed.filter((c) => !c.restored_at).length}
    {@const svcs = stale.services.filter((x) => !x.restored_at && x.state !== "failed").length}
    <div class="modal-back" role="presentation"></div>
    <div class="modal" role="dialog" aria-modal="true" aria-labelledby="st-title">
      <h2 id="st-title"><Icon name="focus" /> LLMCC se cerró con {focusLevelText[stale.level] ?? "Soft"} Focus activo</h2>
      <p class="muted">Quedó pendiente de deshacer:</p>
      <ul class="small">
        {#if apps}<li>{apps} programa(s) cerrados para reabrir</li>{/if}
        {#if svcs}<li>{svcs} servicio(s) parados para volver a arrancar</li>{/if}
        {#if stale.power_before}<li>el plan de energía (volver al anterior)</li>{/if}
        {#if stale.visual_before}<li>los efectos visuales de Windows (volver a los de antes)</li>{/if}
        {#if stale.prio_pid}<li>la prioridad de llama-server (PID {stale.prio_pid})</li>{/if}
        {#if stale.affinity_pid}<li>la afinidad de llama-server (PID {stale.affinity_pid})</li>{/if}
        {#if !apps && !svcs && !stale.power_before && !stale.prio_pid && !stale.affinity_pid}<li>nada, solo cerrar la sesión</li>{/if}
      </ul>
      <div class="modal-actions">
        <button class="btn primary" onclick={restoreStale} disabled={restoring}><Icon name="refresh" size={14} /> {restoring ? "Restaurando…" : "Restaurar ahora"}</button>
        <button class="btn" onclick={() => { stale = null; app.page = "focus"; }}>Ver en Focus</button>
        <button class="btn ghost" onclick={() => (stale = null)}>Más tarde</button>
      </div>
    </div>
  {/if}

  {#if askQuitRunning}
    <div class="modal-back" role="presentation"></div>
    <div class="modal" role="dialog" aria-modal="true" aria-labelledby="qr-title">
      <h2 id="qr-title">¿Cerrar LLMCC y parar el modelo?</h2>
      <p class="muted">Hay un modelo en marcha. Al cerrar LLMCC se para el motor que ha lanzado (el router de Hermes sigue funcionando).</p>
      <div class="modal-actions">
        <button class="btn primary" onclick={() => { askQuitRunning = false; doClose("quit"); }}>Cerrar y parar</button>
        <button class="btn ghost" onclick={() => (askQuitRunning = false)}>Cancelar</button>
      </div>
    </div>
  {/if}

  {#if askClose}
    <div class="modal-back" role="presentation"></div>
    <div class="modal" role="dialog" aria-modal="true" aria-labelledby="cl-title">
      <h2 id="cl-title">¿Minimizar o cerrar LLMCC?</h2>
      <p class="muted">
        Minimizado, LLMCC sigue en la bandeja del sistema (junto al reloj): el motor y el router siguen funcionando y
        vuelves a abrirlo con un clic en su icono. Cerrado, se para todo.
      </p>
      <p class="small muted">Se recuerda tu elección; puedes cambiarla en Configuración.</p>
      <div class="modal-actions">
        <button class="btn primary" onclick={() => chooseClose("tray")}>Minimizar a la bandeja</button>
        <button class="btn" onclick={() => chooseClose("quit")}>Cerrar LLMCC</button>
        <button class="btn ghost" onclick={() => (askClose = false)}>Cancelar</button>
      </div>
    </div>
  {/if}

  {#if app.dragging && app.page !== "sim"}
    <div class="drop-overlay"><Icon name="upload" size={28} /> Suelta el .gguf para simularlo</div>
  {/if}
</div>

<style>
  .shell { display: grid; grid-template-columns: 228px minmax(0, 1fr); grid-template-rows: 34px minmax(0, 1fr); height: 100vh; }
  .shell > .sidebar { grid-row: 1 / 3; grid-column: 1; padding-top: 0; }
  .shell > .content { grid-row: 2; grid-column: 2; }
  .shell.web { grid-template-rows: 14px minmax(0, 1fr); }
  .web-sub { color: var(--accent) !important; font-weight: 700; letter-spacing: .12em !important; text-transform: uppercase; }
  .titlebar { grid-row: 1; grid-column: 2; display: flex; justify-content: flex-end; user-select: none; -webkit-user-select: none; }
  .drag-top { height: 34px; flex: none; margin: 0 -12px -18px; }
  .winbtns { display: flex; height: 34px; }
  .winbtns button { width: 46px; height: 34px; display: grid; place-items: center; border: 0; background: transparent; color: var(--text-2); cursor: default; border-radius: 0; }
  .winbtns button:hover { background: color-mix(in srgb, var(--text) 10%, transparent); color: var(--text); }
  .winbtns button.close:hover { background: #e81123; color: #fff; }

  .sidebar { display: flex; flex-direction: column; gap: 6px; padding: 16px 12px; background: var(--sidebar); border-right: 1px solid var(--border); min-height: 0; }
  .brand { display: flex; align-items: center; gap: 10px; padding: 4px 8px 18px; }
  .brand strong { display: block; font-size: 15px; letter-spacing: .02em; }
  .brand div span { display: block; font-size: 11.5px; color: var(--muted); }
  .logo { width: 38px; height: 38px; border-radius: 11px; display: grid; place-items: center; background: #07060f; border: 1px solid var(--border-strong); box-shadow: 0 0 14px #1ff0ff26, 0 0 22px #a24dff1f; flex: none; }
  :global(:root[data-theme="light"]) .logo { background: #0b0a16; }
  .wordmark { display: flex !important; flex-direction: column; font-style: italic; font-weight: 900; font-size: 21px !important; letter-spacing: .02em !important; line-height: 1; }
  .wordmark em { font-size: 11px; font-weight: 800; color: var(--text-2); letter-spacing: .03em; margin-bottom: 1px; }
  .wordmark .neon-text { display: inline-block !important; font-size: 23px !important; color: transparent !important; padding-right: 3px; filter: drop-shadow(0 0 6px #1ff0ff40); }
  .brand div > span { letter-spacing: .18em; text-transform: uppercase; font-size: 9.5px !important; }

  nav { display: flex; flex-direction: column; gap: 2px; }
  .nav-item {
    display: flex; align-items: center; gap: 11px; height: 36px; padding: 0 10px; border: 0; border-radius: 8px;
    background: transparent; color: var(--text-2); cursor: pointer; text-align: left; font-weight: 500;
    transition: background var(--t), color var(--t); position: relative;
  }
  .nav-item span:first-of-type { flex: 1; }
  .nav-item:hover:not(:disabled) { background: var(--surface-2); color: var(--text); }
  .nav-item.active { background: var(--surface-3); color: var(--text); }
  .nav-item.active::before { content: ""; position: absolute; left: -12px; top: 9px; bottom: 9px; width: 3px; border-radius: 0 3px 3px 0; background: var(--neon); box-shadow: 0 0 10px #1ff0ff80; }
  .nav-item:disabled { opacity: .5; cursor: default; }
  .soon { font-size: 10.5px; padding: 1px 6px; border-radius: 999px; background: var(--surface-3); color: var(--muted); font-weight: 500; }
  .spacer { flex: 1; }

  .theme { display: flex; gap: 2px; padding: 3px; border-radius: 9px; background: var(--surface-2); border: 1px solid var(--border); margin-bottom: 6px; }
  .theme button { flex: 1; height: 24px; border: 0; border-radius: 6px; background: transparent; color: var(--muted); font-size: 11.5px; cursor: pointer; transition: background var(--t), color var(--t); }
  .theme button:hover { color: var(--text); }
  .theme button.on { background: var(--surface); color: var(--text); box-shadow: 0 1px 2px #0002; }
  .engine-pill {
    display: flex; align-items: center; gap: 10px; padding: 10px 12px; border-radius: 10px; border: 1px solid var(--border);
    background: var(--surface); color: var(--text); cursor: pointer; text-align: left; transition: border-color var(--t);
  }
  .engine-pill:hover { border-color: var(--border-strong); }
  .pill-text { display: flex; flex-direction: column; min-width: 0; line-height: 1.3; }
  .pill-text strong { font-size: 12.5px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .pill-text span { font-size: 11.5px; color: var(--muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }

  .content { overflow-y: auto; min-width: 0; scrollbar-gutter: stable; display: flex; flex-direction: column; }
  .page { flex: 1 0 auto; display: flex; flex-direction: column; }
  .page-inner { flex: 1 0 auto; width: 100%; padding: 24px 28px; max-width: 2000px; margin: 0 auto; animation: fade-in 150ms ease; display: flex; flex-direction: column; }
  .page-inner :global(.page-head) { display: flex; align-items: flex-start; justify-content: space-between; gap: 16px; margin-bottom: 20px; }
  .page-inner :global(.page-head p) { margin-top: 2px; }

  .toast {
    position: fixed; right: 20px; bottom: 20px; max-width: 520px; z-index: 50; display: flex; gap: 10px; align-items: flex-start;
    padding: 12px 12px 12px 16px; border-radius: var(--radius); background: var(--surface); color: var(--bad);
    border: 1px solid color-mix(in srgb, var(--bad) 40%, var(--border)); box-shadow: var(--shadow); animation: fade-in 150ms ease;
  }
  .toast.notice { color: var(--ok); border-color: color-mix(in srgb, var(--ok) 40%, var(--border)); }
  .toast p { flex: 1; color: var(--text); white-space: pre-wrap; max-height: 40vh; overflow: auto; }
  .toast :global(svg) { flex: none; margin-top: 3px; }

  .modal-back { position: fixed; inset: 0; z-index: 60; background: #0007; animation: fade-in 120ms ease; }
  .modal {
    position: fixed; z-index: 61; left: 50%; top: 50%; transform: translate(-50%, -50%); width: min(560px, calc(100vw - 40px));
    padding: 20px 22px; border-radius: 14px; background: var(--surface); border: 1px solid var(--border); box-shadow: var(--shadow);
    display: flex; flex-direction: column; gap: 10px; animation: fade-in 150ms ease;
  }
  .modal h2 { display: flex; align-items: center; gap: 8px; font-size: 16px; color: var(--warn); }
  .modal-actions { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 6px; }
  .drop-overlay {
    position: fixed; inset: 12px; z-index: 40; border: 2px dashed var(--accent); border-radius: 16px; pointer-events: none;
    display: flex; align-items: center; justify-content: center; gap: 12px; font-size: 16px; font-weight: 600;
    background: color-mix(in srgb, var(--bg) 75%, transparent); color: var(--accent-strong); backdrop-filter: blur(4px);
  }
</style>
