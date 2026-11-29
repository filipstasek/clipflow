<script lang="ts">
  // Waveform overview from the cached activity envelope (dBFS per bucket),
  // with proposed cuts overlaid. Canvas keeps this cheap for hours of audio.
  import type { CutProposal } from "../types";
  let { overview, duration, cuts = [], threshold = null, onseek }: {
    overview: number[]; duration: number; cuts?: CutProposal[]; threshold?: number | null; onseek?: (t: number) => void;
  } = $props();

  let canvas: HTMLCanvasElement;
  let wrap: HTMLDivElement;
  let width = $state(800);
  const H = 132;
  const FLOOR = -70;

  $effect(() => {
    const ro = new ResizeObserver((e) => (width = Math.max(200, e[0].contentRect.width)));
    ro.observe(wrap);
    return () => ro.disconnect();
  });

  // Layer 1: the waveform bars, rendered once per overview/size into a
  // bitmap. Layer 2: cuts and threshold, redrawn on every toggle (cheap).
  let bars: HTMLCanvasElement | null = null;
  let barsFor: { data: number[]; width: number; dpr: number } | null = null;

  function renderBars(dpr: number) {
    if (bars && barsFor?.data === overview && barsFor.width === width && barsFor.dpr === dpr) return bars;
    bars = bars ?? document.createElement("canvas");
    bars.width = width * dpr;
    bars.height = H * dpr;
    const g = bars.getContext("2d")!;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, width, H);
    g.fillStyle = "#a1a1a6";
    const n = overview.length;
    const mid = H / 2;
    for (let i = 0; i < n; i++) {
      const a = (Math.max(FLOOR, overview[i]) - FLOOR) / -FLOOR;
      const h = Math.max(1, a * (H / 2 - 6));
      g.fillRect((i / n) * width, mid - h, Math.max(1, width / n - 0.4), h * 2);
    }
    barsFor = { data: overview, width, dpr };
    return bars;
  }

  $effect(() => {
    const dpr = window.devicePixelRatio || 1;
    if (canvas.width !== width * dpr) canvas.width = width * dpr;
    if (canvas.height !== H * dpr) canvas.height = H * dpr;
    const g = canvas.getContext("2d")!;
    g.setTransform(1, 0, 0, 1, 0, 0);
    g.clearRect(0, 0, canvas.width, canvas.height);
    g.drawImage(renderBars(dpr), 0, 0);
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    for (const c of cuts) {
      const x0 = (c.start_s / duration) * width;
      const x1 = (c.end_s / duration) * width;
      g.fillStyle = c.accepted ? "rgba(229,72,77,0.5)" : "rgba(237,237,237,0.08)";
      g.fillRect(x0, 0, Math.max(1, x1 - x0), H);
    }
    if (threshold != null) {
      const mid = H / 2;
      const h = ((Math.max(FLOOR, threshold) - FLOOR) / -FLOOR) * (H / 2 - 6);
      g.strokeStyle = "rgba(232,163,61,0.9)";
      g.setLineDash([4, 4]);
      g.beginPath();
      g.moveTo(0, mid - h); g.lineTo(width, mid - h);
      g.moveTo(0, mid + h); g.lineTo(width, mid + h);
      g.stroke();
      g.setLineDash([]);
    }
  });

  function click(e: MouseEvent) {
    const r = canvas.getBoundingClientRect();
    onseek?.(((e.clientX - r.left) / r.width) * duration);
  }
</script>

<div class="wf" bind:this={wrap}>
  <canvas bind:this={canvas} style="width:{width}px;height:{H}px" onclick={click}></canvas>
</div>

<style>
  .wf { width: 100%; background: var(--bg-2); border: 1px solid var(--border); border-radius: var(--radius-sm); overflow: hidden; }
  canvas { display: block; cursor: crosshair; }
</style>
