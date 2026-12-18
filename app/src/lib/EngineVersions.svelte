<script lang="ts">
  import { onMount } from "svelte";
  import { app } from "./state.svelte";
  import { api, type EngineInstall, type EnginePackage, type InstallStatus } from "./api";
  import { bytes, pct } from "./format";
  import Icon from "./Icon.svelte";

  let installs = $state<EngineInstall[] | null>(null);
  let packages = $state<EnginePackage[] | null>(null);
  let pkgError = $state<string | null>(null);
  let chosen = $state(0);
  let job = $state<InstallStatus | null>(null);
  let confirmRemove = $state<string | null>(null);

  const norm = (p: string) => p.toLowerCase().replace(/\//g, "\\");
  const active = $derived(norm(app.serverPath));
  const newest = $derived(installs?.reduce((m, i) => Math.max(m, i.build ?? 0), 0) ?? 0);
  const pkg = $derived(packages?.[chosen] ?? null);
  const alreadyHave = $derived(
    !!pkg && !!installs?.some((i) => i.managed && i.build === pkg.build && i.backends.includes(pkg.backend === "rocm" ? "hip" : pkg.backend)),
  );
  const backendName: Record<string, string> = { vulkan: "Vulkan", cuda: "CUDA", rocm: "ROCm (HIP)", hip: "HIP", cpu: "CPU", sycl: "SYCL", metal: "Metal", opencl: "OpenCL", openvino: "OpenVINO" };
  const name = (b: string) => backendName[b] ?? b;

  async function refresh() {
    try { installs = await api.enginesDetect(); } catch (e) { app.fail(e); }
  }
  async function scanAll() {
    const r = await app.scanServers();
    if (r.length) installs = r;
  }
  async function loadPackages() {
    pkgError = null;
    const rec = app.hw?.recommended_backend === "hip" ? "rocm" : (app.hw?.recommended_backend ?? "vulkan");
    try { packages = await api.enginesAvailable(rec); chosen = 0; } catch (e) { pkgError = String(e); }
  }
  async function poll() {
    job = await api.engineInstallStatus().catch(() => null);
    if (job && !job.finished) setTimeout(poll, 400);
    else if (job?.finished) {
      await refresh();
      if (job.install && !app.running) use(job.install);
    }
  }
  async function install() {
    if (!pkg) return;
    try { await api.engineInstall(pkg); poll(); } catch (e) { app.fail(e); }
  }
  function use(i: EngineInstall) {
    app.serverPath = i.path;
    localStorage.setItem("serverPath", i.path);
  }
  async function remove(i: EngineInstall) {
    confirmRemove = null;
    try {
      await api.engineRemove(i.path);
      if (norm(i.path) === active) app.serverPath = installs?.find((x) => x.path !== i.path)?.path ?? "";
      await refresh();
    } catch (e) { app.fail(e); }
  }

  onMount(() => { refresh(); poll(); });
</script>

<section class="card versions">
  <div class="card-title">
    <Icon name="engine" /> Versiones de llama.cpp
    <span class="spacer"></span>
    <button class="btn sm" onclick={scanAll} disabled={app.scanningServers} title="Recorre todos los discos (puede tardar hasta un minuto)"><Icon name="search" size={14} /> {app.scanningServers ? "Buscando en todo el PC…" : "Buscar en todo el PC"}</button>
    <button class="btn sm ghost" onclick={refresh} title="Volver a buscar en los sitios habituales"><Icon name="refresh" size={14} /></button>
  </div>

  {#if !installs}
    <p class="muted small">Buscando instalaciones…</p>
  {:else if installs.length === 0}
    <p class="muted small">{app.scanningServers ? "Buscando llama-server en todos los discos…" : "No se ha encontrado ningún llama-server. Pulsa «Buscar en todo el PC», descarga la versión oficial aquí abajo (lo más fácil) o elige el ejecutable a mano en el Simulador."}</p>
  {:else}
    <ul class="list">
      {#each installs as i (i.path)}
        {@const on = norm(i.path) === active}
        <li class:on>
          <div class="grow">
            <div class="row1">
              <strong>{i.build ? `b${i.build}` : "versión desconocida"}</strong>
              {#each i.backends.filter((b) => b !== "cpu") as b}<span class="chip accent">{name(b)}</span>{/each}
              {#if i.backends.length === 1 && i.backends[0] === "cpu"}<span class="chip">CPU</span>{/if}
              {#if i.managed}<span class="chip ok">LLMCC</span>{/if}
              {#if i.problem}<span class="chip bad">no arranca</span>{/if}
              {#if on}<span class="chip outline">En uso</span>{/if}
              {#if i.build && newest - i.build > 500}<span class="chip warn" title="Hay versiones mucho más nuevas">antigua</span>{/if}
            </div>
            <p class="muted small mono path" title={i.path}>{i.path}</p>
            {#if i.problem}<p class="small problem">⚠ No arranca: {i.problem}</p>{/if}
          </div>
          {#if !on}<button class="btn sm" onclick={() => use(i)} disabled={app.running}>Usar</button>{/if}
          {#if i.managed}
            {#if confirmRemove === i.path}
              <button class="btn sm danger" onclick={() => remove(i)}>Borrar</button>
              <button class="btn sm ghost" onclick={() => (confirmRemove = null)}>No</button>
            {:else}
              <button class="btn icon sm ghost" onclick={() => (confirmRemove = i.path)} aria-label="Borrar b{i.build}" title="Borrar esta versión"><Icon name="trash" size={14} /></button>
            {/if}
          {/if}
        </li>
      {/each}
    </ul>
  {/if}

  <div class="get">
    {#if job && !job.finished}
      <div class="progress">
        <div class="row1">
          <span>Descargando {job.tag} ({name(job.backend)})</span>
          <span class="muted small">{bytes(job.done, true)} de {bytes(job.total, true)}</span>
          <span class="spacer"></span>
          <button class="btn sm ghost" onclick={() => api.engineInstallCancel()}>Cancelar</button>
        </div>
        <div class="bar"><span style="width:{pct(job.done, job.total)}%"></span></div>
      </div>
    {:else if job?.finished}
      <p class="small" class:ok={!job.error} class:bad={!!job.error}>
        {#if job.error}<Icon name="alert" size={13} /> {job.error}{:else}<Icon name="ok" size={13} /> {job.tag} instalada y verificada (SHA-256). Ya es la versión en uso.{/if}
        <button class="btn sm ghost" onclick={() => { api.engineInstallClear(); job = null; }}>Cerrar</button>
      </p>
    {:else if !packages}
      <button class="btn sm start" onclick={loadPackages}><Icon name="search" size={14} /> Buscar la última versión oficial</button>
      {#if pkgError}<p class="bad small">No se pudo consultar GitHub: {pkgError}</p>{/if}
    {:else if packages.length === 0}
      <p class="muted small">La última build no trae paquetes para este sistema.</p>
    {:else}
      <div class="row1">
        <span>Última oficial: <strong>{packages[0].tag}</strong></span>
        <select class="input sel" bind:value={chosen} aria-label="Backend">
          {#each packages as p, k}<option value={k}>{name(p.backend)}{k === 0 ? " *" : ""} · {bytes(p.total_size, true)}</option>{/each}
        </select>
        <button class="btn sm primary" onclick={install} disabled={!pkg || alreadyHave}
          title={alreadyHave ? "Ya tienes esta versión instalada" : ""}>
          <Icon name="download" size={14} /> Descargar e instalar
        </button>
      </div>
      <p class="muted small">* recomendado para este equipo. De github.com/ggml-org/llama.cpp. Se comprueba el tamaño y la huella SHA-256 antes de instalar en la carpeta de LLMCC; tus instalaciones no se tocan.</p>
    {/if}
  </div>
</section>

<style>
  .versions { display: flex; flex-direction: column; gap: 12px; }
  .problem { margin: 4px 0 0; color: var(--bad, #ff6b6b); }
  .versions .card-title { margin-bottom: 0; }
  .spacer { flex: 1; }
  .list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
  .list li { display: flex; align-items: center; gap: 8px; padding: 8px 10px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--bg); }
  .list li.on { border-color: color-mix(in srgb, var(--accent) 45%, var(--border)); }
  .grow { flex: 1; min-width: 0; }
  .row1 { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .row1 .chip { font-size: 11px; }
  .path { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; margin-top: 2px; }
  .get { display: flex; flex-direction: column; gap: 8px; padding-top: 4px; border-top: 1px solid var(--border); padding-top: 12px; }
  .sel { width: auto; height: 30px; }
  .start { align-self: flex-start; }
  .progress { display: flex; flex-direction: column; gap: 8px; }
  .bar { height: 6px; border-radius: 3px; background: var(--surface-3); overflow: hidden; }
  .bar span { display: block; height: 100%; background: var(--accent); transition: width 300ms ease; }
  .ok { color: var(--ok); display: flex; align-items: center; gap: 6px; }
  .bad { color: var(--bad); display: flex; align-items: center; gap: 6px; }
</style>
