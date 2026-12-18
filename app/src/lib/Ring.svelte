<script lang="ts">
  // Medidor circular: porcentaje usado con la cifra principal en el centro.
  let { used, total, label, sub, size = 108, color = "var(--accent)" }:
    { used: number; total: number; label: string; sub?: string; size?: number; color?: string } = $props();
  const r = 42;
  const c = 2 * Math.PI * r;
  const frac = $derived(total > 0 ? Math.min(1, Math.max(0, used / total)) : 0);
  const tone = $derived(frac > 0.9 ? "var(--bad)" : frac > 0.75 ? "var(--warn)" : color);
</script>

<div class="ring" style="width:{size}px;height:{size}px" role="meter" aria-valuemin="0" aria-valuemax="100"
  aria-valuenow={Math.round(frac * 100)} aria-label="{label} {sub ?? ''}">
  <svg viewBox="0 0 100 100" width={size} height={size}>
    <circle cx="50" cy="50" r={r} class="track" />
    <circle cx="50" cy="50" r={r} class="value" stroke={tone}
      stroke-dasharray="{c * frac} {c}" transform="rotate(-90 50 50)" />
  </svg>
  <div class="center">
    <strong>{label}</strong>
    {#if sub}<span>{sub}</span>{/if}
  </div>
</div>

<style>
  .ring { position: relative; flex: none; }
  circle { fill: none; stroke-width: 8; }
  .track { stroke: var(--surface-3); }
  .value { stroke-linecap: round; transition: stroke-dasharray 400ms ease; }
  .center { position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; line-height: 1.15; }
  strong { font-size: 18px; font-weight: 650; font-variant-numeric: tabular-nums; }
  span { font-size: 11px; color: var(--muted); }
</style>
