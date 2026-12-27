<script lang="ts" module>
  // Se conserva al cambiar de sección.
  let lastQuery = "";
  let lastResults: import("../lib/api").HfRepo[] | null = null;
  let lastRepo: string | null = null;
</script>

<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { app } from "../lib/state.svelte";
  import { api, verdictText, type HfJob, type HfQuant, type HfRepo, type QuantRow, type ScenarioSet, type Verdict } from "../lib/api";
  import Scenarios from "../lib/Scenarios.svelte";
  import { ago, bytes, ctxLabel, pct } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import { IS_WEB } from "../lib/edition";
  import { isWindowsDesktop } from "../lib/platform";

  let query = $state(lastQuery);
  let results = $state<HfRepo[] | null>(lastResults);
  let searching = $state(false);
  let repo = $state<string | null>(lastRepo);
  let quants = $state<HfQuant[] | null>(null);
  let loadingQuants = $state(false);
  let ctx = $state(8192);
  let fits = $state<Record<string, QuantRow | string>>({});
  let scenQuant = $state<HfQuant | null>(null);
  let scen = $state<ScenarioSet | null | string>(null);
  async function showScenarios(q: HfQuant) {
    if (scenQuant === q) { scenQuant = null; return; }
    scenQuant = q; scen = null;
    if (!repo || !app.hw) return;
    try { scen = await api.hfScenarios(repo, q, { ...app.params, n_ctx: ctx }, app.hw, app.gpuIndex); }
    catch (err) { scen = String(err); }
  }
  let rec = $state<{ quant: string; reason: string } | null>(null);
  let job = $state<HfJob | null>(null);
  let hasToken = $state(false);
  let showToken = $state(false);
  let tokenDraft = $state("");
  let confirm = $state<HfQuant | null>(null);

  const verdictClass: Record<Verdict, string> = { comfortable: "ok", tight: "warn", needs_focus: "warn", vram_overflow: "bad", not_recommended: "bad" };
  const models = $derived(quants?.filter((q) => !q.mmproj) ?? []);
  const projectors = $derived(quants?.filter((q) => q.mmproj) ?? []);
  const repoInfo = $derived(results?.find((r) => r.id === repo) ?? null);
  // Gráfico del comparador: contexto máximo con todo en GPU (KV f16).
  const chart = $derived(models.map((q) => {
    const f = fits[q.files[0].path];
    return { q: q.quant, row: typeof f === "object" ? f : null };
  }));
  const chartMax = $derived(Math.max(1, ...chart.map((c) => c.row?.max_ctx_gpu[0]?.ctx ?? 0)));

  async function search(e?: Event) {
    e?.preventDefault();
    if (!query.trim()) return;
    searching = true;
    try { results = await api.hfSearch(query); lastResults = results; lastQuery = query; } catch (err) { app.fail(err); }
    searching = false;
  }

  async function open(id: string) {
    repo = id; lastRepo = id;
    quants = null; fits = {}; rec = null; confirm = null; scenQuant = null;
    loadingQuants = true;
    try { quants = await api.hfQuants(id); } catch (err) { app.fail(err); quants = []; }
    loadingQuants = false;
  }

  // Lee las cabeceras de una en una (para no saturar a Hugging Face) y recalcula al cambiar el contexto.
  let evalSeq = 0;
  async function evaluate() {
    if (!repo || !quants || !app.hw) return;
    const n = ++evalSeq;
    fits = {}; rec = null;
    const r = repo;
    const params = { ...app.params, n_ctx: ctx, gpu_layers: { mode: "auto" as const } };
    for (const q of models) {
      try {
        const f = await api.hfCompare(r, q, params, app.hw, app.gpuIndex);
        if (n !== evalSeq) return;
        fits[q.files[0].path] = f;
      } catch (err) {
        if (n !== evalSeq) return;
        fits[q.files[0].path] = String(err);
      }
    }
    const cands = models.flatMap((q) => {
      const f = fits[q.files[0].path];
      return typeof f === "object" ? [{ quant: q.quant, size: q.total_size, verdict: f.assessment.verdict, full_gpu: f.estimate.gpu_layers > f.estimate.n_layer || f.estimate.total.vram === 0 }] : [];
    });
    rec = await api.recommendQuant(cands, ctxLabel(ctx)).catch(() => null);
  }
  $effect(() => { ctx; if (quants) untrack(evaluate); });

  async function poll() {
    job = await api.hfDownloadStatus().catch(() => null);
    if (job && !job.finished) setTimeout(poll, 500);
  }
  async function download(q: HfQuant) {
    confirm = null;
    if (!repo) return;
    try { await api.hfDownload(repo, q); poll(); } catch (err) { app.fail(err); }
  }
  async function saveToken() {
    try { await api.hfSetToken(tokenDraft.trim() || null); hasToken = await api.hfHasToken(); tokenDraft = ""; showToken = false; } catch (err) { app.fail(err); }
  }

  onMount(async () => {
    poll();
    hasToken = await api.hfHasToken().catch(() => false);
    if (repo && !quants) open(repo);
  });

  const fmtNum = (n: number) => n >= 1e6 ? `${(n / 1e6).toFixed(1)} M` : n >= 1e3 ? `${Math.round(n / 1e3)} k` : String(n);
  const date = (s: string | null) => (s ? ago(Date.parse(s) / 1000) : "");
</script>

<header class="page-head">
  <div>
    <h1>Descubrir</h1>
    <p class="muted">Modelos GGUF de Hugging Face, con el veredicto para este PC antes de descargar nada.</p>
  </div>
  <button class="btn sm ghost" onclick={() => (showToken = !showToken)} title="Token de Hugging Face">
    <Icon name="link" size={14} /> {hasToken ? "Token guardado" : "Token"}
  </button>
</header>

{#if showToken}
  <section class="card token">
    <p class="small">Solo hace falta para repos con acceso restringido (Llama, Gemma…). {IS_WEB ? "Se guarda en el servidor, en el archivo hf-token de la carpeta de datos (solo lo lee LLMCC). También vale HF_TOKEN en /etc/llmcc/llmcc.env." : isWindowsDesktop() ? "Se guarda en el Administrador de credenciales de Windows, no en la base de datos de LLMCC." : "Se guarda en el archivo hf-token de la carpeta de datos de LLMCC, que solo puede leer tu usuario (permisos 600). También vale la variable HF_TOKEN."}</p>
    <form class="row" onsubmit={(e) => { e.preventDefault(); saveToken(); }}>
      <input class="input grow" type="password" placeholder={hasToken ? "Nuevo token (vacío = borrar)" : "hf_…"} bind:value={tokenDraft} autocomplete="off" aria-label="Token de Hugging Face" />
      <button class="btn" type="submit">{tokenDraft.trim() ? "Guardar" : hasToken ? "Borrar" : "Guardar"}</button>
    </form>
  </section>
{/if}

{#if job}
  <section class="card dl" class:done={job.finished}>
    {#if !job.finished}
      <div class="row"><Icon name="download" size={15} /> <span>Descargando <strong>{job.repo}</strong> · {job.quant}</span>
        <span class="muted small">{bytes(job.done)} de {bytes(job.total)}</span><span class="spacer"></span>
        <button class="btn sm ghost" onclick={() => api.hfDownloadCancel()}>Cancelar</button></div>
      <div class="bar"><span style="width:{pct(job.done, job.total)}%"></span></div>
      <p class="muted small">Se puede cancelar y retomar: lo descargado se conserva.</p>
    {:else if job.error}
      <div class="row bad"><Icon name="alert" size={15} /> {job.error}<span class="spacer"></span>
        <button class="btn sm ghost" onclick={() => { api.hfDownloadClear(); job = null; }}>Cerrar</button></div>
    {:else}
      <div class="row ok"><Icon name="ok" size={15} /> {job.quant} de {job.repo} descargado, verificado (SHA-256) y añadido a la Biblioteca.<span class="spacer"></span>
        <button class="btn sm" onclick={() => { app.libraryQuery = job?.repo ?? ""; app.page = "library"; }}>Ver en la Biblioteca</button>
        <button class="btn sm ghost" onclick={() => { api.hfDownloadClear(); job = null; }}>Cerrar</button></div>
    {/if}
  </section>
{/if}

<form class="searchbar" onsubmit={search}>
  <label class="search"><Icon name="search" size={15} />
    <input class="input" placeholder="Buscar modelos: qwen3, gemma, llama 8b…" bind:value={query} spellcheck="false" aria-label="Buscar en Hugging Face" />
  </label>
  <button class="btn primary" type="submit" disabled={searching || !query.trim()}>{searching ? "Buscando…" : "Buscar"}</button>
</form>

<div class="layout" class:has-repo={!!repo}>
  <section class="results">
    {#if results === null}
      <div class="card muted small">Escribe un nombre y pulsa «Buscar». Se ordena por descargas.</div>
    {:else if results.length === 0}
      <div class="card muted small">No hay repos GGUF con ese nombre.</div>
    {:else}
      <ul>
        {#each results as r (r.id)}
          <li>
            <button class="repo" class:on={repo === r.id} onclick={() => open(r.id)}>
              <strong>{r.id.split("/")[1]}</strong>
              <span class="muted small">{r.author ?? r.id.split("/")[0]}</span>
              <span class="meta small">
                <span title="Descargas">↓ {fmtNum(r.downloads)}</span>
                <span title="Me gusta">♥ {fmtNum(r.likes)}</span>
                {#if r.license}<span>{r.license}</span>{/if}
                <span>{date(r.last_modified)}</span>
                {#if r.gated}<span class="chip warn">restringido</span>{/if}
              </span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  {#if repo}
    <section class="card detail">
      <div class="detail-head">
        <div class="grow">
          <h2>{repo}</h2>
          {#if repoInfo}<p class="muted small">{repoInfo.license ?? "licencia sin indicar"} · actualizado {date(repoInfo.last_modified)}{#if repoInfo.gated} · pide aceptar la licencia en huggingface.co{/if}</p>{/if}
        </div>
        <label class="ctx"><span class="muted small">Contexto</span>
          <select class="input" bind:value={ctx}>
            {#each [4096, 8192, 16384, 32768, 65536, 131072] as c}<option value={c}>{ctxLabel(c)}</option>{/each}
          </select>
        </label>
      </div>

      {#if loadingQuants}
        <p class="muted small">Leyendo la lista de archivos…</p>
      {:else if quants && models.length === 0}
        <p class="muted small">Este repo no tiene archivos GGUF de modelo.</p>
      {:else if quants}
        {#if rec}
          <div class="rec"><Icon name="ok" size={16} /><div><strong>Recomendada: {rec.quant}</strong><p class="small">{rec.reason}</p></div></div>
        {/if}
        {#if chart.some((c) => c.row) && chart.some((c) => c.row && c.row.max_ctx_gpu[0]?.ctx !== c.row.train_ctx)}
          <div class="cmp" aria-label="Contexto máximo con todo el modelo en la GPU, por cuantización">
            <p class="cmp-title small">Contexto máximo con todo en la GPU (KV f16)</p>
            {#each chart as c (c.q)}
              {@const v = c.row?.max_ctx_gpu[0]?.ctx ?? null}
              <div class="cmp-row" title={c.row ? `${c.q}: ${v ? ctxLabel(v) : "no cabe entero en la GPU"} · ${bytes(c.row.size)} · calidad ${c.row.quality ?? "?"}` : c.q}>
                <span class="cmp-q">{c.q}</span>
                <span class="cmp-track">{#if v}<span class="cmp-bar" style="width:{(v / chartMax) * 100}%"></span>{/if}</span>
                <span class="cmp-v">{c.row ? (v ? ctxLabel(v) + (v === c.row.train_ctx ? " (tope)" : "") : "no cabe") : "…"}</span>
              </div>
            {/each}
          </div>
        {/if}
        <table class="quants">
          <thead><tr><th>Cuantización</th><th class="r">Tamaño</th><th>En este PC ({ctxLabel(ctx)})</th><th></th></tr></thead>
          <tbody>
            {#each models as q (q.files[0].path)}
              {@const f = fits[q.files[0].path]}
              <tr class:is-rec={rec?.quant === q.quant}>
                <td><strong>{q.quant}</strong>{#if q.files.length > 1} <span class="muted small">· {q.files.length} partes</span>{/if}
                  {#if typeof f === "object" && f.quality}<br /><span class="muted small">calidad {f.quality}</span>{/if}</td>
                <td class="r">{bytes(q.total_size)}</td>
                <td>
                  {#if f === undefined}<span class="muted small">calculando…</span>
                  {:else if typeof f === "string"}<span class="muted small" title={f}>no se pudo leer la cabecera</span>
                  {:else}
                    <span class="chip {verdictClass[f.assessment.verdict]}" title={f.assessment.summary}>{verdictText[f.assessment.verdict]}</span>
                    <span class="muted small"><span class="nw">VRAM {bytes(f.estimate.total.vram)}</span> · <span class="nw">RAM {bytes(f.estimate.total.ram)}</span>{#if f.estimate.gpu_layers <= f.estimate.n_layer} · {f.estimate.gpu_layers}/{f.estimate.n_layer + 1} capas en GPU{/if}</span>
                    <br /><span class="muted small" title="Contexto máximo con todo en GPU según el tipo de KV">máx. en GPU: {f.max_ctx_gpu.map((k) => `${k.ctx ? ctxLabel(k.ctx) : "—"} ${k.kv}`).join(" · ")}</span>
                  {/if}
                </td>
                <td class="r">
                  {#if confirm === q}
                    <button class="btn sm primary" onclick={() => download(q)}>Descargar {bytes(q.total_size)}</button>
                    <button class="btn sm ghost" onclick={() => (confirm = null)}>No</button>
                  {:else}
                    <div class="acts">
                      <button class="btn sm ghost" class:on={scenQuant === q} onclick={() => showScenarios(q)} title="Escenarios para esta cuantización">Escenarios</button>
                      <button class="btn sm" disabled={!!job && !job.finished} onclick={() => (confirm = q)}><Icon name="download" size={13} /> Descargar</button>
                    </div>
                  {/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
        {#if scenQuant}
          <div class="scen-box">
            <div class="row"><strong>Escenarios con {scenQuant.quant}</strong><span class="spacer"></span><button class="btn sm ghost" onclick={() => (scenQuant = null)}>Cerrar</button></div>
            {#if scen === null}<p class="muted small">Calculando…</p>
            {:else if typeof scen === "string"}<p class="muted small">No se pudo leer la cabecera: {scen}</p>
            {:else}<Scenarios set={scen} applyHint="Descárgalo para aplicarlo en el Simulador." />{/if}
          </div>
        {/if}
        {#if projectors.length}
          <p class="muted small">Proyectores de visión (mmproj): {projectors.map((p) => `${p.quant} (${bytes(p.total_size, true)})`).join(", ")}. Se descargan aparte.</p>
          <div class="row">{#each projectors as p}<button class="btn sm ghost" disabled={!!job && !job.finished} onclick={() => download(p)}><Icon name="eye" size={13} /> {p.quant}</button>{/each}</div>
        {/if}
        <p class="muted small">El veredicto sale de leer solo la cabecera de cada GGUF (unos MB), sin bajar el modelo. Las descargas van a la carpeta de LLMCC, se pueden retomar y se comprueban con su SHA-256.</p>
      {/if}
    </section>
  {/if}
</div>

<style>
  .acts { display: flex; gap: 6px; justify-content: flex-end; flex-wrap: wrap; }
  .acts .on { background: var(--accent-soft); }
  .scen-box { display: flex; flex-direction: column; gap: 10px; padding-top: 6px; }
  .cmp { display: flex; flex-direction: column; gap: 4px; }
  .cmp-title { color: var(--muted); font-weight: 600; margin-bottom: 2px; }
  .cmp-row { display: grid; grid-template-columns: 96px 1fr 86px; align-items: center; gap: 8px; font-size: 12px; }
  .cmp-q { font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .cmp-track { height: 10px; }
  .cmp-bar { display: block; height: 100%; min-width: 2px; background: var(--c-weights); border-radius: 2px 4px 4px 2px; }
  .cmp-v { text-align: right; font-variant-numeric: tabular-nums; color: var(--text-2); }
  .nw { white-space: nowrap; }
  .token { margin-bottom: 14px; display: flex; flex-direction: column; gap: 10px; }
  .row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .grow { flex: 1; min-width: 0; }
  .spacer { flex: 1; }
  .dl { margin-bottom: 14px; display: flex; flex-direction: column; gap: 8px; }
  .bar { height: 6px; border-radius: 3px; background: var(--surface-3); overflow: hidden; }
  .bar span { display: block; height: 100%; background: var(--accent); transition: width 300ms ease; }
  .ok { color: var(--ok); }
  .bad { color: var(--bad); }

  .searchbar { display: flex; gap: 8px; margin-bottom: 14px; }
  .search { flex: 1; position: relative; display: flex; align-items: center; color: var(--muted); }
  .search :global(svg) { position: absolute; left: 11px; pointer-events: none; }
  .search input { width: 100%; padding-left: 34px; }

  .layout { display: grid; grid-template-columns: 1fr; gap: 14px; align-items: start; }
  .layout.has-repo { grid-template-columns: minmax(260px, 340px) minmax(0, 1fr); }
  @media (max-width: 980px) { .layout.has-repo { grid-template-columns: 1fr; } }
  .results ul { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
  .repo {
    width: 100%; text-align: left; display: flex; flex-direction: column; gap: 2px; padding: 10px 12px; border-radius: var(--radius-sm);
    border: 1px solid var(--border); background: var(--surface); color: var(--text); cursor: pointer; font: inherit; transition: border-color var(--t), background var(--t);
  }
  .repo:hover { border-color: var(--border-strong); }
  .repo.on { border-color: var(--accent); background: linear-gradient(var(--accent-soft), var(--accent-soft)), var(--surface); }
  .repo strong { overflow-wrap: anywhere; }
  .meta { display: flex; flex-wrap: wrap; gap: 4px 10px; color: var(--text-2); margin-top: 2px; }
  .meta .chip { font-size: 10.5px; }

  .detail { display: flex; flex-direction: column; gap: 12px; min-width: 0; }
  .detail-head { display: flex; gap: 12px; align-items: flex-start; }
  .detail-head h2 { font-size: 15px; overflow-wrap: anywhere; }
  .ctx { display: flex; align-items: center; gap: 8px; }
  .ctx select { width: auto; }
  .rec { display: flex; gap: 10px; padding: 10px 14px; border-radius: var(--radius-sm); background: var(--ok-soft); color: var(--ok); border: 1px solid color-mix(in srgb, var(--ok) 35%, transparent); }
  .rec p { color: var(--text-2); }
  .rec :global(svg) { flex: none; margin-top: 2px; }
  .quants { width: 100%; }
  .quants th { text-align: left; }
  .quants th.r { text-align: right; }
  .quants td { vertical-align: middle; text-align: left; }
  .quants td.r { text-align: right; }
  .quants td .chip { margin-right: 6px; }
  .quants tr.is-rec td { background: color-mix(in srgb, var(--ok) 7%, transparent); }
  .r { text-align: right; white-space: nowrap; font-variant-numeric: tabular-nums; }
</style>
