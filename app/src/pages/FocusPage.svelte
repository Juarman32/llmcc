<script lang="ts">
  // Focus: cerrar aplicaciones (con permiso) para liberar memoria antes de
  // cargar un modelo, y restaurarlas después. Deep y Maximum además paran
  // servicios autorizados, ajustan prioridad/afinidad y el plan de energía.
  import { onMount } from "svelte";
  import { app } from "../lib/state.svelte";
  import {
    api, verdictText,
    type FocusView, type FocusAction, type AppGroup, type Impact, type FocusReport, type RestoreReport,
    type FocusLogEntry, type Verdict, type FocusModel, type FocusLevel, type ServiceList, type ServiceCandidate,
    type FocusSession, focusLevelText, preselected, tweakText,
  } from "../lib/api";
  import { bytes, ago } from "../lib/format";
  import Icon from "../lib/Icon.svelte";

  let view = $state<FocusView | null>(null);
  let loading = $state(false);
  let selected = $state<Set<string>>(new Set());
  let initialized = false;
  let waitSecs = $state(Number(localStorage.getItem("focusWait")) || 10);
  let power = $state(localStorage.getItem("focusPower") === "1");
  let raise = $state(localStorage.getItem("focusRaise") !== "0");
  let busy = $state(false);
  let report = $state<FocusReport | null>(null);
  let restored = $state<RestoreReport | null>(null);
  let confirmKill = $state(false);
  let selImpact = $state<Impact | null>(null);
  let logs = $state<FocusLogEntry[]>([]);
  let showProtected = $state(false);
  let showLog = $state(false);
  let level = $state<FocusLevel>((localStorage.getItem("focusLevel") as FocusLevel) || "soft");
  let reserveCore = $state(localStorage.getItem("focusReserveCore") === "1");
  let svcList = $state<ServiceList | null>(null);
  let svcLoading = $state(false);
  let svcFilter = $state("");
  let visual = $state(localStorage.getItem("focusVisual") !== "0");
  let history = $state<FocusSession[]>([]);
  let showHistory = $state(false);
  let showVisual = $state(false);
  $effect(() => { localStorage.setItem("focusVisual", visual ? "1" : "0"); });
  const deep = $derived(level !== "soft");
  $effect(() => { localStorage.setItem("focusLevel", level); });
  $effect(() => { localStorage.setItem("focusReserveCore", reserveCore ? "1" : "0"); });
  $effect(() => { if (deep && !svcList && !svcLoading) loadServices(); });

  const levelHelp: Record<FocusLevel, string> = {
    soft: "Cierra las aplicaciones que elijas.",
    deep: "Además para los servicios que autorices, sube la prioridad de llama-server, afinidad opcional y vuelve a medir la memoria.",
    maximum: "Como Deep, con prioridad alta, plan de máximo rendimiento (o alto, si no existe) y aviso de lo que sigue usando la GPU.",
  };

  async function loadServices() {
    svcLoading = true;
    try { svcList = await api.focusServices(); } catch (e) { app.fail(e); }
    svcLoading = false;
  }
  async function authorize(c: ServiceCandidate, on: boolean) {
    try {
      await api.focusAuthorize(c.info.name, c.info.display, on);
      c.authorized = on;
    } catch (e) { app.fail(e); await loadServices(); }
  }
  const authorized = $derived(svcList?.services.filter((c) => c.authorized && !c.protected) ?? []);
  const shownServices = $derived.by(() => {
    const q = svcFilter.trim().toLowerCase();
    const l = svcList?.services ?? [];
    return q ? l.filter((c) => c.info.name.toLowerCase().includes(q) || c.info.display.toLowerCase().includes(q)) : l;
  });

  $effect(() => { localStorage.setItem("focusWait", String(waitSecs)); });
  $effect(() => { localStorage.setItem("focusPower", power ? "1" : "0"); });
  $effect(() => { localStorage.setItem("focusRaise", raise ? "1" : "0"); });

  /** Modelo del Simulador, para calcular el efecto en su veredicto. */
  const model = $derived<FocusModel | null>(
    app.model && app.hw ? { path: app.modelPath, params: app.params, hardware: app.hw, gpu_index: app.gpuIndex } : null,
  );

  async function load() {
    loading = true;
    try {
      view = await api.focusPreview(model);
      if (!initialized) {
        selected = recommendedSet();
        initialized = true;
      } else {
        const keys = new Set(view.preview.apps.map((g) => g.key));
        selected = new Set([...selected].filter((k) => keys.has(k)));
      }
      logs = await api.focusLog(40);
      history = await api.focusHistory().catch(() => []);
    } catch (e) { app.fail(e); }
    loading = false;
  }
  onMount(() => { load(); });

  /** Las recomendadas para el nivel: categorías conocidas, sin protegidas ni
   *  documentos sin guardar; la regla «Mantener»/«Cerrar» del usuario manda. */
  function recommendedSet(): Set<string> {
    return new Set((view?.preview.apps ?? []).filter((g) => preselected(g, level)).map((g) => g.key));
  }
  // Al cambiar de nivel se vuelven a marcar las recomendadas de ese nivel.
  let lastLevel: FocusLevel | null = null;
  $effect(() => {
    const l = level;
    if (lastLevel !== null && l !== lastLevel && view) selected = recommendedSet();
    lastLevel = l;
  });
  const visualChanges = $derived(view?.preview.visual_plan.filter((v) => v.changes) ?? []);

  const apps = $derived(view?.preview.apps ?? []);
  const chosen = $derived(apps.filter((g) => selected.has(g.key)));
  const freed = $derived({
    ram: chosen.reduce((a, g) => a + g.freeable_ram, 0),
    vram: chosen.reduce((a, g) => a + g.vram, 0),
  });

  // Efecto de la selección en el veredicto del modelo (la última respuesta gana).
  let seq = 0;
  $effect(() => {
    const { ram, vram } = freed;
    const m = model;
    if (!m) { selImpact = null; return; }
    const n = ++seq;
    const t = setTimeout(() => {
      api.focusImpact(m, ram, vram).then((i) => { if (n === seq) selImpact = i; }).catch(() => {});
    }, 150);
    return () => clearTimeout(t);
  });

  function toggle(g: AppGroup) {
    const s = new Set(selected);
    if (s.has(g.key)) s.delete(g.key); else s.add(g.key);
    selected = s;
  }

  async function setRule(g: AppGroup, a: FocusAction) {
    try {
      const action = g.rule === a ? null : a;
      await api.focusSetRule(g.key, action);
      g.rule = action;
      g.action = action ?? "ask";
      const s = new Set(selected);
      if (g.action === "close") s.add(g.key);
      if (g.action === "keep") s.delete(g.key);
      selected = s;
    } catch (e) { app.fail(e); }
  }

  async function activate() {
    busy = true; report = null; restored = null; confirmKill = false;
    try {
      const pids = chosen.flatMap((g) => g.pids);
      report = await api.focusActivate(pids, waitSecs, power || level === "maximum", raise && app.running, level, reserveCore && app.running, null,
        level === "maximum" ? visual : false);
      if (deep) await loadServices();
      await load();
    } catch (e) { app.fail(e); }
    busy = false;
  }

  async function terminate() {
    if (!report?.remaining.length) return;
    busy = true;
    try {
      const t = await api.focusTerminate(report.remaining.map((r) => r.pid));
      report = { ...report, closed: [...report.closed, ...t.closed], remaining: t.remaining, log: [...report.log, ...t.log] };
      confirmKill = false;
      await load();
    } catch (e) { app.fail(e); }
    busy = false;
  }

  async function relaunchAdmin() {
    try { await api.relaunchAdmin(); } catch (e) { app.fail(e); }
  }

  async function restore() {
    busy = true;
    try {
      restored = await api.focusRestore();
      report = null;
      await load();
      if (svcList) await loadServices();
    } catch (e) { app.fail(e); }
    busy = false;
  }

  const vClass = (v: Verdict) => (v === "comfortable" ? "ok" : v === "tight" || v === "needs_focus" ? "warn" : "bad");
  const session = $derived(view?.preview.session ?? null);
  const pending = $derived(session?.closed.filter((c) => !c.restored_at) ?? []);
  const pendingSvc = $derived(session?.services.filter((x) => !x.restored_at && x.state !== "failed") ?? []);
  const fileName = (p: string | null) => (p ? p.split(/[\\/]/).pop() : "—");
</script>

<header class="page-head">
  <div>
    <h1>Focus</h1>
    <p class="muted">Cierra aplicaciones que elijas para dejar RAM y VRAM al modelo, y vuelve a abrirlas después. Deep y Maximum van más allá, siempre con tu permiso.</p>
  </div>
  <button class="btn" onclick={load} disabled={loading}><Icon name="refresh" size={14} /> Actualizar</button>
</header>

{#if view?.preview.test_pids}
  <p class="banner test small"><Icon name="info" size={14} /> Modo prueba: Focus solo actuará sobre los PID {view.preview.test_pids.join(", ")}.</p>
{/if}

{#if view && !view.preview.elevated}
  <section class="banner admin small">
    <Icon name="alert" size={15} />
    <div class="grow">
      <strong>LLMCC no se está ejecutando como administrador.</strong>
      Funciona todo lo de Soft y los efectos visuales, pero sin permisos de administrador no podrá:
      {view.preview.needs_admin.map((x) => x.replace(/\.$/, "").replace(/^./, (c) => c.toLowerCase())).join("; ")}.
    </div>
    <button class="btn sm" onclick={relaunchAdmin} disabled={app.running} title={app.running ? "Detén el modelo antes" : "Windows pedirá confirmación (UAC)"}>
      <Icon name="refresh" size={13} /> Reiniciar como administrador
    </button>
  </section>
{/if}

{#if session}
  <section class="card active">
    <span class="a-icon"><Icon name="focus" size={20} /></span>
    <div class="grow">
      <h2>{focusLevelText[session.level] ?? "Soft"} Focus activo {#if session.origin === "cli"}<span class="chip outline">desde la CLI</span>{/if}</h2>
      <p class="small muted">
        Desde {ago(session.started_at)} · {pending.length} aplicación(es) para reabrir
        {#if pendingSvc.length} · {pendingSvc.length} servicio(s) para arrancar{/if}
        {#if session.power_before} · plan de energía cambiado{/if}
        {#if session.prio_pid} · prioridad de llama-server subida{/if}
        {#if session.affinity_pid} · afinidad cambiada{/if}
        {#if session.visual_before} · efectos visuales reducidos{/if}
      </p>
      <p class="small warn-text">Se reabren los programas, pero no las pestañas, documentos sin guardar ni el estado que tenían.</p>
    </div>
    <button class="btn primary" onclick={restore} disabled={busy}><Icon name="refresh" size={14} /> Restaurar</button>
  </section>
{/if}

{#if restored}
  <section class="card result">
    <div class="card-title"><Icon name="check" /> Restaurado</div>
    {#each restored.reopened as r}
      <p class="small">{#if r.error}<span class="chip bad">error</span> {r.app}: {r.error}{:else}<span class="chip ok">reabierto</span> {r.app} · PID {r.pid}{/if}</p>
    {/each}
    {#each restored.services as r}
      <p class="small">{#if r.error}<span class="chip bad">error</span> servicio {r.app}: {r.error}{:else}<span class="chip ok">arrancado</span> servicio {r.app}{/if}</p>
    {/each}
    {#if restored.power}<p class="small muted">Plan de energía restaurado.</p>{/if}
    {#if restored.visual}<p class="small muted">{restored.visual}</p>{/if}
    {#if restored.affinity}<p class="small muted">Afinidad restaurada ({restored.affinity}).</p>{/if}
    {#if restored.priority}<p class="small muted">Prioridad restaurada ({restored.priority}).</p>{/if}
    {#if restored.session_id}<p class="small warn-text">{restored.warning}</p>{:else}<p class="small muted">No había nada que restaurar.</p>{/if}
  </section>
{/if}

<div class="layout">
  <section class="card list">
    <div class="card-title">
      <Icon name="pc" /> Aplicaciones abiertas <span class="muted small">· de más a menos RAM liberable</span>
      <span class="spacer"></span>
      {#if view}
        <button class="btn sm ghost" onclick={() => (selected = recommendedSet())} title="Marca las que no hacen falta para el sistema ni para LLMCC en el nivel {focusLevelText[level]}">
          <Icon name="check" size={13} /> Marcar recomendadas
        </button>
      {/if}
    </div>
    {#if !view}
      <p class="muted small">Leyendo procesos…</p>
    {:else if !apps.length}
      <p class="muted small">No hay aplicaciones que se puedan cerrar.</p>
    {:else}
      <table class="tbl">
        <thead><tr><th></th><th>Aplicación</th><th>RAM liberable</th><th>VRAM</th><th>Al activar</th></tr></thead>
        <tbody>
          {#each apps as g, i (g.key)}
            {@const imp = view.impacts[i]}
            <tr class:sel={selected.has(g.key)}>
              <td class="chk">
                <input type="checkbox" checked={selected.has(g.key)} disabled={g.action === "keep"} onchange={() => toggle(g)}
                  aria-label="Cerrar {g.name}" />
              </td>
              <td class="app">
                <strong>{g.name}</strong>
                {#if g.windows}<span class="chip outline" title="Tiene ventana">ventana</span>{:else}<span class="chip outline muted" title="Sin ventana: WM_CLOSE no le llega; solo se podría terminar">sin ventana</span>{/if}
                {#if g.pids.length > 1}<span class="muted small"> · {g.pids.length} procesos</span>{/if}
                {#if g.unsaved}<span class="chip warn" title="El título de la ventana lleva *: puede tener cambios sin guardar. No se marca sola.">sin guardar</span>{/if}
                {#if g.advice}
                  <span class="chip {g.advice.recommend ? 'accent' : 'ok'}" title={g.advice.reason}>{g.advice.recommend ? "Recomendada" : "Mejor no cerrar"} · {g.advice.category}</span>
                  <div class="small muted why">{g.advice.reason}{#if g.advice.recommend && g.advice.min_level !== "soft"} (desde {focusLevelText[g.advice.min_level]}){/if}</div>
                {/if}
                <div class="path small muted" title={g.exe ?? ""}>{g.exe ?? "—"}</div>
                {#if imp && imp.before.verdict !== imp.after.verdict}
                  <div class="small imp">Si la cierras: <span class="chip {vClass(imp.before.verdict)}">{verdictText[imp.before.verdict]}</span> → <span class="chip {vClass(imp.after.verdict)}">{verdictText[imp.after.verdict]}</span></div>
                {/if}
              </td>
              <td title="Working set {bytes(g.ws, true)} · privada {bytes(g.private, true)}">{bytes(g.freeable_ram, true)}<div class="small muted nowrap">privada {bytes(g.private, true)}</div></td>
              <td>{g.vram ? bytes(g.vram, true) : "—"}</td>
              <td>
                <div class="seg mini" role="radiogroup" aria-label="Regla para {g.name}">
                  {#each [["close", "Cerrar"], ["ask", "Preguntar"], ["keep", "Mantener"]] as [v, t]}
                    <button role="radio" aria-checked={g.action === v} class:on={g.action === v} class:saved={g.rule === v}
                      title={g.rule === v ? "Regla guardada (pulsa para quitarla)" : "Guardar como regla"}
                      onclick={() => setRule(g, v as FocusAction)}>{t}</button>
                  {/each}
                </div>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
      <p class="small muted foot">
        RAM liberable: lo menor entre working set y memoria privada de cada proceso (lo compartido no se libera).
        Las reglas se guardan; «Preguntar» deja la casilla a tu elección cada vez.
      </p>
    {/if}

    {#if view}
      <button class="btn ghost sm toggle" onclick={() => (showProtected = !showProtected)}>
        <Icon name="eye" size={14} /> {showProtected ? "Ocultar" : "Ver"} protegidas ({view.preview.protected.length}) · {view.preview.services} servicios sin listar
      </button>
      {#if showProtected}
        <table class="tbl prot">
          <tbody>
            {#each view.preview.protected as g}
              <tr>
                <td class="app"><strong>{g.name}</strong> <span class="chip">{g.protected_label}</span><div class="path small muted">{g.exe ?? "—"}</div></td>
                <td>{bytes(g.ws, true)}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    {/if}

    {#if deep}
      <div class="svc">
        <div class="card-title"><Icon name="engine" /> Servicios para Deep y Maximum
          <span class="muted small">· solo se paran los que autorices</span>
          <input class="input sm filter" placeholder="Buscar servicio" bind:value={svcFilter} aria-label="Buscar servicio" />
        </div>
        {#if !svcList}
          <p class="muted small">{svcLoading ? "Leyendo servicios…" : "No se pudieron leer los servicios."}</p>
        {:else}
          <table class="tbl">
            <thead><tr><th></th><th>Servicio</th><th>Estado</th></tr></thead>
            <tbody>
              {#each shownServices as c (c.info.name)}
                <tr class:sel={c.authorized}>
                  <td class="chk"><input type="checkbox" checked={c.authorized} disabled={!!c.protected && !c.authorized}
                    onchange={(e) => authorize(c, e.currentTarget.checked)} aria-label="Autorizar {c.info.display}" /></td>
                  <td class="app">
                    <strong>{c.info.display}</strong> <span class="muted small">{c.info.name}</span>
                    {#if c.protected}<span class="chip bad">del sistema: {c.protected}; no se parará</span>{/if}
                    <div class="path small muted" title={c.info.binary ?? ""}>{c.info.binary ?? "—"}</div>
                  </td>
                  <td><span class="chip {c.info.state === 'running' ? 'ok' : 'outline'}">{c.info.state === "running" ? "en marcha" : c.info.state === "stopped" ? "parado" : c.info.state}</span></td>
                </tr>
              {/each}
            </tbody>
          </table>
          <p class="small muted foot">
            {svcList.system_hidden} servicios del sistema (Windows, controladores, seguridad, GPU y refrigeración) no se muestran: Focus nunca los para.
            Los que pares se vuelven a arrancar al restaurar. Parar un servicio suele pedir ejecutar LLMCC como administrador; si no, se anota y se sigue.
          </p>
        {/if}
      </div>
    {/if}
  </section>

  <aside class="side">
    <section class="card">
      <div class="card-title"><Icon name="focus" /> Activar Focus</div>
      <div class="seg level" role="radiogroup" aria-label="Nivel de Focus">
        {#each ["soft", "deep", "maximum"] as l}
          <button role="radio" aria-checked={level === l} class:on={level === l} onclick={() => (level = l as FocusLevel)}>{focusLevelText[l as FocusLevel]}</button>
        {/each}
      </div>
      <p class="small muted lhelp">{levelHelp[level]}</p>
      <p class="figure">{bytes(freed.ram, true)} <span class="unit">RAM</span></p>
      <p class="small muted">{chosen.length} aplicación(es) · {bytes(freed.vram, true)} de VRAM</p>

      {#if model}
        <div class="model small">
          <p class="muted">{app.model?.name ?? "Modelo del Simulador"}</p>
          {#if selImpact}
            <p>
              <span class="chip {vClass(selImpact.before.verdict)}">{verdictText[selImpact.before.verdict]}</span>
              {#if selImpact.before.verdict !== selImpact.after.verdict}
                → <span class="chip {vClass(selImpact.after.verdict)}">{verdictText[selImpact.after.verdict]}</span>
              {:else}
                <span class="muted">· no cambia</span>
              {/if}
            </p>
          {/if}
        </div>
      {:else}
        <p class="small muted model">Abre un modelo en el Simulador para ver cómo cambia su veredicto.</p>
      {/if}

      <label class="wait small">Esperar a que se cierren
        <span class="num"><input type="number" min="1" max="120" bind:value={waitSecs} /> s</span>
      </label>
      {#if level === "maximum"}
        <label class="switch small"><input type="checkbox" checked disabled /> Plan de máximo rendimiento (o alto, si no existe)</label>
      {:else}
        <label class="switch small"><input type="checkbox" bind:checked={power} /> Plan de energía de alto rendimiento</label>
      {/if}
      {#if level === "maximum" && view}
        <label class="switch small"><input type="checkbox" bind:checked={visual} /> Quitar animaciones, transparencias y efectos visuales ({visualChanges.length} cambio{visualChanges.length === 1 ? "" : "s"})</label>
        {#if visual}
          <button class="btn ghost sm" onclick={() => (showVisual = !showVisual)}><Icon name="eye" size={13} /> {showVisual ? "Ocultar" : "Ver"} qué cambia</button>
          {#if showVisual}
            <ul class="vplan small">
              {#each view.preview.visual_plan as v (v.key)}
                <li class:same={!v.changes}><strong>{v.label}</strong>: {tweakText(v.current)}{#if v.changes}&nbsp;→ {tweakText(v.target)}{:else}&nbsp;(ya está){/if}
                  <div class="muted">{v.why}</div></li>
              {/each}
            </ul>
            {#if view.preview.not_touched.length}
              <p class="small muted">No se toca: {view.preview.not_touched.map(([k, why]) => `${k} (${why.replace(/[.;]+$/, "")})`).join("; ")}.</p>
            {/if}
          {/if}
          <p class="small muted">Antes de aplicarlo se guarda un punto de restauración de LLMCC (no es uno de Windows): «Restaurar» lo deja todo exactamente como estaba, también si LLMCC se cierra a medias.</p>
        {/if}
      {/if}
      {#if deep}
        <p class="small muted">Prioridad de llama-server: {level === "maximum" ? "alta" : "por encima de lo normal"}{app.running ? "" : " (al tener un modelo en marcha)"}</p>
        <label class="switch small" title={app.running ? "" : "Solo con un modelo en marcha"}>
          <input type="checkbox" bind:checked={reserveCore} disabled={!app.running} /> Dejar el primer núcleo al sistema (afinidad)
        </label>
        <p class="small muted">{authorized.length} servicio(s) autorizado(s){authorized.length ? `: ${authorized.filter((c) => c.info.state === "running").length} en marcha` : ""}</p>
      {:else}
        <label class="switch small" title={app.running ? "" : "Solo con un modelo en marcha"}>
          <input type="checkbox" bind:checked={raise} disabled={!app.running} /> Subir la prioridad de llama-server
        </label>
      {/if}

      <button class="btn primary wide" onclick={activate} disabled={busy || (!deep && !chosen.length && !power && !(raise && app.running))}>
        <Icon name="focus" size={15} /> {busy ? "Activando…" : chosen.length ? `Cerrar ${chosen.length} y activar ${focusLevelText[level]}` : `Activar ${focusLevelText[level]}`}
      </button>
      <p class="small muted">Se pide a cada ventana que se cierre (como al pulsar la X): la aplicación puede preguntar si guardar.</p>
    </section>

    {#if report}
      <section class="card result">
        <div class="card-title"><Icon name="check" /> Resultado</div>
        <p class="small">{focusLevelText[report.level]} · {report.closed.length} cerradas · {report.remaining.length} siguen abiertas · {report.refused.length} no se tocan</p>
        {#each report.closed as t}<p class="small"><span class="chip ok">cerrada</span> {t.name} · {t.pid}</p>{/each}
        {#if report.measure_before && report.measure_after}
          <p class="small">RAM libre {bytes(report.measure_before.ram_available, true)} → <strong>{bytes(report.measure_after.ram_available, true)}</strong>
            {#if report.measure_before.vram_available != null && report.measure_after.vram_available != null}
              · VRAM libre {bytes(report.measure_before.vram_available, true)} → <strong>{bytes(report.measure_after.vram_available, true)}</strong>
            {/if}
          </p>
        {/if}
        {#each report.services_stopped as n}<p class="small"><span class="chip ok">servicio parado</span> {n}</p>{/each}
        {#each report.services_refused as [n, why]}<p class="small"><span class="chip">servicio no parado</span> {n}: {why}</p>{/each}
        {#each report.visual as v}<p class="small"><span class="chip ok">visual</span> {v}</p>{/each}
        {#if report.snapshot}<p class="small muted">Punto de restauración: {fileName(report.snapshot)}</p>{/if}
        {#if report.priority}<p class="small muted">{report.priority}</p>{/if}
        {#if report.affinity}<p class="small muted">{report.affinity}</p>{/if}
        {#if report.gpu_users.length}
          <p class="small warn-text">Siguen usando la GPU:</p>
          {#each report.gpu_users.slice(0, 8) as g}
            <p class="small">{g.name} · {bytes(g.vram, true)}{#if g.protected} <span class="chip outline">protegido: {g.protected}</span>{/if}</p>
          {/each}
        {/if}
        {#each report.refused as [pid, why]}<p class="small"><span class="chip">no se toca</span> {why} · {pid}</p>{/each}
        {#if report.remaining.length}
          {#each report.remaining as t}<p class="small"><span class="chip warn">abierta</span> {t.name} · {t.pid}</p>{/each}
          {#if !confirmKill}
            <button class="btn danger sm" onclick={() => (confirmKill = true)} disabled={busy}><Icon name="stop" size={12} /> Terminar las que siguen abiertas…</button>
          {:else}
            <div class="confirm">
              <p class="small"><strong>¿Terminar {report.remaining.length} proceso(s) a la fuerza?</strong> Se pierde lo que no esté guardado.</p>
              <div class="row">
                <button class="btn danger sm" onclick={terminate} disabled={busy}>Sí, terminar</button>
                <button class="btn sm" onclick={() => (confirmKill = false)}>Cancelar</button>
              </div>
            </div>
          {/if}
        {/if}
      </section>
    {/if}

    <section class="card">
      <button class="btn ghost sm toggle" onclick={() => (showLog = !showLog)}><Icon name="file" size={14} /> Registro ({logs.length})</button>
      {#if showLog}
        <ul class="log small">
          {#each logs as l}<li><span class="muted">{ago(l.ts)}</span> {l.message}</li>{/each}
        </ul>
      {/if}
      <p class="small muted">Lo cerrado y su ruta: {pending.map((c) => fileName(c.exe)).join(", ") || "nada pendiente"}</p>
    </section>

    <section class="card">
      <button class="btn ghost sm toggle" onclick={() => (showHistory = !showHistory)}><Icon name="save" size={14} /> Puntos de restauración ({history.length})</button>
      {#if showHistory}
        <ul class="log small">
          {#each history as h (h.id)}
            <li>
              <span class="muted">{ago(h.started_at)}</span> {focusLevelText[h.level] ?? "Soft"} · {h.closed.length} app(s){h.visual_before ? " · efectos visuales" : ""}{h.power_before ? " · energía" : ""}
              {#if h.ended_at}<span class="chip outline">restaurado</span>{:else}<span class="chip warn">pendiente</span>{/if}
              {#if h.snapshot}<button class="btn icon sm ghost" title="Mostrar {fileName(h.snapshot)}" aria-label="Mostrar el archivo del punto" onclick={() => api.revealPath(h.snapshot!).catch((e) => app.fail(e))}><Icon name="folder" size={13} /></button>{/if}
            </li>
          {/each}
        </ul>
      {/if}
      {#if session}
        <button class="btn sm" onclick={restore} disabled={busy}><Icon name="refresh" size={13} /> Restaurar el último punto</button>
      {:else}
        <p class="small muted">Cada vez que activas Focus se guarda un punto (en la base de datos y en un JSON en %APPDATA%\LLMCC\focus) con el plan de energía, los efectos visuales, prioridades, servicios y las apps abiertas.</p>
      {/if}
    </section>
  </aside>
</div>

<style>
  .layout { display: grid; grid-template-columns: minmax(0, 1fr) 300px; gap: 14px; align-items: start; }
  .side { display: flex; flex-direction: column; gap: 14px; position: sticky; top: 0; }
  @media (max-width: 1240px) {
    .layout { grid-template-columns: 1fr; }
    .side { order: -1; position: static; display: grid; grid-template-columns: repeat(auto-fit, minmax(280px, 1fr)); align-items: start; }
  }
  .list { min-width: 0; overflow-x: auto; }
  .grow { flex: 1; min-width: 0; }

  .banner.admin { display: flex; align-items: center; gap: 10px; padding: 9px 12px; border-radius: 9px; margin-bottom: 14px; background: var(--warn-soft); color: var(--text); border: 1px solid color-mix(in srgb, var(--warn) 35%, transparent); }
  .banner.admin :global(svg) { color: var(--warn); flex: none; }
  .why { margin-top: 2px; }
  .vplan { list-style: none; margin: 4px 0; padding: 0; display: grid; gap: 6px; max-height: 260px; overflow: auto; }
  .vplan li.same { opacity: .6; }
  .banner.test { display: flex; align-items: center; gap: 8px; padding: 8px 12px; border-radius: 9px; margin-bottom: 14px; background: var(--accent-soft); color: var(--accent-strong); }
  .active { display: flex; align-items: center; gap: 14px; margin-bottom: 14px; border-color: color-mix(in srgb, var(--accent) 45%, var(--border)); }
  .active h2 { font-size: 15.5px; }
  .a-icon { width: 40px; height: 40px; border-radius: 11px; display: grid; place-items: center; background: var(--accent-soft); color: var(--accent-strong); flex: none; }
  .warn-text { color: var(--warn); margin-top: 2px; }
  .result { margin-bottom: 14px; display: flex; flex-direction: column; gap: 4px; }
  .side .result { margin-bottom: 0; }

  .tbl { width: 100%; font-size: 13px; }
  .tbl th:nth-child(2), .tbl td.app { text-align: left; }
  .tbl td { vertical-align: top; }
  .tbl td.chk { width: 28px; padding-right: 0; text-align: left; }
  .tbl tr.sel td { background: color-mix(in srgb, var(--accent) 6%, transparent); }
  .app strong { margin-right: 6px; }
  .app .chip { font-size: 10.5px; }
  .path { max-width: 360px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--mono, ui-monospace, monospace); font-size: 11px; margin-top: 2px; }
  .imp { margin-top: 4px; }
  .nowrap, .tbl td:nth-child(3), .tbl td:nth-child(4) { white-space: nowrap; }
  .imp .chip { font-size: 10.5px; }
  .seg.mini { padding: 2px; }
  .seg.mini button { height: 22px; padding: 0 8px; font-size: 11.5px; }
  .seg.mini button.saved::after { content: "•"; margin-left: 3px; color: var(--accent-strong); }
  .foot { margin-top: 10px; }
  .toggle { margin-top: 10px; }
  .prot { margin-top: 6px; }
  .prot .chip { font-size: 10.5px; }

  .figure { font-size: 26px; font-weight: 650; letter-spacing: -.01em; }
  .unit { font-size: 13px; color: var(--muted); font-weight: 500; }
  .model { margin: 10px 0; padding: 8px 10px; border-radius: 9px; background: var(--surface-2); display: flex; flex-direction: column; gap: 4px; }
  .wait { width: 100%; display: flex; align-items: center; justify-content: space-between; gap: 8px; margin: 8px 0; }
  .num { display: inline-flex; align-items: center; gap: 6px; }
  .num input { width: 64px; }
  .switch { margin: 6px 0; display: flex; }
  .wide { width: 100%; justify-content: center; margin: 12px 0 6px; }
  .confirm { margin-top: 6px; padding: 10px; border-radius: 9px; background: var(--bad-soft); display: flex; flex-direction: column; gap: 8px; }
  .row { display: flex; gap: 8px; }
  .level { width: 100%; margin: 2px 0 6px; }
  .level button { flex: 1; }
  .lhelp { margin-bottom: 6px; }
  .svc { margin-top: 18px; padding-top: 14px; border-top: 1px solid var(--border); }
  .svc .card-title { flex-wrap: wrap; }
  .svc .filter { margin-left: auto; width: 180px; }
  .log { list-style: none; margin: 8px 0; padding: 0; max-height: 240px; overflow: auto; display: flex; flex-direction: column; gap: 4px; }
</style>
