<script lang="ts">
  import { app, errText } from "../lib/store.svelte";
  import { call, editorName, exportOutput, SENT_TO_RESOLVE, TARGETS } from "../lib/api";
  import { silence as s } from "../lib/session.svelte";
  import { clock, fileName, fileStem } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import SourcePicker from "../lib/components/SourcePicker.svelte";
  import Waveform from "../lib/components/Waveform.svelte";
  import Slider from "../lib/components/Slider.svelte";
  import ProgressRow from "../lib/components/ProgressRow.svelte";
  import type { AnalysisResult, AudioTrack, ExportTarget, SilenceResult } from "../lib/types";

  const task = $derived(app.task(s.taskId));
  const busy = $derived(task?.state === "running" || task?.state === "queued");
  const accepted = $derived(s.result?.proposals.filter((c) => c.accepted) ?? []);
  const removed = $derived(accepted.reduce((a, c) => a + c.end_s - c.start_s, 0));
  let exporting = $state<ExportTarget | null>(null);
  let timer: ReturnType<typeof setTimeout> | undefined;

  const presets = {
    Gentle: { min_silence_ms: 900, padding_ms: 200, merge_gap_ms: 100, auto_margin_db: 6, keep_breaths: true },
    Standard: { min_silence_ms: 500, padding_ms: 120, merge_gap_ms: 150, auto_margin_db: 8, keep_breaths: false },
    Tight: { min_silence_ms: 300, padding_ms: 60, merge_gap_ms: 220, auto_margin_db: 10, keep_breaths: false },
  };

  // Live timeline: which recordings (audio tracks) to listen to.
  let tracks = $state<AudioTrack[]>([]);
  const timelineName = $derived(app.editor?.timeline ?? null);
  $effect(() => {
    if (s.source !== "live" || !timelineName) return;
    call<AudioTrack[]>("live_audio_tracks")
      .then((t) => {
        tracks = t;
        if (s.tracks) s.tracks = s.tracks.filter((n) => t.some((a) => a.track === n));
      })
      .catch(() => (tracks = []));
  });
  function toggleTrack(n: number) {
    const on = s.tracks ?? tracks.map((t) => t.track);
    const next = on.includes(n) ? on.filter((x) => x !== n) : [...on, n].sort((a, b) => a - b);
    s.tracks = next.length === tracks.length ? null : next;
  }
  const trackOn = (n: number) => !s.tracks || s.tracks.includes(n);

  const ready = $derived(s.source === "file" ? !!s.path : !!app.editor && (!s.tracks || s.tracks.length > 0));

  async function analyze() {
    if (!ready) return;
    s.result = null;
    s.analysis = null;
    try {
      s.taskId = s.source === "live"
        ? await call<number>("start_live_audio", { tracks: s.tracks ? [...s.tracks] : null })
        : await call<number>("start_audio_analysis", { audio: { path: s.path } });
      const t = await app.wait(s.taskId);
      s.analysis = t.result as AnalysisResult;
      await detect();
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  async function detect() {
    if (!s.analysis) return;
    try {
      s.result = await call<SilenceResult>("detect_silence", { envelopeKey: s.analysis.envelope_key, params: $state.snapshot(s.params) });
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  // Re-detection is pure DSP on the cached envelope — instant, so run it live.
  function changed() {
    clearTimeout(timer);
    timer = setTimeout(detect, 120);
  }

  function preset(name: keyof typeof presets) {
    Object.assign(s.params, presets[name]);
    changed();
  }

  function setAll(v: boolean) {
    if (!s.result) return;
    for (const c of s.result.proposals) c.accepted = v;
  }

  /** Live link: the editor gets a new, cut timeline from the current one. */
  async function applyInEditor() {
    if (!s.result) return;
    exporting = "davinci_resolve";
    try {
      const r = await call<{ timeline: string; pieces: number }>("live_apply_cuts", {
        cuts: $state.snapshot(s.result.proposals), durationS: s.result.duration_s, name: null,
      });
      app.notify(`Created “${r.timeline}” in ${editorName(app.editor)} (${r.pieces} clips)`, "ok");
    } catch (e) {
      app.notify(errText(e), "err");
    } finally {
      exporting = null;
    }
  }

  async function exportTo(target: ExportTarget, toResolve = false) {
    if (!s.result || !s.path) return;
    const t = TARGETS[target];
    const output = await exportOutput({ toResolve, name: `${fileStem(s.path)} cuts`, ext: t.ext, label: t.label });
    if (!output) return;
    exporting = target;
    try {
      await call("export_silence", { req: { media: s.path, duration_s: s.result.duration_s, cuts: $state.snapshot(s.result.proposals), target, output } });
      app.notify(toResolve ? SENT_TO_RESOLVE : `Exported ${fileName(output)} — import it in ${t.app}`, "ok");
    } catch (e) {
      app.notify(errText(e), "err");
    } finally {
      exporting = null;
    }
  }
</script>

<div class="page">
  <div class="page-head">
    <div class="grow">
      <h1>Silence cuts</h1>
      <p class="sub">DSP-only detection — no AI model, no GPU. Cuts are proposals until you export.</p>
    </div>
  </div>

  <div class="layout">
    <div class="col main">
      <div class="card">
        <div class="row">
          <SourcePicker bind:source={s.source} bind:path={s.path} />
          <button class="btn primary" disabled={!ready || busy} onclick={analyze}><Icon name="wave" size={15} /> {s.source === "live" ? "Analyze timeline" : "Analyze audio"}</button>
        </div>
        {#if s.source === "live" && app.editor && tracks.length > 1}
          <div class="tracks">
            <span class="muted small">Listen to</span>
            {#each tracks as t (t.track)}
              <button class="chip" class:on={trackOn(t.track)} title={t.files.join(", ")} onclick={() => toggleTrack(t.track)}>
                <span class="mono">A{t.track}</span> {t.files[0]}{t.files.length > 1 ? ` +${t.files.length - 1}` : ""}
              </button>
            {/each}
          </div>
        {/if}
        {#if task}<div style="margin-top:12px"><ProgressRow {task} /></div>{/if}
      </div>

      {#if s.analysis && s.result}
        <div class="card">
          <div class="stats">
            <div><span class="section-title">Original</span><b class="num">{clock(s.result.duration_s)}</b></div>
            <div><span class="section-title">Cuts</span><b class="num">{accepted.length}<span class="muted"> / {s.result.proposals.length}</span></b></div>
            <div><span class="section-title">Removed</span><b class="num cut">−{clock(removed)}</b></div>
            <div><span class="section-title">New length</span><b class="num ok">{clock(s.result.duration_s - removed)}</b></div>
            <div><span class="section-title">Threshold</span><b class="num">{s.result.threshold_db.toFixed(1)} dB</b></div>
          </div>
          <Waveform overview={s.analysis.overview} duration={s.result.duration_s} cuts={s.result.proposals} threshold={s.result.threshold_db} />
          <div class="legend muted small">
            <span><i class="sw wav"></i>Audio level</span>
            <span><i class="sw cut"></i>Proposed cut</span>
            <span><i class="sw th"></i>Threshold</span>
            <span class="spacer"></span>
            <span>Noise floor {s.result.noise_floor_db.toFixed(0)} dB · speech {s.result.speech_level_db.toFixed(0)} dB{s.result.breaths_kept ? ` · ${s.result.breaths_kept} breaths kept` : ""}</span>
          </div>
        </div>

        <div class="card flush">
          <div class="card-head pad">
            <h2>Proposed cuts</h2>
            <button class="btn sm ghost" onclick={() => setAll(true)}>Accept all</button>
            <button class="btn sm ghost" onclick={() => setAll(false)}>Reject all</button>
          </div>
          <div class="cuts">
            <table>
              <thead><tr><th></th><th>Start</th><th>End</th><th>Length</th><th>Level</th><th>Confidence</th></tr></thead>
              <tbody>
                {#each s.result.proposals as c (c.id)}
                  <tr class:off={!c.accepted}>
                    <td style="width:44px"><label class="switch"><input type="checkbox" bind:checked={c.accepted} /><span class="track"></span></label></td>
                    <td class="mono">{clock(c.start_s, true)}</td>
                    <td class="mono">{clock(c.end_s, true)}</td>
                    <td class="mono">{(c.end_s - c.start_s).toFixed(2)} s</td>
                    <td class="mono muted">{c.mean_db.toFixed(0)} dB</td>
                    <td style="width:140px"><div class="conf"><div style="width:{c.confidence * 100}%"></div></div></td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        </div>
      {:else if !busy}
        <div class="card"><div class="empty">
          <div class="ico"><Icon name="scissors" /></div>
          <div><b style="color:var(--text)">Pick a recording to begin</b></div>
          <div class="small">Audio is streamed once and summarised (≈ 1 MB per hour). After that every parameter change is instant.</div>
        </div></div>
      {/if}
    </div>

    <div class="col side">
      <div class="card">
        <div class="card-head"><h2>Detection</h2></div>
        <div class="seg" style="width:100%">
          {#each Object.keys(presets) as name}
            <button style="flex:1" onclick={() => preset(name as keyof typeof presets)}>{name}</button>
          {/each}
        </div>
        <div class="col" style="gap:14px;margin-top:14px">
          <label class="switch small"><input type="checkbox" bind:checked={s.params.auto_threshold} onchange={changed} /><span class="track"></span>Automatic threshold (from noise floor)</label>
          {#if s.params.auto_threshold}
            <Slider label="Margin above noise floor" bind:value={s.params.auto_margin_db} min={2} max={20} unit=" dB" onchange={changed} />
          {:else}
            <Slider label="Threshold" bind:value={s.params.threshold_db} min={-70} max={-15} unit=" dB" onchange={changed} />
          {/if}
          <Slider label="Minimum silence" bind:value={s.params.min_silence_ms} min={150} max={3000} step={50} unit=" ms" hint="Shorter pauses are left alone." onchange={changed} />
          <Slider label="Padding" bind:value={s.params.padding_ms} min={0} max={500} step={10} unit=" ms" hint="Kept on each side so words aren't clipped." onchange={changed} />
          <Slider label="Merge gap" bind:value={s.params.merge_gap_ms} min={0} max={600} step={10} unit=" ms" hint="Clicks shorter than this don't split a cut." onchange={changed} />
          <label class="switch small"><input type="checkbox" bind:checked={s.params.keep_breaths} onchange={changed} /><span class="track"></span>Preserve breaths</label>
          {#if s.params.keep_breaths}
            <Slider label="Max breath length" bind:value={s.params.breath_max_ms} min={150} max={900} step={10} unit=" ms" onchange={changed} />
          {/if}
        </div>
      </div>

      <div class="card">
        <div class="card-head"><h2>Export</h2></div>
        <p class="muted small" style="margin-bottom:12px">Creates a timeline referencing your original media with the accepted cuts applied. Nothing is rendered.</p>
        <div class="col">
          {#if s.source === "live"}
            <button class="btn primary" disabled={!s.result || !accepted.length || !!exporting || !app.editor} onclick={applyInEditor}><Icon name="scissors" size={15} /> Apply cuts in {editorName(app.editor)}</button>
          {:else}
            <button class="btn primary" disabled={!s.result || !accepted.length || !!exporting} onclick={() => exportTo("davinci_resolve", true)}><Icon name="send" size={15} /> Send to Resolve</button>
          {/if}
          <button class="btn" disabled={!s.result || !accepted.length || !!exporting} onclick={() => exportTo("premiere_pro")}><Icon name="download" size={15} /> Premiere Pro (.xml)</button>
          <button class="btn" disabled={!s.result || !accepted.length || !!exporting} onclick={() => exportTo("davinci_resolve")}><Icon name="download" size={15} /> DaVinci Resolve (.fcpxml)</button>
        </div>
      </div>
    </div>
  </div>
</div>

<style>
  .layout { display: grid; grid-template-columns: minmax(0, 1fr) 320px; gap: 16px; align-items: start; }
  .main, .side { gap: 16px; }
  .side { position: sticky; top: 0; }
  .stats { display: grid; grid-template-columns: repeat(5, 1fr); gap: 10px; margin-bottom: 14px; }
  .stats div { display: flex; flex-direction: column; gap: 2px; }
  .stats b { font-size: 20px; font-weight: 500; font-family: var(--mono); font-variant-numeric: tabular-nums; }
  .stats .cut { color: var(--err); }
  .stats .ok { color: var(--text); }
  .legend { display: flex; gap: 16px; align-items: center; margin-top: 10px; flex-wrap: wrap; }
  .legend span { display: inline-flex; align-items: center; gap: 6px; }
  .sw { width: 12px; height: 8px; border-radius: 2px; display: inline-block; }
  .sw.wav { background: #a1a1a6; }
  .sw.cut { background: rgba(229, 72, 77, 0.6); }
  .sw.th { border-top: 2px dashed var(--warn); height: 0; }
  .pad { padding: 14px 16px 0; margin-bottom: 8px; }
  .cuts { max-height: 380px; overflow: auto; }
  tr.off td { opacity: 0.45; }
  .conf { height: 5px; background: var(--bg-2); border-radius: 99px; overflow: hidden; }
  .conf div { height: 100%; background: var(--ok); }
  .tracks { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-top: 12px; }
  .chip { display: inline-flex; align-items: center; gap: 6px; height: 28px; padding: 0 10px; border-radius: 14px; border: 1px solid var(--border-2); background: transparent; color: var(--muted); font: inherit; font-size: 12px; cursor: pointer; max-width: 240px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; transition: background-color 120ms ease, color 120ms ease, border-color 120ms ease; }
  .chip:hover { color: var(--text-2); }
  .chip.on { background: var(--panel-3); color: var(--text); border-color: var(--border-2); }
  .chip .mono { color: var(--muted); }
  .chip.on .mono { color: var(--accent); }
</style>
