<script lang="ts">
  import { onMount } from "svelte";
  import { app, errText } from "../lib/store.svelte";
  import { call, pickSave } from "../lib/api";
  import { transcribe as s } from "../lib/session.svelte";
  import { clock, fileName, fileStem } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import SourcePicker from "../lib/components/SourcePicker.svelte";
  import ProgressRow from "../lib/components/ProgressRow.svelte";
  import type { ModelStatus, Transcript } from "../lib/types";

  let models = $state<ModelStatus[]>([]);
  const p = $derived(app.system!.params);
  const task = $derived(app.task(s.taskId));
  const busy = $derived(task?.state === "running" || task?.state === "queued");
  const installed = $derived(models.filter((m) => m.installed));
  const chosen = $derived(s.modelId ?? p.whisper_model);
  const chosenInstalled = $derived(installed.some((m) => m.id === chosen));
  let filter = $state("");

  const languages = [
    ["sk", "Slovak"], ["cs", "Czech"], ["en", "English"], ["de", "German"], ["hu", "Hungarian"], ["pl", "Polish"], ["auto", "Auto-detect"],
  ];

  onMount(async () => {
    models = await call<ModelStatus[]>("list_models");
  });

  const ready = $derived(s.source === "file" ? !!s.path : !!app.resolve);

  async function start() {
    if (!ready) return;
    s.transcript = null;
    try {
      let path = s.path;
      if (s.source === "resolve") {
        // Resolve renders the timeline mix; times are then timeline times.
        s.taskId = await call<number>("start_resolve_audio");
        path = (await app.wait(s.taskId)).result.path as string;
      }
      s.taskId = await call<number>("start_transcription", {
        req: { audio: { path }, language: s.language === "auto" ? null : s.language, model_id: chosen },
      });
      const t = await app.wait(s.taskId);
      s.transcript = t.result as Transcript;
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  async function exportSrt() {
    if (!s.transcript || !s.path) return;
    const out = await pickSave(fileStem(s.path) + ".srt", "srt", "Subtitles");
    if (!out) return;
    await call("export_srt", { segments: $state.snapshot(s.transcript.segments), output: out });
    app.notify(`Saved ${fileName(out)}`, "ok");
  }

  const shown = $derived(
    (s.transcript?.segments ?? []).filter((x) => !filter || x.text.toLowerCase().includes(filter.toLowerCase())),
  );
</script>

<div class="page">
  <div class="page-head">
    <div class="grow">
      <h1>Transcription</h1>
      <p class="sub">Offline whisper.cpp. Audio is processed in {p.transcription_chunk_s} s chunks with {p.transcription_overlap_s} s overlap; progress is saved and resumes after interruptions.</p>
    </div>
  </div>

  <div class="card">
    <div class="grid" style="grid-template-columns: minmax(0,1fr) 170px 240px auto; align-items:end">
      <div class="field">Source<SourcePicker bind:source={s.source} bind:path={s.path} /></div>
      <label class="field">Language
        <select bind:value={s.language}>{#each languages as [code, name]}<option value={code}>{name}</option>{/each}</select>
      </label>
      <label class="field">Model
        <select value={chosen} onchange={(e) => (s.modelId = e.currentTarget.value)}>
          {#each models as m}<option value={m.id} disabled={!m.installed}>{m.display_name}{m.installed ? "" : " — not downloaded"}{m.id === p.whisper_model ? " ★" : ""}</option>{/each}
        </select>
      </label>
      <button class="btn primary" style="height:42px" disabled={!ready || busy || !chosenInstalled || !app.system?.whisper_available} onclick={start}><Icon name="play" size={14} /> Transcribe</button>
    </div>
    <div class="row wrap info">
      <span class="badge">{p.gpu_backend ? `${p.gpu_backend.toUpperCase()} with CPU fallback` : "CPU"}</span>
      <span class="badge">{p.threads_per_inference} threads</span>
      <span class="badge">Silent chunks skipped</span>
      {#if !chosenInstalled}
        <span class="badge warn">Model not downloaded</span>
        <button class="btn sm" onclick={() => (app.page = "models")}>Open Models</button>
      {/if}
    </div>
    {#if task}<div style="margin-top:12px"><ProgressRow {task} /></div>{/if}
  </div>

  {#if s.transcript}
    {@const t = s.transcript}
    <div class="card flush">
      <div class="card-head pad">
        <h2>Transcript</h2>
        <span class="mono small muted">{t.segments.length} segments</span>
        <span class="badge">{t.model}</span>
        {#if t.backend}<span class="badge accent">{t.backend.toUpperCase()}</span>{/if}
        {#if t.speed_factor > 0}<span class="badge ok" title="Measured on this run">{t.speed_factor.toFixed(1)}× realtime</span>{/if}
        {#if t.chunks_resumed}<span class="badge">{t.chunks_resumed} chunks resumed</span>{/if}
        <input type="text" placeholder="Search…" bind:value={filter} style="width:180px" />
        <button class="btn sm" onclick={exportSrt}><Icon name="download" size={14} /> SRT</button>
        <button class="btn sm primary" onclick={() => (app.page = "captions")}><Icon name="cc" size={14} /> Styled captions</button>
      </div>
      <div class="segs">
        {#each shown as seg}
          <div class="seg-row">
            <span class="ts mono">{clock(seg.start_s)}</span>
            <span class="grow">{seg.text}</span>
            {#if seg.confidence != null && seg.confidence < 0.6}<span class="badge warn" title="Low model confidence">check</span>{/if}
          </div>
        {/each}
      </div>
    </div>
  {:else if !busy}
    <div class="card"><div class="empty">
      <div class="ico"><Icon name="text" /></div>
      <b style="color:var(--text)">Speaker labels come from diarization, not Whisper</b>
      <span class="small">Use the Multicam page to detect who speaks when. Transcription works fully offline on CPU; a GPU only makes it faster.</span>
    </div></div>
  {/if}
</div>

<style>
  .info { margin-top: 12px; gap: 6px; }
  .field { display: flex; flex-direction: column; gap: 5px; font-size: 12px; color: var(--text-2); }
  .pad { padding: 14px 16px; margin: 0; border-bottom: 1px solid var(--border); }
  .segs { max-height: calc(100vh - 360px); overflow: auto; }
  .seg-row { display: flex; gap: 16px; padding: 9px 16px; border-bottom: 1px solid var(--border); align-items: baseline; }
  .seg-row:hover { background: rgba(255, 255, 255, 0.015); }
  .ts { color: var(--muted); min-width: 54px; }
</style>
