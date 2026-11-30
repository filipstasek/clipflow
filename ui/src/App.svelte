<script lang="ts">
  import { onMount } from "svelte";
  import { app } from "./lib/store.svelte";
  import { editorName, isTauri } from "./lib/api";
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
        <div class="ver">Cuts, captions, multicam</div>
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
          <span class="pname">{title(p.profile)}</span>
          <span class="muted small">{p.gpu_backend ? p.gpu_backend.toUpperCase() : "CPU"} · {p.cpu_thread_budget} threads</span>
        </button>
      {/if}
      {#if app.update}
        <button class="upd" onclick={() => (app.page = "settings")}>Version {app.update.version} available</button>
      {/if}
      <div class="link" title={app.editor ? `Connected to ${app.editor.project ?? editorName(app.editor)}` : "Resolve: Workspace › Scripts › ClipFlow · Premiere: install the extension in Settings"}>
        <span class="ldot" class:on={!!app.editor}></span>
        <span class="grow">{app.editor ? `${editorName(app.editor)} · ${app.editor.timeline ?? "no timeline"}` : "No editor connected"}</span>
      </div>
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
  .shell { display: grid; grid-template-columns: 240px 1fr; height: 100vh; }
  aside { background: var(--bg-2); border-right: 1px solid var(--border); display: flex; flex-direction: column; padding: 16px 12px; gap: 24px; min-height: 0; }
  .brand { display: flex; gap: 10px; align-items: center; padding: 0 8px; }
  .brand img { border-radius: 6px; }
  .name { font-weight: 500; font-size: 16px; }
  .ver { font-size: 12px; color: var(--muted); }
  nav { display: flex; flex-direction: column; gap: 2px; flex: 1; overflow: auto; }
  .sep { font-size: 12px; color: var(--muted); padding: 24px 10px 8px; }
  .nav { display: flex; align-items: center; gap: 10px; height: 36px; padding: 0 10px; border: 0; background: transparent; color: var(--text-2); border-radius: var(--radius-sm); cursor: pointer; text-align: left; transition: background-color 140ms var(--ease), color 140ms var(--ease); }
  .nav :global(svg) { color: var(--muted); }
  .nav:hover { background: var(--panel); color: var(--text); }
  .nav.on { background: var(--panel-3); color: var(--text); box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.06); }
  .nav.on :global(svg) { color: var(--text); }
  .count { font-family: var(--mono); font-size: 12px; color: var(--accent); }
  .foot { display: flex; flex-direction: column; gap: 8px; }
  .profile { display: flex; flex-direction: column; gap: 2px; text-align: left; padding: 12px; background: var(--panel); border: 1px solid var(--border); border-radius: var(--radius); cursor: pointer; color: var(--text); }
  .profile:hover { border-color: var(--border-2); }
  .pname { font-weight: 500; }
  .upd { text-align: left; padding: 8px 12px; border-radius: var(--radius-sm); border: 1px solid rgba(232, 163, 61, 0.4); background: var(--accent-soft); color: var(--accent); cursor: pointer; font-size: 12px; }
  .link { display: flex; align-items: center; gap: 8px; padding: 0 4px; font-size: 12px; color: var(--text-2); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .ldot { width: 7px; height: 7px; border-radius: 50%; background: #4a4a4f; flex: none; }
  .ldot.on { background: var(--ok); }
  .live { display: flex; align-items: center; justify-content: space-between; padding: 0 4px; }
  main { overflow: auto; min-width: 0; position: relative; }
  .demo { display: flex; gap: 8px; align-items: center; font-size: 12px; color: var(--text-2); background: var(--bg-2); border-bottom: 1px solid var(--border); padding: 8px 32px; }
  .toast { position: fixed; right: 20px; bottom: 20px; display: flex; gap: 8px; align-items: center; max-width: 460px; padding: 12px 16px; border-radius: var(--radius); background: var(--panel-3); border: 1px solid var(--border-2); box-shadow: var(--shadow); z-index: 50; }
  .toast { animation: rise 300ms var(--ease); }
  @keyframes rise { from { opacity: 0; transform: translateY(8px); } }
  .toast.ok :global(svg) { color: var(--ok); }
  .toast.err { border-color: rgba(248, 113, 113, 0.4); }
  .toast.err :global(svg) { color: var(--err); }
</style>
