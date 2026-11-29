<script lang="ts">
  let { values, max = 0, color = "var(--accent-2)", height = 36 }: { values: number[]; max?: number; color?: string; height?: number } = $props();
  const W = 240;
  const path = $derived.by(() => {
    if (values.length < 2) return "";
    const m = Math.max(max, ...values, 1e-9);
    const step = W / (values.length - 1);
    return values.map((v, i) => `${i ? "L" : "M"}${(i * step).toFixed(1)},${(height - (v / m) * (height - 3) - 1).toFixed(1)}`).join("");
  });
</script>

<svg viewBox="0 0 {W} {height}" preserveAspectRatio="none" style="width:100%;height:{height}px;display:block">
  {#if path}
    <path d="{path}L{W},{height}L0,{height}Z" fill={color} opacity="0.12" />
    <path d={path} fill="none" stroke={color} stroke-width="1.5" vector-effect="non-scaling-stroke" />
  {/if}
</svg>
