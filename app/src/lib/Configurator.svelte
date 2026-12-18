<script lang="ts">
  // Modo avanzado del Simulador: todos los parámetros del llama-server elegido,
  // agrupados por ámbito, con búsqueda, ayuda, validación y el comando en vivo.
  import { open } from "@tauri-apps/plugin-dialog";
  import { app } from "./state.svelte";
  import { groupOrder, groupText, scopeText, type Group, type Param, type Scope, type Issue } from "./api";
  import Icon from "./Icon.svelte";
  import CopyButton from "./CopyButton.svelte";

  const cat = $derived(app.catalog);
  let query = $state("");
  let group = $state<Group>("context");
  let onlySet = $state(false);
  let showAll = $state(false);
  let openHelp = $state<string | null>(null);

  // Flags del modo sencillo: se editan aquí pero viven en los controles del
  // Simulador porque cambian la estimación.
  type Bridge = { get: () => string; set: (v: string | null) => void; choices?: string[] };
  const num = (v: string | null, f: (n: number) => void) => { if (v != null && v !== "" && Number.isFinite(+v)) f(Math.round(+v)); };
  const bridges: Record<string, Bridge> = {
    "--ctx-size": { get: () => String(app.ctx), set: (v) => num(v, (n) => (app.ctx = Math.max(0, n))) },
    "--gpu-layers": {
      get: () => (app.nglMode === "count" ? String(app.nglCount) : app.nglMode),
      set: (v) => {
        if (v === "auto" || v === "all" || v == null || v === "") app.nglMode = (v || "auto") as "auto" | "all";
        else num(v, (n) => { app.nglMode = "count"; app.nglCount = Math.max(0, n); });
      },
    },
    "--flash-attn": { get: () => (app.flashAttn ? "on" : "off"), set: (v) => (app.flashAttn = v !== "off"), choices: ["on", "off"] },
    "--cache-type-k": { get: () => app.ctk, set: (v) => v && (app.ctk = v as typeof app.ctk) },
    "--cache-type-v": { get: () => app.ctv, set: (v) => v && (app.ctv = v as typeof app.ctv) },
    "--batch-size": { get: () => String(app.batch), set: (v) => num(v, (n) => (app.batch = Math.max(1, n))) },
    "--ubatch-size": { get: () => String(app.ubatch), set: (v) => num(v, (n) => (app.ubatch = Math.max(1, n))) },
    "--parallel": { get: () => String(app.parallel), set: (v) => num(v, (n) => (app.parallel = Math.max(1, n))) },
    "--n-cpu-moe": { get: () => String(app.ncmoe), set: (v) => num(v, (n) => (app.ncmoe = Math.max(0, n))) },
    "--load-mode": { get: () => (app.mmap ? "mmap" : "none"), set: (v) => (app.mmap = v === "mmap"), choices: ["none", "mmap"] },
    "--kv-offload": { get: () => (app.kvOffload ? "on" : "off"), set: (v) => (app.kvOffload = v !== "off") },
    "--swa-full": { get: () => (app.swaFull ? "on" : ""), set: (v) => (app.swaFull = v === "on") },
  };
  const isSimple = (p: Param) => p.status.kind === "simple";
  const visible = (p: Param) => showAll || p.status.kind === "editable" || (isSimple(p) && bridges[p.key] != null);

  /** Flag con el que está fijado el parámetro (cualquier alias o su negativa). */
  function setFlag(p: Param): string | null {
    for (const f of [...p.flags, ...p.negatives]) if (f in app.options) return f;
    return null;
  }
  const isSet = (p: Param) => (isSimple(p) ? false : setFlag(p) != null);
  function value(p: Param): string {
    const f = setFlag(p);
    return f == null ? "" : app.options[f];
  }
  function put(p: Param, v: string | null, flag = p.key) {
    const others = [...p.flags, ...p.negatives].filter((f) => f !== flag);
    app.setOption(flag, v == null || (v === "" && !["flag", "toggle"].includes(p.kind) && !p.optional_value) ? null : v, others);
  }
  function reset(p: Param) { app.setOption(p.key, null, [...p.flags, ...p.negatives]); }

  const q = $derived(query.trim().toLowerCase());
  const matches = (p: Param) => !q || p.flags.some((f) => f.includes(q)) || p.negatives.some((f) => f.includes(q))
    || p.help.toLowerCase().includes(q) || groupText[p.group].toLowerCase().includes(q);
  const flagHit = (p: Param) => p.flags.some((f) => f.includes(q)) || p.negatives.some((f) => f.includes(q));
  const list = $derived(
    (cat?.params ?? [])
      .filter((p) => visible(p) && matches(p) && (!onlySet || isSet(p)) && (q || onlySet || p.group === group))
      // Al buscar, primero los que coinciden en el nombre del flag.
      .sort((a, b) => (q ? Number(flagHit(b)) - Number(flagHit(a)) : 0)),
  );
  const counts = $derived.by(() => {
    const c: Partial<Record<Group, { all: number; set: number }>> = {};
    for (const p of cat?.params ?? []) {
      if (!visible(p)) continue;
      const x = (c[p.group] ??= { all: 0, set: 0 });
      x.all++;
      if (isSet(p)) x.set++;
    }
    return c;
  });
  const byScope = $derived.by(() => {
    const c: Record<Scope, number> = { server: 0, load: 0, generation: 0, agent: 0 };
    for (const f of Object.keys(app.options)) {
      const p = cat?.params.find((x) => x.flags.includes(f) || x.negatives.includes(f));
      c[p?.scope ?? "load"]++;
    }
    return c;
  });
  const issues = $derived(app.sim?.issues ?? []);
  function issuesFor(p: Param): Issue[] {
    return issues.filter((i) => p.flags.includes(i.flag) || p.negatives.includes(i.flag) || i.flag === p.key);
  }
  const levelIcon = { error: "x", warning: "alert", info: "info" } as const;
  const statusText = (p: Param) =>
    p.status.kind === "managed" || p.status.kind === "excluded" ? p.status.reason : p.status.kind === "removed" ? "Retirado en esta versión." : "";

  async function pickPath(p: Param) {
    const r = await open({ multiple: false });
    if (typeof r === "string") put(p, r);
  }
  function resetAll() { app.options = {}; }
</script>

{#if !cat}
  <section class="card empty">
    {#if app.catalogError}
      <p><Icon name="alert" size={15} /> No se pudo leer la ayuda de llama-server: {app.catalogError}</p>
    {:else if !app.serverPath}
      <p class="muted">Elige primero la ruta de llama-server (abajo): el catálogo sale de su <code>--help</code>.</p>
    {:else}
      <p class="muted">Leyendo los parámetros de llama-server…</p>
    {/if}
  </section>
{:else}
  <div class="cfg">
    <nav class="groups card" aria-label="Grupos de parámetros">
      <div class="search">
        <Icon name="search" size={14} />
        <input class="input" placeholder="Buscar flag o descripción" bind:value={query} aria-label="Buscar parámetro" />
      </div>
      {#each groupOrder as g}
        {#if counts[g]}
          <button class="gitem" class:on={!q && !onlySet && group === g} onclick={() => { group = g; query = ""; onlySet = false; }}>
            <span>{groupText[g]}</span>
            {#if counts[g]!.set}<span class="chip accent">{counts[g]!.set}</span>{:else}<span class="muted small">{counts[g]!.all}</span>{/if}
          </button>
        {/if}
      {/each}
      <div class="gfoot">
        <label class="switch small"><input type="checkbox" bind:checked={onlySet} /> Solo los cambiados</label>
        <label class="switch small"><input type="checkbox" bind:checked={showAll} /> Ver también los que gestiona LLMCC</label>
        <p class="muted small">llama-server {cat.version?.split(" (")[0] ?? "?"} · {cat.params.length} parámetros leídos de su ayuda.</p>
      </div>
    </nav>

    <section class="plist card">
      <div class="card-title">
        {#if q}Resultados para «{query.trim()}»{:else if onlySet}Parámetros cambiados{:else}{groupText[group]}{/if}
        <span class="muted small">· {list.length}</span>
        <span class="spacer"></span>
        {#if Object.keys(app.options).length}<button class="btn sm ghost" onclick={resetAll}><Icon name="refresh" size={13} /> Restablecer todo</button>{/if}
      </div>
      {#if !q && !onlySet && group === "sampling"}
        <p class="note small"><Icon name="info" size={13} /> Son valores por defecto del servidor: cada petición (el chat, Hermes, la API) puede cambiarlos. Fíjalos solo si los clientes no envían los suyos.</p>
      {/if}
      {#if list.length === 0}
        <p class="muted small">{onlySet ? "Aún no has cambiado ningún parámetro: llama-server usa sus valores por defecto." : "Ningún parámetro coincide."}</p>
      {/if}
      {#each list as p (p.key)}
        {@const b = bridges[p.key]}
        {@const its = issuesFor(p)}
        {@const locked = !b && p.status.kind !== "editable"}
        <div class="row" class:set={isSet(p)} class:locked>
          <div class="name">
            <button class="flag mono" onclick={() => (openHelp = openHelp === p.key ? null : p.key)} aria-expanded={openHelp === p.key}
              title="Ver la ayuda completa">{p.key}{#if p.negatives.length} / {p.negatives.find((n) => n.startsWith("--")) ?? p.negatives[0]}{/if}</button>
            {#if b}<span class="chip accent" title="Cambia la estimación: es el mismo control que en el modo sencillo">estimación</span>{/if}
            {#if p.per_request}<span class="chip" title="Cada petición puede cambiarlo">por petición</span>{/if}
            {#if p.secret}<span class="chip warn" title="No se exporta con el perfil">secreto</span>{/if}
            {#if q}<span class="muted small">{groupText[p.group]}</span>{/if}
            <p class="help small" class:clamp={openHelp !== p.key}>{p.help}</p>
            {#if openHelp === p.key}
              <p class="meta small muted">
                {#if p.flags.length > 1}Alias: <code>{p.flags.join(", ")}</code>.{/if}
                {#if p.default}Por defecto: <code>{p.default}</code>.{/if}
                {#if p.min != null || p.max != null}Rango: {p.min ?? "−∞"} … {p.max ?? "∞"}.{/if}
                {#if p.env}Variable: <code>{p.env}</code>.{/if}
                Ámbito: {scopeText[p.scope]}.
              </p>
            {/if}
            {#if locked}<p class="small muted">{statusText(p)}</p>{/if}
            {#each its as i}<p class="issue small {i.level}"><Icon name={levelIcon[i.level]} size={13} /> {i.message}</p>{/each}
          </div>
          <div class="ctl">
            {#if b}
              {#if p.kind === "toggle" || p.kind === "flag"}
                <label class="switch"><input type="checkbox" checked={b.get() === "on"} onchange={(e) => b.set(e.currentTarget.checked ? "on" : "off")} /></label>
              {:else if p.kind === "choice" || b.choices}
                <select class="input" value={b.get()} onchange={(e) => b.set(e.currentTarget.value)} aria-label={p.key}>
                  {#each b.choices ?? p.choices as c}<option>{c}</option>{/each}
                </select>
              {:else}
                <input class="input" value={b.get()} onchange={(e) => b.set(e.currentTarget.value)} aria-label={p.key} />
              {/if}
            {:else if locked}
              <span class="muted small">—</span>
            {:else if p.kind === "flag"}
              <label class="switch"><input type="checkbox" checked={isSet(p)} onchange={(e) => (e.currentTarget.checked ? put(p, "") : reset(p))} aria-label={p.key} /></label>
            {:else if p.kind === "toggle"}
              {@const f = setFlag(p)}
              <select class="input" aria-label={p.key} value={f == null ? "" : p.negatives.includes(f) ? "off" : "on"}
                onchange={(e) => { const v = e.currentTarget.value; if (!v) reset(p); else put(p, "", v === "on" ? p.key : (p.negatives.find((n) => n.startsWith("--")) ?? p.negatives[0])); }}>
                <option value="">Por defecto{p.default ? ` (${p.default})` : ""}</option>
                <option value="on">Activado</option>
                <option value="off">Desactivado</option>
              </select>
            {:else if p.kind === "choice"}
              <select class="input" aria-label={p.key} value={isSet(p) ? value(p) : "\u0000"}
                onchange={(e) => { const v = e.currentTarget.value; if (v === "\u0000") reset(p); else put(p, v); }}>
                <option value={"\u0000"}>Por defecto{p.default ? ` (${p.default})` : ""}</option>
                {#each p.choices as c}<option value={c}>{c}</option>{/each}
              </select>
            {:else}
              <div class="inline">
                <input class="input grow" class:bad={its.some((i) => i.level === "error")} value={value(p)} aria-label={p.key}
                  placeholder={p.default ?? (p.placeholder ?? "")} inputmode={p.kind === "int" || p.kind === "float" ? "decimal" : undefined}
                  onchange={(e) => put(p, e.currentTarget.value.trim() === "" ? null : e.currentTarget.value.trim())} />
                {#if p.kind === "path"}<button class="btn icon" onclick={() => pickPath(p)} aria-label="Elegir archivo" title="Elegir…"><Icon name="folder" size={15} /></button>{/if}
              </div>
            {/if}
            {#if isSet(p)}<button class="btn sm ghost reset" onclick={() => reset(p)} title="Volver al valor por defecto" aria-label="Restablecer {p.key}"><Icon name="x" size={12} /></button>{/if}
          </div>
        </div>
      {/each}
    </section>

    <aside class="side">
      <section class="card">
        <div class="card-title"><Icon name="terminal" /> Comando en vivo <span class="spacer"></span>{#if app.sim}<CopyButton text={app.sim.command_line} />{/if}</div>
        <pre class="cmd">{app.sim?.command_line ?? "…"}</pre>
        <div class="scopes">
          {#each Object.entries(byScope) as [s, n]}
            <span class="chip" class:accent={n > 0}>{scopeText[s as Scope]} · {n}</span>
          {/each}
        </div>
        <p class="muted small">Los cambios se guardan con el perfil, separados por ámbito: servidor, carga, generación y agente.</p>
      </section>
      <section class="card">
        <div class="card-title"><Icon name={issues.some((i) => i.level === "error") ? "alert" : "ok"} /> Comprobaciones</div>
        {#if issues.length === 0}
          <p class="muted small">Sin conflictos conocidos. Tipos, rangos y flags comprobados contra esta versión de llama-server.</p>
        {/if}
        {#each issues as i}
          <p class="issue small {i.level}"><Icon name={levelIcon[i.level]} size={13} /> <span>{#if !i.message.includes(i.flag)}<code>{i.flag}</code> {/if}{i.message}</span></p>
        {/each}
      </section>
    </aside>
  </div>
{/if}

<style>
  .empty p { display: flex; gap: 8px; align-items: center; }
  .cfg { display: grid; grid-template-columns: 220px minmax(0, 1fr) 340px; gap: 14px; align-items: start; }
  @media (max-width: 1240px) { .cfg { grid-template-columns: 200px minmax(0, 1fr); } .side { grid-column: 1 / -1; } }
  @media (max-width: 860px) { .cfg { grid-template-columns: 1fr; } }
  .groups { padding: 10px; display: flex; flex-direction: column; gap: 2px; position: sticky; top: 0; }
  .search { position: relative; margin-bottom: 8px; }
  .search :global(svg) { position: absolute; left: 10px; top: 10px; color: var(--muted); }
  .search .input { width: 100%; padding-left: 30px; }
  .gitem { display: flex; justify-content: space-between; align-items: center; gap: 8px; border: 0; background: transparent; color: var(--text-2);
    padding: 6px 9px; border-radius: 7px; cursor: pointer; text-align: left; font-size: 13px; transition: background var(--t), color var(--t); }
  .gitem:hover { background: var(--surface-2); color: var(--text); }
  .gitem.on { background: var(--accent-soft); color: var(--accent-strong); font-weight: 600; }
  .gfoot { margin-top: 10px; padding-top: 10px; border-top: 1px solid var(--border); display: flex; flex-direction: column; gap: 8px; }
  .gfoot .switch { gap: 8px; }
  .plist { padding: 12px 16px; min-width: 0; }
  .spacer { flex: 1; }
  .card-title :global(.btn) { margin: -6px -8px -6px 0; }
  .note { display: flex; gap: 6px; color: var(--text-2); background: var(--surface-2); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 8px 10px; margin-bottom: 8px; }
  .note :global(svg), .issue :global(svg) { flex: none; margin-top: 3px; }
  .row { display: grid; grid-template-columns: minmax(0, 1fr) 230px; gap: 14px; padding: 10px 0; border-top: 1px solid var(--border); align-items: start; }
  .row:first-of-type { border-top: 0; }
  .row.set .flag { color: var(--accent-strong); }
  .row.locked { opacity: .7; }
  .name { min-width: 0; display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
  .flag { border: 0; background: none; padding: 0; cursor: pointer; color: var(--text); font-weight: 600; text-align: left; overflow-wrap: anywhere; }
  .flag:hover { text-decoration: underline; }
  .help { flex-basis: 100%; color: var(--text-2); }
  .help.clamp { display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
  .meta { flex-basis: 100%; }
  .meta code, .issue code { font-size: 11.5px; }
  .name > p.small.muted { flex-basis: 100%; }
  .issue { flex-basis: 100%; display: flex; gap: 6px; align-items: flex-start; margin: 2px 0; }
  .issue.error { color: var(--bad); }
  .issue.warning { color: var(--warn); }
  .issue.info { color: var(--text-2); }
  .ctl { display: flex; gap: 4px; align-items: center; justify-content: flex-end; }
  .ctl > select, .ctl > .inline { flex: 1; min-width: 0; }
  .ctl select.input { width: 100%; }
  .inline { display: flex; gap: 6px; }
  .grow { flex: 1; min-width: 0; }
  .input.bad { border-color: var(--bad); }
  .reset { width: 26px; padding: 0; }
  .side { display: flex; flex-direction: column; gap: 14px; position: sticky; top: 0; }
  .cmd { margin: 0 0 10px; padding: 10px 12px; background: var(--bg); border: 1px solid var(--border); border-radius: var(--radius-sm);
    white-space: pre-wrap; overflow-wrap: anywhere; color: var(--text-2); line-height: 1.55; max-height: 280px; overflow: auto; }
  .scopes { display: flex; flex-wrap: wrap; gap: 6px; margin-bottom: 8px; }
</style>
