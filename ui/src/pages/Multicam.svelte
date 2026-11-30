<script lang="ts">
  import { app, errText } from "../lib/store.svelte";
  import { call, editorName, exportOutput, pickTimeline, SENT_TO_RESOLVE, TARGETS } from "../lib/api";
  import { multicam as s, type MicRow } from "../lib/session.svelte";
  import { clock, duration, fileName, title } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import FilePick from "../lib/components/FilePick.svelte";
  import Slider from "../lib/components/Slider.svelte";
  import ProgressRow from "../lib/components/ProgressRow.svelte";
  import type { BridgeStatus, Camera, ExportTarget, MulticamPlan, MulticamSuggestion, Shot, SpeakerTurn } from "../lib/types";
  import { onMount } from "svelte";

  // Camera series: distinct but calm hues; the wide shot usually sits first and reads neutral.
  const COLORS = ["#8e8e93", "#e8a33d", "#4fb3a9", "#7a9cc6", "#d47a8a", "#9bb37a"];
  const p = $derived(app.system!.params);
  const task = $derived(app.task(s.taskId));
  const busy = $derived(task?.state === "running" || task?.state === "queued");
  const speakers = $derived(s.mics.map((m) => m.speaker).filter(Boolean));
  const camColor = (id: string) => COLORS[Math.max(0, s.cameras.findIndex((c) => c.id === id)) % COLORS.length];
  // A speaker gets the colour of their close-up camera, so both lanes read together.
  const spkColor = (name: string) => {
    if (name === "unknown") return "#475066";
    const cam = s.cameras.find((c) => c.role.type === "closeup" && c.role.speakers.includes(name));
    return cam ? camColor(cam.id) : COLORS[(speakers.indexOf(name) + 3) % COLORS.length];
  };

  let viewStart = $state(0);
  let viewLen = $state(120);
  let selected = $state<Shot | null>(null);
  let syncing = $state<string | null>(null);
  let timer: ReturnType<typeof setTimeout> | undefined;

  if (s.cameras.length === 0) {
    s.cameras = [
      { id: "cam1", name: "Wide", media_path: "", role: { type: "wide" }, sync_offset_s: 0 },
      { id: "cam2", name: "Close-up A", media_path: "", role: { type: "closeup", speakers: ["Anna"] }, sync_offset_s: 0 },
      { id: "cam3", name: "Close-up B", media_path: "", role: { type: "closeup", speakers: ["Boris"] }, sync_offset_s: 0 },
    ];
  }

  let bridge = $state<BridgeStatus | null>(null);
  onMount(async () => {
    bridge = await call<BridgeStatus>("bridge_status");
  });

  /** From a timeline XML file, or live from the editor when `path` is null. */
  async function loadTimeline(path: string | null, live = false) {
    if (!path && !live) return;
    try {
      const sug = live
        ? await call<MulticamSuggestion>("live_timeline")
        : await call<MulticamSuggestion>("import_editor_timeline", { path });
      s.live = live;
      s.cameras = sug.cameras;
      s.mics = sug.mics.map((m) => ({ speaker: m.speaker, path: m.path, channel: m.channel, offset_s: m.offset_s }));
      s.source = sug.timeline.name;
      s.duration = sug.timeline.duration_s;
      s.turns = null;
      s.plan = null;
      s.overrides = [];
      app.notify(`Loaded “${sug.timeline.name}”: ${sug.cameras.length} cameras, ${sug.mics.length} microphones`, "ok");
      for (const w of sug.warnings) app.notify(w, "info");
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  function addCamera() {
    const n = s.cameras.length + 1;
    s.cameras.push({ id: `cam${Date.now()}`, name: `Camera ${n}`, media_path: "", role: { type: "closeup", speakers: [] }, sync_offset_s: 0 });
  }

  function setRole(c: Camera, v: string) {
    c.role = v === "wide" ? { type: "wide" } : { type: "closeup", speakers: [v] };
    replan();
  }

  async function analyzeSpeakers() {
    const mics = s.mics.filter((m) => m.path && m.speaker);
    if (!mics.length) return app.notify("Add at least one microphone file", "err");
    try {
      s.taskId = await call<number>("start_mic_diarization", {
        mics: mics.map((m) => ({ speaker: m.speaker, audio: micRef(m) })),
      });
      const t = await app.wait(s.taskId);
      s.turns = t.result.turns as SpeakerTurn[];
      s.duration = t.result.duration_s;
      viewStart = 0;
      await replanNow();
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  async function autoSync(c: Camera) {
    const ref = s.masterAudio ? masterRef() : micRef(s.mics.find((m) => m.path));
    if (!ref || !c.media_path) return app.notify("Needs a camera file and a reference (master audio or a microphone)", "err");
    syncing = c.id;
    try {
      // The backend returns the offset on the timeline clock.
      const id = await call<number>("start_sync_analysis", { reference: ref, other: { path: c.media_path } });
      const t = await app.wait(id);
      c.sync_offset_s = Math.round(t.result.offset_s * 1000) / 1000;
      app.notify(`${c.name}: offset ${c.sync_offset_s.toFixed(2)} s (confidence ${(t.result.confidence * 100).toFixed(0)}%)`, t.result.confidence > 0.5 ? "ok" : "info");
      replan();
    } catch (e) {
      app.notify(errText(e), "err");
    } finally {
      syncing = null;
    }
  }

  // Audio sources as the backend expects them: file + position on the timeline.
  function micRef(m: MicRow | undefined) {
    return m?.path ? { path: m.path, channel: m.channel ?? null, offset_s: m.offset_s ?? 0 } : null;
  }
  function masterRef() {
    if (!s.masterAudio) return null;
    return { path: s.masterAudio, offset_s: s.mics.find((m) => m.path === s.masterAudio)?.offset_s ?? 0 };
  }

  async function replanNow() {
    if (!s.turns || !s.cameras.length) return;
    try {
      s.plan = await call<MulticamPlan>("decide_multicam", {
        turns: $state.snapshot(s.turns),
        cameras: $state.snapshot(s.cameras),
        rules: $state.snapshot(s.rules),
        overrides: $state.snapshot(s.overrides),
        durationS: s.duration,
      });
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  function replan() {
    clearTimeout(timer);
    timer = setTimeout(replanNow, 100);
  }

  function override(shot: Shot, cameraId: string) {
    s.overrides = [...s.overrides.filter((o) => !(o.start_s === shot.start_s && o.end_s === shot.end_s)), { start_s: shot.start_s, end_s: shot.end_s, camera_id: cameraId }];
    selected = null;
    replanNow();
  }

  /** Live link: the editor gets a new timeline with the chosen camera per shot. */
  async function buildInEditor() {
    if (!s.plan) return;
    try {
      const r = await call<{ timeline: string; pieces: number }>("live_build_multicam", { shots: $state.snapshot(s.plan.shots), name: null });
      app.notify(`Created “${r.timeline}” in ${editorName(app.editor)} (${r.pieces} clips)`, "ok");
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  async function exportTo(target: ExportTarget, toResolve = false) {
    if (!s.plan) return;
    if (s.cameras.some((c) => !c.media_path)) return app.notify("Every camera needs a media file before export", "err");
    const t = TARGETS[target];
    const out = await exportOutput({ toResolve, name: `${s.source ?? "multicam"} ClipFlow`, ext: t.ext, label: t.label });
    if (!out) return;
    try {
      await call("export_multicam", {
        req: { cameras: $state.snapshot(s.cameras), shots: $state.snapshot(s.plan.shots), master_audio: masterRef(), target, output: out },
      });
      app.notify(toResolve ? SENT_TO_RESOLVE : `Exported ${fileName(out)}`, "ok");
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  const vEnd = $derived(Math.min(s.duration, viewStart + (viewLen || s.duration)));
  const vLen = $derived(Math.max(1e-6, vEnd - viewStart));
  const inView = <T extends { start_s: number; end_s: number }>(xs: T[]) => xs.filter((x) => x.end_s > viewStart && x.start_s < vEnd);
  const pos = (a: number, b: number) => {
    const l = ((Math.max(a, viewStart) - viewStart) / vLen) * 100;
    const w = ((Math.min(b, vEnd) - Math.max(a, viewStart)) / vLen) * 100;
    return `left:${l}%;width:${Math.max(0.15, w)}%`;
  };
  const ticks = $derived.by(() => {
    const step = vLen > 1200 ? 300 : vLen > 300 ? 60 : vLen > 60 ? 15 : 5;
    const out: number[] = [];
    for (let t = Math.ceil(viewStart / step) * step; t <= vEnd; t += step) out.push(t);
    return out;
  });
</script>

<div class="page">
  <div class="page-head">
    <div class="grow">
      <h1>Multicam</h1>
      <p class="sub">Camera decisions from speaker activity — no video is decoded or rendered. The result is an edit list for your editor.</p>
    </div>
    {#if !p.live_multicam_preview}<span class="badge" title="Set by the Eco profile">Live preview off ({title(p.profile)})</span>{/if}
  </div>

  <div class="card editor">
    <div class="eico"><Icon name="link" size={18} /></div>
    <div class="grow">
      <h2>{s.source ? `From your editor: ${s.source}` : "Start from your editor timeline"}</h2>
      <p class="muted small">
        Sync the cameras and microphones in Resolve or Premiere as usual. ClipFlow reads which file is on which track and the sync offsets — nothing to pick by hand.
        {#if bridge?.latest}<br />Latest from Resolve: <b style="color:var(--text)">{fileName(bridge.latest)}</b>{bridge.latest_age_s != null ? ` · ${bridge.latest_age_s < 3600 ? Math.round(bridge.latest_age_s / 60) + " min ago" : "earlier"}` : ""}{/if}
      </p>
    </div>
    {#if app.editor}
      <button class="btn primary" onclick={() => loadTimeline(null, true)}><Icon name="link" size={15} /> Use “{app.editor.timeline ?? "timeline"}”</button>
    {:else}
      <button class="btn primary" disabled={!bridge?.latest} title={bridge?.latest ? "" : "In Resolve: Workspace › Scripts › ClipFlow"} onclick={() => loadTimeline(bridge!.latest)}><Icon name="download" size={15} /> Load from Resolve</button>
    {/if}
    <button class="btn" onclick={async () => loadTimeline(await pickTimeline())}><Icon name="file" size={15} /> Open timeline XML…</button>
  </div>

  <div class="grid g2" style="align-items:start">
    <div class="card">
      <div class="card-head"><h2>Cameras</h2><button class="btn sm" onclick={addCamera}><Icon name="plus" size={14} /> Add</button></div>
      <div class="col">
        {#each s.cameras as c, i (c.id)}
          <div class="cam">
            <span class="swatch" style="background:{COLORS[i % COLORS.length]}"></span>
            <input type="text" bind:value={c.name} style="width:96px" />
            <div class="grow"><FilePick compact path={c.media_path || null} label="Video file" onpick={(p) => (c.media_path = p)} /></div>
            <select value={c.role.type === "wide" ? "wide" : c.role.speakers[0] ?? ""} onchange={(e) => setRole(c, e.currentTarget.value)} style="width:118px">
              <option value="wide">Wide shot</option>
              {#each speakers as sp}<option value={sp}>Close-up · {sp}</option>{/each}
            </select>
            <input type="number" step="0.01" bind:value={c.sync_offset_s} onchange={replan} title="Sync offset (s)" style="width:64px" />
            <button class="btn sm icon" title="Auto-sync from audio" disabled={syncing === c.id} onclick={() => autoSync(c)}><Icon name="link" size={13} /></button>
            <button class="btn sm icon ghost" title="Remove" onclick={() => { s.cameras.splice(i, 1); replan(); }}><Icon name="trash" size={13} /></button>
          </div>
        {/each}
      </div>
    </div>

    <div class="card">
      <div class="card-head"><h2>Speaker microphones</h2><button class="btn sm" onclick={() => s.mics.push({ speaker: `Speaker ${s.mics.length + 1}`, path: null, channel: null })}><Icon name="plus" size={14} /> Add</button></div>
      <div class="col">
        {#each s.mics as m, i}
          <div class="cam">
            <span class="swatch" style="background:{spkColor(m.speaker)}"><Icon name="mic" size={11} /></span>
            <input type="text" bind:value={m.speaker} style="width:96px" />
            <div class="grow"><FilePick compact bind:path={m.path} label="Mic / recorder file" /></div>
            <input type="number" min="0" placeholder="ch" bind:value={m.channel} title="Channel (blank = mix)" style="width:60px" />
            {#if m.offset_s}<span class="badge" title="Position on the editor timeline">{m.offset_s > 0 ? "+" : ""}{m.offset_s.toFixed(2)} s</span>{/if}
            <button class="btn sm icon ghost" title="Remove" onclick={() => s.mics.splice(i, 1)}><Icon name="trash" size={13} /></button>
          </div>
        {/each}
        <label class="field" style="margin-top:6px">Master audio for the timeline (optional)
          <FilePick compact bind:path={s.masterAudio} label="Recorder mix — used under all cameras" />
        </label>
        <button class="btn primary" style="align-self:flex-start;margin-top:4px" disabled={busy} onclick={analyzeSpeakers}><Icon name="activity" size={15} /> Analyze speakers</button>
        <p class="muted small">One mic per person → pure DSP, no model. Bleed between mics and overlapping speech are detected.</p>
        {#if task}<ProgressRow {task} />{/if}
      </div>
    </div>
  </div>

  {#if s.plan && s.turns}
    <div class="card">
      <div class="card-head">
        <h2>Edit decisions</h2>
        <span class="mono small muted">{s.plan.shots.length} shots · {s.plan.switches} switches · avg {s.plan.average_shot_s.toFixed(1)} s</span>
        {#if s.overrides.length}<button class="btn sm ghost" onclick={() => { s.overrides = []; replanNow(); }}>Clear {s.overrides.length} overrides</button>{/if}
        <div class="seg">
          {#each [[60, "1 min"], [120, "2 min"], [600, "10 min"], [0, "All"]] as [len, lab]}
            <button class:on={viewLen === len} onclick={() => { viewLen = len as number; viewStart = Math.min(viewStart, Math.max(0, s.duration - (len as number))); }}>{lab}</button>
          {/each}
        </div>
      </div>

      {#each s.plan.warnings as w}<div class="callout warn" style="margin-bottom:10px"><Icon name="alert" /> {w}</div>{/each}

      <div class="tl">
        <div class="lane-label">Cameras</div>
        <div class="lane">
          {#each inView(s.plan.shots) as sh}
            <button class="shot" class:manual={sh.reason === "manual"} class:sel={selected === sh} style="{pos(sh.start_s, sh.end_s)};background:{camColor(sh.camera_id)}" title="{s.cameras.find((c) => c.id === sh.camera_id)?.name} · {clock(sh.start_s)}–{clock(sh.end_s)} · {sh.reason}" onclick={() => (selected = sh)}>
              <span>{s.cameras.find((c) => c.id === sh.camera_id)?.name}</span>
            </button>
          {/each}
        </div>
        <div class="lane-label">Speaker</div>
        <div class="lane thin">
          {#each inView(s.turns) as t}
            <div class="turn" class:ov={t.overlap_with.length > 0} style="{pos(t.start_s, t.end_s)};background:{spkColor(t.speaker)};opacity:{0.35 + t.confidence * 0.65}" title="{t.speaker} · {(t.confidence * 100).toFixed(0)}%{t.overlap_with.length ? ' · overlap' : ''}"></div>
          {/each}
        </div>
        <div></div>
        <div class="ruler">{#each ticks as t}<span style="left:{((t - viewStart) / vLen) * 100}%">{clock(t)}</span>{/each}</div>
      </div>
      {#if viewLen && s.duration > viewLen}
        <input type="range" min="0" max={Math.max(0, s.duration - viewLen)} step="1" bind:value={viewStart} style="margin-top:8px" />
      {/if}

      {#if selected}
        <div class="pick">
          <span class="small">Shot {clock(selected.start_s, true)} – {clock(selected.end_s, true)} ({duration(selected.end_s - selected.start_s)}) · switch to:</span>
          {#each s.cameras as c, i}
            <button class="btn sm" onclick={() => override(selected!, c.id)}><span class="swatch sm" style="background:{COLORS[i % COLORS.length]}"></span>{c.name}</button>
          {/each}
          <button class="btn sm ghost" onclick={() => (selected = null)}><Icon name="x" size={13} /></button>
        </div>
      {/if}

      <div class="bottom">
        <div class="screen">
          <span class="section-title">Screen time</span>
          {#each s.plan.screen_time as [id, secs]}
            <div class="st">
              <span class="name">{s.cameras.find((c) => c.id === id)?.name ?? id}</span>
              <div class="bar"><div style="width:{(secs / s.duration) * 100}%;background:{camColor(id)}"></div></div>
              <span class="mono small muted">{((secs / s.duration) * 100).toFixed(0)}%</span>
            </div>
          {/each}
        </div>
        <div class="row" style="align-self:flex-end">
          {#if s.live && app.editor}
            <button class="btn primary" onclick={buildInEditor}><Icon name="camera" size={15} /> Build edit in {editorName(app.editor)}</button>
          {:else}
            <button class="btn primary" onclick={() => exportTo("davinci_resolve", true)}><Icon name="send" size={15} /> Send to Resolve</button>
          {/if}
          <button class="btn" onclick={() => exportTo("premiere_pro")}><Icon name="download" size={15} /> Premiere Pro</button>
          <button class="btn" onclick={() => exportTo("davinci_resolve")}><Icon name="download" size={15} /> DaVinci Resolve</button>
        </div>
      </div>
    </div>
  {/if}

  <div class="card">
    <div class="card-head"><h2>Switching rules</h2></div>
    <div class="grid g4">
      <Slider label="Minimum shot" bind:value={s.rules.min_shot_s} min={0.5} max={8} step={0.1} unit=" s" onchange={replan} />
      <Slider label="Cooldown before cutting back" bind:value={s.rules.switch_cooldown_s} min={0} max={6} step={0.1} unit=" s" onchange={replan} />
      <Slider label="Ignore turns shorter than" bind:value={s.rules.min_turn_s} min={0} max={3} step={0.1} unit=" s" onchange={replan} />
      <Slider label="Cut lead-in" bind:value={s.rules.lead_in_s} min={0} max={1} step={0.05} unit=" s" onchange={replan} />
      <label class="field">When people talk over each other
        <select bind:value={s.rules.on_overlap} onchange={replan}><option value="wide">Cut to wide</option><option value="hold">Hold current</option></select>
      </label>
      <label class="field">When the speaker is uncertain
        <select bind:value={s.rules.on_unknown} onchange={replan}><option value="hold">Hold current</option><option value="wide">Cut to wide</option></select>
      </label>
      <Slider label="Min. speaker confidence" bind:value={s.rules.min_confidence} min={0} max={0.9} step={0.05} onchange={replan} />
      <Slider label="Wide insert after close-up of" bind:value={s.rules.max_closeup_s} min={8} max={90} step={1} unit=" s" onchange={replan} />
    </div>
  </div>
</div>

<style>
  .editor { display: flex; align-items: center; gap: 16px; }
  .eico { color: var(--muted); display: grid; place-items: center; flex: none; }
  .editor h2 { margin-bottom: 3px; }
  .cam { display: flex; align-items: center; gap: 8px; }
  .swatch { width: 20px; height: 20px; border-radius: 6px; flex: none; display: grid; place-items: center; color: #0d0f13; }
  .swatch.sm { width: 10px; height: 10px; border-radius: 3px; display: inline-block; }
  .tl { display: grid; grid-template-columns: 64px 1fr; gap: 6px 10px; align-items: center; }
  .lane-label { font-size: 12px; color: var(--muted); }
  .lane { position: relative; height: 40px; background: var(--bg-2); border-radius: 6px; overflow: hidden; border: 1px solid var(--border); }
  .lane.thin { height: 16px; }
  .shot { position: absolute; top: 0; bottom: 0; border: 0; border-right: 1px solid var(--bg); padding: 0 6px; cursor: pointer; color: #0b0d11; font-size: 11px; font-weight: 600; overflow: hidden; text-align: left; opacity: 0.92; }
  .shot span { white-space: nowrap; }
  .shot:hover, .shot.sel { opacity: 1; box-shadow: inset 0 0 0 2px #fff; }
  .shot.manual { background-image: repeating-linear-gradient(135deg, rgba(255, 255, 255, 0.25) 0 6px, transparent 6px 12px) !important; }
  .turn { position: absolute; top: 2px; bottom: 2px; border-radius: 2px; }
  .turn.ov { background-image: repeating-linear-gradient(90deg, rgba(0, 0, 0, 0.35) 0 3px, transparent 3px 6px) !important; }
  .ruler { position: relative; height: 16px; font-size: 10.5px; color: var(--muted); font-family: var(--mono); }
  .ruler span { position: absolute; transform: translateX(-50%); white-space: nowrap; }
  .pick { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; margin-top: 12px; padding: 8px 10px; background: var(--panel-2); border: 1px solid var(--border); border-radius: var(--radius-sm); }
  .bottom { display: flex; gap: 20px; margin-top: 16px; padding-top: 14px; border-top: 1px solid var(--border); }
  .screen { flex: 1; display: flex; flex-direction: column; gap: 6px; max-width: 520px; }
  .st { display: grid; grid-template-columns: 110px 1fr 40px; gap: 10px; align-items: center; font-size: 12px; }
  .st .name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-2); }
  .st .bar { height: 7px; background: var(--bg-2); border-radius: 99px; overflow: hidden; }
  .st .bar div { height: 100%; border-radius: 99px; }
</style>
