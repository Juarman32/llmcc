<script lang="ts" module>
  let scannedThisSession = false;
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { app } from "../lib/state.svelte";
  import { api, hermesApi, verdictText, rulesBadge, type HermesModel, type LibraryEntry, type ModelDirs, type Verdict } from "../lib/api";
  import { ago, bytes, ctxLabel, paramsLabel } from "../lib/format";
  import Icon from "../lib/Icon.svelte";

  type Filter = "all" | "fits" | "vision" | "moe";
  type Sort = "name" | "size" | "verdict" | "used" | "added" | "family" | "params";

  let query = $state(app.libraryQuery);
  app.libraryQuery = "";
  let filter = $state<Filter>("all");
  let sort = $state<Sort>((localStorage.getItem("librarySort") as Sort) ?? "name");
  let showDrafts = $state(false);
  let showDirs = $state(false);
  // Entradas del router de Hermes por archivo de modelo (para «En Hermes»).
  let inHermes = $state<Record<string, HermesModel[]>>({});
  $effect(() => {
    void app.hermesRev;
    hermesApi.info().then((i) => {
      const by: Record<string, HermesModel[]> = {};
      for (const m of i.state?.models ?? []) (by[m.model.toLowerCase()] ??= []).push(m);
      inHermes = by;
    }).catch(() => {});
  });
  let dirs = $state<ModelDirs | null>(null);
  /** Perfil elegido por modelo para "Iniciar". */
  let chosen = $state<Record<number, number | null>>({});

  const verdictRank: Record<Verdict, number> = { comfortable: 0, tight: 1, needs_focus: 2, vram_overflow: 3, not_recommended: 4 };
  const verdictClass: Record<Verdict, string> = { comfortable: "ok", tight: "warn", needs_focus: "warn", vram_overflow: "bad", not_recommended: "bad" };

  // ---- Filtros avanzados (familia, cuantización, tamaño, uso) y agrupar ----
  type SizeB = "all" | "s" | "m" | "l" | "xl";
  type Where = "all" | "hermes" | "used" | "unused" | "probed";
  const savedF = (() => { try { return JSON.parse(localStorage.getItem("libraryFilters") ?? "{}"); } catch { return {}; } })();
  let fam = $state<string>(savedF.fam ?? "");
  let quant = $state<string>(savedF.quant ?? "");
  let sizeB = $state<SizeB>(savedF.sizeB ?? "all");
  let where = $state<Where>(savedF.where ?? "all");
  let grouped = $state<boolean>(savedF.grouped ?? false);
  let collapsed = $state<Record<string, boolean>>({});
  $effect(() => { localStorage.setItem("libraryFilters", JSON.stringify({ fam, quant, sizeB, where, grouped })); });
  const SIZES: Record<SizeB, [string, number, number]> = {
    all: ["Cualquier tamaño", 0, Infinity], s: ["Menos de 8 GB", 0, 8e9], m: ["8–16 GB", 8e9, 16e9], l: ["16–32 GB", 16e9, 32e9], xl: ["Más de 32 GB", 32e9, Infinity],
  };
  /** Familia a partir del nombre: lo que va antes del tamaño o la cuantización
   *  ("Qwen4-35B-A3B" → Qwen4, "gemma-4-12B-it" → Gemma 4, "gpt-oss-20b" → Gpt oss). */
  function familyOf(m: LibraryEntry["model"]): string {
    const base = (m.name ?? m.path.split(/[\\/]/).pop() ?? "").replace(/\.gguf$/i, "");
    const toks = base.split(/[-_\s]+/).filter(Boolean);
    const out: string[] = [];
    for (const t of toks) {
      if (/^\d+(\.\d+)?[bm]$/i.test(t) || /^a\d+(\.\d+)?b$/i.test(t) || /^(ud|i?q\d.*|bf16|f16|f32|mxfp4|gguf|gsq|it|instruct|chat|base|\d{5}|of)$/i.test(t)) break;
      out.push(t);
    }
    const words = (out.length ? out : toks.slice(0, 1)).map((w) => /^[a-z]{2,3}$/.test(w) ? w.toUpperCase() : w.charAt(0).toUpperCase() + w.slice(1));
    return words.join(" ");
  }
  const famKey = (m: LibraryEntry["model"]) => familyOf(m).toLowerCase();

  const all = $derived(app.library ?? []);
  const drafts = $derived(all.filter((e) => e.model.draft).length);
  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    const list = all.filter((e) => {
      const m = e.model;
      if (m.draft && !showDrafts) return false;
      if (q && ![m.name, m.path, m.architecture, m.quantization, m.hf_repo].some((x) => x?.toLowerCase().includes(q))) return false;
      if (fam && famKey(m) !== fam) return false;
      if (quant && (m.quantization ?? "—") !== quant) return false;
      if (sizeB !== "all" && !(m.size_bytes >= SIZES[sizeB][1] && m.size_bytes < SIZES[sizeB][2])) return false;
      if (where === "hermes" && !(inHermes[m.path.toLowerCase()]?.length)) return false;
      if (where === "used" && !e.last_run) return false;
      if (where === "unused" && e.last_run) return false;
      if (where === "probed" && !app.probes[m.path]) return false;
      if (filter === "fits") return e.fit != null && verdictRank[e.fit.assessment.verdict] <= 1;
      if (filter === "vision") return m.mmproj != null;
      if (filter === "moe") return m.expert_count != null && m.expert_count > 0;
      return true;
    });
    const name = (e: LibraryEntry) => (e.model.name ?? e.model.path).toLowerCase();
    const cmp: Record<Sort, (a: LibraryEntry, b: LibraryEntry) => number> = {
      name: (a, b) => name(a).localeCompare(name(b)),
      size: (a, b) => b.model.size_bytes - a.model.size_bytes,
      verdict: (a, b) => (a.fit ? verdictRank[a.fit.assessment.verdict] : 9) - (b.fit ? verdictRank[b.fit.assessment.verdict] : 9) || name(a).localeCompare(name(b)),
      used: (a, b) => (b.last_run?.started_at ?? 0) - (a.last_run?.started_at ?? 0) || name(a).localeCompare(name(b)),
      added: (a, b) => b.model.added_at - a.model.added_at,
      family: (a, b) => famKey(a.model).localeCompare(famKey(b.model)) || b.model.n_params - a.model.n_params,
      params: (a, b) => b.model.n_params - a.model.n_params,
    };
    return list.sort((a, b) => Number(a.model.missing) - Number(b.model.missing) || cmp[sort](a, b));
  });

  $effect(() => { localStorage.setItem("librarySort", sort); });

  // Opciones de los filtros, con cuántos hay de cada (sin contar auxiliares ni ausentes).
  const base = $derived(all.filter((e) => (showDrafts || !e.model.draft)));
  const famOpts = $derived.by(() => {
    const m = new Map<string, { label: string; n: number; bytes: number }>();
    for (const e of base) {
      const k = famKey(e.model);
      const x = m.get(k) ?? { label: familyOf(e.model), n: 0, bytes: 0 };
      x.n++; x.bytes += e.model.size_bytes;
      m.set(k, x);
    }
    return [...m.entries()].sort((a, b) => b[1].n - a[1].n || a[1].label.localeCompare(b[1].label));
  });
  const quantOpts = $derived.by(() => {
    const m = new Map<string, number>();
    for (const e of base) { const q = e.model.quantization ?? "—"; m.set(q, (m.get(q) ?? 0) + 1); }
    return [...m.entries()].sort((a, b) => a[0].localeCompare(b[0]));
  });
  const activeFilters = $derived([fam, quant].filter(Boolean).length + Number(sizeB !== "all") + Number(where !== "all") + Number(filter !== "all") + Number(!!query.trim()));
  function clearFilters() { fam = ""; quant = ""; sizeB = "all"; where = "all"; filter = "all"; query = ""; }
  const groups = $derived.by(() => {
    if (!grouped) return [{ key: "", label: "", items: shown, bytes: 0 }];
    const m = new Map<string, { key: string; label: string; items: LibraryEntry[]; bytes: number }>();
    for (const e of shown) {
      const k = famKey(e.model);
      const g = m.get(k) ?? { key: k, label: familyOf(e.model), items: [], bytes: 0 };
      g.items.push(e); g.bytes += e.model.size_bytes;
      m.set(k, g);
    }
    return [...m.values()].sort((a, b) => a.label.localeCompare(b.label));
  });

  const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
  const summary = $derived(
    plural(all.length - drafts, "modelo", "modelos") +
    (drafts ? ` y ${plural(drafts, "auxiliar", "auxiliares")}` : "") +
    (dirs ? ` en ${plural(dirs.dirs.length, "carpeta", "carpetas")}.` : "."),
  );

  onMount(async () => {
    if (!app.hw) await app.loadHardware();
    await app.loadLibrary();
    void app.loadProbes();
    // Una vez por sesión, buscar cambios en las carpetas (si nada cambió
    // apenas tarda: no se releen los archivos con el mismo tamaño y fecha).
    if (!scannedThisSession) { scannedThisSession = true; await app.scanLibrary(); }
    dirs = await api.modelDirs().catch(() => null);
  });

  async function addDir() {
    const p = await open({ directory: true, multiple: false });
    if (typeof p !== "string" || !dirs) return;
    if (dirs.dirs.includes(p)) return;
    await saveDirs([...dirs.dirs, p]);
  }
  async function saveDirs(d: string[] | null) {
    try {
      await api.setModelDirs(d);
      dirs = await api.modelDirs();
      await app.scanLibrary();
    } catch (e) { app.fail(e); }
  }
  async function forget(e: LibraryEntry) {
    try { await api.libraryForget(e.model.id); await app.loadLibrary(); } catch (err) { app.fail(err); }
  }
  function profileFor(e: LibraryEntry) {
    const id = chosen[e.model.id] ?? e.profiles[0]?.id ?? null;
    return e.profiles.find((p) => p.id === id) ?? null;
  }
  const folder = (p: string) => p.replace(/[\\/][^\\/]*$/, "");
</script>

<header class="page-head">
  <div>
    <h1>Biblioteca</h1>
    <p class="muted">
      {#if app.library}{summary}{/if}
      El veredicto se calcula ahora, con la memoria libre de este momento.
    </p>
  </div>
  <div class="head-actions">
    <button class="btn" class:on={showDirs} onclick={() => (showDirs = !showDirs)} aria-expanded={showDirs}><Icon name="folder" /> Carpetas</button>
    <button class="btn primary" onclick={() => app.scanLibrary()} disabled={app.libraryBusy}>
      <Icon name="refresh" /> {app.libraryBusy ? "Buscando…" : "Buscar modelos"}
    </button>
  </div>
</header>

{#if showDirs && dirs}
  <section class="card dirs">
    <div class="card-title"><Icon name="folder" /> Carpetas de modelos <span class="muted small">· se recorren hasta 5 niveles; se ignoran las ocultas</span></div>
    <ul>
      {#each dirs.dirs as d}
        <li>
          <span class="mono">{d}</span>
          <button class="btn icon sm ghost" onclick={() => api.revealPath(d).catch((e) => app.fail(e))} aria-label="Abrir {d}" title="Abrir"><Icon name="link" size={14} /></button>
          <button class="btn icon sm ghost" onclick={() => saveDirs(dirs!.dirs.filter((x) => x !== d))} aria-label="Quitar {d}" title="Quitar"><Icon name="x" size={14} /></button>
        </li>
      {/each}
    </ul>
    <div class="row">
      <button class="btn sm" onclick={addDir}><Icon name="plus" size={14} /> Añadir carpeta</button>
      {#if dirs.custom}<button class="btn sm ghost" onclick={() => saveDirs(null)}>Volver a las de por defecto</button>{/if}
    </div>
  </section>
{/if}


<div class="toolbar">
  <label class="search">
    <Icon name="search" size={15} />
    <input class="input" placeholder="Buscar por nombre, arquitectura, cuantización…" bind:value={query} aria-label="Buscar modelos" spellcheck="false" />
  </label>
  <div class="seg" role="radiogroup" aria-label="Filtro">
    {#each [["all", "Todos"], ["fits", "Caben"], ["vision", "Visión"], ["moe", "MoE"]] as [v, t]}
      <button role="radio" aria-checked={filter === v} class:on={filter === v} onclick={() => (filter = v as Filter)}>{t}</button>
    {/each}
  </div>
  <label class="sort">
    <span class="muted small">Ordenar</span>
    <select class="input" bind:value={sort}>
      <option value="name">Nombre</option>
      <option value="verdict">Veredicto</option>
      <option value="size">Tamaño</option>
      <option value="used">Último uso</option>
      <option value="added">Añadido</option>
      <option value="family">Familia</option>
      <option value="params">Parámetros</option>
    </select>
  </label>
  {#if drafts}
    <label class="switch small"><input type="checkbox" bind:checked={showDrafts} /> Auxiliares ({drafts})</label>
  {/if}
</div>
<div class="toolbar filters">
  <select class="input" bind:value={fam} aria-label="Familia">
    <option value="">Todas las familias ({famOpts.length})</option>
    {#each famOpts as [k, f]}<option value={k}>{f.label} · {f.n} · {bytes(f.bytes)}</option>{/each}
  </select>
  <select class="input" bind:value={quant} aria-label="Cuantización">
    <option value="">Todas las cuantizaciones</option>
    {#each quantOpts as [q, n]}<option value={q}>{q} · {n}</option>{/each}
  </select>
  <select class="input" bind:value={sizeB} aria-label="Tamaño">
    {#each Object.entries(SIZES) as [k, v]}<option value={k}>{v[0]}</option>{/each}
  </select>
  <select class="input" bind:value={where} aria-label="Uso">
    <option value="all">Cualquier uso</option>
    <option value="hermes">En Hermes</option>
    <option value="used">Usados alguna vez</option>
    <option value="unused">Sin usar</option>
    <option value="probed">Con prueba de agente</option>
  </select>
  <label class="switch small"><input type="checkbox" bind:checked={grouped} /> Agrupar por familia</label>
  {#if activeFilters}
    <span class="muted small">{shown.length} de {base.length}</span>
    <button class="btn sm ghost" onclick={clearFilters}><Icon name="x" size={13} /> Quitar filtros ({activeFilters})</button>
  {/if}
</div>

{#if !app.library}
  <div class="card muted">Cargando la biblioteca…</div>
{:else if all.length === 0}
  <div class="card empty">
    <Icon name="library" size={28} />
    <strong>No hay modelos todavía</strong>
    <p class="muted">Añade la carpeta donde guardas tus .gguf y pulsa «Buscar modelos», o abre uno en el Simulador.</p>
    <button class="btn" onclick={() => (showDirs = true)}><Icon name="folder" /> Configurar carpetas</button>
  </div>
{:else if shown.length === 0}
  <div class="card muted">Ningún modelo coincide con el filtro.</div>
{:else}
  {#snippet item(e: LibraryEntry)}
      {@const m = e.model}
      {@const prof = profileFor(e)}
      <li class="card item" class:missing={m.missing}>
        <div class="info">
          <div class="title">
            <strong title={m.name ?? ""}>{m.name ?? m.path.split(/[\\/]/).pop()}</strong>
            {#if m.missing}<span class="chip bad">No encontrado</span>{/if}
          </div>
          <p class="muted small path" title={m.path}>{m.path}</p>
          <div class="chips">
            <span class="chip accent">{m.architecture}</span>
            <span class="chip">{paramsLabel(m.n_params)}</span>
            {#if m.quantization}<span class="chip">{m.quantization}</span>{/if}
            <span class="chip">{bytes(m.size_bytes)}</span>
            {#if m.context_length}<span class="chip">ctx {ctxLabel(m.context_length)}</span>{/if}
            {#if m.expert_count}<span class="chip warn">MoE</span>{/if}
            {#if m.mmproj}<span class="chip ok" title={m.mmproj}><Icon name="eye" size={12} /> Visión</span>{/if}
            {#if m.parts.length > 1}<span class="chip">{m.parts.length} partes</span>{/if}
            {#if m.draft}<span class="chip outline" title="Modelo borrador para decodificación especulativa: no se usa solo">Auxiliar</span>{/if}
            {#if m.hf_repo}<span class="chip outline" title={m.hf_file ?? ""}>{m.hf_repo}</span>{/if}
            {#each inHermes[m.path.toLowerCase()] ?? [] as h (h.id)}
              <span class="chip hermes-chip" class:bad={!!h.last_error} title={h.last_error ? `No arranca en el router: ${h.last_error}` : `En el selector de Hermes como ${h.id}`}>Hermes {h.ctx ? ctxLabel(h.ctx) : ""}{#if h.last_error} ✗{/if}</span>
            {/each}
          </div>
        </div>

        <div class="status">
          {#if e.fit}
            <span class="chip {verdictClass[e.fit.assessment.verdict]} verdict" title={e.fit.assessment.summary}>{verdictText[e.fit.assessment.verdict]}</span>
            {#if app.libraryRules[m.path]}
              {@const rr = app.libraryRules[m.path]}
              <span class="chip {rulesBadge(rr).cls}" title={rr.findings.filter((f) => f.severity !== "info").map((f) => `${f.title}: ${f.detail}`).join(" · ") || "Ninguna regla de la malla salta con esta configuración"}>{rulesBadge(rr).text}</span>
            {/if}
            {#if app.probes[m.path]}
              {@const pr = app.probes[m.path]}
              <span class="chip {pr.passed === pr.total ? 'ok' : pr.passed >= pr.total - 1 ? 'warn' : 'bad'}"
                title="Prueba de herramientas ({pr.extended ? 'ampliada' : 'básica'}, {ago(pr.at)}): {pr.report?.cases.map((c) => `${c.ok ? '✓' : '✗'} ${c.name}`).join(' · ') ?? ''}{pr.tok_s ? ` · ${pr.tok_s.toFixed(0)} tok/s` : ''}">Agente: {pr.passed}/{pr.total}</span>
            {/if}
            <span class="muted small">
              {e.fit.profile ? `perfil «${e.fit.profile}»` : "por defecto"} · {ctxLabel(e.fit.estimate.n_ctx)} ·
              VRAM {bytes(e.fit.estimate.total.vram)} · RAM {bytes(e.fit.estimate.total.ram)}
            </span>
          {:else if e.error}
            <span class="chip bad" title={e.error}>No se pudo leer</span>
          {:else if m.draft}
            <span class="muted small">Se carga junto a otro modelo</span>
          {/if}
          <span class="muted small">
            {#if e.last_run}Usado {ago(e.last_run.started_at)}{#if e.last_run.proc_vram} · {bytes(e.last_run.proc_vram)} VRAM real{/if} · {e.runs} {e.runs === 1 ? "vez" : "veces"}{:else}Sin usar{/if}
          </span>
        </div>

        <div class="actions">
          {#if !m.missing && !m.draft}
            {#if e.profiles.length > 1}
              <select class="input sm" aria-label="Perfil para {m.name}" value={prof?.id}
                onchange={(ev) => (chosen[m.id] = +ev.currentTarget.value)}>
                {#each e.profiles as p}<option value={p.id}>{p.name}</option>{/each}
              </select>
            {/if}
            <button class="btn sm primary" disabled={app.running || app.busy || !app.serverPath}
              title={app.running ? "Ya hay un modelo en marcha" : !app.serverPath ? "Elige llama-server en el Simulador" : prof ? `Iniciar con «${prof.name}»` : "Iniciar con los parámetros por defecto"}
              onclick={() => app.startWith(m.path, prof)}>
              <Icon name="play" size={14} /> {e.profiles.length === 1 && prof ? prof.name : "Iniciar"}
            </button>
            <button class="btn sm" onclick={() => app.openInSim(m.path, prof ?? undefined)}><Icon name="sim" size={14} /> Simular</button>
            <button class="btn sm hermes" aria-label="Enviar {m.name} a Hermes"
              title={prof ? `Enviar a Hermes con «${prof.name}»` : "Enviar a Hermes (contexto de 64K)"}
              onclick={() => (app.hermesTarget = { path: m.path, name: m.name ?? m.path.split(/[\\/]/).pop() ?? "", params: prof?.params ?? null, options: null, profileId: prof?.id ?? null, profileName: prof?.name ?? null })}>
              Hermes</button>
          {/if}
          {#if m.missing}
            <button class="btn sm ghost" onclick={() => forget(e)} title="Quita el registro; no borra nada del disco"><Icon name="trash" size={14} /> Olvidar</button>
          {:else}
            <button class="btn icon sm ghost" onclick={() => api.revealPath(m.path).catch((err) => app.fail(err))}
              aria-label="Abrir carpeta de {m.name}" title="Mostrar en {folder(m.path)}"><Icon name="folder" size={15} /></button>
          {/if}
        </div>
      </li>
  {/snippet}
  {#each groups as g (g.key)}
    {#if grouped}
      <button class="ghead" onclick={() => (collapsed[g.key] = !collapsed[g.key])} aria-expanded={!collapsed[g.key]}>
        <span class="caret" class:shut={collapsed[g.key]}>▾</span>
        <strong>{g.label}</strong>
        <span class="muted small">{g.items.length} {g.items.length === 1 ? "modelo" : "modelos"} · {bytes(g.bytes)}</span>
      </button>
    {/if}
    {#if !collapsed[g.key]}
      <ul class="list">
        {#each g.items as e (e.model.id)}{@render item(e)}{/each}
      </ul>
    {/if}
  {/each}
{/if}

<style>
  .head-actions { display: flex; gap: 8px; flex: none; }
  .btn.on { border-color: var(--accent); color: var(--accent-strong); }

  .dirs { margin-bottom: 14px; display: flex; flex-direction: column; gap: 10px; }
  .dirs ul { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 4px; }
  .dirs li { display: flex; align-items: center; gap: 6px; padding: 4px 4px 4px 10px; border-radius: 8px; background: var(--bg); border: 1px solid var(--border); }
  .dirs li .mono { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .row { display: flex; gap: 8px; }

  .toolbar { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; margin-bottom: 14px; }
  .search { flex: 1 1 280px; position: relative; display: flex; align-items: center; color: var(--muted); }
  .search :global(svg) { position: absolute; left: 11px; pointer-events: none; }
  .search input { width: 100%; padding-left: 34px; }
  .sort { display: flex; align-items: center; gap: 8px; }
  .sort select { width: auto; }
  .filters { margin-top: -6px; }
  .filters select { width: auto; max-width: 260px; }
  .ghead { display: flex; align-items: center; gap: 10px; width: 100%; background: none; border: 0; color: inherit; font: inherit; cursor: pointer; padding: 10px 2px 8px; text-align: left; }
  .ghead strong { font-size: 15px; }
  .caret { display: inline-block; transition: transform var(--t); color: var(--muted); }
  .caret.shut { transform: rotate(-90deg); }

  .empty { display: flex; flex-direction: column; align-items: center; gap: 8px; padding: 40px; text-align: center; color: var(--muted); }
  .empty strong { color: var(--text); font-size: 15px; }

  .list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 10px; }
  .item { display: grid; grid-template-columns: minmax(0, 1.5fr) minmax(220px, 1fr) 372px; gap: 18px; align-items: center; padding: 14px 16px; transition: border-color var(--t); }
  .item:hover { border-color: var(--border-strong); }
  .item.missing { opacity: .62; }
  @media (max-width: 1100px) { .item { grid-template-columns: minmax(0, 1fr) 372px; } .status { grid-column: 1 / -1; grid-row: 2; } }
  .info { min-width: 0; display: flex; flex-direction: column; gap: 6px; }
  .title { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .title strong { font-size: 14.5px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .path { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; direction: rtl; text-align: left; margin-top: -4px; }
  .chips { display: flex; flex-wrap: wrap; gap: 5px; }
  .chips .chip { font-size: 11.5px; }
  .chips :global(svg) { vertical-align: -2px; }
  .status { display: flex; flex-direction: column; gap: 4px; align-items: flex-start; min-width: 0; }
  .verdict { font-weight: 600; }
  .actions { display: flex; align-items: center; gap: 6px; justify-content: flex-end; }
  .actions select { width: 150px; height: 30px; }
</style>
