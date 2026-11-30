<script lang="ts">
  import { app, errText } from "../lib/store.svelte";
  import { call, editorName, on, pickFolder } from "../lib/api";
  import { bytes, title } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import type { AppSettings, BridgeStatus, GpuPolicy, SystemInfo, UpdateInfo } from "../lib/types";
  import { onMount } from "svelte";

  let bridge = $state<BridgeStatus | null>(null);
  onMount(async () => (bridge = await call<BridgeStatus>("bridge_status")));

  let checking = $state(false);
  let installing = $state(false);
  let checked = $state(false);
  let progress = $state<{ downloaded: number; total: number | null } | null>(null);

  async function checkNow() {
    checking = true;
    try {
      app.update = await call<UpdateInfo | null>("check_update");
      checked = true;
    } catch (e) {
      app.notify(errText(e), "err");
    } finally {
      checking = false;
    }
  }

  async function installNow() {
    installing = true;
    const off = await on<{ downloaded: number; total: number | null }>("update-progress", (p) => (progress = p));
    try {
      await call("install_update"); // restarts the app on success
    } catch (e) {
      app.notify(errText(e), "err");
    } finally {
      installing = false;
      off();
    }
  }

  async function installScripts() {
    try {
      const dir = await call<string>("install_resolve_scripts");
      bridge = await call<BridgeStatus>("bridge_status");
      app.notify(`Installed into ${dir} — restart Resolve once`, "ok");
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  async function installPremiere() {
    try {
      const dir = await call<string>("install_premiere_extension");
      bridge = await call<BridgeStatus>("bridge_status");
      app.notify(`Installed into ${dir} — restart Premiere Pro once`, "ok");
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  const sys = $derived(app.system!);
  const p = $derived(sys.params);
  let draft = $state<AppSettings>(structuredClone($state.snapshot(app.system!.settings)));
  const dirty = $derived(JSON.stringify(draft) !== JSON.stringify(sys.settings));
  const o = $derived(draft.overrides);

  async function save() {
    try {
      app.system = await call<SystemInfo>("update_settings", { settings: $state.snapshot(draft) });
      draft = structuredClone($state.snapshot(app.system.settings));
      app.notify("Settings saved — profile parameters updated", "ok");
    } catch (e) {
      app.notify(errText(e), "err");
    }
  }

  function resetOverrides() {
    for (const k of Object.keys(draft.overrides)) (draft.overrides as any)[k] = null;
  }

  async function clearCache() {
    const freed = await call<number>("clear_cache");
    app.notify(`Freed ${bytes(freed)}`, "ok");
    app.refreshSystem();
  }

  async function unload() {
    const did = await call<boolean>("unload_model");
    app.notify(did ? "Model released from memory" : "No model was loaded", "info");
  }

  function num(v: string): number | null {
    const n = parseFloat(v);
    return isNaN(n) ? null : n;
  }
</script>

<div class="page">
  <div class="page-head">
    <div class="grow">
      <h1>Settings</h1>
      <p class="sub">Overrides apply on top of the {title(p.profile)} profile. Empty = use the profile value.</p>
    </div>
    <button class="btn ghost" onclick={() => (draft = structuredClone($state.snapshot(sys.settings)))} disabled={!dirty}>Discard</button>
    <button class="btn primary" onclick={save} disabled={!dirty}><Icon name="check" size={15} /> Save</button>
  </div>

  <div class="grid g2" style="align-items:start">
    <div class="card">
      <div class="card-head"><h2>Processing limits</h2><button class="btn sm ghost" onclick={resetOverrides}>Reset to profile</button></div>
      <div class="form">
        <div class="lab">CPU threads<span class="muted small">Profile: {p.cpu_thread_budget} of {sys.hardware.cpu.logical_threads}</span></div>
        <input type="number" min="1" max={sys.hardware.cpu.logical_threads} placeholder={String(p.cpu_thread_budget)} value={o.cpu_threads ?? ""} oninput={(e) => (o.cpu_threads = num(e.currentTarget.value))} />

        <div class="lab">Parallel tasks<span class="muted small">Profile: {p.max_concurrent_tasks}</span></div>
        <input type="number" min="1" max="8" placeholder={String(p.max_concurrent_tasks)} value={o.max_concurrent_tasks ?? ""} oninput={(e) => (o.max_concurrent_tasks = num(e.currentTarget.value))} />

        <div class="lab">GPU acceleration<span class="muted small">Always falls back to CPU</span></div>
        <div class="seg">
          {#each [[null, "Profile"], ["off", "Off"], ["auto", "Auto"], ["prefer", "Prefer"]] as [v, lab]}
            <button class:on={o.gpu_policy === v} onclick={() => (o.gpu_policy = v as GpuPolicy | null)}>{lab}</button>
          {/each}
        </div>

        <div class="lab">Memory budget<span class="muted small">Profile: {bytes(p.memory_budget_bytes, 0)}</span></div>
        <div class="row"><input type="number" min="512" step="256" placeholder={String(Math.round(p.memory_budget_bytes / 1048576))} value={o.memory_budget_mb ?? ""} oninput={(e) => (o.memory_budget_mb = num(e.currentTarget.value))} /><span class="muted small">MB</span></div>

        <div class="lab">Cache budget<span class="muted small">Profile: {bytes(p.cache_budget_bytes, 0)}</span></div>
        <div class="row"><input type="number" min="64" step="64" placeholder={String(Math.round(p.cache_budget_bytes / 1048576))} value={o.cache_budget_mb ?? ""} oninput={(e) => (o.cache_budget_mb = num(e.currentTarget.value))} /><span class="muted small">MB</span></div>

        <div class="lab">Transcription chunk<span class="muted small">Profile: {p.transcription_chunk_s} s / {p.transcription_overlap_s} s overlap</span></div>
        <div class="row">
          <input type="number" min="5" max="30" placeholder={String(p.transcription_chunk_s)} value={o.chunk_seconds ?? ""} oninput={(e) => (o.chunk_seconds = num(e.currentTarget.value))} /><span class="muted small">s</span>
          <input type="number" min="0" max="7" step="0.5" placeholder={String(p.transcription_overlap_s)} value={o.chunk_overlap_seconds ?? ""} oninput={(e) => (o.chunk_overlap_seconds = num(e.currentTarget.value))} /><span class="muted small">s overlap</span>
        </div>

        <div class="lab">Proxy resolution<span class="muted small">Profile: {p.proxy_height}p</span></div>
        <select value={o.proxy_height ?? ""} onchange={(e) => (o.proxy_height = num(e.currentTarget.value))}>
          <option value="">Profile ({p.proxy_height}p)</option>
          {#each [360, 540, 720, 1080] as h}<option value={h}>{h}p</option>{/each}
        </select>

        <div class="lab">Live multicam preview<span class="muted small">Decisions never need it</span></div>
        <select value={o.live_multicam_preview == null ? "" : String(o.live_multicam_preview)} onchange={(e) => (o.live_multicam_preview = e.currentTarget.value === "" ? null : e.currentTarget.value === "true")}>
          <option value="">Profile ({p.live_multicam_preview ? "on" : "off"})</option><option value="true">On</option><option value="false">Off</option>
        </select>
      </div>
    </div>

    <div class="col" style="gap:16px">
      <div class="card">
        <div class="card-head"><h2>Sharing the machine with your editor</h2></div>
        <div class="col">
          <p class="small" style="color:var(--text-2)">Lower ClipFlow's processing priority so Premiere Pro or DaVinci Resolve stay responsive. Only ClipFlow's own worker threads and its FFmpeg processes are affected — never other applications or system settings.</p>
          <label class="switch"><input type="checkbox" bind:checked={draft.low_priority_consent} /><span class="track"></span>I allow ClipFlow to lower the priority of its own processing</label>
          <div class="seg" style="align-self:flex-start;opacity:{draft.low_priority_consent ? 1 : 0.45}">
            <button class:on={draft.processing_priority === "normal"} disabled={!draft.low_priority_consent} onclick={() => (draft.processing_priority = "normal")}>Normal</button>
            <button class:on={draft.processing_priority === "low"} disabled={!draft.low_priority_consent} onclick={() => (draft.processing_priority = "low")}>Below normal</button>
          </div>
        </div>
      </div>

      <div class="card">
        <div class="card-head"><h2>Updates</h2><span class="mono small muted">v{sys.version}</span></div>
        <div class="col">
          <div class="row">
            <span class="small grow" style="color:var(--text-2)">Channel</span>
            <div class="seg">
              <button class:on={draft.update_channel === "stable"} onclick={() => (draft.update_channel = "stable")}>Stable</button>
              <button class:on={draft.update_channel === "beta"} onclick={() => (draft.update_channel = "beta")}>Beta</button>
            </div>
          </div>
          <p class="small muted">{draft.update_channel === "beta" ? "Every new build as soon as it is released. Good for testing; may have rough edges." : "Builds that ran as beta first and were then promoted."} Updates are signed and never install without your click.</p>
          <label class="switch small"><input type="checkbox" bind:checked={draft.check_updates_on_start} /><span class="track"></span>Check for updates when ClipFlow starts</label>
          {#if app.update}
            <div class="integ">
              <div class="row"><b class="grow">Version {app.update.version}</b><span class="muted small">current {app.update.current}</span></div>
              {#if app.update.notes}<p class="small" style="color:var(--text-2);white-space:pre-line">{app.update.notes.trim()}</p>{/if}
              {#if installing && progress}
                <div class="progress"><div style="width:{progress.total ? (progress.downloaded / progress.total) * 100 : 30}%"></div></div>
              {/if}
              <button class="btn primary sm" style="align-self:flex-start" disabled={installing || app.activeTasks.length > 0} onclick={installNow}>{installing ? "Installing…" : "Install and restart"}</button>
              {#if app.activeTasks.length > 0}<p class="small muted">Finish or cancel running tasks first.</p>{/if}
            </div>
          {:else if checked}
            <p class="small muted">You are on the newest {sys.settings.update_channel} version.</p>
          {/if}
          <button class="btn sm" style="align-self:flex-start" disabled={checking || dirty} title={dirty ? "Save settings first" : ""} onclick={checkNow}><Icon name="refresh" size={13} /> {checking ? "Checking…" : "Check now"}</button>
        </div>
      </div>

      {#snippet status(kind: "resolve" | "premiere")}
        {@const on = app.editor?.editor === kind ? app.editor : null}
        <div class="row">
          <p class="small muted grow">Status: {#if on}<b style="color:var(--ok)">connected</b> · {on.project ?? ""} › {on.timeline ?? "no timeline"}{:else}not connected{/if}</p>
          {#if on}<button class="btn sm" onclick={() => call("live_disconnect").then(() => app.notify(`Disconnecting from ${editorName(on)}`, "info"))}>Disconnect</button>{/if}
        </div>
      {/snippet}
      <div class="card">
        <div class="card-head"><h2>Editor integration</h2></div>
        <div class="col">
          <div class="integ">
            <div class="row"><b class="grow">DaVinci Resolve</b>{#if bridge?.resolve_scripts_installed}<span class="badge ok"><Icon name="check" size={12} />Scripts installed</span>{:else}<span class="badge">Not installed</span>{/if}</div>
            <p class="small muted">Works with the free version. In Resolve run <b>Workspace › Scripts › ClipFlow</b> once — it connects in the background with no window (run it again to disconnect). ClipFlow then reads the current timeline, renders its audio, builds cut and multicam timelines and adds Text+ captions directly. A Text+ title must be in the Media Pool once for captions.</p>
            {@render status("resolve")}
            <button class="btn sm" style="align-self:flex-start" onclick={installScripts}><Icon name="download" size={13} /> {bridge?.resolve_scripts_installed ? "Reinstall" : "Install"} Resolve scripts</button>
          </div>
          <div class="integ">
            <div class="row"><b class="grow">Premiere Pro</b>{#if bridge?.premiere_extension_installed}<span class="badge ok"><Icon name="check" size={12} />Extension installed</span>{:else}<span class="badge">Not installed</span>{/if}</div>
            <p class="small muted">Premiere Pro 2021 or newer, Mac or Windows. Install the extension and restart Premiere once — it then connects by itself in the background whenever Premiere is open (<b>Window › Extensions › ClipFlow</b> shows the status). ClipFlow reads the open sequence, mixes its audio for analysis, and imports cut and multicam sequences and caption tracks directly.</p>
            {@render status("premiere")}
            <button class="btn sm" style="align-self:flex-start" disabled={bridge != null && bridge.premiere_extension_dir == null} title={bridge != null && bridge.premiere_extension_dir == null ? "Premiere Pro runs on Mac and Windows" : ""} onclick={installPremiere}><Icon name="download" size={13} /> {bridge?.premiere_extension_installed ? "Reinstall" : "Install"} Premiere extension</button>
            <p class="small muted">Without the extension: <b>File › Export › Final Cut Pro XML</b>, open it on the Multicam page, and bring results back with <b>File › Import</b>.</p>
          </div>
          {#if bridge}<p class="muted small mono">Bridge folder: {bridge.inbox.replace(/[\\/]inbox$/, "")}</p>{/if}
        </div>
      </div>

      <div class="card">
        <div class="card-head"><h2>Tools & storage</h2></div>
        <div class="col">
          <label class="field">FFmpeg executable (blank = bundled / PATH)
            <input type="text" placeholder={sys.ffmpeg ?? "not found"} value={draft.ffmpeg_path ?? ""} oninput={(e) => (draft.ffmpeg_path = e.currentTarget.value || null)} />
          </label>
          <label class="field">Model folder
            <div class="row"><input class="grow" type="text" value={draft.model_dir ?? sys.model_dir} readonly /><button class="btn sm" onclick={async () => { const f = await pickFolder("Model folder"); if (f) draft.model_dir = f; }}><Icon name="folder" size={13} /></button></div>
          </label>
          <label class="field">Cache folder ({bytes(sys.cache_size_bytes)} used)
            <div class="row"><input class="grow" type="text" value={draft.cache_dir ?? sys.cache_dir} readonly /><button class="btn sm" onclick={async () => { const f = await pickFolder("Cache folder"); if (f) draft.cache_dir = f; }}><Icon name="folder" size={13} /></button></div>
          </label>
          <label class="switch small"><input type="checkbox" bind:checked={draft.detect_on_startup} /><span class="track"></span>Detect hardware on every start</label>
          <div class="row" style="margin-top:4px">
            <button class="btn sm" onclick={clearCache}><Icon name="trash" size={13} /> Clear cache</button>
            <button class="btn sm" onclick={unload}><Icon name="memory" size={13} /> Release model memory</button>
          </div>
        </div>
      </div>
      <p class="muted small">ClipFlow {sys.version} · {sys.ffmpeg ?? "FFmpeg not found"}</p>
    </div>
  </div>
</div>

<style>
  .form { display: grid; grid-template-columns: 1fr auto; gap: 14px 16px; align-items: center; }
  .form > .lab { display: flex; flex-direction: column; font-size: 13px; }
  .form select { width: 170px; }
  .integ { display: flex; flex-direction: column; gap: 6px; padding: 10px 12px; background: var(--panel-2); border: 1px solid var(--border); border-radius: var(--radius-sm); }
</style>
