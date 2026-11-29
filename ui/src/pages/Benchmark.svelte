<script lang="ts">
  import { onMount } from "svelte";
  import { app, errText } from "../lib/store.svelte";
  import { call } from "../lib/api";
  import { bytes, title } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import FilePick from "../lib/components/FilePick.svelte";
  import ProgressRow from "../lib/components/ProgressRow.svelte";
  import type { BenchReport } from "../lib/types";

  let input = $state<string | null>(null);
  let syntheticMin = $state(30);
  let transcribeS = $state(60);
  let taskId = $state<number | null>(null);
  let reports = $state<BenchReport[]>([]);
  let current = $state<BenchReport | null>(null);
  let jank = $state<{ maxGap: number; slow: number; frames: number } | null>(null);
  const task = $derived(app.task(taskId));
  const busy = $derived(task?.state === "running" || task?.state === "queued");

  onMount(async () => {
    reports = await call<BenchReport[]>("list_benchmarks");
    current = reports[0] ?? null;
  });

  // Measures the UI itself while the benchmark runs: the longest gap between
  // animation frames and how many frames took > 50 ms.
  function watchFrames() {
    let last = performance.now();
    const j = { maxGap: 0, slow: 0, frames: 0 };
    let raf = 0;
    const loop = (t: number) => {
      const gap = t - last;
      last = t;
      j.frames++;
      j.maxGap = Math.max(j.maxGap, gap);
      if (gap > 50) j.slow++;
      jank = { ...j };
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    return () => cancelAnimationFrame(raf);
  }

  async function run() {
    jank = null;
    const stop = watchFrames();
    try {
      taskId = await call<number>("start_benchmark", { req: { input, synthetic_s: syntheticMin * 60, transcribe_s: transcribeS } });
      const t = await app.wait(taskId);
      if (t.result) {
        current = t.result as BenchReport;
        reports = [current, ...reports];
      }
    } catch (e) {
      app.notify(errText(e), "err");
    } finally {
      stop();
    }
  }

  const names: Record<string, string> = {
    hardware_detection: "Hardware detection",
    dsp_envelope_synthetic: "Audio analysis (streamed DSP)",
    silence_detection: "Silence detection",
    media_decode_analysis: "Decode + analyze your file",
    chunking_and_multicam: "Chunk plan + multicam decisions (1 h)",
    diarization_mic_activity: "Speaker activity (mics)",
    model_load: "Model load",
    transcription: "Transcription",
  };
</script>

<div class="page">
  <div class="page-head">
    <div class="grow">
      <h1>Benchmark</h1>
      <p class="sub">Measures this machine with the active profile. Every number is measured — nothing is estimated, and no speed is claimed without a run.</p>
    </div>
  </div>

  <div class="card">
    <div class="grid" style="grid-template-columns: minmax(0,1fr) 150px 150px auto; align-items:end">
      <label class="field">Your recording (optional — enables decode & transcription stages)<FilePick bind:path={input} label="Choose a test file" /></label>
      <label class="field">Synthetic audio<select bind:value={syntheticMin}><option value={10}>10 min</option><option value={30}>30 min</option><option value={60}>60 min</option><option value={180}>3 hours</option></select></label>
      <label class="field">Transcribe up to<select bind:value={transcribeS}><option value={30}>30 s</option><option value={60}>60 s</option><option value={300}>5 min</option></select></label>
      <button class="btn primary" style="height:42px" disabled={busy} onclick={run}><Icon name="flask" size={15} /> Run benchmark</button>
    </div>
    {#if task}<div style="margin-top:12px"><ProgressRow {task} /></div>{/if}
    {#if jank}
      <div class="row small muted" style="margin-top:10px">
        <Icon name="gauge" size={14} /> UI during run: longest frame gap <b class="mono" style="color:var(--text)">{jank.maxGap.toFixed(0)} ms</b> · {jank.slow} slow frames of {jank.frames}
      </div>
    {/if}
  </div>

  {#if current}
    <div class="card flush">
      <div class="card-head pad">
        <h2>Results</h2>
        <span class="badge accent">{title(current.params.profile)}</span>
        <span class="badge">{current.params.cpu_thread_budget} threads · {current.params.gpu_backend?.toUpperCase() ?? "CPU"}</span>
        <span class="muted small">{new Date(current.created_unix * 1000).toLocaleString()}</span>
      </div>
      <table>
        <thead><tr><th>Stage</th><th>Wall time</th><th>Speed</th><th>Peak RAM</th><th>RAM growth</th><th>CPU</th><th>Thread delay</th><th>GPU / VRAM</th></tr></thead>
        <tbody>
          {#each current.stages as st}
            <tr>
              <td><b>{names[st.name] ?? st.name}</b>{#if st.notes.length && !st.skipped}<div class="muted small notes">{st.notes.join(" · ")}</div>{/if}</td>
              {#if st.skipped}
                <td colspan="7" class="muted">Skipped — {st.skipped}</td>
              {:else}
                <td class="mono">{st.wall_ms < 1000 ? `${st.wall_ms.toFixed(0)} ms` : `${(st.wall_ms / 1000).toFixed(2)} s`}</td>
                <td class="mono">{#if st.speed_x != null}<span class="badge {st.speed_x >= 1 ? 'ok' : 'warn'}">{st.speed_x >= 100 ? st.speed_x.toFixed(0) : st.speed_x.toFixed(2)}×</span>{:else}—{/if}</td>
                <td class="mono">{st.peak_rss_mb.toFixed(0)} MB</td>
                <td class="mono">{st.rss_growth_mb.toFixed(1)} MB</td>
                <td class="mono">{st.mean_cpu_percent.toFixed(0)}%</td>
                <td class="mono">{st.max_heartbeat_delay_ms.toFixed(1)} ms</td>
                <td class="mono">{st.gpu_util_percent_max != null ? `${st.gpu_util_percent_max.toFixed(0)}% / ${st.vram_used_mb_max?.toFixed(0)} MB` : "—"}</td>
              {/if}
            </tr>
          {/each}
        </tbody>
      </table>
      <div class="foot muted small">
        Speed = seconds of audio processed per second of wall time (≥ 1× is faster than realtime). Thread delay = how late a 16 ms ticker woke up — a proxy for UI stutter.
        Hardware: {current.hardware.cpu.model} · {bytes(current.hardware.memory.total_bytes, 0)} RAM{current.hardware.gpus[0] ? ` · ${current.hardware.gpus[0].name}` : ""}.
      </div>
    </div>
  {:else if !busy}
    <div class="card"><div class="empty"><div class="ico"><Icon name="activity" /></div>No benchmark yet on this machine.<span class="small">Results are saved and can be compared across profiles. The CLI <code>clipflow-bench</code> runs the same stages.</span></div></div>
  {/if}

  {#if reports.length > 1}
    <div class="card">
      <div class="card-head"><h2>History</h2></div>
      <div class="col" style="gap:6px">
        {#each reports as r}
          <button class="hist" class:on={r === current} onclick={() => (current = r)}>
            <span class="mono small">{new Date(r.created_unix * 1000).toLocaleString()}</span>
            <span class="badge">{title(r.params.profile)}</span>
            <span class="muted small grow">{r.stages.find((s) => s.name === "transcription" && !s.skipped)?.speed_x?.toFixed(2) ?? "—"}× transcription</span>
          </button>
        {/each}
      </div>
    </div>
  {/if}
</div>

<style>
  .pad { padding: 14px 16px; margin: 0; border-bottom: 1px solid var(--border); }
  .notes { max-width: 460px; }
  .foot { padding: 12px 16px; border-top: 1px solid var(--border); }
  .hist { display: flex; gap: 12px; align-items: center; padding: 7px 10px; background: var(--panel-2); border: 1px solid var(--border); border-radius: var(--radius-sm); cursor: pointer; color: var(--text); text-align: left; }
  .hist.on { border-color: var(--accent); }
</style>
