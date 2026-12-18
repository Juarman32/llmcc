<script lang="ts">
  // Strata en el Simulador: ¿este modelo lo sirve Strata? y atajo al configurador.
  // La estimación de memoria del Simulador es la de llama.cpp; Strata planifica
  // por su cuenta (expertos entre VRAM, RAM y SSD), así que aquí solo se enseña
  // lo que dice Strata.
  import { app } from "./state.svelte";
  import { strataApi, type StrataScan } from "./api";
  import Icon from "./Icon.svelte";

  let installed = $state<boolean | null>(null);
  strataApi.info(false).then((i) => (installed = !!i.installed)).catch(() => (installed = false));

  let scan = $state<StrataScan | null>(null);
  let err = $state<string | null>(null);
  let busy = $state(false);
  let checked = $state<string | null>(null);
  const path = $derived(app.modelPath);
  // Solo se comprueba solo con nombres de la familia que Strata sirve; el resto, a petición.
  const likely = $derived(/qwen|inkling|hy4|flash-next/i.test(path ?? ""));
  async function check() {
    if (!path) return;
    busy = true; err = null; scan = null; checked = path;
    try { scan = await strataApi.scan(path); } catch (e) { err = String(e); }
    busy = false;
  }
  $effect(() => { if (installed && path && likely && checked !== path) check(); });

  const norm = (p: string) => p.replace(/\//g, "\\").toLowerCase();
  const build = $derived(scan && path ? scan.builds.find((b) => b.files.some((f) => norm(f.path) === norm(path))) ?? null : null);
  const note = $derived(scan && path ? scan.files.find((f) => norm(f.path) === norm(path))?.note ?? "" : "");

  function configure() {
    app.strataModelPath = path;
    app.page = "strata";
  }
</script>

{#if installed && path}
  <section class="card strata">
    <div class="card-title"><Icon name="server" /> Strata con este modelo
      <span class="spacer"></span>
      {#if !scan && !busy && checked !== path}<button class="btn sm" onclick={check}>Comprobar</button>{/if}
    </div>
    {#if busy}
      <p class="small muted">Preguntando a Strata (lee los archivos, no escribe nada)…</p>
    {:else if err}
      <p class="small warn">{err}</p>
    {:else if build?.can_start}
      <p class="small ok"><Icon name="ok" size={13} /> Strata lo sirve: <strong>{build.title}</strong>{build.download_gb > 0 ? ` · faltan ${build.download_gb} GB${build.missing.every((m) => m.optional) ? " opcionales" : ""}` : ""}.</p>
      <p class="small muted">Strata reparte los expertos entre VRAM, RAM y SSD con su propio plan: la memoria de arriba es la de llama.cpp. El plan de Strata y su velocidad real se ven en su pestaña.</p>
      <div><button class="btn sm" onclick={configure}><Icon name="server" size={13} /> Configurar en Strata</button></div>
    {:else if build}
      <p class="small warn"><Icon name="alert" size={13} /> Strata reconoce «{build.title}», pero {build.missing.some((m) => !m.optional) ? `le faltan archivos (${build.missing.filter((m) => !m.optional).map((m) => m.name).join(", ")})` : "no es una de las cuantizaciones que sabe servir"}: no puede arrancarlo.</p>
    {:else if scan}
      <p class="small muted"><Icon name="x" size={13} /> Strata no sirve este modelo{note ? `: ${note}` : ""}. Su catálogo es cerrado (familia Qwen sobre todo).</p>
    {:else}
      <p class="small muted">¿Lo puede servir Strata? Pulsa «Comprobar».</p>
    {/if}
  </section>
{/if}

<style>
  .spacer { flex: 1; }
  p.small { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; margin: 0 0 6px; }
  .ok { color: var(--ok); }
  .warn { color: var(--warn); }
</style>
