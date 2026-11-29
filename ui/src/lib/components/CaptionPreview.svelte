<script lang="ts">
  // CSS rendering of a caption in a given style, scaled to the preview frame.
  // Approximates what ASS / the editor will draw; fonts render if installed.
  import type { Caption, CaptionStyle } from "../types";
  let { style, caption, time = null, width = 360, sample = false }: {
    style: CaptionStyle; caption: Caption | null; time?: number | null; width?: number; sample?: boolean;
  } = $props();

  const ref = $derived(style.aspect === "portrait" ? { w: 1080, h: 1920 } : { w: 1920, h: 1080 });
  const scale = $derived(width / ref.w);
  const height = $derived(Math.round((width * ref.h) / ref.w));

  function rgba(hex: string) {
    const h = hex.replace("#", "");
    const n = (i: number) => parseInt(h.slice(i, i + 2), 16);
    const a = h.length >= 8 ? n(6) / 255 : 1;
    return `rgba(${n(0)},${n(2)},${n(4)},${a})`;
  }

  const textCss = $derived.by(() => {
    const fs = Math.max(7, style.font_size * scale);
    const ow = style.outline_width * scale * 2;
    const sh = style.shadow > 0 ? `${style.shadow * scale * 2}px ${style.shadow * scale * 2}px ${style.shadow * scale * 3}px rgba(0,0,0,.6)` : "none";
    return [
      `font-family:'${style.font_family}', system-ui, sans-serif`,
      `font-size:${fs}px`,
      `font-weight:${style.bold ? 800 : 500}`,
      `color:${rgba(style.text_color)}`,
      `text-transform:${style.uppercase ? "uppercase" : "none"}`,
      ow > 0 && !style.box_color ? `-webkit-text-stroke:${ow}px ${rgba(style.outline_color)};paint-order:stroke fill` : "",
      `text-shadow:${sh}`,
      style.box_color ? `background:${rgba(style.box_color)};padding:${fs * 0.12}px ${fs * 0.35}px;border-radius:${fs * 0.15}px;box-decoration-break:clone;-webkit-box-decoration-break:clone` : "",
    ].join(";");
  });

  const posCss = $derived(
    style.position === "middle"
      ? "top:50%;transform:translateY(-50%)"
      : style.position === "top"
        ? `top:${style.margin_percent}%`
        : `bottom:${style.margin_percent}%`,
  );

  // Index of the word being spoken at `time`.
  const active = $derived.by(() => {
    if (!caption || time == null || !style.highlight_color) return sample ? 1 : -1;
    let a = -1;
    caption.words.forEach((w, i) => {
      if (time! >= w.start_s) a = i;
    });
    return a;
  });

  const lines = $derived.by(() => {
    if (!caption) return [] as { text: string; i: number }[][];
    const out: { text: string; i: number }[][] = caption.lines.map(() => []);
    caption.words.forEach((w, i) => out[Math.min(w.line, out.length - 1)]?.push({ text: w.text, i }));
    return out;
  });
</script>

<div class="frame" style="width:{width}px;height:{height}px">
  <div class="bg"></div>
  {#if caption}
    <div class="cap" style={posCss}>
      {#each lines as line}
        <div class="line"><span style={textCss}>{#each line as w, k}{#if k > 0}{" "}{/if}<span style={w.i === active && style.highlight_color ? `color:${rgba(style.highlight_color)}` : ""}>{w.text}</span>{/each}</span></div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .frame { position: relative; border-radius: 10px; overflow: hidden; border: 1px solid var(--border-2); flex: none; }
  .bg { position: absolute; inset: 0; background:
      radial-gradient(circle at 30% 35%, rgba(124, 92, 255, 0.35), transparent 55%),
      radial-gradient(circle at 75% 70%, rgba(34, 211, 238, 0.25), transparent 55%),
      linear-gradient(160deg, #1d2230, #0c0e13); }
  .cap { position: absolute; left: 6%; right: 6%; text-align: center; display: flex; flex-direction: column; align-items: center; gap: 0.1em; }
  .line { line-height: 1.22; }
</style>
