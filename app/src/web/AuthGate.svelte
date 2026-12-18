<script lang="ts">
  // LLMCC Server: crear la cuenta (primer inicio) o entrar.
  import { auth } from "./auth";

  let { configured }: { configured: boolean } = $props();
  let code = $state("");
  let user = $state("");
  let password = $state("");
  let repeat = $state("");
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function submit(ev: SubmitEvent) {
    ev.preventDefault();
    error = null;
    if (!configured && password !== repeat) { error = "Las contraseñas no coinciden."; return; }
    busy = true;
    try {
      if (configured) await auth.login(user, password);
      else await auth.setup(code, user, password);
      location.reload();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
</script>

<div class="gate">
  <form class="card box" onsubmit={submit}>
    <div class="brand">
      <svg viewBox="140 220 760 560" width="44" height="34" aria-hidden="true">
        <defs>
          <linearGradient id="ag-neon" x1="140" y1="260" x2="900" y2="780" gradientUnits="userSpaceOnUse">
            <stop offset="0" stop-color="#1ff0ff" /><stop offset=".45" stop-color="#3b9dff" /><stop offset=".78" stop-color="#a24dff" /><stop offset="1" stop-color="#ff4fd8" />
          </linearGradient>
        </defs>
        <rect x="150" y="300" width="560" height="440" rx="44" fill="none" stroke="url(#ag-neon)" stroke-width="30" opacity=".5" />
        <rect x="300" y="240" width="574" height="452" rx="46" fill="var(--surface)" stroke="url(#ag-neon)" stroke-width="40" />
        <path d="M587 380 L727 448 L587 516 L447 448 Z" fill="url(#ag-neon)" />
        <path d="M447 530 L587 598 L727 530" fill="none" stroke="url(#ag-neon)" stroke-width="40" stroke-linejoin="round" stroke-linecap="round" />
      </svg>
      <div>
        <strong>LLMCC Server</strong>
        <span>{configured ? "Inicia sesión" : "Crea tu cuenta"}</span>
      </div>
    </div>

    {#if !configured}
      <p class="small muted">
        Es el primer inicio. Para que solo quien instaló el servidor pueda crear la cuenta, escribe el código de
        instalación: lo mostró el instalador y también sale con <code>sudo llmcc-server setup-code --data /var/lib/llmcc</code>
        o en <code>journalctl -u llmcc</code>.
      </p>
      <label><span>Código de instalación</span>
        <input class="input mono" bind:value={code} placeholder="XXXX-XXXX" autocomplete="off" spellcheck="false" required />
      </label>
    {/if}
    <label><span>Usuario</span>
      <input class="input" bind:value={user} autocomplete="username" spellcheck="false" required />
    </label>
    <label><span>Contraseña</span>
      <input class="input" type="password" bind:value={password} autocomplete={configured ? "current-password" : "new-password"} minlength={configured ? undefined : 8} required />
    </label>
    {#if !configured}
      <label><span>Repite la contraseña</span>
        <input class="input" type="password" bind:value={repeat} autocomplete="new-password" required />
      </label>
      <p class="small muted">Mínimo 8 caracteres. Luego se cambia en Configuración.</p>
    {/if}
    {#if error}<p class="err small">{error}</p>{/if}
    <button class="btn primary" disabled={busy}>{busy ? "Un momento…" : configured ? "Entrar" : "Crear cuenta y entrar"}</button>
  </form>
</div>

<style>
  .gate { min-height: 100vh; display: grid; place-items: center; padding: 24px; background: var(--bg); }
  .box { width: min(420px, 100%); display: flex; flex-direction: column; gap: 12px; padding: 24px; }
  .brand { display: flex; align-items: center; gap: 12px; margin-bottom: 4px; }
  .brand strong { display: block; font-size: 18px; }
  .brand span { color: var(--muted); font-size: 13px; }
  label { display: flex; flex-direction: column; gap: 4px; font-size: 12.5px; color: var(--muted); }
  p { margin: 0; }
  .err { color: var(--bad); }
  code { font-size: 11.5px; white-space: nowrap; }
</style>
