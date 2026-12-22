<script lang="ts">
  import { locale } from "../i18n";
  // LLMCC Server: Hermes está en otra máquina (p. ej. otro CT por Tailscale).
  // Dos formas de llevarle los modelos del router:
  //  - por SSH con una llave limitada (diff, copia allí y «Deshacer»);
  //  - copiando el bloque YAML a mano.
  import { onMount } from "svelte";
  import { hermesRemoteApi, type HermesState, type HermesRemoteInfo, type HermesRemotePlan, type HermesRemoteTest, type HostKey } from "./api";
  import { app } from "./state.svelte";
  import CopyButton from "./CopyButton.svelte";
  import DiffView from "./DiffView.svelte";
  import Icon from "./Icon.svelte";

  let { st }: { st: HermesState } = $props();

  let info = $state<HermesRemoteInfo | null>(null);
  let tab = $state<"ssh" | "yaml">((localStorage.getItem("hermesRemoteTab") as "ssh" | "yaml") ?? "ssh");
  $effect(() => localStorage.setItem("hermesRemoteTab", tab));

  // Cómo ve Hermes a este servidor.
  let host = $state(localStorage.getItem("hermesRemoteHost") ?? location.hostname);
  $effect(() => localStorage.setItem("hermesRemoteHost", host));
  // Equipo de Hermes.
  let hHost = $state("");
  let hPort = $state(22);
  let scanned = $state<HostKey | null>(null);
  let test = $state<HermesRemoteTest | null>(null);
  let plan = $state<HermesRemotePlan | null>(null);
  let busy = $state<string | null>(null);
  let error = $state<string | null>(null);

  const url = $derived(`http://${host}:${st.router_port}/v1`);
  const yaml = $derived.by(() => {
    const ms = st.models;
    const lines = [
      "providers:",
      "  ia-llmcc:",
      `    api: ${url}`,
      ...(st.key ? [`    api_key: ${st.key}`] : []),
      "    discover_models: false",
      "    request_timeout_seconds: 900",
      "    models:",
      ...(ms.length ? ms.flatMap((m) => [`      ${m.id}:`, `        context_length: ${m.ctx ?? m.context_length ?? 65536}`]) : ["      {}"]),
      "model_aliases:",
      ...ms.flatMap((m) => [`  ${m.id}:`, `    model: ${m.id}`, "    provider: custom", `    base_url: ${url}`, ...(st.key ? [`    api_key: ${st.key}`] : [])]),
    ];
    return lines.join("\n") + "\n";
  });

  const ready = $derived(!!info?.config && !!info?.trusted && !!info?.public_key);
  const setupCmd = $derived(
    info?.setup_script ? `cat > /root/llmcc-hermes-setup.sh <<'LLMCC_EOF'\n${info.setup_script.trimEnd()}\nLLMCC_EOF\nbash /root/llmcc-hermes-setup.sh\n` : "",
  );
  const lastUndoable = $derived(info?.changes.find((c) => !c.undone_at) ?? null);

  async function run<T>(what: string, f: () => Promise<T>): Promise<T | undefined> {
    busy = what;
    error = null;
    try {
      return await f();
    } catch (e) {
      error = String(e);
    } finally {
      busy = null;
    }
  }

  async function load() {
    const i = await run("info", () => hermesRemoteApi.info());
    if (!i) return;
    info = i;
    if (i.config) {
      hHost = i.config.host;
      hPort = i.config.port;
      if (i.config.router_host) host = i.config.router_host;
    }
  }
  onMount(load);

  async function keygen() {
    const i = await run("keygen", () => hermesRemoteApi.keygen());
    if (i) info = i;
  }
  async function scan() {
    scanned = null;
    const ks = await run("scan", () => hermesRemoteApi.scan(hHost.trim(), Number(hPort) || 22));
    if (ks) scanned = ks[0];
  }
  const cfg = () => ({ host: hHost.trim(), port: Number(hPort) || 22, user: "llmcc-sync", router_host: host.trim(), restart_after: info?.config?.restart_after ?? false });
  async function trust() {
    if (!scanned) return;
    const i = await run("trust", () => hermesRemoteApi.save(cfg(), scanned));
    if (!i) return;
    info = i;
    scanned = null;
    await doTest();
  }
  async function saveCfg(patch: Partial<ReturnType<typeof cfg>> = {}) {
    const i = await run("save", () => hermesRemoteApi.save({ ...cfg(), ...patch }, null));
    if (i) info = i;
  }
  async function doTest() {
    test = (await run("test", () => hermesRemoteApi.test())) ?? null;
    if (test) await doPlan();
  }
  async function doPlan() {
    if (info?.config && info.config.router_host !== host.trim()) await saveCfg();
    plan = (await run("plan", () => hermesRemoteApi.plan())) ?? null;
  }
  async function apply() {
    if (!plan) return;
    const ch = await run("apply", () => hermesRemoteApi.apply(plan!));
    if (!ch) return;
    app.notice = `Hermes actualizado: copia ${ch.backup} junto a su config.yaml.` + (info?.config?.restart_after ? " Hermes reiniciado." : " Reinicia Hermes para que lo lea.");
    plan = null;
    await load();
    await doPlan();
  }
  async function undo(id: number) {
    await run("undo", () => hermesRemoteApi.undo(id));
    if (error) return;
    app.notice = "Cambio deshecho en el config.yaml de Hermes.";
    await load();
    await doPlan();
  }
  async function restart() {
    await run("restart", () => hermesRemoteApi.restart());
    if (!error) app.notice = "Hermes reiniciado.";
  }

  // Al cambiar los modelos del router, se vuelve a comparar con Hermes.
  const ids = $derived(st.models.map((m) => m.id).join(","));
  let lastIds = "";
  $effect(() => {
    const now = ids;
    if (ready && now !== lastIds) {
      lastIds = now;
      doPlan();
    }
  });

  const fmt = (t: number) => new Date(t * 1000).toLocaleString(locale);
</script>

<section class="remote">
  <div class="title"><Icon name="link" size={14} /> Conectar Hermes web (en otra máquina)</div>
  <p class="small muted">
    El router escucha en todas las interfaces de este servidor, puerto <strong>{st.router_port}</strong>. Hermes tiene que llegar a
    <code>{url}</code> (con Tailscale, usa el nombre o la IP 100.x de este servidor).
  </p>
  <label class="field"><span>Nombre o IP de este servidor, visto desde Hermes</span>
    <input class="input mono" bind:value={host} spellcheck="false" />
  </label>

  <div class="tabs" role="tablist">
    <button role="tab" class:on={tab === "ssh"} onclick={() => (tab = "ssh")}>Escribir por SSH</button>
    <button role="tab" class:on={tab === "yaml"} onclick={() => (tab = "yaml")}>Copiar el YAML</button>
  </div>

  {#if tab === "yaml"}
    <p class="small">
      Pega esto en el <code>config.yaml</code> de Hermes (fusionándolo con sus <code>providers:</code> y <code>model_aliases:</code>)
      y reinícialo. Cuando envíes otro modelo a Hermes, vuelve a copiarlo.
    </p>
    <div class="snippet"><pre>{yaml}</pre><CopyButton text={yaml} label="Copiar YAML" /></div>
    <p class="small muted">Prueba desde el CT de Hermes: <code>curl {url}/models</code></p>
  {:else if info}
    <ol class="steps">
      <!-- 1. Llave -->
      <li class:done={!!info.public_key}>
        <strong>Llave de LLMCC.</strong>
        {#if info.public_key}
          <span class="small muted mono key">{info.public_key}</span>
        {:else}
          <span class="small muted">Una llave SSH propia, que no sale de este servidor.</span>
          <button class="btn sm" disabled={!!busy} onclick={keygen}>{busy === "keygen" ? "Creando…" : "Crear la llave"}</button>
        {/if}
      </li>

      <!-- 2. Preparar el equipo de Hermes -->
      <li class:done={ready} class:off={!info.public_key}>
        <strong>Prepara el equipo de Hermes</strong>
        <span class="small muted">
          Ejecuta esto como <code>root</code> en el CT de Hermes (por ejemplo, en la consola de Proxmox). Crea el usuario
          <code>llmcc-sync</code>: su llave solo puede leer y escribir el <code>config.yaml</code> de Hermes (dejando una copia) y, si
          lo permites, reiniciarlo; solo entra por Tailscale. Al final muestra la huella del equipo.
        </span>
        {#if setupCmd}
          <div class="row">
            <CopyButton text={setupCmd} label="Copiar la orden" />
            <details><summary class="small">Ver el script</summary><pre class="script">{info.setup_script}</pre></details>
          </div>
        {/if}
      </li>

      <!-- 3. Equipo y huella -->
      <li class:done={ready} class:off={!info.public_key}>
        <strong>Conecta y confirma que es tu equipo</strong>
        <div class="row">
          <label class="field grow"><span>Equipo de Hermes (nombre o IP de Tailscale)</span>
            <input class="input mono" bind:value={hHost} placeholder="hermes" spellcheck="false" />
          </label>
          <label class="field port"><span>Puerto SSH</span>
            <input class="input mono" type="number" min="1" max="65535" bind:value={hPort} />
          </label>
          <button class="btn sm" disabled={!!busy || !hHost.trim()} onclick={scan}>{busy === "scan" ? "Conectando…" : "Comprobar huella"}</button>
        </div>
        {#if scanned}
          <div class="fp">
            <span class="small">Huella de <strong>{hHost}</strong>:</span>
            <code class="mono">{scanned.fingerprint}</code>
            <span class="small muted">¿Es la misma que mostró el script en el CT de Hermes?</span>
            <div class="row">
              <button class="btn sm primary" disabled={!!busy} onclick={trust}>Sí, es mi equipo</button>
              <button class="btn sm ghost" onclick={() => (scanned = null)}>No</button>
            </div>
          </div>
        {:else if info.trusted && info.config}
          <span class="small ok"><Icon name="ok" size={12} /> {info.config.host}:{info.config.port} · {info.trusted}</span>
        {/if}
      </li>

      <!-- 4. Sincronizar -->
      <li class:off={!ready}>
        <strong>Llevar los modelos a Hermes</strong>
        {#if ready}
          <div class="row">
            <button class="btn sm" disabled={!!busy} onclick={doTest}>{busy === "test" ? "Probando…" : "Probar la conexión"}</button>
            <button class="btn sm" disabled={!!busy} onclick={doPlan}>{busy === "plan" ? "Comparando…" : "Comparar con Hermes"}</button>
            {#if test?.restart}
              <label class="switch small"><input type="checkbox" checked={info.config?.restart_after} disabled={!!busy}
                onchange={(e) => saveCfg({ restart_after: e.currentTarget.checked })} /> Reiniciar {test.restart} después</label>
              <button class="btn sm ghost" disabled={!!busy} onclick={restart}>Reiniciar ahora</button>
            {/if}
          </div>
          {#if test}
            <span class="small muted">Conectado: <code>{test.path}</code> (dueño {test.owner}){test.validates ? " · valida el YAML antes de escribir" : ""}</span>
          {/if}
          {#if plan}
            {#if plan.diff}
              <span class="small">
                {#if plan.added.length}Añadir: <strong>{plan.added.join(", ")}</strong>. {/if}
                {#if plan.removed.length}Quitar: <strong>{plan.removed.join(", ")}</strong>. {/if}
                Proveedor <code>{plan.provider}</code> → <code>{plan.url}</code>
              </span>
              <DiffView text={plan.diff} />
              <div class="row">
                <button class="btn sm primary" disabled={!!busy} onclick={apply}><Icon name="send" size={13} /> {busy === "apply" ? "Escribiendo…" : "Escribir en Hermes"}</button>
                <span class="small muted">Antes se guarda una copia junto a su config.yaml.</span>
              </div>
            {:else}
              <span class="small ok"><Icon name="ok" size={12} /> Hermes ya tiene todos los modelos de LLMCC de este router.</span>
            {/if}
          {/if}
        {:else}
          <span class="small muted">Primero los pasos de arriba.</span>
        {/if}
      </li>
    </ol>

    {#if info.changes.length}
      <div class="hist">
        <div class="small muted">Cambios en Hermes</div>
        {#each info.changes.slice(0, 6) as c (c.id)}
          <div class="hrow small">
            <span>{fmt(c.at)} · {c.host}</span>
            <span class="grow">{c.added.length ? `+${c.added.join(", ")}` : ""} {c.removed.length ? `−${c.removed.join(", ")}` : ""}</span>
            {#if c.undone_at}<span class="muted">deshecho</span>
            {:else if lastUndoable?.id === c.id}<button class="btn sm ghost" disabled={!!busy} onclick={() => undo(c.id)}>Deshacer</button>{/if}
          </div>
        {/each}
      </div>
    {/if}
  {/if}

  {#if error}<p class="small err"><Icon name="alert" size={12} /> {error}</p>{/if}
</section>

<style>
  .remote { margin-top: 12px; padding: 12px; border: 1px dashed var(--border-strong); border-radius: var(--radius-sm); display: flex; flex-direction: column; gap: 8px; }
  .title { font-weight: 650; display: flex; align-items: center; gap: 6px; }
  .field { display: flex; flex-direction: column; gap: 4px; font-size: 12.5px; color: var(--muted); max-width: 420px; }
  .field.grow { flex: 1; min-width: 200px; }
  .field.port { width: 100px; }
  .snippet { position: relative; }
  .snippet :global(button) { position: absolute; top: 8px; right: 8px; }
  pre { margin: 0; padding: 10px 12px; max-height: 260px; overflow: auto; background: var(--surface-2); border: 1px solid var(--border); border-radius: var(--radius-sm); font: 12px/1.45 var(--mono); }
  pre.script { max-height: 200px; margin-top: 6px; font-size: 11px; }
  p { margin: 0; }
  .tabs { display: flex; gap: 4px; border-bottom: 1px solid var(--border); }
  .tabs button { background: none; border: 0; border-bottom: 2px solid transparent; padding: 6px 10px; color: var(--muted); cursor: pointer; font: inherit; font-size: 13px; }
  .tabs button.on { color: var(--text); border-bottom-color: var(--accent); font-weight: 600; }
  .steps { margin: 0; padding-left: 22px; display: flex; flex-direction: column; gap: 14px; }
  .steps li { display: list-item; }
  .steps li > :global(*) { margin-top: 6px; }
  .steps li > :global(*:first-child) { margin-top: 0; }
  .steps li > strong, .steps li > span { display: block; }
  .steps li::marker { font-weight: 700; color: var(--accent); }
  .steps li.off { opacity: 0.55; }
  .steps li.done::marker { color: var(--ok); }
  .row { display: flex; flex-wrap: wrap; gap: 8px; align-items: flex-end; width: 100%; }
  .row details { flex: 1; min-width: 200px; }
  .key { white-space: normal; overflow-wrap: anywhere; }
  .fp { display: flex; flex-direction: column; gap: 4px; padding: 8px 10px; border: 1px solid var(--accent); border-radius: var(--radius-sm); }
  .fp code { font-size: 13px; }
  .ok { color: var(--ok); display: inline-flex; align-items: center; gap: 4px; }
  .err { color: var(--bad); display: flex; gap: 4px; align-items: flex-start; }
  .hist { display: flex; flex-direction: column; gap: 4px; border-top: 1px solid var(--border); padding-top: 8px; }
  .hrow { display: flex; gap: 10px; align-items: center; }
  .grow { flex: 1; }
</style>
