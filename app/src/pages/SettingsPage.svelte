<script lang="ts">
  // Configuración: ventana (qué hace la X), tema y, en LLMCC Server, la cuenta.
  import { onMount } from "svelte";
  import { app } from "../lib/state.svelte";
  import { IS_WEB } from "../lib/edition";
  import { platform } from "../lib/platform";
  import { getCloseAction, setCloseAction, type CloseAction } from "../lib/closeAction";
  import Icon from "../lib/Icon.svelte";
  import { LANGS, savedLang, setLang } from "../i18n";

  const chosenLang = savedLang();

  let close = $state<CloseAction>(getCloseAction());
  function setClose(v: CloseAction) {
    close = v;
    setCloseAction(v);
  }

  const themes: [("system" | "dark" | "light"), string][] = [["system", "Como el sistema"], ["dark", "Oscuro"], ["light", "Claro"]];

  // LLMCC Server: cuenta.
  let user = $state<string | null>(null);
  let cur = $state("");
  let next = $state("");
  let next2 = $state("");
  let busy = $state(false);
  let msg = $state<{ ok: boolean; text: string } | null>(null);
  onMount(async () => {
    if (!IS_WEB) return;
    const { auth } = await import("../web/auth");
    user = (await auth.state().catch(() => null))?.user ?? null;
  });
  async function changePassword(ev: SubmitEvent) {
    ev.preventDefault();
    msg = null;
    if (next !== next2) { msg = { ok: false, text: "Las contraseñas nuevas no coinciden." }; return; }
    busy = true;
    try {
      const { auth } = await import("../web/auth");
      await auth.changePassword(cur, next);
      cur = next = next2 = "";
      msg = { ok: true, text: "Contraseña cambiada. Las demás sesiones se han cerrado." };
    } catch (e) {
      msg = { ok: false, text: String(e) };
    } finally {
      busy = false;
    }
  }
  async function logout() {
    const { auth } = await import("../web/auth");
    await auth.logout().catch(() => {});
    location.reload();
  }
</script>

<header class="head">
  <h1>Configuración</h1>
  <p class="muted">Cómo se comporta LLMCC.</p>
</header>

<div class="grid">
  {#if !IS_WEB && !platform.tray}
    <section class="card">
      <div class="card-title"><Icon name="pc" size={15} /> Al cerrar la ventana (X)</div>
      <p class="small">La X cierra LLMCC y para el motor que haya lanzado.</p>
      <p class="small muted">Este escritorio no muestra iconos en la bandeja del sistema{platform.desktop ? ` (${platform.desktop})` : ""}, así que LLMCC no se queda oculto en ella. En GNOME, la extensión «AppIndicator and KStatusNotifierItem Support» la añade; tras instalarla, vuelve a abrir LLMCC.</p>
    </section>
  {:else if !IS_WEB}
    <section class="card">
      <div class="card-title"><Icon name="pc" size={15} /> Al cerrar la ventana (X)</div>
      <div class="opts" role="radiogroup" aria-label="Al cerrar la ventana">
        <label class="opt" class:on={close !== "quit"}>
          <input type="radio" name="close" checked={close !== "quit"} onchange={() => setClose("tray")} />
          <span><strong>Minimizar a la bandeja</strong>
            <small class="muted">LLMCC sigue junto al reloj: el motor y el router siguen funcionando. Se abre con un clic en su icono; «Salir» en su menú lo cierra del todo.</small></span>
        </label>
        <label class="opt" class:on={close === "quit"}>
          <input type="radio" name="close" checked={close === "quit"} onchange={() => setClose("quit")} />
          <span><strong>Cerrar LLMCC</strong>
            <small class="muted">Se cierra la app y se para el motor que haya lanzado.</small></span>
        </label>
      </div>
      {#if close === "ask"}<p class="small muted">Aún no lo has elegido: la primera vez que pulses la X te lo preguntará (por defecto, minimizar).</p>{/if}
    </section>
  {/if}

  <section class="card">
    <div class="card-title"><Icon name="chat" size={15} /> <span translate="no">Idioma · Language · 语言</span></div>
    <div class="opts row" role="radiogroup" aria-label="Idioma">
      <label class="opt" class:on={!chosenLang}>
        <input type="radio" name="lang" checked={!chosenLang} onchange={() => setLang(null)} /> <span>Como el sistema</span>
      </label>
      {#each LANGS as l}
        <label class="opt" class:on={chosenLang === l.id}>
          <input type="radio" name="lang" checked={chosenLang === l.id} onchange={() => setLang(l.id)} /> <span translate="no">{l.name}</span>
        </label>
      {/each}
    </div>
  </section>

  <section class="card">
    <div class="card-title"><Icon name="eye" size={15} /> Tema</div>
    <div class="opts row" role="radiogroup" aria-label="Tema">
      {#each themes as [v, t]}
        <label class="opt" class:on={app.theme === v}>
          <input type="radio" name="theme" checked={app.theme === v} onchange={() => app.setTheme(v)} /> <span>{t}</span>
        </label>
      {/each}
    </div>
  </section>

  {#if IS_WEB}
    <section class="card">
      <div class="card-title"><Icon name="server" size={15} /> Cuenta</div>
      {#if user}
        <p class="small">Has entrado como <strong>{user}</strong>.</p>
        <form class="pw" onsubmit={changePassword}>
          <label><span>Contraseña actual</span><input class="input" type="password" bind:value={cur} autocomplete="current-password" required /></label>
          <label><span>Contraseña nueva</span><input class="input" type="password" bind:value={next} minlength="8" autocomplete="new-password" required /></label>
          <label><span>Repite la nueva</span><input class="input" type="password" bind:value={next2} autocomplete="new-password" required /></label>
          <div class="actions">
            <button class="btn primary" disabled={busy}>{busy ? "Guardando…" : "Cambiar contraseña"}</button>
            <button type="button" class="btn ghost" onclick={logout}><Icon name="logout" size={14} /> Cerrar sesión</button>
          </div>
          {#if msg}<p class="small" class:ok={msg.ok} class:bad={!msg.ok}>{msg.text}</p>{/if}
        </form>
      {:else}
        <p class="small muted">Servidor sin contraseña (arrancado con <code>--no-auth</code>).</p>
      {/if}
    </section>
  {/if}
</div>

<style>
  .head h1 { margin: 0 0 4px; }
  .head p { margin: 0 0 18px; }
  .grid { display: grid; gap: 16px; grid-template-columns: repeat(auto-fill, minmax(380px, 1fr)); align-items: start; }
  .opts { display: flex; flex-direction: column; gap: 8px; }
  .opts.row { flex-direction: row; flex-wrap: wrap; }
  .opt { display: flex; gap: 10px; align-items: flex-start; padding: 10px 12px; border: 1px solid var(--border); border-radius: var(--radius-sm); cursor: pointer; }
  .opt.on { border-color: var(--accent); background: var(--accent-soft); }
  .opt input { margin-top: 3px; accent-color: var(--accent); }
  .opt strong { display: block; font-size: 13.5px; }
  .opt small { display: block; font-size: 12px; margin-top: 2px; }
  .pw { display: flex; flex-direction: column; gap: 10px; }
  .pw label { display: flex; flex-direction: column; gap: 4px; font-size: 12.5px; color: var(--muted); }
  .actions { display: flex; gap: 8px; flex-wrap: wrap; }
  .ok { color: var(--ok); }
  .bad { color: var(--bad); }
  p { margin: 0; }
</style>
