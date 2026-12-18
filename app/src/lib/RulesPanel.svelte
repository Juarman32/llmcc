<script lang="ts">
  // Malla de reglas: lo que revisa LLMCC de la configuración antes de lanzar
  // (capas, caché KV, contexto, MoE, plantilla, archivos…) y sus correcciones.
  import { app } from "./state.svelte";
  import { rulesBadge, type RuleFinding, type RulesReport, type RuleSeverity } from "./api";
  import Icon from "./Icon.svelte";

  let { report, compact = false }: { report: RulesReport | null | undefined; compact?: boolean } = $props();
  let open = $state(false);

  const badge = $derived(rulesBadge(report));
  const order: Record<RuleSeverity, number> = { error: 0, warning: 1, info: 2 };
  const shown = $derived<RuleFinding[]>(
    [...(report?.findings ?? [])].sort((a, b) => order[a.severity] - order[b.severity]),
  );
  const fixes = $derived(shown.filter((f) => f.severity !== "info").flatMap((f) => f.fixes));
  const sevText: Record<RuleSeverity, string> = { error: "Error", warning: "Aviso", info: "Info" };
  const sevCls: Record<RuleSeverity, string> = { error: "bad", warning: "warn", info: "outline" };
</script>

{#if report}
  <section class="rules" class:compact>
    <button class="head" onclick={() => (open = !open)} aria-expanded={open}>
      <Icon name={report.errors ? "alert" : report.warnings ? "alert" : "ok"} size={15} />
      <span class="title">Malla de reglas</span>
      <span class="chip {badge.cls}">{badge.text}</span>
      {#if shown.length}<span class="muted small">{open ? "Ocultar" : `Ver ${shown.length}`}</span>{/if}
    </button>
    {#if open && shown.length}
      <ul>
        {#each shown as f (f.id + f.title)}
          <li>
            <span class="chip {sevCls[f.severity]}">{sevText[f.severity]}</span>
            <div>
              <strong>{f.title}</strong> <code class="muted small">{f.id}</code>
              <p class="small muted">{f.detail}</p>
              {#if f.fixes.length}
                <button class="btn sm" onclick={() => app.applyFixes(f.fixes)}><Icon name="check" size={13} /> Corregir</button>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
      {#if fixes.length > 1}
        <button class="btn primary sm" onclick={() => app.applyFixes(fixes)}><Icon name="check" size={13} /> Aplicar correcciones ({fixes.length})</button>
      {/if}
    {/if}
  </section>
{/if}

<style>
  .rules { border: 1px solid var(--border); border-radius: 10px; padding: 8px 10px; display: grid; gap: 8px; }
  .head { display: flex; align-items: center; gap: 8px; background: none; border: 0; padding: 0; color: inherit; cursor: pointer; text-align: left; font: inherit; }
  .title { font-weight: 600; }
  ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 10px; }
  li { display: grid; grid-template-columns: auto 1fr; gap: 8px; align-items: start; }
  li p { margin: 2px 0 6px; }
  code { font-size: 11px; }
</style>
