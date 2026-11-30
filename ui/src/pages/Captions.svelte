<script lang="ts">
  import { onMount } from "svelte";
  import { app, errText } from "../lib/store.svelte";
  import { call, editorName, exportOutput, SENT_TO_RESOLVE } from "../lib/api";
  import { captions as s, transcribe } from "../lib/session.svelte";
  import { clock, fileName, fileStem } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import Slider from "../lib/components/Slider.svelte";
  import CaptionPreview from "../lib/components/CaptionPreview.svelte";
  import type { Caption, CaptionPreset } from "../lib/types";

  let presets = $state<CaptionPreset[]>([]);
  let fonts = $state<string[]>([]);
  let time = $state(0);
  let playing = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let raf = 0;

  const transcript = $derived(transcribe.transcript);
  const duration = $derived(s.captions.length ? s.captions[s.captions.length - 1].end_s : 0);
  const current = $derived(s.captions.find((c) => time >= c.start_s && time < c.end_s) ?? null);
  const sampleCaption = $derived<Caption>({
    start_s: 0, end_s: 1, speaker: null,
    lines: ["Toto je ukážka"],
    words: ["Toto", "je", "ukážka"].map((t, i) => ({ start_s: i * 0.3, end_s: i * 0.3 + 0.3, text: t, line: 0 })),
  });

  onMount(async () => {
    const r = await call<{ presets: CaptionPreset[]; fonts: string[] }>("caption_presets");
    presets = r.presets;
    fonts = r.fonts;
    if (!s.style) applyPreset(presets.find((p) => p.id === s.presetId) ?? presets[0]);
    else rebuild();
  });
  $effect(() => () => cancelAnimationFrame(raf));

  function applyPreset(p: CaptionPreset) {
    s.presetId = p.id;
    s.style = $state.snapshot(p.style);
    s.layout = $state.snapshot(p.layout);
    rebuild();
  }

  async function rebuild() {
    if (!transcript || !s.layout) return;
    try {
      s.captions = await call<Caption[]>("build_captions", { segments: $state.snapshot(transcript.segments), layout: $state.snapshot(s.layout) });
      if (time === 0 && s.captions[0]) time = s.captions[0].start_s + 0.01;
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  function layoutChanged() {
    clearTimeout(timer);
    timer = setTimeout(rebuild, 120);
  }

  function togglePlay() {
    playing = !playing;
    if (!playing) return cancelAnimationFrame(raf);
    let last = performance.now();
    const step = (t: number) => {
      time += (t - last) / 1000;
      last = t;
      if (time >= duration) time = s.captions[0]?.start_s ?? 0;
      if (playing) raf = requestAnimationFrame(step);
    };
    raf = requestAnimationFrame(step);
  }

  let adding = $state(false);

  /** Live link: Text+ clips in Resolve, a caption track in Premiere. */
  async function addToEditor() {
    if (!s.style) return;
    adding = true;
    try {
      const r = await call<{ added: number; styled: number; track: number }>("live_add_captions", {
        captions: $state.snapshot(s.captions), style: $state.snapshot(s.style),
      });
      app.notify(app.editor?.editor === "premiere"
        ? `Added ${r.added} captions as a caption track`
        : `Added ${r.added} captions on V${r.track}${r.styled < r.added ? ` (${r.added - r.styled} without style)` : ""}`, "ok");
    } catch (e) {
      app.notify(errText(e), "err");
    } finally {
      adding = false;
    }
  }

  async function exportAs(format: "srt" | "ass" | "fcpxml", toResolve = false) {
    if (!s.style || !s.captions.length) return;
    const base = transcribe.path ? fileStem(transcribe.path) : "captions";
    const label = { srt: "Subtitles (SRT)", ass: "Styled subtitles (ASS)", fcpxml: "DaVinci Resolve titles (FCPXML)" }[format];
    const output = await exportOutput({ toResolve, name: toResolve ? `${base} captions` : base, ext: format, label });
    if (!output) return;
    try {
      const req = { captions: $state.snapshot(s.captions), style: $state.snapshot(s.style), output };
      await call("export_captions", { req: { ...req, format } });
      if (toResolve) {
        // An .srt next to it is imported too, for an editable subtitle track.
        await call("export_captions", { req: { ...req, format: "srt", output: output.replace(/\.fcpxml$/, ".srt") } });
        app.notify(SENT_TO_RESOLVE, "ok");
      } else {
        app.notify(`Saved ${fileName(output)}`, "ok");
      }
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  const colors = ["#FFFFFF", "#FFE14D", "#4ADE80", "#22D3EE", "#F472B6", "#FB923C"];
</script>

<div class="page">
  <div class="page-head">
    <div class="grow">
      <h1>Captions</h1>
      <p class="sub">Word-timed captions from your transcript — Reels/TikTok or YouTube style, editable in your editor.</p>
    </div>
  </div>

  {#if !transcript}
    <div class="card"><div class="empty">
      <div class="ico"><Icon name="text" /></div>
      <b style="color:var(--text)">Transcribe a recording first</b>
      <span class="small">Captions use word-level timing from the transcription.</span>
      <button class="btn primary" onclick={() => (app.page = "transcribe")}>Open Transcription</button>
    </div></div>
  {:else if s.style && s.layout}
    <div class="presets">
      {#each presets as p}
        <button class="preset" class:on={s.presetId === p.id} onclick={() => applyPreset(p)}>
          <CaptionPreview style={p.style} caption={sampleCaption} width={p.style.aspect === "portrait" ? 92 : 164} sample />
          <div class="pinfo">
            <b>{p.name}</b>
            <span class="muted small">{p.description}</span>
          </div>
        </button>
      {/each}
    </div>

    <div class="layout">
      <div class="col" style="gap:16px">
        <div class="card preview-card">
          <CaptionPreview style={s.style} caption={current} {time} width={s.style.aspect === "portrait" ? 300 : 560} />
          <div class="row" style="width:100%;max-width:560px">
            <button class="btn icon" onclick={togglePlay} title={playing ? "Pause" : "Play"}><Icon name={playing ? "x" : "play"} size={14} /></button>
            <input type="range" min={s.captions[0]?.start_s ?? 0} max={duration} step="0.01" bind:value={time} />
            <span class="mono small muted" style="min-width:70px">{clock(time, true)}</span>
          </div>
          <p class="muted small">Preview uses installed fonts. Install {s.style.font_family} on the editing computer too.</p>
        </div>

        <div class="card flush">
          <div class="card-head pad">
            <h2>Captions</h2>
            <span class="mono small muted">{s.captions.length}</span>
          </div>
          <div class="caps">
            {#each s.captions as c}
              <button class="caprow" class:on={c === current} onclick={() => (time = c.start_s + 0.01)}>
                <span class="mono ts">{clock(c.start_s, true)}</span>
                <span class="grow">{#each c.lines as l, i}{#if i}<br />{/if}{s.style.uppercase ? l.toUpperCase() : l}{/each}</span>
                <span class="mono muted small">{(c.end_s - c.start_s).toFixed(1)} s</span>
              </button>
            {/each}
          </div>
        </div>
      </div>

      <div class="col side">
        <div class="card">
          <div class="card-head"><h2>Style</h2></div>
          <div class="col" style="gap:12px">
            <div class="seg" style="width:100%">
              <button style="flex:1" class:on={s.style.aspect === "portrait"} onclick={() => (s.style!.aspect = "portrait")}>9:16 Reels</button>
              <button style="flex:1" class:on={s.style.aspect === "landscape"} onclick={() => (s.style!.aspect = "landscape")}>16:9 YouTube</button>
            </div>
            <label class="field">Font
              <select bind:value={s.style.font_family}>{#each fonts as f}<option value={f}>{f}</option>{/each}</select>
            </label>
            <Slider label="Size" bind:value={s.style.font_size} min={24} max={180} unit=" px" />
            <div class="row">
              <label class="switch small"><input type="checkbox" bind:checked={s.style.bold} /><span class="track"></span>Bold</label>
              <label class="switch small"><input type="checkbox" bind:checked={s.style.uppercase} /><span class="track"></span>All caps</label>
            </div>
            <div class="field">Text colour
              <div class="swatches">{#each colors as c}<button class="sw" class:on={s.style.text_color === c} style="background:{c}" aria-label={c} onclick={() => (s.style!.text_color = c)}></button>{/each}</div>
            </div>
            <label class="switch small"><input type="checkbox" checked={!!s.style.highlight_color} onchange={(e) => (s.style!.highlight_color = e.currentTarget.checked ? "#FFE14D" : null)} /><span class="track"></span>Highlight spoken word</label>
            {#if s.style.highlight_color}
              <div class="swatches">{#each colors.slice(1) as c}<button class="sw" class:on={s.style.highlight_color === c} style="background:{c}" aria-label={c} onclick={() => (s.style!.highlight_color = c)}></button>{/each}</div>
            {/if}
            <label class="switch small"><input type="checkbox" checked={!!s.style.box_color} onchange={(e) => (s.style!.box_color = e.currentTarget.checked ? "#000000B3" : null)} /><span class="track"></span>Background box</label>
            {#if !s.style.box_color}<Slider label="Outline" bind:value={s.style.outline_width} min={0} max={10} step={0.5} unit=" px" />{/if}
            <div class="field">Position
              <div class="seg">
                {#each ["top", "middle", "bottom"] as p}<button class:on={s.style.position === p} onclick={() => (s.style!.position = p as "top")}>{p[0].toUpperCase() + p.slice(1)}</button>{/each}
              </div>
            </div>
            {#if s.style.position !== "middle"}<Slider label="Distance from edge" bind:value={s.style.margin_percent} min={2} max={40} unit="%" />{/if}
          </div>
        </div>

        <div class="card">
          <div class="card-head"><h2>Text layout</h2></div>
          <div class="col" style="gap:12px">
            <Slider label="Characters per line" bind:value={s.layout.max_chars_per_line} min={8} max={60} onchange={layoutChanged} />
            <Slider label="Lines" bind:value={s.layout.max_lines} min={1} max={2} onchange={layoutChanged} />
            <div class="field">Words per caption
              <div class="seg">
                {#each [[1, "1"], [2, "2"], [3, "3"], [5, "5"], [0, "Any"]] as [v, lab]}
                  <button class:on={(s.layout.max_words ?? 0) === v} onclick={() => { s.layout!.max_words = (v as number) || null; layoutChanged(); }}>{lab}</button>
                {/each}
              </div>
            </div>
            <Slider label="Reading speed" bind:value={s.layout.max_cps} min={10} max={30} unit=" chars/s" onchange={layoutChanged} />
            <label class="switch small"><input type="checkbox" bind:checked={s.layout.keep_short_words_together} onchange={layoutChanged} /><span class="track"></span>Keep v, s, z, k, a, i, o, u with the next word</label>
          </div>
        </div>

        <div class="card">
          <div class="card-head"><h2>Export</h2></div>
          <div class="col">
            {#if app.editor}
              <button class="btn primary" disabled={!s.captions.length || adding} onclick={addToEditor}><Icon name="cc" size={15} /> Add to “{app.editor.timeline ?? "timeline"}” in {editorName(app.editor)}</button>
            {:else}
              <button class="btn primary" disabled={!s.captions.length} onclick={() => exportAs("fcpxml", true)}><Icon name="upload" size={15} /> Send to DaVinci Resolve</button>
            {/if}
            <button class="btn" disabled={!s.captions.length} onclick={() => exportAs("srt")}><Icon name="download" size={15} /> SRT — subtitle track (Resolve, Premiere)</button>
            <button class="btn" disabled={!s.captions.length} onclick={() => exportAs("ass")}><Icon name="download" size={15} /> ASS — full styling & highlight</button>
            <button class="btn ghost" disabled={!s.captions.length} onclick={() => exportAs("fcpxml")}><Icon name="download" size={15} /> Resolve titles (.fcpxml)…</button>
            <p class="muted small">Premiere: import the SRT as a caption track and apply a track style. Resolve titles are imported as a separate timeline — copy the title track onto your edit.</p>
          </div>
        </div>
      </div>
    </div>
  {/if}
</div>

<style>
  .presets { display: grid; grid-template-columns: repeat(6, minmax(0, 1fr)); gap: 10px; }
  @media (max-width: 1300px) { .presets { grid-template-columns: repeat(3, minmax(0, 1fr)); } }
  .preset { display: flex; gap: 10px; align-items: center; padding: 10px; border-radius: var(--radius); background: var(--panel); border: 1px solid var(--border); cursor: pointer; color: var(--text); text-align: left; }
  .preset:hover { border-color: var(--border-2); }
  .preset.on { border-color: rgba(232, 163, 61, 0.55); background: var(--panel-3); }
  .pinfo { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .pinfo b { font-size: 12.5px; }
  .pinfo span { font-size: 11px; line-height: 1.35; }
  .layout { display: grid; grid-template-columns: minmax(0, 1fr) 330px; gap: 16px; align-items: start; }
  .preview-card { display: flex; flex-direction: column; align-items: center; gap: 12px; }
  .pad { padding: 14px 16px; margin: 0; border-bottom: 1px solid var(--border); }
  .caps { max-height: 360px; overflow: auto; }
  .caprow { display: flex; gap: 14px; width: 100%; text-align: left; padding: 8px 16px; background: transparent; border: 0; border-bottom: 1px solid var(--border); color: var(--text); cursor: pointer; align-items: baseline; }
  .caprow:hover { background: rgba(255, 255, 255, 0.02); }
  .caprow.on { background: var(--panel-3); box-shadow: inset 2px 0 0 var(--accent); }
  .ts { color: var(--muted); font-size: 12px; min-width: 66px; }
  .swatches { display: flex; gap: 6px; }
  .sw { width: 24px; height: 24px; border-radius: 6px; border: 2px solid transparent; cursor: pointer; box-shadow: inset 0 0 0 1px rgba(0, 0, 0, 0.3); }
  .sw.on { border-color: var(--accent); }
  .field { display: flex; flex-direction: column; gap: 5px; font-size: 12px; color: var(--text-2); }
  .side { gap: 16px; }
</style>
