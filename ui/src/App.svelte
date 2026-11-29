<script lang="ts">
  import { onMount } from "svelte";
  import { app } from "./lib/store.svelte";
  import { isTauri } from "./lib/api";
  import { bytes, title } from "./lib/format";
  import Icon from "./lib/Icon.svelte";
  import Overview from "./pages/Overview.svelte";
  import Silence from "./pages/Silence.svelte";
  import Transcribe from "./pages/Transcribe.svelte";
  import Multicam from "./pages/Multicam.svelte";
  import Captions from "./pages/Captions.svelte";
  import Tasks from "./pages/Tasks.svelte";
  import Models from "./pages/Models.svelte";
  import Benchmark from "./pages/Benchmark.svelte";
  import Settings from "./pages/Settings.svelte";

  const nav = [
    { id: "overview", label: "Overview", icon: "gauge" },
    { id: "silence", label: "Silence cuts", icon: "scissors" },
    { id: "transcribe", label: "Transcription", icon: "text" },
    { id: "captions", label: "Captions", icon: "cc" },
    { id: "multicam", label: "Multicam", icon: "camera" },
    { sep: "System" },
    { id: "tasks", label: "Tasks", icon: "list" },
    { id: "models", label: "Models", icon: "box" },
    { id: "benchmark", label: "Benchmark", icon: "activity" },
    { id: "settings", label: "Settings", icon: "settings" },
  ] as const;

  let error = $state<string | null>(null);
  onMount(() => {
    app.init().catch((e) => (error = String(e)));
  });

  const active = $derived(app.activeTasks.length);
  const res = $derived(app.resources);
  const p = $derived(app.system?.params);
  const pressureClass = $derived(res?.pressure === "critical" ? "err" : res?.pressure === "elevated" ? "warn" : "ok");
</script>

<div class="shell">
  <aside>
    <div class="brand">
      <img src="/favicon.png" alt="" width="28" height="28" />
      <div>
        <div class="name">ClipFlow</div>
        <div class="ver">offline editing assistant</div>
      </div>
    </div>

    <nav>
      {#each nav as item}
        {#if "sep" in item}
          <div class="sep">{item.sep}</div>
        {:else}
          <button class="nav" class:on={app.page === item.id} onclick={() => (app.page = item.id)}>
            <Icon name={item.icon} size={16} />
            <span class="grow">{item.label}</span>
            {#if item.id === "tasks" && active > 0}<span class="count">{active}</span>{/if}
          </button>
        {/if}
      {/each}
    </nav>

    <div class="foot">
      {#if p}
        <button class="profile" onclick={() => (app.page = "overview")} title="Performance profile">
          <span class="section-title">Profile</span>
          <span class="pname"><Icon name={p.profile === "eco" ? "leaf" : p.profile === "balanced" ? "scale" : "zap"} size={14} /> {title(p.profile)}</span>
          <span class="muted small">{p.gpu_backend ? p.gpu_backend.toUpperCase() : "CPU"} · {p.cpu_thread_budget} threads</span>
        </button>
      {/if}
      {#if res}
        <div class="live">
          <span class="badge {pressureClass}"><span class="dot"></span>{res.pressure === "normal" ? "Memory OK" : title(res.pressure)}</span>
          <span class="mono muted small" title="ClipFlow memory use">{bytes(res.process_rss_bytes, 0)}</span>
        </div>
      {/if}
    </div>
  </aside>

  <main>
    {#if !isTauri}
      <div class="demo"><Icon name="info" size={14} /> Browser preview — demo data simulating the reference laptop (i5-10300H · GTX 1650 Ti · 32 GB). Run the desktop app for real processing.</div>
    {/if}
    {#if error}
      <div class="page"><div class="callout warn"><Icon name="alert" /> Could not start: {error}</div></div>
    {:else if !app.system}
      <div class="empty" style="height:100%"><div class="ico"><Icon name="refresh" /></div>Detecting hardware…</div>
    {:else if app.page === "overview"}<Overview />
    {:else if app.page === "silence"}<Silence />
    {:else if app.page === "transcribe"}<Transcribe />
    {:else if app.page === "captions"}<Captions />
    {:else if app.page === "multicam"}<Multicam />
    {:else if app.page === "tasks"}<Tasks />
    {:else if app.page === "models"}<Models />
    {:else if app.page === "benchmark"}<Benchmark />
    {:else if app.page === "settings"}<Settings />
    {/if}
  </main>

  {#if app.toast}
    <div class="toast {app.toast.kind}">
      <Icon name={app.toast.kind === "err" ? "alert" : app.toast.kind === "ok" ? "check" : "info"} size={15} />
      {app.toast.text}
    </div>
  {/if}
</div>

<style>
  .shell { display: grid; grid-template-columns: 228px 1fr; height: 100vh; }
  aside { background: var(--bg-2); border-right: 1px solid var(--border); display: flex; flex-direction: column; padding: 16px 12px; gap: 18px; min-height: 0; }
  .brand { display: flex; gap: 10px; align-items: center; padding: 2px 6px; }
  .brand img { border-radius: 8px; }
  .name { font-weight: 650; font-size: 15px; letter-spacing: -0.01em; }
  .ver { font-size: 11px; color: var(--muted); }
  nav { display: flex; flex-direction: column; gap: 2px; flex: 1; overflow: auto; }
  .sep { font-size: 10.5px; text-transform: uppercase; letter-spacing: 0.09em; color: var(--muted); padding: 14px 10px 6px; font-weight: 600; }
  .nav { display: flex; align-items: center; gap: 10px; height: 34px; padding: 0 10px; border: 0; background: transparent; color: var(--text-2); border-radius: var(--radius-sm); cursor: pointer; text-align: left; }
  .nav:hover { background: var(--panel); color: var(--text); }
  .nav.on { background: var(--accent-soft); color: #fff; }
  .nav.on :global(svg) { color: #a896ff; }
  .count { background: var(--accent); color: #fff; font-size: 11px; border-radius: 99px; min-width: 19px; height: 19px; display: grid; place-items: center; padding: 0 5px; }
  .foot { display: flex; flex-direction: column; gap: 10px; }
  .profile { display: flex; flex-direction: column; gap: 2px; text-align: left; padding: 10px 12px; background: var(--panel); border: 1px solid var(--border); border-radius: var(--radius); cursor: pointer; color: var(--text); }
  .profile:hover { border-color: var(--border-2); }
  .pname { display: flex; align-items: center; gap: 6px; font-weight: 600; }
  .live { display: flex; align-items: center; justify-content: space-between; padding: 0 4px; }
  main { overflow: auto; min-width: 0; position: relative; }
  .demo { display: flex; gap: 8px; align-items: center; font-size: 12px; color: #c9bdff; background: var(--accent-soft); border-bottom: 1px solid rgba(124, 92, 255, 0.25); padding: 7px 28px; }
  .toast { position: fixed; right: 20px; bottom: 20px; display: flex; gap: 9px; align-items: center; max-width: 460px; padding: 11px 14px; border-radius: var(--radius); background: var(--panel-3); border: 1px solid var(--border-2); box-shadow: var(--shadow); z-index: 50; }
  .toast.ok :global(svg) { color: var(--ok); }
  .toast.err { border-color: rgba(248, 113, 113, 0.4); }
  .toast.err :global(svg) { color: var(--err); }
</style>
