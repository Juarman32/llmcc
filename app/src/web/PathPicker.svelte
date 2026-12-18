<script lang="ts">
  // Explorador de carpetas del servidor (LLMCC Server).
  import { onMount } from "svelte";
  import { serverInfo } from "./bus";

  let { directory, title, extensions, start, done }: {
    directory: boolean; title: string; extensions: string[]; start: string | null; done: (p: string | null) => void;
  } = $props();

  interface Entry { name: string; dir: boolean; size: number }
  let path = $state("");
  let parent = $state<string | null>(null);
  let entries = $state<Entry[]>([]);
  let typed = $state("");
  let error = $state<string | null>(null);
  let sep = $state("/");

  async function go(p: string | null) {
    error = null;
    const r = await fetch(`/api/fs?path=${encodeURIComponent(p ?? "")}`);
    const b = await r.json();
    if (!r.ok) { error = String(b); return; }
    path = b.path; parent = b.parent; entries = b.entries; typed = b.path;
  }
  const join = (n: string) => (path.endsWith(sep) ? path + n : path + sep + n);
  const visible = $derived(entries.filter((e) => e.dir || (!directory && (extensions.length === 0 || extensions.some((x) => e.name.toLowerCase().endsWith("." + x.toLowerCase()))))));
  const gib = (b: number) => (b >= 1 << 30 ? (b / (1 << 30)).toFixed(1) + " GiB" : b >= 1 << 20 ? (b / (1 << 20)).toFixed(0) + " MiB" : (b / 1024).toFixed(0) + " KiB");

  onMount(async () => {
    const info = await serverInfo().catch(() => null);
    if (info?.os === "windows") sep = "\\";
    await go(start ?? null);
  });
  function onkey(e: KeyboardEvent) { if (e.key === "Escape") done(null); }
</script>

<svelte:window onkeydown={onkey} />
<div class="pp-back" role="presentation" onclick={(e) => e.target === e.currentTarget && done(null)}>
  <div class="pp card" role="dialog" aria-modal="true" aria-label={title}>
    <header>
      <strong>{title}</strong>
      <span class="muted">Rutas del servidor</span>
    </header>
    <form class="pp-path" onsubmit={(e) => { e.preventDefault(); go(typed); }}>
      <button type="button" class="btn" disabled={!parent} onclick={() => go(parent)} title="Subir">↑</button>
      <input class="input" bind:value={typed} spellcheck="false" />
      <button class="btn" type="submit">Ir</button>
    </form>
    {#if error}<p class="pp-err">{error}</p>{/if}
    <ul class="pp-list">
      {#each visible as e (e.name)}
        <li>
          {#if e.dir}
            <button class="pp-item" ondblclick={() => go(join(e.name))} onclick={() => go(join(e.name))}>📁 {e.name}</button>
          {:else}
            <button class="pp-item" ondblclick={() => done(join(e.name))} onclick={() => (typed = join(e.name))}>
              <span>📄 {e.name}</span><span class="muted">{gib(e.size)}</span>
            </button>
          {/if}
        </li>
      {:else}
        <li class="muted pp-empty">{directory ? "Sin subcarpetas" : "Nada que elegir aquí"}</li>
      {/each}
    </ul>
    <footer>
      <button class="btn" onclick={() => done(null)}>Cancelar</button>
      {#if directory}
        <button class="btn primary" onclick={() => done(path)}>Elegir esta carpeta</button>
      {:else}
        <button class="btn primary" disabled={typed === path} onclick={() => done(typed)}>Elegir</button>
      {/if}
    </footer>
  </div>
</div>

<style>
  .pp-back { position: fixed; inset: 0; z-index: 1000; display: grid; place-items: center; background: #0008; backdrop-filter: blur(2px); }
  .pp { width: min(720px, 94vw); max-height: 84vh; display: flex; flex-direction: column; gap: 10px; padding: 16px; background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius); box-shadow: var(--shadow); }
  header { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; }
  .muted { color: var(--muted); font-size: 12.5px; }
  .pp-path { display: flex; gap: 6px; }
  .pp-path .input { flex: 1; font-family: var(--mono); font-size: 12.5px; }
  .pp-list { list-style: none; margin: 0; padding: 4px; overflow: auto; flex: 1; min-height: 240px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--surface-2); }
  .pp-item { width: 100%; display: flex; justify-content: space-between; gap: 10px; text-align: left; padding: 6px 8px; border: 0; border-radius: 6px; background: none; color: var(--text); cursor: pointer; font: inherit; }
  .pp-item:hover { background: var(--surface-3); }
  .pp-empty { padding: 12px; }
  .pp-err { color: var(--bad); margin: 0; font-size: 13px; }
  footer { display: flex; justify-content: flex-end; gap: 8px; }
</style>
