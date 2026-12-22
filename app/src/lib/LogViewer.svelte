<script lang="ts">
  import { locale } from "../i18n";
  // Terminal de registros (Diagnóstico): lo que hace LLMCC, la salida de cada
  // llama-server y los registros del router de Hermes, con exportar y abrir carpeta.
  import { onDestroy, onMount, tick } from "svelte";
  import { save } from "@tauri-apps/plugin-dialog";
  import { api, type LogFile } from "./api";
  import { app } from "./state.svelte";
  import Icon from "./Icon.svelte";

  let files = $state<LogFile[] | null>(null);
  let sel = $state<string>("");
  let text = $state("");
  let filter = $state("");
  let onlyErrors = $state(false);
  let follow = $state(true);
  let exporting = $state(false);
  let term = $state<HTMLPreElement | null>(null);
  let timer: ReturnType<typeof setInterval> | undefined;

  const groupName = { llmcc: "LLMCC", "llama-server": "llama-server", router: "Router de Hermes" } as const;
  const groups = $derived(
    (["llmcc", "llama-server", "router"] as const)
      .map((g) => ({ g, items: (files ?? []).filter((f) => f.group === g) }))
      .filter((x) => x.items.length),
  );

  const errRe = /(\berror\b|\bERROR\b|failed|fall[óo]|no se pudo|no arranca|exception|panic|\bE\s)/i;
  const warnRe = /(\bwarn|aviso|warning|\bW\s)/i;
  const lines = $derived.by(() => {
    const f = filter.trim().toLowerCase();
    return text
      .split(/\r?\n/)
      .filter((l) => l && (!f || l.toLowerCase().includes(f)) && (!onlyErrors || errRe.test(l)))
      .slice(-4000);
  });
  const lineClass = (l: string) => (errRe.test(l) ? "e" : warnRe.test(l) ? "w" : "");

  async function loadList() {
    try {
      files = await api.logsList();
      if (!sel || !files.some((f) => f.path === sel)) sel = (files.find((f) => f.group === "llmcc") ?? files[0])?.path ?? "";
    } catch (e) { app.fail(e); }
  }

  async function loadText() {
    if (!sel) { text = ""; return; }
    try {
      const atBottom = !term || term.scrollTop + term.clientHeight >= term.scrollHeight - 30;
      text = await api.logsRead(sel);
      if (atBottom) { await tick(); if (term) term.scrollTop = term.scrollHeight; }
    } catch (e) { text = String(e); }
  }

  $effect(() => { void sel; loadText(); });

  onMount(async () => {
    await loadList();
    timer = setInterval(() => { if (follow) { loadList(); loadText(); } }, 2500);
  });
  onDestroy(() => clearInterval(timer));

  function when(t: number) {
    const d = new Date(t * 1000);
    return d.toLocaleString(locale, { day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit" });
  }
  const kb = (n: number) => (n < 1024 * 1024 ? `${Math.max(1, Math.round(n / 1024))} KB` : `${(n / 1048576).toFixed(1)} MB`);

  async function exportAll() {
    const d = new Date();
    const p2 = (n: number) => String(n).padStart(2, "0");
    const name = `LLMCC-registros-${d.getFullYear()}-${p2(d.getMonth() + 1)}-${p2(d.getDate())}_${p2(d.getHours())}${p2(d.getMinutes())}.zip`;
    const dest = await save({ defaultPath: name, filters: [{ name: "Zip", extensions: ["zip"] }] });
    if (!dest) return;
    exporting = true;
    try {
      const extra = [
        `llama-server elegido: ${app.serverPath || "ninguno"}`,
        `Modelo en el Simulador: ${app.modelPath || "ninguno"}`,
        `Puerto del Simulador: ${app.port}`,
        app.error ? `Último error en pantalla: ${app.error}` : "",
      ].filter(Boolean).join("\n");
      const p = await api.logsExport(dest, extra);
      app.notice = `Registros exportados en ${p}. Puedes enviar ese zip para que vean qué pasa en este equipo.`;
    } catch (e) { app.fail(e); }
    exporting = false;
  }
</script>

<section class="card logs">
  <div class="card-title"><Icon name="terminal" /> Registros
    <span class="muted small">· de LLMCC, de cada llama-server y del router de Hermes; se guardan 14 días</span>
    <div class="right acts">
      <button class="btn sm" onclick={() => api.logsOpenDir().catch((e) => app.fail(e))}><Icon name="folder" size={14} /> Abrir carpeta</button>
      <button class="btn sm primary" onclick={exportAll} disabled={exporting}><Icon name="download" size={14} /> {exporting ? "Exportando…" : "Exportar registros"}</button>
    </div>
  </div>

  <div class="bar">
    <select class="input" bind:value={sel} aria-label="Registro">
      {#if !files?.length}<option value="">{files ? "Todavía no hay registros" : "Cargando…"}</option>{/if}
      {#each groups as { g, items }}
        <optgroup label={groupName[g]}>
          {#each items as f (f.path)}
            <option value={f.path}>{f.name} · {when(f.modified)} · {kb(f.size)}</option>
          {/each}
        </optgroup>
      {/each}
    </select>
    <input class="input" placeholder="Filtrar…" bind:value={filter} aria-label="Filtrar líneas" />
    <label class="switch small"><input type="checkbox" bind:checked={onlyErrors} /> Solo errores</label>
    <label class="switch small"><input type="checkbox" bind:checked={follow} /> En directo</label>
  </div>

  <pre class="term" bind:this={term}>{#if !lines.length}<span class="dim">{sel ? (filter || onlyErrors ? "Ninguna línea coincide." : "Registro vacío.") : "Sin registros todavía: aparecerán al usar LLMCC."}</span>{:else}{#each lines as l}<span class={lineClass(l)}>{l}</span>
{/each}{/if}</pre>
  <p class="muted small">«Exportar registros» crea un zip con todos (ordenados por fecha) y un <code>resumen.txt</code> del equipo, los llama-server encontrados y el router. No incluye el <code>config.yaml</code> de Hermes, que puede llevar claves; sí rutas del equipo.</p>
</section>

<style>
  .logs { margin-top: 14px; display: flex; flex-direction: column; gap: 10px; }
  .card-title { flex-wrap: wrap; }
  .right { margin-left: auto; }
  .acts { display: flex; gap: 8px; }
  .bar { display: grid; grid-template-columns: minmax(0, 1fr) 220px auto auto; gap: 10px; align-items: center; }
  @media (max-width: 1000px) { .bar { grid-template-columns: 1fr 1fr; } }
  .bar .switch { white-space: nowrap; }
  .term {
    margin: 0; height: 380px; overflow: auto; padding: 10px 12px; border-radius: 10px;
    background: #05050a; color: #c9d1e4; border: 1px solid var(--border);
    font-family: var(--mono, ui-monospace, "Cascadia Mono", Consolas, monospace); font-size: 12px; line-height: 1.45;
    white-space: pre-wrap; overflow-wrap: anywhere;
  }
  .term .e { color: #ff7b8f; }
  .term .w { color: #ffc76b; }
  .term .dim { color: #6b7390; }
</style>
