<script lang="ts">
  // Diff unificado con colores (líneas «+», «-» y cabeceras).
  let { text }: { text: string } = $props();
  const lines = $derived(text.replace(/\n$/, "").split("\n"));
  const cls = (l: string) =>
    l.startsWith("---") || l.startsWith("+++") ? "file" : l.startsWith("@@") ? "hunk" : l.startsWith("+") ? "add" : l.startsWith("-") ? "del" : "";
</script>

<pre class="diff">{#each lines as l}<span class={cls(l)}>{l || " "}</span>{/each}</pre>

<style>
  .diff { margin: 0 0 8px; padding: 8px 0; border-radius: 8px; background: var(--bg); border: 1px solid var(--border); overflow: auto; max-height: 260px; font-size: 12px; line-height: 1.45; }
  .diff span { display: block; padding: 0 10px; white-space: pre; }
  .add { background: var(--ok-soft); color: var(--ok); }
  .del { background: var(--bad-soft); color: var(--bad); }
  .hunk { color: var(--accent-strong); }
  .file { color: var(--muted); font-weight: 600; }
</style>
