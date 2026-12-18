<script lang="ts">
  // Plantillas por tarea, importar y exportar perfiles (desde la tarjeta Perfiles del Simulador).
  import { open, save } from "@tauri-apps/plugin-dialog";
  import { app } from "./state.svelte";
  import { api, flattenOptions, verdictText, type ImportPreview, type TaskPlan } from "./api";
  import { ctxLabel } from "./format";
  import Icon from "./Icon.svelte";

  let { mode = $bindable<"tasks" | "import" | "export" | null>(null) }: { mode?: "tasks" | "import" | "export" | null } = $props();

  const close = () => { mode = null; };
  const verdictClass = (v: string) => (v === "comfortable" ? "ok" : v === "tight" || v === "needs_focus" ? "warn" : "bad");

  // --- Plantillas -------------------------------------------------------------
  let plans = $state<TaskPlan[] | null>(null);
  let plansError = $state<string | null>(null);
  $effect(() => {
    if (mode !== "tasks" || !app.hw || !app.modelPath) return;
    plans = null; plansError = null;
    api.taskPlans(app.modelPath, app.hw, app.gpuIndex, app.serverPath || null)
      .then((p) => (plans = p)).catch((e) => (plansError = String(e)));
  });
  function applyPlan(p: TaskPlan) {
    app.applyParams(p.params);
    app.options = flattenOptions(p.options);
    app.task = p.task;
    app.profileId = null;
    close();
  }
  async function savePlan(p: TaskPlan) {
    applyPlan(p);
    await app.saveProfile(p.name);
  }

  // --- Importar ---------------------------------------------------------------
  let importPath = $state<string | null>(null);
  let preview = $state<ImportPreview | null>(null);
  let importBusy = $state(false);
  let importName = $state("");
  let targetModel = $state<number | null>(null);
  let models = $state<{ id: number; name: string }[]>([]);
  async function pickImport() {
    const p = await open({ multiple: false, filters: [{ name: "Perfil de LLMCC", extensions: ["yaml", "yml", "json"] }] });
    if (typeof p !== "string") { if (!importPath) close(); return; }
    importPath = p; targetModel = null;
    await loadPreview();
  }
  async function loadPreview() {
    if (!importPath || !app.hw) return;
    importBusy = true;
    try {
      preview = await api.profileImportPreview(importPath, targetModel, app.hw, app.gpuIndex, app.serverPath || null);
      importName = preview.imported?.file.profile.name ?? "";
      if (preview.model) targetModel = preview.model.id;
      if (!models.length) {
        const lib = app.library ?? (await api.libraryEntries(app.hw, app.gpuIndex));
        models = lib.filter((e) => !e.model.missing && !e.model.draft).map((e) => ({ id: e.model.id, name: `${e.model.name ?? e.model.path.split(/[\\/]/).pop()} · ${e.model.quantization ?? ""}` }));
      }
    } catch (e) { app.fail(e); close(); }
    importBusy = false;
  }
  $effect(() => { if (mode === "import" && !importPath) pickImport(); });
  async function applyImport() {
    if (!importPath || targetModel == null || !app.hw) return;
    importBusy = true;
    try {
      const list = await api.profileImportApply(importPath, targetModel, importName.trim() || "Importado", app.hw, app.gpuIndex, app.serverPath || null);
      const m = models.find((x) => x.id === targetModel);
      const saved = list.find((p) => p.name === (importName.trim() || "Importado"));
      if (targetModel === app.modelId) {
        app.profiles = list;
        if (saved) app.applyProfile(saved);
      }
      app.notice = `Perfil «${saved?.name}» guardado en ${m?.name ?? "el modelo"}.`;
      importPath = null; preview = null; close();
    } catch (e) { app.fail(e); }
    importBusy = false;
  }
  function cancelImport() { importPath = null; preview = null; close(); }

  // --- Exportar ---------------------------------------------------------------
  const exportProfile = $derived(app.profiles.find((p) => p.id === app.profileId) ?? null);
  let withBench = $state(true);
  let withSha = $state(false);
  let withPrivate = $state(false);
  let exportBusy = $state(false);
  async function doExport() {
    if (!exportProfile || !app.hw) return;
    const safe = exportProfile.name.replace(/[^\p{L}\p{N} _.-]+/gu, "").trim() || "perfil";
    let dest: string | null;
    try {
      dest = await save({ defaultPath: `${safe}.yaml`, filters: [{ name: "YAML", extensions: ["yaml"] }, { name: "JSON", extensions: ["json"] }] });
    } catch (e) { app.fail(e); return; }
    if (!dest) return;
    exportBusy = true;
    try {
      await api.profileExport(exportProfile.id, dest, withBench, withSha, withPrivate, app.hw, app.serverPath || null);
      app.notice = `Perfil exportado a ${dest}`;
      close();
    } catch (e) { app.fail(e); }
    exportBusy = false;
  }
</script>

{#if mode === "tasks"}
  <div class="dlg-back" role="presentation" onclick={close}></div>
  <div class="dlg wide" role="dialog" aria-modal="true" aria-labelledby="tp-title">
    <header>
      <h2 id="tp-title"><Icon name="save" /> Plantillas por tarea</h2>
      <button class="btn icon sm ghost" onclick={close} aria-label="Cerrar"><Icon name="x" size={14} /></button>
    </header>
    <p class="muted small">Ajustan contexto, muestreo y slots para cada uso, adaptados a {app.model?.name ?? "este modelo"} y a este PC. Aplicar solo cambia los controles; guárdalo como perfil si te sirve.</p>
    {#if plansError}<p class="bad small">{plansError}</p>{/if}
    {#if !plans && !plansError}<p class="muted">Calculando…</p>{/if}
    {#if plans}
      <div class="plans">
        {#each plans as p (p.task)}
          <article class="plan" class:off={!p.available}>
            <div class="ph">
              <strong>{p.label}</strong>
              <span class="chip">{ctxLabel(p.params.n_ctx)}</span>
              <span class="chip {p.available ? verdictClass(p.assessment.verdict) : ''}">{p.available ? verdictText[p.assessment.verdict] : "No disponible"}</span>
            </div>
            <p class="small purpose">{p.purpose}</p>
            <ul class="small">{#each p.notes as n}<li>{n}</li>{/each}</ul>
            <div class="opts">
              {#each Object.entries(flattenOptions(p.options)) as [k, v]}<code>{k}{v ? ` ${v}` : ""}</code>{/each}
            </div>
            <div class="pa">
              <button class="btn sm" disabled={!p.available} onclick={() => applyPlan(p)}>Aplicar</button>
              <button class="btn sm primary" disabled={!p.available || app.modelId == null} onclick={() => savePlan(p)}>Guardar como perfil</button>
            </div>
          </article>
        {/each}
      </div>
    {/if}
  </div>
{/if}

{#if mode === "import" && preview}
  {@const imp = preview.imported}
  <div class="dlg-back" role="presentation" onclick={cancelImport}></div>
  <div class="dlg wide" role="dialog" aria-modal="true" aria-labelledby="ip-title">
    <header>
      <h2 id="ip-title"><Icon name="download" /> Importar perfil</h2>
      <button class="btn icon sm ghost" onclick={cancelImport} aria-label="Cerrar"><Icon name="x" size={14} /></button>
    </header>
    <p class="muted small path">{importPath}</p>
    {#if !imp}
      <div class="rejected">
        <p><Icon name="x" size={15} /> <strong>Perfil rechazado.</strong> No se ha importado nada.</p>
        <ul class="small">{#each preview.errors as e}<li>{e}</li>{/each}</ul>
      </div>
      <div class="dlg-actions"><button class="btn" onclick={cancelImport}>Cerrar</button></div>
    {:else}
      <div class="two">
        <div class="col">
          <h3>Perfil</h3>
          <p><strong>{imp.file.profile.name}</strong>{#if imp.file.profile.task} <span class="chip">{imp.file.profile.task}</span>{/if}</p>
          <p class="small muted">Para <code>{imp.file.profile.model.file}</code>{#if imp.file.profile.model.repository} de {imp.file.profile.model.repository}{/if}{#if imp.file.profile.engine_version} · llama.cpp {imp.file.profile.engine_version}{/if}</p>
          {#if imp.file.profile.description}
            <div class="untrusted small"><span class="muted">Descripción del autor (no verificada):</span><p>{imp.file.profile.description}</p></div>
          {/if}
          {#if imp.file.hardware}
            <p class="small muted">Creado en: {[imp.file.hardware.gpu, imp.file.hardware.vram_gb != null ? `${imp.file.hardware.vram_gb} GiB VRAM` : null, imp.file.hardware.cpu, imp.file.hardware.ram_gb != null ? `${imp.file.hardware.ram_gb} GiB RAM` : null].filter(Boolean).join(" · ")}</p>
          {/if}
          {#if imp.file.benchmark?.generation_tokens_per_second}
            <p class="small muted">Su benchmark: {imp.file.benchmark.generation_tokens_per_second} tok/s generando{imp.file.benchmark.prompt_tokens_per_second ? `, ${imp.file.benchmark.prompt_tokens_per_second} tok/s de prefill` : ""}.</p>
          {/if}
          {#each imp.warnings as w}<p class="warn small"><Icon name="alert" size={13} /> {w}</p>{/each}

          <label class="field"><span>Modelo de tu Biblioteca</span>
            <select class="input" bind:value={targetModel} onchange={loadPreview}>
              <option value={null}>{preview.model ? "" : "No lo tienes: elige otro"}</option>
              {#each models as m}<option value={m.id}>{m.name}</option>{/each}
            </select>
          </label>
          <label class="field"><span>Guardar como</span>
            <input class="input" bind:value={importName} maxlength="60" />
          </label>
          {#if preview.replaces}<p class="warn small"><Icon name="alert" size={13} /> Sustituye a tu perfil con ese nombre.</p>{/if}
        </div>
        <div class="col">
          <h3>Cambios</h3>
          {#if preview.changes.length}
            <table class="diff">
              <thead><tr><th>Parámetro</th><th>Ahora</th><th>Con el perfil</th></tr></thead>
              <tbody>
                {#each preview.changes as c}
                  <tr><td>{c.field}</td><td class="muted">{c.before ?? "—"}</td><td>{c.after ?? "(se quita)"}</td></tr>
                {/each}
              </tbody>
            </table>
          {:else}<p class="muted small">Igual que tu perfil actual.</p>{/if}
          {#if preview.adapted}
            {@const a = preview.adapted}
            <h3>En este PC</h3>
            <p class="small {verdictClass(a.assessment.verdict)}"><strong>{verdictText[a.assessment.verdict]}:</strong> {a.assessment.summary}</p>
            <ul class="small">{#each a.notes as n}<li>{n}</li>{/each}</ul>
          {/if}
        </div>
      </div>
      <div class="dlg-actions">
        <button class="btn ghost" onclick={cancelImport}>Cancelar</button>
        <button class="btn primary" disabled={importBusy || targetModel == null || !preview.adapted} onclick={applyImport}>
          <Icon name="check" size={14} /> Aplicar y guardar
        </button>
      </div>
    {/if}
  </div>
{/if}

{#if mode === "export"}
  <div class="dlg-back" role="presentation" onclick={close}></div>
  <div class="dlg" role="dialog" aria-modal="true" aria-labelledby="ep-title">
    <header>
      <h2 id="ep-title"><Icon name="upload" /> Exportar perfil</h2>
      <button class="btn icon sm ghost" onclick={close} aria-label="Cerrar"><Icon name="x" size={14} /></button>
    </header>
    {#if !exportProfile}
      <p class="muted">Aplica primero el perfil que quieras exportar (o guarda los ajustes actuales como perfil).</p>
    {:else}
      <p>«<strong>{exportProfile.name}</strong>» · {ctxLabel(exportProfile.params.n_ctx)} · {Object.keys(flattenOptions(exportProfile.options)).length} opciones avanzadas</p>
      <p class="small muted">Formato YAML o JSON con <code>schema_version: 1</code>: modelo y archivo, motor y versión, parámetros por ámbito y tu hardware. Sin rutas de tu PC ni secretos.</p>
      <label class="switch"><input type="checkbox" bind:checked={withBench} /> Incluir el último benchmark del modelo</label>
      <label class="switch"><input type="checkbox" bind:checked={withSha} /> Calcular el SHA-256 del modelo (tarda en modelos grandes)</label>
      <label class="switch"><input type="checkbox" bind:checked={withPrivate} /> Incluir rutas completas y secretos</label>
      {#if withPrivate}<p class="warn small"><Icon name="alert" size={13} /> El archivo llevará rutas de tu PC y claves como --api-key: no lo compartas.</p>{/if}
      <div class="dlg-actions">
        <button class="btn ghost" onclick={close}>Cancelar</button>
        <button class="btn primary" disabled={exportBusy} onclick={doExport}><Icon name="save" size={14} /> {exportBusy ? "Exportando…" : "Guardar archivo…"}</button>
      </div>
    {/if}
  </div>
{/if}

<style>
  .plans { display: grid; grid-template-columns: repeat(auto-fill, minmax(300px, 1fr)); gap: 12px; }
  .plan { border: 1px solid var(--border); border-radius: var(--radius); padding: 12px 14px; background: var(--surface-2); display: flex; flex-direction: column; gap: 6px; }
  .plan.off { opacity: .65; }
  .ph { display: flex; gap: 6px; align-items: center; flex-wrap: wrap; }
  .ph strong { margin-right: auto; font-size: 14.5px; }
  .purpose { color: var(--text-2); }
  ul { margin: 0; padding-left: 18px; color: var(--text-2); display: flex; flex-direction: column; gap: 2px; }
  .opts { display: flex; flex-wrap: wrap; gap: 4px; }
  .opts code { font-size: 11px; background: var(--surface-3); padding: 1px 6px; border-radius: 5px; color: var(--text-2); }
  .pa { display: flex; gap: 6px; justify-content: flex-end; margin-top: auto; padding-top: 4px; }
  .path { overflow-wrap: anywhere; }
  .rejected { border: 1px solid color-mix(in srgb, var(--bad) 40%, var(--border)); background: var(--bad-soft); border-radius: var(--radius-sm); padding: 10px 12px; }
  .rejected p { display: flex; gap: 6px; align-items: center; color: var(--bad); }
  .rejected ul { margin-top: 6px; color: var(--text); }
  .two { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1.2fr); gap: 20px; }
  @media (max-width: 900px) { .two { grid-template-columns: 1fr; } }
  .col { display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  .col h3 { margin-top: 4px; }
  .untrusted { border-left: 3px solid var(--border-strong); padding: 4px 10px; background: var(--surface-2); border-radius: 4px; }
  .untrusted p { white-space: pre-wrap; overflow-wrap: anywhere; margin-top: 2px; }
  .warn { color: var(--warn); display: flex; gap: 6px; align-items: flex-start; }
  .warn :global(svg) { flex: none; margin-top: 3px; }
  .ok { color: var(--ok); } .bad { color: var(--bad); }
  p.warn { color: var(--warn); }
  .diff { font-size: 12.5px; }
  .diff td, .diff th { text-align: left; }
  .diff td:first-child { font-family: var(--mono); font-size: 12px; }
  .chip.ok { color: var(--ok); } .chip.warn { color: var(--warn); } .chip.bad { color: var(--bad); }
</style>
