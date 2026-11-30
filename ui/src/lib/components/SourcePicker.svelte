<script lang="ts">
  // Choose where audio comes from: a media file, or the timeline that is open
  // in Resolve or Premiere Pro (live link).
  import { app } from "../store.svelte";
  import { editorName } from "../api";
  import FilePick from "./FilePick.svelte";
  let { source = $bindable("file"), path = $bindable(null), label = "Choose a video or audio file" }: {
    source?: "file" | "live"; path?: string | null; label?: string;
  } = $props();
  const r = $derived(app.editor);
</script>

<div class="sp">
  <div class="seg">
    <button class:on={source === "file"} onclick={() => (source = "file")}>File</button>
    <button class:on={source === "live"} onclick={() => (source = "live")}>{r ? `${editorName(r)} timeline` : "Editor timeline"}</button>
  </div>
  {#if source === "file"}
    <div class="grow"><FilePick bind:path {label} /></div>
  {:else if r}
    <div class="grow live"><span class="dot ok"></span><span>{r.timeline ?? "No timeline open"}</span><span class="muted small">{r.project ?? ""}</span></div>
  {:else}
    <div class="grow live muted"><span class="dot"></span>Resolve: <b>Workspace › Scripts › ClipFlow</b> · Premiere: open it with the ClipFlow extension</div>
  {/if}
</div>

<style>
  .sp { display: flex; align-items: center; gap: 12px; flex: 1; min-width: 0; }
  .live { display: flex; align-items: center; gap: 8px; height: 40px; padding: 0 12px; background: var(--bg-2); border: 1px solid var(--border-2); border-radius: var(--radius-sm); min-width: 0; white-space: nowrap; overflow: hidden; }
  .live b { color: var(--text); font-weight: 500; }
  .dot { width: 7px; height: 7px; border-radius: 50%; background: var(--muted); flex: none; }
  .dot.ok { background: var(--ok); }
</style>
