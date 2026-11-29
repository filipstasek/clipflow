<script lang="ts">
  let { label, value = $bindable(), min, max, step = 1, unit = "", hint = "", disabled = false, onchange }: {
    label: string; value: number; min: number; max: number; step?: number; unit?: string; hint?: string; disabled?: boolean; onchange?: () => void;
  } = $props();
</script>

<div class="sl" class:disabled>
  <div class="row">
    <span class="lab">{label}</span>
    <span class="spacer"></span>
    <span class="v mono">{value}{unit}</span>
  </div>
  <input type="range" {min} {max} {step} bind:value {disabled} oninput={() => onchange?.()} />
  {#if hint}<span class="hint">{hint}</span>{/if}
</div>

<style>
  .sl { display: flex; flex-direction: column; gap: 3px; }
  .sl.disabled { opacity: 0.45; }
  .lab { font-size: 12px; color: var(--text-2); }
  .v { font-size: 12px; color: var(--text); }
  .hint { font-size: 11px; color: var(--muted); }
</style>
