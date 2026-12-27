<script lang="ts">
  import { isWindowsDesktop } from "./platform";
  // Servidores MCP del chat: alta, edición, prueba (lista sus tools y su coste) y baja.
  import { chatApi, type McpServer, type McpTool } from "./api";
  import { app } from "./state.svelte";
  import Icon from "./Icon.svelte";

  let { servers = $bindable([]), onclose }: { servers: McpServer[]; onclose: () => void } = $props();

  type Draft = { name: string; command: string; args: string; env: string; cwd: string };
  const empty: Draft = { name: "", command: "", args: "", env: "", cwd: "" };
  let draft = $state<Draft>({ ...empty });
  let editing = $state<string | null>(null);
  let tested = $state<Record<string, { tools: McpTool[]; tokens: number | null } | string>>({});
  let busy = $state<string | null>(null);

  const toServer = (d: Draft): McpServer => ({
    name: d.name.trim(),
    command: d.command.trim(),
    args: d.args.split("\n").map((a) => a.trim()).filter(Boolean),
    env: Object.fromEntries(d.env.split("\n").map((l) => l.trim()).filter((l) => l.includes("=")).map((l) => [l.slice(0, l.indexOf("=")).trim(), l.slice(l.indexOf("=") + 1).trim()])),
    cwd: d.cwd.trim() || null,
  });
  const toDraft = (s: McpServer): Draft => ({
    name: s.name, command: s.command, args: s.args.join("\n"),
    env: Object.entries(s.env ?? {}).map(([k, v]) => `${k}=${v}`).join("\n"), cwd: s.cwd ?? "",
  });

  async function save(list: McpServer[]) {
    await chatApi.mcpSetServers(list);
    servers = list;
  }
  async function submit() {
    const s = toServer(draft);
    const list = editing ? servers.map((x) => (x.name === editing ? s : x)) : [...servers, s];
    try { await save(list); draft = { ...empty }; editing = null; await test(s); } catch (e) { app.fail(e); }
  }
  async function remove(s: McpServer) {
    try { await save(servers.filter((x) => x.name !== s.name)); } catch (e) { app.fail(e); }
  }
  async function test(s: McpServer) {
    busy = s.name;
    try { tested[s.name] = await chatApi.mcpTest(s); } catch (e) { tested[s.name] = String(e); }
    busy = null;
  }
</script>

<div class="card mcp">
  <div class="card-title">
    <Icon name="link" /> Servidores MCP
    <span class="muted small">· por stdio; sus tools pasan por los mismos permisos (lectura, escritura o borrado según declare el servidor) y su salida se trata como contenido externo</span>
    <button class="btn icon sm ghost close" onclick={onclose} aria-label="Cerrar servidores MCP"><Icon name="x" size={14} /></button>
  </div>

  {#each servers as s (s.name)}
    {@const t = tested[s.name]}
    <div class="srv">
      <div class="head">
        <strong>{s.name}</strong>
        <span class="mono small muted cmd" title={[s.command, ...s.args].join(" ")}>{[s.command, ...s.args].join(" ")}</span>
        <button class="btn sm" disabled={busy === s.name} onclick={() => test(s)}><Icon name="check" size={13} /> {busy === s.name ? "Probando…" : "Probar"}</button>
        <button class="btn sm ghost" onclick={() => { editing = s.name; draft = toDraft(s); }}>Editar</button>
        <button class="btn icon sm ghost" onclick={() => remove(s)} aria-label="Quitar {s.name}"><Icon name="trash" size={13} /></button>
      </div>
      {#if typeof t === "string"}
        <p class="small err">{t}</p>
      {:else if t}
        <p class="small muted">{t.tools.length} tools{#if t.tokens} · {t.tokens} tokens en el prompt{/if}:
          {#each t.tools as x, i}<span class="mono" title={x.description}>{x.name}</span><span class="tag {x.destructive ? 'bad' : x.read_only ? 'ok' : 'warn'}">{x.destructive ? "borra" : x.read_only ? "lee" : "escribe"}</span>{i < t.tools.length - 1 ? " " : ""}{/each}
        </p>
      {/if}
    </div>
  {:else}
    <p class="small muted">Ninguno todavía. Ejemplo: <span class="mono">npx</span> con los argumentos
      <span class="mono">-y</span>, <span class="mono">@modelcontextprotocol/server-filesystem</span> y una carpeta.</p>
  {/each}

  <form class="form" onsubmit={(e) => { e.preventDefault(); submit(); }}>
    <label>Nombre <input class="input sm" bind:value={draft.name} placeholder="fs" required /></label>
    <label>Comando <input class="input sm" bind:value={draft.command} placeholder={isWindowsDesktop() ? "npx, uvx, python o una ruta .exe" : "npx, uvx, python3 o una ruta"} required /></label>
    <label class="wide">Argumentos (uno por línea) <textarea class="input sm" rows="3" bind:value={draft.args}></textarea></label>
    <label>Variables (NOMBRE=valor, una por línea) <textarea class="input sm" rows="3" bind:value={draft.env}></textarea></label>
    <label>Carpeta de trabajo <input class="input sm" bind:value={draft.cwd} placeholder="opcional" /></label>
    <div class="btns">
      <button class="btn sm primary" type="submit"><Icon name={editing ? "save" : "plus"} size={13} /> {editing ? "Guardar cambios" : "Añadir y probar"}</button>
      {#if editing}<button class="btn sm ghost" type="button" onclick={() => { editing = null; draft = { ...empty }; }}>Cancelar</button>{/if}
    </div>
  </form>
</div>

<style>
  .mcp { display: flex; flex-direction: column; gap: 8px; max-height: 360px; overflow: auto; }
  .card-title { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .close { margin-left: auto; }
  .srv { border: 1px solid var(--border); border-radius: 8px; padding: 6px 10px; }
  .srv p { margin: 4px 0 0; }
  .head { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .cmd { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .tag { font-size: 10.5px; margin-left: 3px; padding: 0 5px; border-radius: 4px; }
  .tag.ok { color: var(--ok); } .tag.warn { color: var(--warn); } .tag.bad { color: var(--bad); }
  .err { color: var(--bad); }
  .form { display: grid; grid-template-columns: 1fr 1fr; gap: 6px 10px; }
  .form label { display: flex; flex-direction: column; gap: 2px; font-size: 12px; color: var(--muted); }
  .form textarea { resize: vertical; font-family: var(--mono, monospace); }
  .btns { grid-column: 1 / -1; display: flex; gap: 8px; }
</style>
