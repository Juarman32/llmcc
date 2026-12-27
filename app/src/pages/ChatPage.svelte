<script lang="ts">
  // Chat agéntico: conversaciones con historial, streaming, herramientas por
  // grupos, confirmación de cada acción que cambia algo y auditoría.
  import { onDestroy, onMount, tick, untrack } from "svelte";
  import { isWindowsDesktop } from "../lib/platform";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import { open } from "@tauri-apps/plugin-dialog";
  import { app } from "../lib/state.svelte";
  import {
    api, chatApi, type AgentEvent, type AgentMode, type AuditRow, type ChatConv, type ChatItem, type ChatServer, type LibraryEntry, type McpServer,
    type ChatSettings, type ToolGroup, type TurnStats,
  } from "../lib/api";
  import { ago } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import DiffView from "../lib/DiffView.svelte";
  import { renderMarkdown } from "../lib/markdown";
  import McpPanel from "../lib/McpPanel.svelte";

  type Tool = {
    id: string; name: string; summary: string; args: any;
    status: "running" | "confirm" | "ok" | "error" | "denied" | "rejected";
    output: string; decision: string; preview: string; reason: string;
  };
  type Item =
    | { kind: "user"; text: string }
    | { kind: "assistant"; text: string; reasoning: string }
    | { kind: "tool"; tool: Tool };

  const groupInfo: { id: ToolGroup; label: string; hint: string }[] = [
    { id: "files", label: "Archivos", hint: "listar, leer, buscar, crear, modificar, mover, borrar (a la Papelera)" },
    { id: "web", label: "Web", hint: "buscar, leer páginas, descargar" },
    { id: "terminal", label: "Terminal", hint: isWindowsDesktop() ? "PowerShell o cmd con tiempo límite" : "bash o sh con tiempo límite, sin sudo" },
    { id: "network", label: "Red", hint: "ping, puertos, DNS, peticiones HTTP" },
    { id: "ssh", label: "SSH", hint: "comandos en otros equipos con tus claves" },
    { id: "services", label: "Servicios", hint: "listar, arrancar y parar (administrador)" },
  ];
  const modes: { id: AgentMode; label: string; hint: string }[] = [
    { id: "read_only", label: "Solo lectura", hint: "No puede cambiar nada" },
    { id: "ask", label: "Preguntar", hint: "Confirmas cada acción que cambia algo" },
    { id: "auto", label: "Autónomo", hint: "Sin preguntar dentro de las carpetas permitidas; fuera, pregunta" },
  ];

  let convs = $state<ChatConv[]>([]);
  let current = $state<ChatConv | null>(null);
  let items = $state<Item[]>([]);
  let server = $state<ChatServer | null>(null);
  let costs = $state<Partial<Record<ToolGroup, number>>>({});
  let systemTokens = $state<number | null>(null);
  let used = $state<number | null>(null);
  let tokS = $state<number | null>(null);
  let running = $state(false);
  let draft = $state("");
  let error = $state<string | null>(null);
  let showAudit = $state(false);
  let showMcp = $state(false);
  let mcpServers = $state<McpServer[]>([]);
  let audit = $state<AuditRow[]>([]);
  let scroller: HTMLDivElement | undefined = $state();
  let unlisten: UnlistenFn[] = [];

  const settings = $derived(current?.settings ?? null);
  const toolsCost = $derived(settings ? settings.groups.reduce((a, g) => a + (costs[g] ?? 0), 0) : 0);
  const baseCost = $derived((systemTokens ?? 0) + toolsCost);
  const nCtx = $derived(server?.n_ctx ?? null);
  const shownUsed = $derived(used ?? baseCost);
  const pct = $derived(nCtx ? Math.min(100, (shownUsed / nCtx) * 100) : 0);
  const pending = $derived(items.some((i) => i.kind === "tool" && i.tool.status === "confirm"));

  // --- Modelo: elegir, arrancar o cambiar sin salir del chat ---
  let pick = $state("");
  /** El usuario ya eligió en el selector: la recomendación no lo cambia. */
  let userPicked = false;
  let pickProfile = $state<number | null>(null);
  let confirmSwitch = $state(false);
  let probing = $state(false);
  const candidates = $derived((app.library ?? []).filter((e) => !e.model.missing && !e.model.draft));
  const pickEntry = $derived(candidates.find((e) => e.model.path === pick) ?? null);
  const fits = (e: LibraryEntry) => !e.fit || !["vram_overflow", "not_recommended"].includes(e.fit.assessment.verdict);
  /** El que mejor pasó la prueba de herramientas entre los que caben (a igualdad, el más rápido). */
  const recommended = $derived.by(() => {
    let best: LibraryEntry | null = null;
    for (const e of candidates) {
      const p = app.probes[e.model.path];
      if (!p || !fits(e)) continue;
      const b = best && app.probes[best.model.path];
      const r = p.passed / p.total, rb = b ? b.passed / b.total : -1;
      if (!b || r > rb || (r === rb && (p.tok_s ?? 0) > (b.tok_s ?? 0))) best = e;
    }
    return best;
  });
  const nameOf = (e: LibraryEntry) => e.model.name ?? e.model.path.split(/[\\/]/).pop() ?? e.model.path;
  function optionLabel(e: LibraryEntry) {
    const p = app.probes[e.model.path];
    return nameOf(e) + (p ? ` · agente ${p.passed}/${p.total}` : "") + (e === recommended ? " ★" : "") + (fits(e) ? "" : " · no cabe");
  }
  const runningName = $derived(server ? (candidates.find((e) => e.model.path === server!.path) ? nameOf(candidates.find((e) => e.model.path === server!.path)!) : server.model ?? "modelo") : null);
  const starting = $derived(app.busy || (app.engine != null && ["starting", "loading"].includes(app.engine.state.state)));

  // Al cambiar el modelo en marcha, el selector lo sigue; si no hay ninguno,
  // propone el recomendado. No pisa lo que elija el usuario mientras tanto.
  const serverPath = $derived(server?.path ?? null);
  const firstPath = $derived((recommended ?? candidates[0])?.model.path ?? null);
  $effect(() => {
    const path = serverPath;
    untrack(() => { if (path) pick = path; });
  });
  $effect(() => {
    const first = firstPath;
    untrack(() => { if (!userPicked && !serverPath && first) pick = first; });
  });
  $effect(() => { void pick; pickProfile = pickEntry?.profiles.length === 1 ? pickEntry.profiles[0].id : null; confirmSwitch = false; });

  async function loadModel() {
    if (!pickEntry) return;
    if (server && !confirmSwitch) { confirmSwitch = true; return; }
    confirmSwitch = false;
    error = null;
    if (running && current) await chatApi.cancel(current.id).catch(() => {});
    if (app.running) await app.stop();
    const prof = pickEntry.profiles.find((p) => p.id === pickProfile) ?? null;
    await app.startWith(pickEntry.model.path, prof, true);
    if (app.error) error = app.error;
  }

  async function runProbe() {
    probing = true; error = null;
    try {
      const r = await chatApi.probeRun(true);
      await app.loadProbes();
      error = null;
      app.notice = `Prueba de herramientas: ${r.passed}/${r.total}.`;
    } catch (e) { error = String(e); }
    probing = false;
  }

  async function refreshServer() {
    server = await chatApi.server().catch(() => null);
    if (server) {
      const c = await chatApi.toolCosts().catch(() => []);
      costs = Object.fromEntries(c);
    }
  }
  async function refreshSystemTokens() {
    systemTokens = settings && server ? await chatApi.systemTokens(settings).catch(() => null) : null;
  }

  async function loadConvs() {
    convs = await chatApi.list().catch((e) => { app.fail(e); return []; });
  }

  function fromHistory(list: ChatItem[]): Item[] {
    const out: Item[] = [];
    const byId = new Map<string, Tool>();
    for (const { message: m, meta } of list) {
      if (m.role === "user") out.push({ kind: "user", text: m.content ?? "" });
      else if (m.role === "assistant") {
        if (m.content) out.push({ kind: "assistant", text: m.content, reasoning: "" });
        for (const c of m.tool_calls ?? []) {
          let args: any = {};
          try { args = JSON.parse(c.function.arguments || "{}"); } catch { /* texto tal cual */ }
          const summary = Object.values(args ?? {}).map((v) => (typeof v === "string" ? v : JSON.stringify(v))).join(" · ").slice(0, 160);
          const t: Tool = { id: c.id, name: c.function.name, summary, args, status: "ok", output: "", decision: "", preview: "", reason: "" };
          byId.set(c.id, t);
          out.push({ kind: "tool", tool: t });
        }
      } else if (m.role === "tool") {
        const t = byId.get(m.tool_call_id);
        if (t) {
          t.output = String(m.content ?? "").replace(/^<<<externo>>>\n|\n<<<fin externo>>>$/g, "");
          t.decision = meta?.decision ?? "";
          t.status = meta ? (meta.ok ? "ok" : meta.decision === "denied" ? "denied" : meta.decision === "rejected" ? "rejected" : "error") : "ok";
        }
      }
    }
    return out;
  }

  async function select(c: ChatConv) {
    current = c;
    used = null; tokS = null; error = null;
    items = fromHistory(await chatApi.messages(c.id).catch(() => []));
    await refreshSystemTokens();
    scrollDown();
  }

  async function newConv() {
    const base: ChatSettings = current?.settings
      ? { ...current.settings }
      : { mode: "ask", allowed: [], groups: ["files"], search: { kind: "duck_duck_go" }, temperature: null };
    const id = await chatApi.create(base);
    await loadConvs();
    const c = convs.find((x) => x.id === id);
    if (c) await select(c);
  }

  async function removeConv(c: ChatConv) {
    await chatApi.remove(c.id).catch((e) => app.fail(e));
    if (current?.id === c.id) { current = null; items = []; }
    await loadConvs();
  }

  async function saveSettings(s: ChatSettings) {
    if (!current) return;
    current = { ...current, settings: s };
    await chatApi.update(current.id, null, s).catch((e) => app.fail(e));
    convs = convs.map((c) => (c.id === current!.id ? current! : c));
    await refreshSystemTokens();
  }
  const setMode = (m: AgentMode) => settings && saveSettings({ ...settings, mode: m });
  const toggleGroup = (g: ToolGroup) =>
    settings && saveSettings({ ...settings, groups: settings.groups.includes(g) ? settings.groups.filter((x) => x !== g) : [...settings.groups, g] });
  async function addFolder() {
    const p = await open({ directory: true, multiple: false });
    if (typeof p === "string" && settings && !settings.allowed.includes(p)) await saveSettings({ ...settings, allowed: [...settings.allowed, p] });
  }
  const toggleMcp = (n: string) => {
    if (!settings) return;
    const cur = settings.mcp ?? [];
    saveSettings({ ...settings, mcp: cur.includes(n) ? cur.filter((x) => x !== n) : [...cur, n] });
  };
  const removeFolder = (p: string) => settings && saveSettings({ ...settings, allowed: settings.allowed.filter((x) => x !== p) });

  function scrollDown() {
    tick().then(() => scroller?.scrollTo({ top: scroller.scrollHeight }));
  }

  function lastAssistant(): { kind: "assistant"; text: string; reasoning: string } {
    const last = items[items.length - 1];
    if (last?.kind === "assistant") return last;
    const n = { kind: "assistant" as const, text: "", reasoning: "" };
    items.push(n);
    return items[items.length - 1] as typeof n;
  }
  function toolById(id: string): Tool | undefined {
    for (let i = items.length - 1; i >= 0; i--) {
      const it = items[i];
      if (it.kind === "tool" && it.tool.id === id) return it.tool;
    }
  }

  function onEvent(e: AgentEvent) {
    switch (e.type) {
      case "text": lastAssistant().text += e.delta; break;
      case "reasoning": lastAssistant().reasoning += e.delta; break;
      case "tool_start":
        items.push({ kind: "tool", tool: { id: e.id, name: e.name, summary: e.summary, args: e.args, status: "running", output: "", decision: "", preview: "", reason: "" } });
        break;
      case "confirm": {
        const t = toolById(e.id);
        if (t) { t.status = "confirm"; t.preview = e.preview; t.reason = e.reason; t.summary = e.summary; }
        break;
      }
      case "tool_end": {
        const t = toolById(e.id);
        if (t) {
          t.output = e.output.replace(/^<<<externo>>>\n|\n<<<fin externo>>>$/g, "");
          t.decision = e.decision;
          t.status = e.ok ? "ok" : e.decision === "denied" ? "denied" : e.decision === "rejected" ? "rejected" : "error";
        }
        break;
      }
      case "stats":
        used = e.prompt_tokens + e.completion_tokens;
        if (e.tok_s > 0) tokS = e.tok_s;
        break;
    }
    scrollDown();
  }

  async function send() {
    const text = draft.trim();
    if (!text || running || !current) return;
    if (!server) { error = "No hay ningún modelo en marcha: inicia uno desde la Biblioteca."; return; }
    error = null;
    items.push({ kind: "user", text });
    draft = "";
    running = true;
    scrollDown();
    try { await chatApi.send(current.id, text); }
    catch (e) { running = false; error = String(e); }
  }
  async function cancel() { if (current) await chatApi.cancel(current.id).catch(() => {}); }
  async function decide(t: Tool, allow: boolean) {
    await chatApi.confirm(t.id, allow).catch((e) => app.fail(e));
    t.status = allow ? "running" : "rejected";
  }
  /** Botón «Copiar» de los bloques de código y enlaces (se abren en el navegador). */
  async function onMsgsClick(e: MouseEvent) {
    const t = e.target as HTMLElement;
    const copy = t.closest("button.copy");
    if (copy) {
      const code = copy.parentElement?.querySelector("code")?.textContent ?? "";
      await navigator.clipboard.writeText(code).catch(() => {});
      copy.textContent = "Copiado";
      setTimeout(() => (copy.textContent = "Copiar"), 1500);
      return;
    }
    const a = t.closest("a[data-ext]") as HTMLAnchorElement | null;
    if (a) {
      e.preventDefault();
      await api.openUrl(a.getAttribute("href") ?? "").catch((err) => app.fail(err));
    }
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); send(); }
  }
  async function toggleAudit() {
    showAudit = !showAudit;
    if (showAudit) audit = await chatApi.audit(200).catch(() => []);
  }

  onMount(async () => {
    unlisten.push(await listen<{ conv: number; event: AgentEvent }>("agent-event", (ev) => {
      if (ev.payload.conv === current?.id) onEvent(ev.payload.event);
    }));
    unlisten.push(await listen<{ conv: number; error: string | null; stats: TurnStats | null }>("agent-end", (ev) => {
      if (ev.payload.conv !== current?.id) return;
      running = false;
      if (ev.payload.error && ev.payload.error !== "cancelado") error = ev.payload.error;
      if (ev.payload.error === "cancelado") error = "Cancelado.";
      loadConvs();
      if (showAudit) chatApi.audit(200).then((a) => (audit = a)).catch(() => {});
    }));
    await refreshServer();
    if (!app.library) { if (!app.hw) await app.loadHardware(); await app.loadLibrary(); }
    void app.loadProbes();
    mcpServers = await chatApi.mcpServers().catch(() => []);
    await loadConvs();
    if (convs.length) await select(convs[0]);
  });
  onDestroy(() => unlisten.forEach((u) => u()));

  // Al cambiar de modelo, se vuelve a medir.
  const engineState = $derived(app.engine?.state.state ?? null);
  $effect(() => { void engineState; refreshServer().then(refreshSystemTokens); });

  const statusText: Record<Tool["status"], string> = {
    running: "en curso", confirm: "esperando tu confirmación", ok: "hecho", error: "error", denied: "denegado por la política", rejected: "denegado por ti",
  };
  const decisionText: Record<string, string> = {
    allowed: "permitido", confirmed: "confirmado por ti", rejected: "denegado por ti", denied: "bloqueado por la política",
  };
  const looksDiff = (s: string) => s.startsWith("--- ");
  const ctxK = (n: number) => `${Math.round(n / 1024)}K`;
  const k = (n: number) => (n >= 1000 ? `${(n / 1000).toFixed(1)}K` : String(n));
</script>

<div class="chat">
  <aside class="convs">
    <button class="btn primary" onclick={newConv}><Icon name="plus" size={14} /> Nueva conversación</button>
    <ul>
      {#each convs as c (c.id)}
        <li class:on={current?.id === c.id}>
          <button class="conv" onclick={() => select(c)} title={c.title}>
            <span class="t">{c.title}</span>
            <span class="muted small">{ago(c.updated_at)}</span>
          </button>
          <button class="btn icon sm ghost del" onclick={() => removeConv(c)} aria-label="Borrar «{c.title}»" title="Borrar conversación"><Icon name="trash" size={13} /></button>
        </li>
      {/each}
    </ul>
    <button class="btn sm ghost" class:on={showAudit} onclick={toggleAudit}><Icon name="info" size={13} /> Auditoría</button>
  </aside>

  <section class="main">
    {#if !current}
      <div class="card empty">
        <Icon name="chat" size={28} />
        <strong>Chat local con herramientas</strong>
        <p class="muted">Habla con el modelo que tengas en marcha. Puede leer y cambiar archivos, buscar en la web o usar la terminal,
          siempre dentro de lo que permitas: tú eliges el modo, las carpetas y qué herramientas tiene.</p>
        <button class="btn primary" onclick={newConv}><Icon name="plus" size={14} /> Empezar</button>
      </div>
    {:else if settings}
      {#if confirmSwitch && server && pickEntry}
        <div class="switch card">
          <Icon name="alert" size={15} />
          <span>Ya hay otro modelo cargado: <strong>{runningName}</strong>. Se detendrá para cargar <strong>{nameOf(pickEntry)}</strong>{running ? " y se cancelará la respuesta en curso" : ""}.</span>
          <button class="btn sm primary" onclick={loadModel}>Cambiar de modelo</button>
          <button class="btn sm ghost" onclick={() => { confirmSwitch = false; if (server) pick = server.path; }}>Cancelar</button>
        </div>
      {/if}
      <header class="bar">
        <div class="row1">
          <div class="picker">
            <span class="dot" class:ok={!!server && !starting} class:busy={starting} title={server ? `En marcha: ${runningName}` : starting ? "Cargando…" : "Sin modelo"}></span>
            {#if candidates.length}
              <select class="input sm" bind:value={pick} aria-label="Modelo" disabled={starting} onchange={() => (userPicked = true)}>
                {#each candidates as e (e.model.id)}<option value={e.model.path}>{optionLabel(e)}</option>{/each}
              </select>
              {#if pickEntry && pickEntry.profiles.length}
                <select class="input sm" bind:value={pickProfile} aria-label="Perfil" disabled={starting}>
                  <option value={null}>Por defecto</option>
                  {#each pickEntry.profiles as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
                </select>
              {/if}
              {#if starting}
                <span class="small muted">Cargando…</span>
              {:else if !server || pick !== server.path}
                <button class="btn sm primary" disabled={!pickEntry || !app.serverPath} onclick={loadModel}
                  title={!app.serverPath ? "Elige llama-server en el Simulador" : ""}>
                  <Icon name="play" size={13} /> {server ? "Cambiar" : "Cargar"}</button>
              {:else if !app.probes[server.path]}
                <button class="btn sm" disabled={probing || running} onclick={runProbe}
                  title="Siete casos en una carpeta temporal (≈1 min): cuánto se puede fiar el chat de este modelo con herramientas">
                  <Icon name="check" size={13} /> {probing ? "Probando…" : "Probar herramientas"}</button>
              {/if}
            {:else}
              <span class="small muted">La Biblioteca está vacía: <button class="link" onclick={() => (app.page = "library")}>añade modelos</button></span>
            {/if}
          </div>
          <div class="seg" role="radiogroup" aria-label="Modo">
            {#each modes as m}
              <button role="radio" aria-checked={settings.mode === m.id} class:on={settings.mode === m.id} title={m.hint} onclick={() => setMode(m.id)}>{m.label}</button>
            {/each}
          </div>
          {#if nCtx}
            <div class="ctx" title="Prompt de sistema {k(systemTokens ?? 0)} + herramientas {k(toolsCost)}{used != null ? ` · conversación hasta ahora ${k(used)}` : ''}">
              <div class="ctxbar"><span class="base" style="width: {Math.min(100, (baseCost / nCtx) * 100)}%"></span><span class="conv" style="width: {Math.max(0, pct - (baseCost / nCtx) * 100)}%"></span></div>
              <span class="small muted">{k(shownUsed)} / {ctxK(nCtx)} ctx{#if tokS} · {tokS.toFixed(0)} tok/s{/if}</span>
            </div>
          {/if}
        </div>
        <div class="row2">
          {#each groupInfo as g}
            <button class="chip tg" class:on={settings.groups.includes(g.id)} title={g.hint} onclick={() => toggleGroup(g.id)}>
              {g.label}{#if costs[g.id]} <span class="cost">+{k(costs[g.id]!)}</span>{/if}
            </button>
          {/each}
          <span class="sep"></span>
          <span class="small muted">Carpetas:</span>
          {#each settings.allowed as p}
            <span class="chip folder" title={p}>{p.split(/[\\/]/).filter(Boolean).pop()}<button onclick={() => removeFolder(p)} aria-label="Quitar {p}"><Icon name="x" size={11} /></button></span>
          {:else}
            <span class="small muted">ninguna (todo pregunta)</span>
          {/each}
          <button class="btn icon sm ghost" onclick={addFolder} aria-label="Añadir carpeta permitida" title="Añadir carpeta permitida"><Icon name="plus" size={13} /></button>
          <span class="sep"></span>
          {#each mcpServers as m (m.name)}
            <button class="chip tg" class:on={(settings.mcp ?? []).includes(m.name)} title="Servidor MCP: {[m.command, ...m.args].join(' ')}" onclick={() => toggleMcp(m.name)}>MCP {m.name}</button>
          {/each}
          <button class="btn sm ghost" class:on={showMcp} onclick={() => (showMcp = !showMcp)} title="Configurar servidores MCP"><Icon name="link" size={13} /> MCP</button>
        </div>
      </header>
      {#if showMcp}<McpPanel bind:servers={mcpServers} onclose={() => (showMcp = false)} />{/if}

      {#if showAudit}
        <div class="card audit">
          <div class="card-title"><Icon name="info" /> Auditoría <span class="muted small">· cada herramienta usada, con su decisión (los secretos se ocultan)</span></div>
          <table class="small">
            <thead><tr><th>Cuándo</th><th>Herramienta</th><th>Qué</th><th>Decisión</th><th>ms</th></tr></thead>
            <tbody>
              {#each audit as a (a.id)}
                <tr class:bad={!a.ok}><td>{ago(a.at)}</td><td class="mono">{a.tool}</td><td title={a.args}>{a.summary}</td><td>{decisionText[a.decision] ?? a.decision}</td><td>{a.ms}</td></tr>
              {:else}<tr><td colspan="5" class="muted">Sin registros todavía.</td></tr>{/each}
            </tbody>
          </table>
        </div>
      {/if}

      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div class="msgs" bind:this={scroller} onclick={onMsgsClick}>
        {#each items as it, i (i)}
          {#if it.kind === "user"}
            <div class="msg user" translate="no"><p>{it.text}</p></div>
          {:else if it.kind === "assistant"}
            <div class="msg bot">
              {#if it.reasoning}<details class="think"><summary class="small muted">Razonamiento</summary><p class="small" translate="no">{it.reasoning}</p></details>{/if}
              {#if it.text}<div class="md" translate="no">{@html renderMarkdown(it.text)}</div>{/if}
            </div>
          {:else}
            {@const t = it.tool}
            <div class="tool {t.status}">
              <div class="th">
                <Icon name={t.status === "ok" ? "check" : t.status === "confirm" ? "alert" : t.status === "running" ? "refresh" : "x"} size={13} />
                <span class="mono name">{t.name}</span>
                <span class="sum">{t.summary}</span>
                <span class="small muted st">{statusText[t.status]}</span>
              </div>
              {#if t.status === "confirm"}
                <p class="small reason">Pide confirmación: {t.reason}.</p>
                {#if t.preview}
                  {#if looksDiff(t.preview)}<DiffView text={t.preview} />{:else}<pre class="preview">{t.preview}</pre>{/if}
                {/if}
                <div class="actions">
                  <button class="btn sm primary" onclick={() => decide(t, true)}><Icon name="check" size={13} /> Permitir</button>
                  <button class="btn sm" onclick={() => decide(t, false)}><Icon name="x" size={13} /> Denegar</button>
                </div>
              {:else if t.output}
                <details>
                  <summary class="small muted">Resultado</summary>
                  <pre class="out">{t.output}</pre>
                </details>
              {/if}
            </div>
          {/if}
        {/each}
        {#if running && !pending}<p class="small muted typing">Pensando…</p>{/if}
        {#if error}<p class="small err"><Icon name="alert" size={13} /> {error}</p>{/if}
      </div>

      <form class="composer" onsubmit={(e) => { e.preventDefault(); send(); }}>
        <textarea class="input" rows="2" bind:value={draft} onkeydown={onKey} disabled={!server}
          placeholder={server ? "Escribe… (Intro envía, Mayús+Intro salto de línea)" : "Inicia un modelo para chatear"}></textarea>
        {#if running}
          <button type="button" class="btn" onclick={cancel}><Icon name="stop" size={14} /> Cancelar</button>
        {:else}
          <button type="submit" class="btn primary" disabled={!draft.trim() || !server}><Icon name="play" size={13} /> Enviar</button>
        {/if}
      </form>
    {/if}
  </section>
</div>

<style>
  .chat { display: grid; grid-template-columns: 230px minmax(0, 1fr); gap: 14px; height: calc(100vh - 56px); min-height: 0; }
  .convs { display: flex; flex-direction: column; gap: 8px; min-height: 0; }
  .convs ul { list-style: none; margin: 0; padding: 0; overflow: auto; flex: 1; display: flex; flex-direction: column; gap: 2px; }
  .convs li { display: flex; align-items: center; border-radius: 8px; }
  .convs li.on, .convs li:hover { background: var(--surface-3); }
  .conv { flex: 1; min-width: 0; display: flex; flex-direction: column; align-items: flex-start; gap: 1px; padding: 6px 8px; background: none; border: 0; color: var(--text); cursor: pointer; text-align: left; }
  .conv .t { width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 13px; }
  .del { opacity: 0; }
  .convs li:hover .del { opacity: 1; }
  .btn.on { border-color: var(--accent); color: var(--accent-strong); }
  .main { display: flex; flex-direction: column; gap: 10px; min-height: 0; min-width: 0; }
  .empty { display: flex; flex-direction: column; align-items: center; gap: 8px; padding: 40px; text-align: center; margin: auto 0; }
  .empty p { max-width: 520px; }
  .bar { display: flex; flex-direction: column; gap: 8px; padding-bottom: 8px; border-bottom: 1px solid var(--border); }
  .row1, .row2 { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .picker { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .picker select { max-width: 330px; }
  .dot.busy { background: var(--warn); }
  .switch { display: flex; align-items: center; gap: 10px; padding: 8px 12px; border-color: var(--warn); }
  .switch span { flex: 1; font-size: 13px; }
  .switch :global(svg) { color: var(--warn); flex: none; }
  .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--muted); display: inline-block; }
  .dot.ok { background: var(--ok); }
  .link { background: none; border: 0; padding: 0; color: var(--accent-strong); cursor: pointer; font: inherit; }
  .ctx { margin-left: auto; display: flex; align-items: center; gap: 8px; }
  .ctxbar { width: 140px; height: 7px; border-radius: 4px; background: var(--surface-3); overflow: hidden; display: flex; }
  .ctxbar .base { background: var(--warn); height: 100%; }
  .ctxbar .conv { background: var(--accent); height: 100%; border-left: 2px solid var(--surface); }
  .tg { cursor: pointer; border: 1px solid var(--border); background: transparent; color: var(--muted); }
  .tg.on { background: var(--accent-soft); color: var(--accent-strong); border-color: transparent; }
  .cost { opacity: .75; font-size: 10.5px; }
  .sep { width: 1px; height: 18px; background: var(--border); }
  .folder { display: inline-flex; align-items: center; gap: 4px; }
  .folder button { background: none; border: 0; padding: 0; color: inherit; cursor: pointer; display: inline-flex; }
  .audit { max-height: 220px; overflow: auto; }
  .audit table { width: 100%; border-collapse: collapse; }
  .audit td, .audit th { text-align: left; padding: 3px 6px; border-bottom: 1px solid var(--border); }
  .audit tr.bad td { color: var(--bad); }
  .msgs { flex: 1; min-height: 0; overflow: auto; display: flex; flex-direction: column; gap: 10px; padding-right: 4px; }
  .msg p { margin: 0; white-space: pre-wrap; word-break: break-word; line-height: 1.5; }
  .msg.user { align-self: flex-end; max-width: 78%; background: var(--accent-soft); padding: 8px 12px; border-radius: 12px 12px 2px 12px; }
  .msg.bot { max-width: 92%; }
  .think { margin-bottom: 4px; }
  .md { line-height: 1.55; word-break: break-word; }
  .md :global(p) { margin: 0 0 .55em; }
  .md :global(p:last-child) { margin-bottom: 0; }
  .md :global(h3), .md :global(h4), .md :global(h5), .md :global(h6) { margin: .8em 0 .35em; font-size: 14.5px; }
  .md :global(ul), .md :global(ol) { margin: .2em 0 .6em; padding-left: 1.4em; }
  .md :global(li) { margin: .15em 0; }
  .md :global(code) { font-family: var(--mono, ui-monospace, monospace); font-size: 12.5px; background: var(--surface-3); padding: 1px 5px; border-radius: 5px; }
  .md :global(.code) { position: relative; margin: .4em 0 .7em; border: 1px solid var(--border); border-radius: 8px; background: var(--bg); }
  .md :global(.code pre) { margin: 0; padding: 10px 12px; overflow: auto; max-height: 420px; }
  .md :global(.code pre code) { background: none; padding: 0; white-space: pre; }
  .md :global(.code .lang) { position: absolute; top: 4px; left: 10px; font-size: 10.5px; color: var(--muted); }
  .md :global(.code .lang + .copy + pre) { padding-top: 22px; }
  .md :global(.copy) { position: absolute; top: 4px; right: 6px; font: inherit; font-size: 11px; padding: 2px 8px; border-radius: 6px; border: 1px solid var(--border); background: var(--surface); color: var(--muted); cursor: pointer; }
  .md :global(.copy:hover) { color: var(--text); }
  .md :global(.table) { overflow: auto; margin: .4em 0 .7em; }
  .md :global(table) { border-collapse: collapse; font-size: 13px; }
  .md :global(th), .md :global(td) { border: 1px solid var(--border); padding: 4px 10px; text-align: left; }
  .md :global(th) { background: var(--surface-3); }
  .md :global(blockquote) { margin: .4em 0; padding: 2px 10px; border-left: 3px solid var(--border); color: var(--muted); }
  .md :global(hr) { border: 0; border-top: 1px solid var(--border); margin: .8em 0; }
  .md :global(a) { color: var(--accent-strong); }
  .think p { color: var(--muted); }
  .tool { border: 1px solid var(--border); border-radius: 10px; padding: 7px 10px; background: var(--surface); max-width: 92%; }
  .tool.confirm { border-color: var(--warn); }
  .tool.error, .tool.denied { border-color: color-mix(in srgb, var(--bad) 50%, var(--border)); }
  .th { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .th :global(svg) { flex: none; }
  .tool.ok .th :global(svg) { color: var(--ok); }
  .tool.confirm .th :global(svg) { color: var(--warn); }
  .tool.error .th :global(svg), .tool.denied .th :global(svg), .tool.rejected .th :global(svg) { color: var(--bad); }
  .name { font-size: 12px; color: var(--accent-strong); }
  .sum { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 13px; }
  .st { flex: none; }
  .reason { margin: 6px 0; color: var(--warn); }
  .preview, .out { margin: 6px 0 0; padding: 8px 10px; border-radius: 8px; background: var(--bg); border: 1px solid var(--border); max-height: 260px; overflow: auto; font-size: 12px; white-space: pre-wrap; word-break: break-all; }
  .actions { display: flex; gap: 8px; margin-top: 6px; }
  details summary { cursor: pointer; margin-top: 4px; }
  .typing { margin: 0; }
  .err { color: var(--bad); display: flex; gap: 6px; align-items: center; margin: 0; }
  .composer { display: flex; gap: 8px; align-items: flex-end; }
  .composer textarea { flex: 1; resize: vertical; min-height: 44px; max-height: 200px; font: inherit; }
</style>
