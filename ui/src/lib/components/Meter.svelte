<script lang="ts">
  let { label, value, max, text, sub = "", warnAt = 0.75, errAt = 0.92 }: {
    label: string; value: number; max: number; text: string; sub?: string; warnAt?: number; errAt?: number;
  } = $props();
  const f = $derived(max > 0 ? Math.min(1, Math.max(0, value / max)) : 0);
  const color = $derived(f >= errAt ? "var(--err)" : f >= warnAt ? "var(--warn)" : "var(--accent-2)");
</script>

<div class="meter">
  <div class="top">
    <span class="label">{label}</span>
    <span class="val num">{text}</span>
  </div>
  <div class="bar"><div style="width:{f * 100}%; background:{color}"></div></div>
  {#if sub}<div class="sub">{sub}</div>{/if}
</div>

<style>
  .meter { display: flex; flex-direction: column; gap: 6px; }
  .top { display: flex; justify-content: space-between; gap: 8px; align-items: baseline; }
  .label { color: var(--text-2); font-size: 12px; }
  .val { font-family: var(--mono); font-size: 12px; }
  .bar { height: 6px; background: var(--bg-2); border-radius: 99px; overflow: hidden; }
  .bar div { height: 100%; border-radius: 99px; transition: width 0.4s, background 0.4s; }
  .sub { font-size: 11.5px; color: var(--muted); }
</style>
