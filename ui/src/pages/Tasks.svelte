<script lang="ts">
  import { app } from "../lib/store.svelte";
  import { call } from "../lib/api";
  import { title } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import type { TaskInfo } from "../lib/types";

  const p = $derived(app.system!.params);
  const sorted = $derived([...app.tasks].sort((a, b) => order(a) - order(b) || b.id - a.id));
  function order(t: TaskInfo) {
    return { running: 0, queued: 1, failed: 2, completed: 3, cancelled: 4 }[t.state];
  }
  const icons: Record<string, string> = {
    silence_detection: "scissors", audio_analysis: "wave", transcription: "text", diarization: "mic", proxy_generation: "camera",
    multicam_analysis: "camera", sync_analysis: "link", model_download: "download", benchmark: "activity", export: "upload",
  };
  const stateBadge: Record<string, string> = { running: "accent", queued: "", completed: "ok", failed: "err", cancelled: "warn" };

  function elapsed(t: TaskInfo) {
    const ms = t.elapsed_ms ?? (t.started_at ? Date.now() - t.started_at * 1000 : 0);
    return ms < 1000 ? `${ms} ms` : ms < 60000 ? `${(ms / 1000).toFixed(1)} s` : `${Math.floor(ms / 60000)} min ${Math.round((ms % 60000) / 1000)} s`;
  }
</script>

<div class="page">
  <div class="page-head">
    <div class="grow">
      <h1>Tasks</h1>
      <p class="sub">Everything heavy runs here, outside the UI thread. Up to {p.max_concurrent_tasks} at once, one AI model at a time; fewer when memory gets tight.</p>
    </div>
    <button class="btn" onclick={() => call("clear_finished_tasks").then(() => (app.tasks = app.tasks.filter((t) => t.state === "running" || t.state === "queued")))}>Clear finished</button>
  </div>

  {#if sorted.length === 0}
    <div class="card"><div class="empty"><div class="ico"><Icon name="list" /></div>No tasks yet. Analysis, transcription, downloads and benchmarks appear here.</div></div>
  {:else}
    <div class="card flush">
      {#each sorted as t (t.id)}
        <div class="task">
          <span class="ti"><Icon name={icons[t.kind] ?? "file"} size={16} /></span>
          <div class="grow col" style="gap:5px">
            <div class="row">
              <b class="grow name">{t.title}</b>
              <span class="badge {stateBadge[t.state]}">{title(t.state)}</span>
            </div>
            {#if t.state === "running" || t.state === "queued"}
              <div class="progress"><div style="width:{t.progress * 100}%"></div></div>
            {/if}
            <div class="row small muted">
              <span>{t.error && t.state === "failed" ? "" : t.message}</span>
              {#if t.attempts > 1}<span>· attempt {t.attempts}/{t.max_retries + 1}</span>{/if}
              <span class="spacer"></span>
              {#if t.started_at}<span class="mono">{elapsed(t)}</span>{/if}
            </div>
            {#if t.error && t.state === "failed"}<div class="callout warn small"><Icon name="alert" size={14} />{t.error}</div>{/if}
          </div>
          {#if t.state === "running" || t.state === "queued"}
            <button class="btn sm danger" onclick={() => call("cancel_task", { id: t.id })}><Icon name="x" size={13} /> Cancel</button>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .task { display: flex; gap: 14px; align-items: flex-start; padding: 14px 16px; border-bottom: 1px solid var(--border); }
  .task:last-child { border-bottom: 0; }
  .ti { width: 32px; height: 32px; border-radius: 8px; background: var(--panel-3); display: grid; place-items: center; color: var(--accent-2); flex: none; }
  .name { font-weight: 550; }
</style>
