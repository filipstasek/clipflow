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

  $effect(() => {
    const dpr = window.devicePixelRatio || 1;
    canvas.width = width * dpr;
    canvas.height = H * dpr;
    const g = canvas.getContext("2d")!;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, width, H);
    const mid = H / 2;
    // waveform
    const n = overview.length;
    const grad = g.createLinearGradient(0, 0, width, 0);
    grad.addColorStop(0, "#7c5cff");
    grad.addColorStop(1, "#22d3ee");
    g.fillStyle = grad;
    for (let i = 0; i < n; i++) {
      const db = Math.max(FLOOR, overview[i]);
      const a = (db - FLOOR) / -FLOOR;
      const h = Math.max(1, a * (H / 2 - 6));
      const x = (i / n) * width;
      g.fillRect(x, mid - h, Math.max(1, width / n - 0.4), h * 2);
    }
    // cuts drawn over the waveform so they stay visible
    
    for (const c of cuts) {
      const x0 = (c.start_s / duration) * width;
      const x1 = (c.end_s / duration) * width;
      g.fillStyle = c.accepted ? "rgba(248,113,113,0.42)" : "rgba(148,163,184,0.12)";
      g.fillRect(x0, 0, Math.max(1, x1 - x0), H);
    }
    // threshold lines
    if (threshold != null) {
      const a = (Math.max(FLOOR, threshold) - FLOOR) / -FLOOR;
      const h = a * (H / 2 - 6);
      g.strokeStyle = "rgba(251,191,36,0.8)";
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
