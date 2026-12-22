<script lang="ts">
  import { locale } from "../i18n";
  import { onDestroy, onMount } from "svelte";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import { open } from "@tauri-apps/plugin-dialog";
  import { app } from "../lib/state.svelte";
  import {
    api, strataApi, type StrataInfo, type StrataLaunchOptions, type StrataPlan, type StrataScan,
    type StrataTelemetry, type StrataCatalog, type StrataCatalogRow, type StrataAlias, type HermesPlan, type HermesChange, type StrataInstalledModel, type StrataScanBuild,
    hermesApi,
  } from "../lib/api";
  import DiffView from "../lib/DiffView.svelte";
  import { bytes, tpsTier } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import CopyButton from "../lib/CopyButton.svelte";

  // ---- Instalación ----
  let info = $state<StrataInfo | null>(null);
  /** El servidor en marcha no es de `strata launch` (no se puede parar desde aquí). */
  let external = $state(false);
  let loadingInfo = $state(false);
  async function refresh(checkLatest = false) {
    loadingInfo = true;
    try {
      const i = await strataApi.info(checkLatest);
      // Un servidor que no arrancó `strata launch` desde aquí (la app de Strata, otra consola):
      // se le reconoce por su telemetría en el puerto elegido.
      external = false;
      if (i.installed && !i.running.length && opts.port) {
        const url = `http://127.0.0.1:${opts.port}`;
        const t = await strataApi.telemetry(url).catch(() => null);
        if (t?.instance?.server === "strata") {
          i.running = [{ name: `puerto ${opts.port}`, state: "ready", port: opts.port, url }];
          external = true;
        }
      }
      info = i;
    } catch (e) { app.fail(e); }
    loadingInfo = false;
  }

  // Avance de las tareas largas (actualizar, arrancar): líneas de Strata.
  let busy = $state<null | "update" | "start" | "stop" | "plan">(null);
  let lines = $state<string[]>([]);
  let unlisten: UnlistenFn | null = null;
  const pct = $derived.by(() => {
    const m = lines.at(-1)?.match(/(\d{1,3})%/);
    return m ? Math.min(100, Number(m[1])) : null;
  });

  async function update() {
    busy = "update";
    lines = [];
    try {
      const r = await strataApi.update();
      const nothing = /up to date/i.test(r) && !/download|install|switch/i.test(r);
      app.notice = !info?.installed ? "Strata instalado." : nothing ? "Strata ya estaba al día: no ha cambiado nada." : "Strata actualizado.";
      lines = [...lines, r];
    } catch (e) { app.fail(e); }
    busy = null;
    await refresh(true);
  }

  // ---- Configurador ----
  const KEY = "strataOpts";
  const saved = (() => { try { return JSON.parse(localStorage.getItem(KEY) ?? "null"); } catch { return null; } })();
  let mode = $state<"files" | "catalog">(saved?.mode ?? "files");
  let opts = $state<StrataLaunchOptions>({
    model_path: app.strataModelPath ?? saved?.model_path ?? null,
    model: saved?.model ?? null, family: saved?.family ?? null,
    context: saved?.context ?? "32k", kv: saved?.kv ?? null, vision: saved?.vision ?? "off",
    mtp: saved?.mtp ?? null, thinking: saved?.thinking ?? null, parallel: saved?.parallel ?? null,
    port: saved?.port ?? 8090,
  });
  app.strataModelPath = null;
  $effect(() => { localStorage.setItem(KEY, JSON.stringify({ ...$state.snapshot(opts), mode })); });

  // Catálogo de Strata para este PC (qué compilaciones acepta y si caben).
  let catalog = $state<StrataCatalog | null>(null);
  const families = $derived.by(() => {
    const m = new Map<string, { id: string; title: string; rows: StrataCatalogRow[] }>();
    for (const r of catalog?.rows ?? []) {
      if (r.custom) continue;
      const f = m.get(r.family) ?? { id: r.family, title: r.family_title ?? r.family, rows: [] };
      f.rows.push(r);
      m.set(r.family, f);
    }
    return [...m.values()];
  });
  const famRows = $derived(families.find((f) => f.id === opts.family)?.rows ?? []);
  function fitText(r: StrataCatalogRow) {
    return r.words === "fits" ? "cabe" : r.words === "may run slower" ? "cabe, más lento (usa más RAM/SSD)" : (r.words ?? "");
  }
  // Arquitectura del GGUF → familia de Strata (para decir qué cuantizaciones sí acepta).
  const ARCH_FAMILY: Record<string, string> = { qwen4exp: "qwen4-35b-a3b", qwen35moe: "qwen36" };

  // ---- Qué modelos sirve Strata ----
  // 1) Los instalados en Strata (descargados del catálogo o ya preparados).
  let installed = $state<StrataInstalledModel[]>([]);
  async function loadInstalled() { installed = await strataApi.installed().catch(() => installed); }
  /** Fila del catálogo de un modelo instalado (`<familia>-<compilación>`). */
  function rowOf(id: string) {
    return catalog?.rows.find((r) => `${r.family}-${r.model}`.toLowerCase() === id.toLowerCase()) ?? null;
  }
  const installedRows = $derived(installed.map((m) => ({ m, r: rowOf(m.id) })));
  // 2) Tus GGUF (carpetas de la Biblioteca) que Strata acepta, según su `strata scan`.
  type Accepted = { path: string; build: StrataScanBuild };
  let accepted = $state<Accepted[] | null>(null);
  let libCount = $state(0);
  const libDirs = $derived([...new Set((app.library ?? []).map((e) => e.model.path.replace(/[\\/][^\\/]*$/, "")))]);
  let scannedKey = "";
  $effect(() => {
    const dirs = libDirs, ok = installedOk;
    const key = dirs.join("|");
    if (!ok || !dirs.length || key === scannedKey) return;
    scannedKey = key;
    libCount = (app.library ?? []).length;
    strataApi.scanDirs(dirs).then((scans) => {
      const out: Accepted[] = [];
      for (const sc of scans) for (const b of sc.builds) {
        if (!b.can_start || !b.files.length) continue;
        const main = b.files.find((f) => /shard1|model/.test(f.role)) ?? b.files[0];
        if (!out.some((a) => norm(a.path) === norm(main.path))) out.push({ path: main.path, build: b });
      }
      accepted = out;
    }).catch(() => (accepted = []));
  });
  // Los que ya están instalados no se repiten como «tus GGUF».
  const acceptedFree = $derived((accepted ?? []).filter((a) => !installed.some((m) => m.id.toLowerCase() === `${a.build.family}-${a.build.model}`.toLowerCase())));
  onMount(() => { if (!app.library) app.loadLibrary(); });
  /** Valor del selector: `strata:<id>` (instalado) o la ruta del GGUF. */
  const selValue = $derived(opts.model_path ?? (opts.family && opts.model ? `strata:${opts.family}-${opts.model}`.toLowerCase() : ""));
  function choose(v: string) {
    if (v.startsWith("strata:")) {
      const r = rowOf(v.slice(7));
      opts.model_path = null;
      opts.family = r?.family ?? null;
      opts.model = r?.model ?? null;
    } else {
      opts.model_path = v || null;
      opts.family = null; opts.model = null;
    }
  }

  async function pickFile() {
    const f = await open({ multiple: false, filters: [{ name: "GGUF", extensions: ["gguf"] }] });
    if (typeof f === "string") opts.model_path = f;
  }

  // ¿Strata puede usar estos archivos? (`strata scan`, solo lectura)
  let scan = $state<StrataScan | null>(null);
  let scanning = $state(false);
  let scanErr = $state<string | null>(null);
  let scanSeq = 0;
  const installedOk = $derived(!!info?.installed);
  $effect(() => {
    const path = mode === "files" ? opts.model_path : null;
    const ok = installedOk;
    scan = null; scanErr = null;
    if (!path || !ok) return;
    const id = ++scanSeq;
    scanning = true;
    strataApi.scan(path)
      .then((r) => { if (id === scanSeq) scan = r; })
      .catch((e) => { if (id === scanSeq) scanErr = String(e); })
      .finally(() => { if (id === scanSeq) scanning = false; });
  });
  const norm = (p: string) => p.replace(/\//g, "\\").toLowerCase();
  const build = $derived(
    scan && opts.model_path
      ? scan.builds.find((b) => b.files.some((f) => norm(f.path) === norm(opts.model_path!))) ?? null
      : null,
  );
  const scanFamily = $derived.by(() => {
    if (!scan || !opts.model_path) return null;
    const f = scan.files.find((f) => norm(f.path) === norm(opts.model_path!));
    const id = f?.arch ? ARCH_FAMILY[f.arch] : undefined;
    return id ? families.find((x) => x.id === id) ?? null : null;
  });
  const scanNote = $derived(
    scan && opts.model_path ? scan.files.find((f) => norm(f.path) === norm(opts.model_path!))?.note ?? "" : "",
  );

  // Con tus archivos, Strata necesita además saber qué compilación son
  // (familia y cuantización): se las da su propio `strata scan`.
  // Un modelo instalado a partir de tus GGUF necesita su carpeta: sin ella,
  // Strata baja su propia copia del modelo.
  const ownDir = $derived(
    installed.find((m) => opts.family && opts.model && m.id.toLowerCase() === `${opts.family}-${opts.model}`.toLowerCase())?.own_dir ?? null,
  );
  const launchOpts = $derived<StrataLaunchOptions>(
    mode === "files" && opts.model_path
      ? { ...opts, family: build?.can_start ? build.family || null : null, model: build?.can_start ? build.model || null : null }
      : { ...opts, model_path: mode === "files" ? ownDir : null },
  );

  const ready = $derived(mode === "files" && opts.model_path ? !scanning : !!(opts.family && opts.model));
  let plan = $state<StrataPlan | null>(null);
  let gpuBusy = $state<number | null>(null);
  async function makePlan() {
    busy = "plan";
    plan = null;
    try {
      const [p, hw] = await Promise.all([strataApi.plan(launchOpts), api.hardware().catch(() => null)]);
      plan = p;
      const g = hw?.gpus.filter((g) => !g.integrated).sort((a, b) => b.dedicated_vram - a.dedicated_vram)[0];
      gpuBusy = g?.dedicated_used ?? null;
    } catch (e) { app.fail(e); }
    busy = null;
  }
  const planError = $derived(
    plan && !plan.ok ? (typeof plan.error === "string" ? plan.error : plan.error?.message ?? "Strata no acepta esta configuración") : null,
  );

  const warnings = $derived.by(() => {
    const w: string[] = [];
    if (opts.port === 8080) w.push("El puerto 8080 es el del router de Hermes: si está en marcha, Strata no podrá usarlo.");
    if (app.engine && app.engine.state.state !== "exited")
      w.push("Hay un modelo cargado en LLMCC (pestaña Motor). Strata y ese modelo no caben a la vez en la GPU: detenlo antes.");
    if (gpuBusy != null && gpuBusy > 3 * 2 ** 30)
      w.push(`La GPU ya tiene ${bytes(gpuBusy)} ocupados (¿router de Hermes u otro modelo cargado?). Strata necesitará casi toda la VRAM.`);
    return w;
  });

  /** Descarga que pediría arrancar (GB), confirmada con un segundo clic. */
  let confirmDl = $state<number | null>(null);
  // Cualquier cambio de opciones deja viejo el plan que se enseñaba.
  $effect(() => { JSON.stringify(launchOpts); confirmDl = null; plan = null; });
  async function start() {
    busy = "start";
    lines = [];
    try {
      // Nunca descargar sin avisar: si el plan baja algo grande, primero se enseña.
      if (confirmDl == null) {
        const p = await strataApi.plan(launchOpts);
        const gb = p.plan?.download?.gb ?? 0;
        if (gb >= 2) {
          plan = p;
          confirmDl = gb;
          busy = null;
          return;
        }
      }
      confirmDl = null;
      await strataApi.start(launchOpts);
      app.notice = "Strata está sirviendo.";
    } catch (e) { app.fail(e); }
    busy = null;
    await refresh();
  }
  async function stop() {
    busy = "stop";
    try { await strataApi.stop(); app.notice = "Strata parado."; } catch (e) { app.fail(e); }
    busy = null;
    tele = null;
    await refresh();
  }

  // ---- Monitor (telemetría de solo lectura, cada segundo) ----
  const server = $derived(info?.running.find((r) => r.state === "ready") ?? info?.running[0] ?? null);
  let tele = $state<StrataTelemetry | null>(null);
  let teleErr = $state<string | null>(null);
  const HIST = 60;
  let hist = $state<{ tps: (number | null)[]; util: (number | null)[]; vram: (number | null)[]; power: (number | null)[] }>(
    { tps: [], util: [], vram: [], power: [] },
  );
  function push(a: (number | null)[], v: number | null) { a.push(v); if (a.length > HIST) a.shift(); }
  let timer: ReturnType<typeof setInterval> | null = null;
  let frozen = $state(false);
  async function poll() {
    if (!server || frozen) return;
    try {
      const t = await strataApi.telemetry(server.url);
      tele = t;
      teleErr = null;
      const d = t.devices.find((d) => d.mem_total != null) ?? t.devices[0];
      push(hist.tps, t.rates.answer_tok_s);
      push(hist.util, d?.util ?? null);
      push(hist.vram, d?.mem_used ?? null);
      push(hist.power, d?.power ?? null);
    } catch (e) { teleErr = String(e); }
  }
  $effect(() => {
    if (timer) clearInterval(timer);
    timer = null;
    if (server) { poll(); timer = setInterval(poll, 1000); }
  });

  const dev = $derived(tele ? (tele.devices.find((d) => d.mem_total != null) ?? tele.devices[0] ?? null) : null);
  const phase = $derived.by(() => {
    if (!tele) return null;
    const w = tele.work;
    if ((w.active ?? 0) > 0) return (tele.rates.answer_tok_s ?? 0) > 0 ? "gen" : "read";
    if ((w.queued ?? 0) > 0) return "queued";
    if (tele.model.loaded === false) return "unloaded";
    return "idle";
  });
  const phases = [["idle", "En espera"], ["read", "Leyendo"], ["gen", "Generando"], ["queued", "En cola"]] as const;
  const live = $derived(tele?.work.requests[0] ?? null);
  // Tokens generados por la petición en curso: el motor no siempre los da por
  // petición, así que salen del contador del servidor desde que empezó.
  let base = $state<{ id: string; counter: number } | null>(null);
  $effect(() => {
    const c = tele?.rates.output_tokens_server_counter ?? null;
    if (!live || c == null) { base = null; return; }
    if (base?.id !== live.id) base = { id: live.id, counter: c };
  });
  const liveGen = $derived(
    live?.generated ?? (live && base && tele?.rates.output_tokens_server_counter != null
      ? Math.max(0, tele.rates.output_tokens_server_counter - base.counter) : null),
  );
  const ctxUsed = $derived.by(() => {
    const s = tele?.work.slots.filter((s) => s.held_tokens != null) ?? [];
    if (s.length) return Math.max(...s.map((s) => s.held_tokens!));
    return live ? (live.prompt_tokens ?? 0) + (liveGen ?? 0) : null;
  });

  function pctOf(a: number | null | undefined, b: number | null | undefined) {
    return a != null && b ? Math.min(100, (a / b) * 100) : null;
  }
  function hhmmss(t: number) { return new Date(t * 1000).toLocaleTimeString(locale, { hour12: false }); }
  function n(v: number | null | undefined, d = 0) { return v == null ? "—" : v.toLocaleString(locale, { maximumFractionDigits: d, minimumFractionDigits: d }); }
  function gib(b: number | null | undefined) { return b == null ? "—" : n(b / 2 ** 30, 1); }
  function spark(a: (number | null)[], max?: number) {
    const vals = a.map((v) => v ?? 0);
    const m = max ?? Math.max(1, ...vals);
    return vals.map((v) => Math.max(0, Math.min(1, v / m)));
  }

  onMount(async () => {
    unlisten = await listen<string>("strata-progress", (ev) => { lines = [...lines.slice(-199), ev.payload]; });
    await refresh(true);
    if (info?.installed) { strataApi.catalog().then((c) => (catalog = c)).catch(() => {}); loadInstalled(); }
  });
  // ---- Descargas del catálogo ----
  const selRow = $derived(famRows.find((r) => r.model === opts.model) ?? null);
  let dl = $state<{ family: string; model: string; lines: string[] } | null>(null);
  const dlPct = $derived.by(() => {
    const m = dl?.lines.at(-1)?.match(/(\d{1,3})%/);
    return m ? Math.min(100, Number(m[1])) : null;
  });
  let unlistenDl: UnlistenFn | null = null;
  async function download(r: StrataCatalogRow) {
    dl = { family: r.family, model: r.model, lines: [] };
    unlistenDl ??= await listen<string>("strata-download", (e) => {
      if (!dl) return;
      const l = e.payload;
      // Las líneas de avance de un mismo archivo se sustituyen (no se apilan).
      const key = l.split(":")[0];
      const last = dl.lines.at(-1);
      dl.lines = last && /\d+%\)$/.test(l) && last.split(":")[0] === key ? [...dl.lines.slice(0, -1), l] : [...dl.lines.slice(-40), l];
    });
    try {
      app.notice = `${r.model}: ` + (await strataApi.download(r.family, r.model));
      catalog = await strataApi.catalog().catch(() => catalog);
      await loadInstalled();
      dl = null;
    } catch (e) {
      app.fail(e);
      if (dl) dl.lines = [...dl.lines, "✗ " + String(e)];
    }
  }
  function dlSize(r: StrataCatalogRow) {
    const free = catalog?.disk_free_gb;
    const room = free != null ? ` · libres ${n(free, 0)} GB` : "";
    const where = catalog?.data_dir ? ` en ${catalog.data_dir}` : "";
    return `${n(r.download_gb, 1)} GB${where}${room}`;
  }
  const noRoom = $derived(!!selRow && catalog?.disk_free_gb != null && (selRow.download_gb ?? 0) > catalog.disk_free_gb);

  // ---- Quitar modelos de Strata ----
  let removing = $state<StrataInstalledModel | null>(null);
  let removeBusy = $state(false);
  const servingId = $derived(tele?.model?.id?.toLowerCase() ?? null);
  async function removeModel() {
    if (!removing) return;
    removeBusy = true;
    try {
      const m = await strataApi.removeInstalled(removing.id, (info?.running ?? []).map((r) => r.url));
      app.notice = `Quitado ${m.id}: ${n(m.total_bytes / 1e9, 1)} GB a la Papelera de reciclaje.`;
      if (selValue === `strata:${m.id}`.toLowerCase()) { opts.family = null; opts.model = null; }
      removing = null;
      await loadInstalled();
      catalog = await strataApi.catalog().catch(() => catalog);
    } catch (e) { app.fail(e); }
    removeBusy = false;
  }

  // ---- Chat (la web de Strata en una ventana de LLMCC) ----
  function openChat() {
    if (server) strataApi.openChat(server.url).catch((e) => app.fail(e));
  }

  // ---- Puerto libre al azar ----
  let portBusy = $state(false);
  async function randomPort() {
    portBusy = true;
    try {
      const avoid = aliases.map((a) => Number(a.base_url.match(/:(\d+)\//)?.[1] ?? 0)).filter((p) => p && p !== opts.port);
      opts.port = await strataApi.freePort([...avoid, opts.port ?? 0]);
    } catch (e) { app.fail(e); }
    portBusy = false;
  }

  // ---- Strata en Hermes ----
  let aliases = $state<StrataAlias[]>([]);
  let hPlan = $state<HermesPlan | null>(null);
  let hDone = $state<HermesChange | null>(null);
  let hBusy = $state<null | "plan" | "apply" | "check" | "undo">(null);
  let hCheck = $state<string | null>(null);
  // El alias se calcula con lo elegido en «Servidor» (no hace falta que Strata esté en marcha).
  const CTX: Record<string, number> = { "32k": 32768, "64k": 65536, "128k": 131072, "256k": 262144 };
  const selFamily = $derived(mode === "files" && opts.model_path ? (build?.can_start ? build.family : null) : opts.family);
  const selCtx = $derived(CTX[opts.context ?? ""] ?? null);
  const slug = (f: string) => f.toLowerCase().replace(/[^a-z0-9.]+/g, "-").replace(/^-+|-+$/g, "");
  const selAlias = $derived(selFamily && selCtx ? `llmcc-strata-${slug(selFamily)}-${Math.round(selCtx / 1024)}k` : null);
  const selAliasEntry = $derived(selAlias ? aliases.find((a) => a.id === selAlias) ?? null : null);
  const selAliasPort = $derived(selAliasEntry ? Number(selAliasEntry.base_url.match(/:(\d+)\//)?.[1] ?? 0) : null);
  const serverPort = $derived(server ? Number(new URL(server.url).port) : null);
  const ownAliases = $derived(aliases.filter((a) => a.managed));
  const otherAliases = $derived(aliases.filter((a) => !a.managed));
  async function loadAliases() { aliases = await strataApi.hermesAliases().catch(() => []); }
  async function planHermes(removeId?: string) {
    hBusy = "plan"; hDone = null;
    try {
      hPlan = removeId ? await strataApi.hermesPlanRemove(removeId)
        : await strataApi.hermesPlanAdd(selFamily!, opts.port!, selCtx!);
    } catch (e) { app.fail(e); }
    hBusy = null;
  }
  async function applyHermes() {
    if (!hPlan) return;
    hBusy = "apply";
    try {
      hDone = await hermesApi.apply(hPlan);
      app.notice = hPlan.kind === "strata-add" ? `Hermes ya tiene «${hPlan.id}».` : `Quitado «${hPlan.id}» de Hermes.`;
      hPlan = null;
      await loadAliases();
    } catch (e) { app.fail(e); }
    hBusy = null;
  }
  async function undoHermes() {
    if (!hDone) return;
    hBusy = "undo";
    try { await hermesApi.undo(hDone.id); app.notice = "Cambio deshecho: config.yaml vuelve a estar como antes."; hDone = null; await loadAliases(); }
    catch (e) { app.fail(e); }
    hBusy = null;
  }
  async function checkHermes() {
    if (!server) return;
    hBusy = "check"; hCheck = null;
    try {
      const out = await strataApi.checkHermes(server.url);
      hCheck = out.split("\n").filter((l) => /^(PASS|FAIL)/.test(l.trim())).join("\n") || out.split("\n").slice(-4).join("\n");
    } catch (e) {
      hCheck = String(e).split("\n").filter((l) => /^(PASS|FAIL)/.test(l.trim())).join("\n") || String(e);
    }
    hBusy = null;
  }
  onMount(loadAliases);

  onDestroy(() => { unlisten?.(); unlistenDl?.(); if (timer) clearInterval(timer); });
</script>

<header class="page-head">
  <div>
    <h1>Strata</h1>
    <p class="muted">Servidor de inferencia con motor propio para modelos Qwen grandes: instalarlo, configurarlo y vigilarlo en vivo.</p>
  </div>
  <button class="btn" onclick={() => refresh(true)} disabled={loadingInfo || !!busy}>
    <Icon name="refresh" size={14} /> Comprobar
  </button>
</header>

<!-- Instalación y actualización -->
<section class="card">
  <div class="card-title"><Icon name="download" /> Instalación</div>
  {#if !info}
    <p class="muted small">{loadingInfo ? "Buscando Strata…" : "—"}</p>
  {:else}
    <div class="inst">
      <div class="grow">
        {#if info.installed}
          <p><strong>Strata {info.installed.version}</strong> <span class="muted small">(Terminal {info.installed.build ?? "?"})</span>
            {#if info.update_available}<span class="chip warn">Hay una versión nueva: {info.latest}</span>
            {:else if info.latest}<span class="chip ok">Al día</span>{/if}</p>
          <p class="muted small mono">{info.installed.root}</p>
        {:else}
          <p><strong>Strata no está instalado.</strong>
            {#if info.latest}<span class="muted small">Última versión: {info.latest}</span>{/if}</p>
          <p class="muted small">Se instala con el instalador oficial (sin permisos de administrador): comprueba el SHA-256 y la firma antes de dejar nada.</p>
        {/if}
        {#if info.latest_error}<p class="small warn-text">{info.latest_error}</p>{/if}
      </div>
      <button class="btn primary" onclick={update} disabled={!!busy}>
        <Icon name="download" size={14} />
        {busy === "update" ? "Actualizando…" : info.installed ? "Actualizar Strata" : "Instalar Strata"}
      </button>
    </div>
    {#if info.installed}
      <p class="muted small">«Actualizar» trae el Terminal y el motor de tu tarjeta firmados. Si hay un modelo sirviendo, lo para y lo vuelve a arrancar al acabar.</p>
    {/if}
  {/if}
  {#if busy === "update" || busy === "start" || (lines.length && !busy)}
    <div class="progress">
      {#if pct != null && busy}<div class="bar"><span style:width="{pct}%"></span></div>{/if}
      <pre>{lines.slice(-8).join("\n") || "Empezando…"}</pre>
    </div>
  {/if}
</section>

{#if info?.installed}
  <!-- Configurador -->
  <section class="card">
    <div class="card-title"><Icon name="sim" /> Servidor
      <span class="spacer"></span>
      {#if server}<span class="chip ok">Sirviendo en {server.url}</span>{:else}<span class="chip">Parado</span>{/if}
    </div>

    <div class="cfg">
      <div class="field wide">
        <span>Modelo</span>
        <div class="seg">
          <button class:on={mode === "files"} onclick={() => (mode = "files")}>Mis modelos</button>
          <button class:on={mode === "catalog"} onclick={() => (mode = "catalog")}>Catálogo de Strata (descarga)</button>
        </div>
      </div>
      {#if mode === "files"}
        <div class="field wide">
          <span>Modelo que sirve Strata</span>
          <div class="pick">
            <select class="input" value={selValue} onchange={(e) => choose(e.currentTarget.value)}>
              <option value="">{accepted === null && libDirs.length ? "Buscando qué modelos sirve Strata…" : "Elige un modelo…"}</option>
              {#if installedRows.length}
                <optgroup label="Listos en Strata (descargados o preparados)">
                  {#each installedRows as { m, r }}
                    <option value={`strata:${m.id}`.toLowerCase()}>{r ? `${r.family_title} ${r.model}` : m.id}</option>
                  {/each}
                </optgroup>
              {/if}
              {#if acceptedFree.length}
                <optgroup label="Tus GGUF que Strata acepta">
                  {#each acceptedFree as a}<option value={a.path}>{a.build.title} · {a.path.split(/[\\/]/).pop()}</option>{/each}
                </optgroup>
              {/if}
              {#if opts.model_path && !acceptedFree.some((a) => norm(a.path) === norm(opts.model_path!))}
                <option value={opts.model_path}>{opts.model_path.split(/[\\/]/).pop()} (otro archivo)</option>
              {/if}
            </select>
            <button class="btn icon" onclick={pickFile} title="Probar otro archivo…" aria-label="Elegir otro archivo"><Icon name="folder" size={15} /></button>
          </div>
          {#if accepted !== null && libCount}
            <p class="small muted">Solo salen los que Strata puede servir: {installedRows.length} instalados y {acceptedFree.length} de tus GGUF. El resto de tu Biblioteca ({libCount - (accepted?.length ?? 0)}) no lo sirve Strata. Para más, el «Catálogo de Strata».</p>
          {/if}
          {#if !opts.model_path && opts.family && opts.model && mode === "files"}
            {@const im = installed.find((m) => m.id.toLowerCase() === `${opts.family}-${opts.model}`.toLowerCase())}
            {#if im}<p class="small ok-text"><Icon name="ok" size={13} /> Listo en Strata: no hay que descargar nada{im.own_dir ? " (usa tus GGUF y lo que Strata preparó)" : ""}.</p>{/if}
          {/if}
          {#if opts.model_path}
            {#if scanning}<p class="small muted">Comprobando con Strata…</p>
            {:else if scanErr}<p class="small warn-text">{scanErr}</p>
            {:else if build?.can_start}
              <p class="small ok-text"><Icon name="ok" size={13} /> Strata lo reconoce: <strong>{build.title}</strong>
                {#if build.download_gb > 0} · {build.missing.every((m) => m.optional) ? `faltan ${build.download_gb} GB opcionales (${build.missing.map((m) => m.role === "mmproj" ? "lector de imágenes" : m.role).join(", ")})` : `faltan ${build.download_gb} GB (se descargan al arrancar)`}{/if}</p>
            {:else if build}
              <p class="small warn-text"><Icon name="alert" size={13} /> Strata reconoce «{build.title}», pero {build.missing.some((m) => !m.optional) ? `le faltan archivos (${build.missing.filter((m) => !m.optional).map((m) => m.name).join(", ")})` : "no es una de las cuantizaciones que sabe servir"}: no puede arrancarlo.</p>
            {:else if scan}
              <p class="small bad-text"><Icon name="x" size={13} /> Strata no sirve este modelo{scanNote ? `: ${scanNote}` : "."} Strata solo acepta su catálogo (familia Qwen sobre todo).</p>
            {/if}
          {/if}
          {#if scan && !build?.can_start && scanFamily}
            <div class="accept">
              <p class="small">De <strong>{scanFamily.title}</strong> Strata acepta estas compilaciones (cabe = en tu GPU + RAM):</p>
              <ul>
                {#each scanFamily.rows as r}
                  <li><code>{r.model}</code> <span class="muted">{r.download_gb} GB · {fitText(r)}{r.installed ? " · ya la tienes" : ""}</span></li>
                {/each}
              </ul>
              <p class="small muted">Las «UD-…» son los GGUF de Unsloth: sirven tal cual. Compact/Balanced/Ultra son paquetes propios de Strata (se descargan desde el catálogo).</p>
            </div>
          {/if}
        </div>
      {:else}
        <label class="field">
          <span>Familia</span>
          <select class="input" value={opts.family ?? ""} onchange={(e) => { opts.family = e.currentTarget.value || null; opts.model = null; }}>
            <option value="">Elige una familia…</option>
            {#each families as f}<option value={f.id}>{f.title}</option>{/each}
          </select>
        </label>
        <label class="field">
          <span>Compilación</span>
          <select class="input" value={opts.model ?? ""} onchange={(e) => (opts.model = e.currentTarget.value || null)} disabled={!famRows.length}>
            <option value="">{famRows.length ? "Elige una…" : catalog ? "—" : "Leyendo el catálogo…"}</option>
            {#each famRows as r}
              <option value={r.model}>{r.model} · {r.download_gb} GB · {fitText(r)}{r.installed ? " · instalada" : ""}{r.recommended ? " · recomendada" : ""}</option>
            {/each}
          </select>
        </label>
        {#if selRow || dl}
          <div class="field dlbox">
            {#if dl}
              <span>Descargando {dl.model}{dlPct != null ? ` · ${dlPct} %` : ""}</span>
              {#if dlPct != null}<div class="bar"><div style="width:{dlPct}%"></div></div>{/if}
              <pre class="small">{dl.lines.slice(-4).join("\n")}</pre>
              <button class="btn sm danger" onclick={() => strataApi.cancelDownload().catch((e) => app.fail(e))}><Icon name="x" size={13} /> Cancelar (se reanuda luego)</button>
            {:else if selRow && !selRow.installed}
              <span>Descarga</span>
              <p class="small muted">{dlSize(selRow)}. Se baja y se prepara sin arrancarla; si se corta, sigue donde iba.</p>
              {#if noRoom}<p class="small bad-text">No cabe en ese disco.</p>{/if}
              <button class="btn sm" onclick={() => download(selRow)} disabled={!!busy || noRoom}><Icon name="download" size={13} /> Descargar {selRow.model}</button>
            {:else if selRow}
              <span>Descarga</span>
              <p class="small ok-text"><Icon name="ok" size={13} /> Ya la tienes: «Arrancar» la usa directamente.</p>
            {/if}
          </div>
        {/if}
      {/if}

      <div class="field">
        <span>Contexto</span>
        <div class="seg">
          {#each ["32k", "64k", "128k", "256k"] as c}
            <button class:on={opts.context === c} onclick={() => (opts.context = c)}>{c.toUpperCase()}</button>
          {/each}
        </div>
      </div>
      <label class="field">
        <span>Memoria de la conversación (KV)</span>
        <select class="input" bind:value={opts.kv}>
          <option value={null}>int8 (por defecto)</option>
          <option value="q4_0">q4_0 (la mitad de memoria)</option>
          <option value="k8v4">k8v4</option>
          <option value="fp16">fp16</option>
        </select>
      </label>
      <label class="field">
        <span>Borrador MTP</span>
        <select class="input" bind:value={opts.mtp}>
          <option value={null}>Lo que decida Strata</option>
          <option value="on">Sí (más rápido; descarga la capa de borrador)</option>
          <option value="off">No (algo más lento, menos memoria)</option>
        </select>
      </label>
      <label class="field">
        <span>Imágenes</span>
        <select class="input" bind:value={opts.vision}>
          <option value="off">No (solo texto)</option>
          <option value="on">Sí (elige lector según la VRAM)</option>
          <option value="cpu">Sí, lector en CPU</option>
          <option value="gpu">Sí, lector en GPU</option>
        </select>
      </label>
      <label class="field">
        <span>Peticiones a la vez</span>
        <input class="input" type="number" min="1" max="64" placeholder="Automático"
          value={opts.parallel ?? ""} oninput={(e) => (opts.parallel = e.currentTarget.value ? Number(e.currentTarget.value) : null)} />
      </label>
      <label class="field">
        <span>Puerto (solo este PC)</span>
        <div class="pick">
          <input class="input" type="number" min="1024" max="65535" bind:value={opts.port} />
          <button class="btn icon" onclick={randomPort} disabled={portBusy || !!busy}
            title="Elige un puerto libre entre 8090 y 8199 (nunca 8080/8081, los de Hermes, ni los de otros alias)" aria-label="Puerto libre al azar">🎲</button>
        </div>
        {#if opts.port === 8080 || opts.port === 8081}<span class="small warn-text">Es un puerto de Hermes: chocarían.</span>{/if}
      </label>
    </div>

    {#each warnings as w}<p class="small warn-text"><Icon name="alert" size={13} /> {w}</p>{/each}

    <div class="actions">
      <button class="btn" onclick={makePlan} disabled={!!busy || !ready}>
        <Icon name="eye" size={14} /> {busy === "plan" ? "Calculando…" : "Ver el plan"}
      </button>
      <button class="btn primary" onclick={start} disabled={!!busy || !ready}>
        <Icon name="play" size={14} /> {busy === "start" ? "Arrancando…" : confirmDl != null ? `Descargar ${n(confirmDl, 1)} GB y arrancar` : server ? "Rearrancar con esto" : "Arrancar"}
      </button>
      <button class="btn danger" onclick={stop} disabled={!!busy || !server || external}
        title={external ? "Este servidor no lo arrancó «strata launch»: páralo desde donde lo abriste" : undefined}>
        <Icon name="stop" size={14} /> {busy === "stop" ? "Parando…" : "Parar"}
      </button>
    </div>

    {#if planError}
      <p class="small bad-text"><Icon name="x" size={13} /> {planError}</p>
    {:else if plan?.plan}
      {@const p = plan.plan}
      <div class="plan">
        {#if p.model}<p><strong>{p.model.title}</strong> · {p.model.model_gb} GB {p.model.own_files ? "(tus archivos, donde están)" : "(se descarga)"}{#if p.drafting && opts.mtp !== "off"} · {p.drafting}{/if}</p>{/if}
        {#if p.download}<p class="small">{p.download.text}</p>{/if}
        {#each p.warnings as w}<p class="small warn-text">{w}</p>{/each}
        <div class="flags"><code>{p.flags}</code><CopyButton text={p.flags} /></div>
      </div>
    {/if}
  </section>

  <!-- Modelos de Strata -->
  {#if installed.length}
    <section class="card">
      <div class="card-title"><Icon name="library" /> Modelos en Strata
        <span class="muted small">· {n(installed.reduce((a, m) => a + m.total_bytes, 0) / 1e9, 1)} GB en disco</span></div>
      <div class="rows">
        {#each installedRows as { m, r }}
          <div class="mrow">
            <span class="chip">{r?.family_title ?? "Strata"}</span>
            <code>{m.id}</code>
            <span class="muted small grow">{r?.model ?? ""} · {n(m.total_bytes / 1e9, 1)} GB{m.own_dir ? " · preparado con tus GGUF (se quedan)" : " · descargado por Strata"}{servingId === m.id.toLowerCase() ? " · sirviendo ahora" : ""}</span>
            <button class="btn sm ghost" onclick={() => { mode = "files"; choose(`strata:${m.id}`); }}>Usar</button>
            <button class="btn sm ghost" onclick={() => (removing = m)} disabled={servingId === m.id.toLowerCase()}
              title={servingId === m.id.toLowerCase() ? "Para Strata antes de quitarlo" : undefined}><Icon name="trash" size={12} /> Quitar</button>
          </div>
          {#if removing?.id === m.id}
            <div class="plan">
              <p><strong>Quitar {m.id}</strong>: se libera {n(m.total_bytes / 1e9, 1)} GB.</p>
              <ul class="small mono rmlist">
                {#each m.items as it}<li>{it.path} <span class="muted">· {it.bytes > 1e8 ? `${n(it.bytes / 1e9, 1)} GB` : it.bytes > 1e5 ? `${n(it.bytes / 1e6, 1)} MB` : `${n(it.bytes / 1e3, 1)} KB`}</span></li>{/each}
              </ul>
              {#if m.own_dir}<p class="small">Tus archivos de <code>{m.own_dir}</code> se quedan: solo se va lo que Strata preparó a partir de ellos.</p>{/if}
              <p class="small warn-text">Va a la Papelera de reciclaje; si algo no cabe en ella, Windows lo borra del todo.</p>
              <div class="actions">
                <button class="btn danger" onclick={removeModel} disabled={removeBusy}><Icon name="trash" size={14} /> {removeBusy ? "Quitando…" : "Quitar"}</button>
                <button class="btn ghost" onclick={() => (removing = null)} disabled={removeBusy}>Cancelar</button>
              </div>
            </div>
          {/if}
        {/each}
      </div>
    </section>
  {/if}

  <!-- Hermes -->
  <section class="card">
    <div class="card-title"><Icon name="link" /> Strata en Hermes
      <span class="spacer"></span>
      {#if server}
        <button class="btn sm" onclick={checkHermes} disabled={!!hBusy} title="strata connect hermes --check: un prompt y una llamada a una tool como las haría Hermes">
          <Icon name="check" size={13} /> {hBusy === "check" ? "Probando…" : "Probar como Hermes"}</button>
      {/if}
    </div>
    <p class="small muted">Hermes solo puede usar los modelos que tiene apuntados en su configuración. LLMCC apunta ahí el modelo de Strata (con copia, se puede deshacer), y Hermes le habla directo a Strata, sin su router ni llama.cpp: por eso va más rápido.</p>
    {#if hCheck}<pre class="check">{hCheck}</pre>{/if}

    {#if selAlias}
      {@const servingSel = !!server && serverPort === opts.port && !!servingId && rowOf(servingId)?.family === selFamily}
      <ol class="steps">
        <li class:done={!!selAliasEntry}>
          <span class="num">{selAliasEntry ? "✓" : "1"}</span>
          <div class="grow">
            <strong>Apuntar el modelo en Hermes</strong> <span class="muted small">(una sola vez)</span>
            {#if selAliasEntry}
              <p class="small muted">Hecho: Hermes ya lo conoce como <code>{selAlias}</code>.
                <button class="btn sm ghost" onclick={() => planHermes(selAlias!)} disabled={!!hBusy}>Quitarlo</button></p>
              {#if selAliasPort && selAliasPort !== opts.port}<p class="small warn-text"><Icon name="alert" size={13} /> Está apuntado al puerto {selAliasPort}, pero ahora has elegido el {opts.port}: quítalo y vuelve a apuntarlo.</p>{/if}
            {:else}
              <p class="small muted">Con el puerto {opts.port} y {Math.round((selCtx ?? 0) / 1024)}K de contexto que tienes elegidos arriba.</p>
              <button class="btn sm" onclick={() => planHermes()} disabled={!!hBusy}><Icon name="plus" size={13} /> {hBusy === "plan" ? "Preparando…" : "Apuntar en Hermes"}</button>
            {/if}
            {#if (selCtx ?? 0) < 64000}<p class="small warn-text"><Icon name="alert" size={13} /> Hermes pide 64K de contexto o más: elige 64K o 128K arriba.</p>{/if}
          </div>
        </li>
        <li class:done={servingSel}>
          <span class="num">{servingSel ? "✓" : "2"}</span>
          <div class="grow">
            <strong>Arrancar Strata con este modelo</strong>
            <p class="small muted">{servingSel ? `Sirviendo en el puerto ${opts.port}.` : "Con «Arrancar», arriba. Tiene que estar sirviendo mientras lo uses en Hermes."}</p>
          </div>
        </li>
        <li>
          <span class="num">3</span>
          <div class="grow">
            <strong>En Hermes, cambiar a este modelo</strong>
            <div class="hrow"><code class="big">/model {selAlias}</code><CopyButton text={`/model ${selAlias}`} /></div>
            <p class="small muted">Pégalo en el chat de Hermes. Si Hermes estaba abierto antes del paso 1, reinícialo para que lo vea.</p>
          </div>
        </li>
      </ol>
    {:else}
      <p class="small muted">Elige un modelo en «Servidor» y aquí verás los pasos para usarlo en Hermes.</p>
    {/if}

    {#if ownAliases.length}
      <div class="rows">
        {#each ownAliases as a}
          <div class="mrow">
            <span class="chip accent">LLMCC</span>
            <code>{a.id}</code>
            <span class="muted small grow">{a.base_url}{a.context_length ? ` · ${Math.round(a.context_length / 1024)}K` : ""}</span>
            <CopyButton text={`/model ${a.id}`} />
            <button class="btn sm ghost" onclick={() => planHermes(a.id)} disabled={!!hBusy}><Icon name="trash" size={12} /> Quitar</button>
          </div>
        {/each}
      </div>
    {/if}
    {#if otherAliases.length}
      <details class="small muted">
        <summary>{otherAliases.length} {otherAliases.length === 1 ? "alias de Strata que no creó LLMCC" : "alias de Strata que no creó LLMCC"} (LLMCC no los toca)</summary>
        <ul class="aliases">
          {#each otherAliases as a}<li><code>{a.id}</code> <span>{a.base_url}{a.context_length ? ` · ${Math.round(a.context_length / 1024)}K` : ""}</span></li>{/each}
        </ul>
      </details>
    {/if}
    {#if hPlan}
      <div class="plan">
        <p><strong>{hPlan.kind === "strata-add" ? "Se añade" : "Se quita"} «{hPlan.id}»</strong> · solo cambia <code>config.yaml</code> (se guarda una copia antes)</p>
        {#each hPlan.notes as nt}<p class="small {nt.severity === 'warning' ? 'warn-text' : 'muted'}">{nt.text}</p>{/each}
        <DiffView text={hPlan.router_diff} />
        <div class="actions">
          <button class="btn primary" onclick={applyHermes} disabled={!!hBusy}><Icon name="check" size={14} /> {hBusy === "apply" ? "Aplicando…" : "Aplicar"}</button>
          <button class="btn ghost" onclick={() => (hPlan = null)} disabled={!!hBusy}>Cancelar</button>
        </div>
      </div>
    {/if}
    {#if hDone}
      <p class="small ok-text"><Icon name="ok" size={13} /> Hecho. Abre Hermes (o en una sesión abierta, <code>/model {hDone.model_id}</code>).
        <button class="btn sm ghost" onclick={undoHermes} disabled={!!hBusy}>Deshacer</button></p>
    {/if}
  </section>

  <!-- Monitor -->
  <section class="card monitor">
    <div class="card-title"><Icon name="engine" /> Strata Monitor
      {#if server}<span class="muted small mono">{server.url}</span>{/if}
      <span class="spacer"></span>
      {#if server}
        <span class="chip {teleErr ? 'warn' : 'ok'}">{teleErr ? "SIN DATOS" : frozen ? "CONGELADO" : "EN VIVO"}</span>
        <button class="btn sm" onclick={() => (frozen = !frozen)}>{frozen ? "Reanudar" : "Congelar"}</button>
        <button class="btn sm primary" onclick={openChat} title="La web de Strata (chat, imágenes, actividad) en una ventana de LLMCC, sin abrir el navegador"><Icon name="chat" size={13} /> Abrir chat</button>
        <button class="btn sm" onclick={() => strataApi.openMonitor(server.url).catch((e) => app.fail(e))}
          title="Abre `strata monitor` en una consola aparte"><Icon name="terminal" size={13} /> Monitor original</button>
      {/if}
    </div>

    {#if !server}
      <p class="muted small">Cuando Strata esté sirviendo verás aquí su estado en vivo (solo lectura: el monitor nunca arranca ni para nada).</p>
    {:else if teleErr && !tele}
      <p class="small warn-text">{teleErr}</p>
    {:else if tele}
      <div class="mhead">
        <strong>{tele.model.id ?? "—"}</strong>
        {#if tele.model.context}<span class="muted small">{Math.round(tele.model.context / 1024)}K de contexto</span>{/if}
        <span class="spacer"></span>
        <span class="phases">
          {#each phases as [id, label]}<span class:on={phase === id} class="ph {id}">{label}</span>{/each}
        </span>
      </div>
      {#if live}
        <div class="reqbar" title="Petición en curso">
          <span class="small muted">Petición {live.id}: {n(live.prompt_tokens)} de prompt{liveGen != null ? ` · ${n(liveGen)} generados` : ""}</span>
        </div>
      {/if}

      <div class="tiles">
        <article class="tile tps {tpsTier(tele.rates.answer_tok_s)}">
          <h4>Velocidad</h4>
          <p class="big">{tele.rates.answer_tok_s != null ? n(tele.rates.answer_tok_s, 1) : "—"} <small>tok/s</small></p>
          <p class="muted small">prompt {n(tele.rates.prefill_tok_s)} tok/s</p>
          <div class="spark" aria-hidden="true">{#each spark(hist.tps) as v}<i style:height="{v * 100}%"></i>{/each}</div>
        </article>
        <article class="tile">
          <h4>Carga GPU</h4>
          <p class="big">{n(dev?.util)} <small>%</small></p>
          <p class="muted small">{dev?.name ?? "—"}</p>
          <div class="spark" aria-hidden="true">{#each spark(hist.util, 100) as v}<i style:height="{v * 100}%"></i>{/each}</div>
        </article>
        <article class="tile">
          <h4>VRAM</h4>
          <p class="big">{gib(dev?.mem_used)} <small>/ {gib(dev?.mem_total)} GiB</small></p>
          <p class="muted small">{n(pctOf(dev?.mem_used, dev?.mem_total))} % ocupada</p>
          <div class="meter"><span style:width="{pctOf(dev?.mem_used, dev?.mem_total) ?? 0}%"></span></div>
        </article>
        <article class="tile" class:hot={(dev?.temp ?? 0) >= 85}>
          <h4>Temperatura GPU</h4>
          <p class="big">{n(dev?.temp)} <small>°C</small></p>
          <div class="meter temp"><span style:width="{Math.min(100, ((dev?.temp ?? 0) / 100) * 100)}%"></span></div>
        </article>
        <article class="tile">
          <h4>Consumo</h4>
          <p class="big">{n(dev?.power)} <small>W</small></p>
          <p class="muted small">{dev?.power_limit ? `de ${n(dev.power_limit)} W` : "límite desconocido"}</p>
          <div class="spark" aria-hidden="true">{#each spark(hist.power) as v}<i style:height="{v * 100}%"></i>{/each}</div>
        </article>
        <article class="tile">
          <h4>PCIe</h4>
          <p class="big">{dev?.pcie_gen ? `Gen${dev.pcie_gen}` : "—"} <small>{dev?.pcie_width ? `x${dev.pcie_width}` : ""}</small></p>
          <p class="muted small">{dev?.pcie_gen_max ? `máximo Gen${dev.pcie_gen_max} x${dev.pcie_width_max ?? "?"}` : ""}</p>
        </article>
        <article class="tile">
          <h4>RAM del sistema</h4>
          <p class="big">{gib(tele.ram.used)} <small>/ {gib(tele.ram.total)} GiB</small></p>
          <div class="meter"><span style:width="{pctOf(tele.ram.used, tele.ram.total) ?? 0}%"></span></div>
        </article>
        <article class="tile">
          <h4>Contexto en uso</h4>
          <p class="big">{ctxUsed != null ? n(ctxUsed) : "—"} <small>/ {n(tele.model.context)}</small></p>
          <div class="meter"><span style:width="{pctOf(ctxUsed, tele.model.context) ?? 0}%"></span></div>
          <p class="muted small">{n(tele.totals.requests)} peticiones · {n(tele.totals.output_tokens)} tokens generados</p>
        </article>
      </div>

      <h4 class="sub">Peticiones recientes</h4>
      {#if tele.recent.length}
        <table class="recent">
          <thead><tr><th>Hora</th><th>Fin</th><th class="r">Prompt</th><th class="r">Reutilizado</th><th class="r">Salida</th><th class="r">tok/s</th><th class="r">Duración</th></tr></thead>
          <tbody>
            {#each tele.recent.slice(0, 10) as r (r.id)}
              {@const tps = r.output_tokens && r.output_tokens >= 8 && r.decode_ms ? r.output_tokens / (r.decode_ms / 1000) : null}
              <tr>
                <td class="mono">{hhmmss(r.time)}</td>
                <td>{r.finish === "stop" ? "Terminó" : r.finish === "length" ? "Límite" : (r.finish ?? "—")}</td>
                <td class="r">{n(r.prompt_tokens)}</td>
                <td class="r">{n(r.reused)}</td>
                <td class="r">{n(r.output_tokens)}</td>
                <td class="r"><span class="tpsv {tpsTier(tps)}">{n(tps, 1)}</span></td>
                <td class="r">{n(r.duration_s, 1)} s</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="muted small">Aún no ha respondido nada.</p>
      {/if}
    {/if}
  </section>
{/if}

<style>
  .inst { display: flex; align-items: center; gap: 14px; }
  .inst p { margin: 0 0 4px; display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .grow { flex: 1; min-width: 0; }
  .mono { font-family: var(--mono, ui-monospace, monospace); font-size: 12px; }
  .progress { margin-top: 10px; display: flex; flex-direction: column; gap: 6px; }
  .progress pre { margin: 0; padding: 8px 10px; border-radius: 8px; background: var(--surface-2); border: 1px solid var(--border);
    font-size: 12px; max-height: 160px; overflow: auto; white-space: pre-wrap; }
  .bar { height: 5px; border-radius: 3px; background: var(--border); overflow: hidden; }
  .bar span { display: block; height: 100%; background: var(--accent); transition: width .3s; }
  .cfg { display: grid; grid-template-columns: repeat(auto-fill, minmax(220px, 1fr)); gap: 12px 16px; margin-bottom: 10px; }
  .cfg .wide { grid-column: 1 / -1; }
  .cfg .seg { align-self: flex-start; }
  .pick { display: flex; gap: 8px; }
  .pick select { flex: 1; min-width: 0; }
  .actions { display: flex; gap: 10px; flex-wrap: wrap; margin-top: 8px; }
  .plan { margin-top: 12px; padding: 10px 12px; border-radius: 10px; background: var(--surface-2); border: 1px solid var(--border); }
  .plan p { margin: 0 0 6px; }
  .flags { display: flex; align-items: center; gap: 8px; }
  .flags code { flex: 1; font-size: 11.5px; overflow-x: auto; white-space: nowrap; }
  .warn-text { color: var(--warn); }
  .steps { list-style: none; margin: 10px 0; padding: 0; display: flex; flex-direction: column; gap: 8px; }
  .steps li { display: flex; gap: 12px; padding: 10px 12px; border: 1px solid var(--border); border-radius: 10px; }
  .steps li.done { border-color: color-mix(in srgb, var(--ok) 45%, var(--border)); }
  .steps .num { flex-shrink: 0; width: 24px; height: 24px; border-radius: 50%; display: grid; place-items: center; font-size: 13px; font-weight: 600; background: var(--surface-2); }
  .steps li.done .num { background: var(--ok); color: var(--bg, #000); }
  .steps p { margin: 3px 0; }
  .steps code.big { font-size: 14px; }
  .hrow { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .chip.accent { color: var(--accent); }
  .rows { display: flex; flex-direction: column; gap: 6px; }
  .mrow { display: flex; align-items: center; gap: 10px; padding: 8px 12px; border: 1px solid var(--border); border-radius: 10px; }
  .mrow .grow { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .mrow button, .mrow .chip, .mrow code { flex-shrink: 0; }
  .rmlist { margin: 4px 0 8px; padding-left: 18px; }
  .dlbox pre { margin: 4px 0; white-space: pre-wrap; max-height: 5.5em; overflow: hidden; }
  .check { margin: 6px 0; font-size: 12.5px; white-space: pre-wrap; }
  .aliases { list-style: none; margin: 6px 0; padding: 0; display: flex; flex-direction: column; gap: 4px; }
  .aliases li { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .accept { margin-top: 6px; padding: 8px 12px; border-radius: 10px; background: var(--surface-2); border: 1px solid var(--border); }
  .accept p { margin: 0 0 4px; }
  .accept ul { margin: 0 0 6px; padding-left: 18px; font-size: 12.5px; columns: 2; }
  .bad-text { color: var(--bad); }
  .ok-text { color: var(--ok); }
  .spacer { flex: 1; }
  p.small { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }

  .mhead { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-bottom: 8px; }
  .phases { display: inline-flex; gap: 4px; }
  .ph { font-size: 12px; padding: 2px 8px; border-radius: 6px; color: var(--muted); border: 1px solid transparent; }
  .ph.on { color: var(--text); border-color: var(--border-strong); background: var(--surface-3); font-weight: 600; }
  .ph.gen.on { color: var(--ok); border-color: color-mix(in srgb, var(--ok) 45%, transparent); background: var(--ok-soft); }
  .ph.read.on { color: var(--accent-strong); border-color: color-mix(in srgb, var(--accent) 45%, transparent); background: var(--accent-soft); }
  .ph.queued.on { color: var(--warn); border-color: color-mix(in srgb, var(--warn) 45%, transparent); background: var(--warn-soft); }
  .reqbar { display: flex; flex-direction: column; gap: 4px; margin-bottom: 10px; }

  .tiles { display: grid; grid-template-columns: repeat(auto-fill, minmax(190px, 1fr)); gap: 10px; }
  .tile { --c: var(--accent); border: 1px solid var(--border); border-radius: 10px; padding: 10px 12px; background: var(--surface-2);
    display: flex; flex-direction: column; gap: 4px; min-height: 104px; }
  .tile h4 { margin: 0; font-size: 12px; font-weight: 600; color: var(--text-2); }
  .tile p { margin: 0; }
  .tile .big { font-size: 22px; font-weight: 700; font-variant-numeric: tabular-nums; line-height: 1.1; }
  .tile .big small { font-size: 12px; font-weight: 500; color: var(--muted); }
  .tile.tps .big { color: var(--c); }
  .tile.tps.slow { --c: var(--bad); }
  .tile.tps.mid { --c: var(--warn); }
  .tile.tps.pale { --c: var(--tps-pale); }
  .tile.tps.vivid { --c: var(--tps-vivid); }
  .tile.tps { border-color: color-mix(in srgb, var(--c) 35%, var(--border)); }
  .tile.hot .big { color: var(--bad); }
  .spark { margin-top: auto; height: 22px; display: flex; align-items: flex-end; gap: 1px; }
  .spark i { flex: 1; min-height: 1px; background: color-mix(in srgb, var(--c) 70%, transparent); border-radius: 1px 1px 0 0; }
  .meter { margin-top: auto; height: 6px; border-radius: 3px; background: var(--border); overflow: hidden; }
  .meter span { display: block; height: 100%; background: var(--c); border-radius: 3px; transition: width .4s; }
  .meter.temp span { background: var(--warn); }
  h4.sub { margin: 16px 0 6px; font-size: 13px; color: var(--text-2); }
  .recent { width: 100%; border-collapse: collapse; font-size: 12.5px; font-variant-numeric: tabular-nums; }
  .recent th, .recent td { padding: 5px 8px; border-bottom: 1px solid var(--border); text-align: left; }
  .recent th { color: var(--muted); font-weight: 500; }
  .recent .r { text-align: right; }
  .tpsv.slow { color: var(--bad); }
  .tpsv.mid { color: var(--warn); }
  .tpsv.pale { color: var(--tps-pale); }
  .tpsv.vivid { color: var(--tps-vivid); }
  section + section { margin-top: 14px; }
</style>
