<script lang="ts">
  import { app, errText } from "../lib/store.svelte";
  import { call } from "../lib/api";
  import { bytes, title } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import Meter from "../lib/components/Meter.svelte";
  import Sparkline from "../lib/components/Sparkline.svelte";
  import type { Profile, SystemInfo } from "../lib/types";

  const sys = $derived(app.system!);
  const hw = $derived(sys.hardware);
  const p = $derived(sys.params);
  const res = $derived(app.resources);
  const gpu = $derived(hw.gpus.find((g) => !g.integrated) ?? hw.gpus[0]);
  let detecting = $state(false);

  const meta: Record<Profile, { icon: string; blurb: string }> = {
    eco: { icon: "leaf", blurb: "Weak laptops, battery, CPU-only. Lowest memory, stability first." },
    balanced: { icon: "scale", blurb: "Default. GPU only when it helps, bounded memory, editor stays smooth." },
    performance: { icon: "zap", blurb: "Stronger machines. More concurrency, larger buffers, GPU preferred." },
  };

  async function redetect() {
    detecting = true;
    try {
      app.system = await call<SystemInfo>("detect_hardware");
      app.notify("Hardware detected", "ok");
    } catch (e) {
      app.notify(errText(e), "err");
    } finally {
      detecting = false;
    }
  }

  async function setProfile(profile: Profile | null) {
    const settings = { ...sys.settings, profile };
    app.system = await call<SystemInfo>("update_settings", { settings });
    app.notify(profile ? `${title(profile)} profile active` : "Using the recommended profile", "ok");
  }

  function backendState(b: (typeof hw.backends)[number]) {
    if (b.available_on_system && b.compiled_in) return { cls: "ok", text: "Ready" };
    if (b.available_on_system) return { cls: "warn", text: "Not in this build" };
    return { cls: "", text: "Unavailable" };
  }
</script>

<div class="page">
  <div class="page-head">
    <div class="grow">
      <h1>Overview</h1>
      <p class="sub">Detected hardware and how ClipFlow will use it.</p>
    </div>
    <button class="btn" onclick={redetect} disabled={detecting}>
      <Icon name="refresh" size={15} /> {detecting ? "Detecting…" : "Re-detect hardware"}
    </button>
  </div>

  {#if hw.warnings.length}
    <div class="callout warn"><Icon name="alert" /> <div>{#each hw.warnings as w}<div>{w}</div>{/each}</div></div>
  {/if}

  <!-- Hardware -->
  <div class="grid g4">
    <div class="card hw">
      <div class="hw-head"><span class="ico"><Icon name="cpu" /></span><span class="section-title">Processor</span></div>
      <div class="big">{hw.cpu.model.replace(/\(R\)|\(TM\)|CPU|@.*$/g, "").replace(/\s+/g, " ").trim()}</div>
      <div class="muted small">{hw.cpu.physical_cores ?? "?"} cores · {hw.cpu.logical_threads} threads · {hw.cpu.arch}</div>
      <div class="chips">{#each hw.cpu.features as f}<span class="badge">{f.toUpperCase()}</span>{/each}</div>
    </div>
    <div class="card hw">
      <div class="hw-head"><span class="ico"><Icon name="memory" /></span><span class="section-title">Memory</span></div>
      <div class="big num">{bytes(hw.memory.total_bytes, 0)}</div>
      <div class="muted small">{bytes(res?.system_available_bytes ?? hw.memory.available_bytes)} available now</div>
      {#if hw.storage[0]}<div class="muted small">Disk {hw.storage[0].mount}: {bytes(hw.storage[0].available_bytes, 0)} free</div>{/if}
    </div>
    <div class="card hw">
      <div class="hw-head"><span class="ico"><Icon name="gpu" /></span><span class="section-title">Graphics</span></div>
      {#if gpu}
        <div class="big">{gpu.name.replace("NVIDIA ", "")}</div>
        <div class="muted small">
          {gpu.vram_total_bytes ? `${bytes(gpu.vram_total_bytes, 0)} VRAM` : "VRAM unknown"}{gpu.vram_free_bytes ? ` · ${bytes(gpu.vram_free_bytes)} free` : ""}
        </div>
        {#if hw.gpus.length > 1}<div class="muted small">+ {hw.gpus.filter((g) => g !== gpu).map((g) => g.name).join(", ")}</div>{/if}
      {:else}
        <div class="big">No GPU</div>
        <div class="muted small">CPU inference — fully supported.</div>
      {/if}
    </div>
    <div class="card hw">
      <div class="hw-head"><span class="ico"><Icon name="zap" /></span><span class="section-title">Inference backends</span></div>
      <div class="backends">
        {#each hw.backends as b}
          {@const s = backendState(b)}
          <div class="be" title={b.note}>
            <span>{b.backend.toUpperCase()}</span>
            <span class="badge {s.cls}">{s.text}</span>
          </div>
        {/each}
      </div>
    </div>
  </div>

  <!-- Profiles -->
  <div class="card">
    <div class="card-head">
      <h2>Performance profile</h2>
      <label class="switch small">
        <input type="checkbox" checked={sys.settings.profile === null} onchange={(e) => setProfile(e.currentTarget.checked ? null : p.profile)} />
        <span class="track"></span>
        Automatic (recommended: {title(sys.recommended)})
      </label>
    </div>
    <div class="grid g3">
      {#each sys.all_profiles as prof}
        {@const on = prof.profile === p.profile}
        <button class="prof" class:on onclick={() => setProfile(prof.profile)}>
          <div class="row">
            <span class="pico"><Icon name={meta[prof.profile].icon} size={18} /></span>
            <h3 class="grow">{title(prof.profile)}</h3>
            {#if prof.profile === sys.recommended}<span class="badge accent">Recommended</span>{/if}
            {#if on}<span class="badge ok"><Icon name="check" size={12} />Active</span>{/if}
          </div>
          <p class="muted small blurb">{meta[prof.profile].blurb}</p>
          <dl>
            <dt>CPU threads</dt><dd>{prof.cpu_thread_budget}</dd>
            <dt>Inference</dt><dd>{prof.gpu_backend ? prof.gpu_backend.toUpperCase() : "CPU"}</dd>
            <dt>Whisper model</dt><dd>{prof.whisper_model}</dd>
            <dt>Parallel tasks</dt><dd>{prof.max_concurrent_tasks}</dd>
            <dt>Memory budget</dt><dd>{bytes(prof.memory_budget_bytes, 0)}</dd>
            <dt>Cache</dt><dd>{bytes(prof.cache_budget_bytes, 0)}</dd>
            <dt>Proxy</dt><dd>{prof.proxy_height}p</dd>
            <dt>Live multicam</dt><dd>{prof.live_multicam_preview ? `${prof.max_preview_streams} streams` : "Off"}</dd>
          </dl>
        </button>
      {/each}
    </div>
    <div class="why">
      <span class="section-title">Why these values</span>
      <ul>{#each p.reasons as r}<li>{r}</li>{/each}</ul>
    </div>
  </div>

  <!-- Live resources -->
  <div class="grid g2">
    <div class="card">
      <div class="card-head"><h2>ClipFlow resource use</h2><span class="badge">live</span></div>
      {#if res}
        <div class="col" style="gap:14px">
          <Meter label="Memory (ClipFlow)" value={res.process_rss_bytes} max={p.memory_budget_bytes} text="{bytes(res.process_rss_bytes)} / {bytes(p.memory_budget_bytes, 0)}" sub="Soft budget from the profile — new tasks wait when exceeded." />
          <Meter label="System memory in use" value={res.system_total_bytes - res.system_available_bytes} max={res.system_total_bytes} text="{bytes(res.system_available_bytes)} free" warnAt={0.8} />
          <div>
            <div class="row"><span class="small" style="color:var(--text-2)">CPU (ClipFlow)</span><span class="spacer"></span><span class="mono small">{res.process_cpu_percent.toFixed(0)}% <span class="muted">of one core</span></span></div>
            <Sparkline values={app.cpuHistory} max={hw.cpu.logical_threads * 100} />
          </div>
        </div>
      {:else}
        <p class="muted">Waiting for first sample…</p>
      {/if}
    </div>
    <div class="card">
      <div class="card-head"><h2>Background work</h2></div>
      <div class="col">
        <div class="kv"><span>Active tasks</span><b class="num">{app.activeTasks.length} <span class="muted">/ {p.max_concurrent_tasks} at once</span></b></div>
        <div class="kv"><span>FFmpeg</span>{#if sys.ffmpeg}<span class="badge ok">{sys.ffmpeg.split(" ").slice(0, 3).join(" ")}</span>{:else}<span class="badge err">Not found</span>{/if}</div>
        <div class="kv"><span>Transcription engine</span>{#if sys.whisper_available}<span class="badge ok">whisper.cpp</span>{:else}<span class="badge warn">Not in this build</span>{/if}</div>
        <div class="kv"><span>Model unload after idle</span><b class="num">{p.model_idle_unload_s} s</b></div>
        <div class="kv"><span>Chunk / overlap</span><b class="num">{p.transcription_chunk_s} s / {p.transcription_overlap_s} s</b></div>
        <div class="kv"><span>Cache</span><b class="num">{bytes(sys.cache_size_bytes)} <span class="muted">/ {bytes(p.cache_budget_bytes, 0)}</span></b></div>
        {#if app.activeTasks.length}
          <button class="btn sm" style="align-self:flex-start" onclick={() => (app.page = "tasks")}>Open task queue</button>
        {/if}
      </div>
    </div>
  </div>
</div>

<style>
  .hw { display: flex; flex-direction: column; gap: 6px; }
  .hw-head { display: flex; align-items: center; gap: 8px; margin-bottom: 4px; }
  .ico { width: 28px; height: 28px; border-radius: 8px; display: grid; place-items: center; background: var(--accent-soft); color: #a896ff; }
  .big { font-size: 15px; font-weight: 600; line-height: 1.3; }
  .chips { display: flex; flex-wrap: wrap; gap: 4px; margin-top: 4px; }
  .chips .badge { height: 19px; font-size: 10.5px; font-family: var(--mono); }
  .backends { display: flex; flex-direction: column; gap: 6px; }
  .be { display: flex; justify-content: space-between; align-items: center; font-family: var(--mono); font-size: 12px; }
  .prof { text-align: left; display: flex; flex-direction: column; gap: 10px; padding: 14px; border-radius: var(--radius); background: var(--panel-2); border: 1px solid var(--border); cursor: pointer; color: var(--text); transition: border-color 0.15s, background 0.15s; }
  .prof:hover { border-color: var(--border-2); }
  .prof.on { border-color: var(--accent); background: linear-gradient(180deg, rgba(124, 92, 255, 0.1), var(--panel-2) 70%); }
  .pico { width: 30px; height: 30px; display: grid; place-items: center; border-radius: 8px; background: var(--panel-3); color: var(--accent-2); }
  .prof.on .pico { background: var(--accent); color: #fff; }
  .blurb { min-height: 36px; }
  dl { display: grid; grid-template-columns: 1fr auto; gap: 5px 10px; margin: 0; font-size: 12px; }
  dt { color: var(--muted); }
  dd { margin: 0; font-family: var(--mono); text-align: right; }
  .why { margin-top: 14px; padding-top: 12px; border-top: 1px solid var(--border); }
  .why ul { margin: 6px 0 0; padding-left: 18px; color: var(--text-2); font-size: 12.5px; }
  .kv { display: flex; justify-content: space-between; align-items: center; gap: 10px; font-size: 12.5px; color: var(--text-2); }
  .kv b { color: var(--text); font-weight: 500; }
</style>
