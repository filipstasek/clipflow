<script lang="ts">
  import { onMount } from "svelte";
  import { app, errText } from "../lib/store.svelte";
  import { call } from "../lib/api";
  import { bytes } from "../lib/format";
  import Icon from "../lib/Icon.svelte";
  import type { ModelStatus } from "../lib/types";

  let models = $state<ModelStatus[]>([]);
  let downloads = $state<Record<string, number>>({});
  const sys = $derived(app.system!);
  const p = $derived(sys.params);
  const ram = $derived(sys.hardware.memory.total_bytes);
  const vram = $derived(sys.hardware.gpus.find((g) => !g.integrated)?.vram_free_bytes ?? null);

  async function load() {
    models = await call<ModelStatus[]>("list_models");
  }
  onMount(load);

  async function download(m: ModelStatus) {
    try {
      const id = await call<number>("download_model", { id: m.id });
      downloads[m.id] = id;
      await app.wait(id);
      app.notify(`${m.display_name} ready (checksum verified)`, "ok");
    } catch (e) {
      app.notify(errText(e), "err");
    } finally {
      delete downloads[m.id];
      load();
    }
  }

  async function remove(m: ModelStatus) {
    await call("delete_model", { id: m.id });
    load();
  }

  const quality: Record<string, string> = { Poor: "err", Weak: "warn", Usable: "", Good: "ok", Best: "ok" };
  const fits = (m: ModelStatus) => m.est_ram_bytes < ram * 0.5;
</script>

<div class="page">
  <div class="page-head">
    <div class="grow">
      <h1>Models</h1>
      <p class="sub">Downloaded once, verified with SHA-256, then used fully offline. Only one model is loaded at a time and it is released after {p.model_idle_unload_s} s idle.</p>
    </div>
  </div>

  <div class="callout info"><Icon name="info" /> <span>Memory figures are planning estimates. Slovak quality is a qualitative expectation — run the Benchmark with your own recordings to measure speed on this machine.</span></div>

  <div class="card flush">
    <table>
      <thead><tr><th>Model</th><th>Size</th><th>RAM (est.)</th><th>VRAM (est.)</th><th>Slovak</th><th>License</th><th></th></tr></thead>
      <tbody>
        {#each models as m (m.id)}
          {@const task = app.task(downloads[m.id])}
          <tr>
            <td>
              <div class="row" style="gap:8px">
                <b>{m.display_name}</b>
                {#if m.id === p.whisper_model}<span class="badge accent">Profile default</span>{/if}
                {#if !fits(m)}<span class="badge warn">Large for this RAM</span>{/if}
              </div>
              <div class="muted small">{m.notes}</div>
            </td>
            <td class="mono">{bytes(m.size_bytes, 0)}</td>
            <td class="mono">{bytes(m.est_ram_bytes, 1)}</td>
            <td class="mono">{bytes(m.est_vram_bytes, 1)}{#if vram != null && m.est_vram_bytes + 1024 ** 3 > vram}<span class="muted" title="Not enough free VRAM with headroom → CPU"> *</span>{/if}</td>
            <td><span class="badge {quality[m.slovak_quality]}">{m.slovak_quality}</span></td>
            <td class="muted">{m.license}</td>
            <td style="width:210px;text-align:right">
              {#if task && (task.state === "running" || task.state === "queued")}
                <div class="col" style="gap:4px">
                  <div class="progress"><div style="width:{task.progress * 100}%"></div></div>
                  <div class="row small muted"><span class="grow">{task.message}</span><button class="btn sm ghost" onclick={() => call("cancel_task", { id: task.id })}>Cancel</button></div>
                </div>
              {:else if m.installed}
                <div class="row" style="justify-content:flex-end"><span class="badge ok"><Icon name="check" size={12} />Installed</span><button class="btn sm icon ghost" title="Delete" onclick={() => remove(m)}><Icon name="trash" size={13} /></button></div>
              {:else}
                <button class="btn sm" onclick={() => download(m)}><Icon name="download" size={13} /> Download</button>
              {/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  <p class="muted small">Models are stored in <code>{sys.model_dir}</code></p>
</div>
