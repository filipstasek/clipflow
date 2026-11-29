<script lang="ts">
  import Icon from "../Icon.svelte";
  import { fileName } from "../format";
  import { pickMedia } from "../api";
  let { path = $bindable(null), label = "Choose file", onpick, compact = false }: {
    path?: string | null; label?: string; onpick?: (p: string) => void; compact?: boolean;
  } = $props();

  async function choose() {
    const p = await pickMedia(label);
    if (p) {
      path = p;
      onpick?.(p);
    }
  }
</script>

<button class="fp" class:compact onclick={choose} title={path ?? label}>
  <span class="ico"><Icon name={path ? "file" : "upload"} size={compact ? 14 : 16} /></span>
  <span class="grow txt">
    {#if path}
      <span class="name">{fileName(path)}</span>
      {#if !compact}<span class="path">{path}</span>{/if}
    {:else}
      <span class="name muted">{label}</span>
    {/if}
  </span>
</button>

<style>
  .fp { display: flex; align-items: center; gap: 10px; width: 100%; text-align: left; padding: 9px 12px; background: var(--bg-2); border: 1px dashed var(--border-2); border-radius: var(--radius-sm); cursor: pointer; color: var(--text); }
  .fp:hover { border-color: rgba(237, 237, 237, 0.28); background: var(--panel-2); }
  .fp.compact { padding: 5px 9px; }
  .ico { color: var(--muted); display: grid; place-items: center; }
  .txt { display: flex; flex-direction: column; min-width: 0; }
  .name, .path { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .path { font-size: 11px; color: var(--muted); font-family: var(--mono); }
</style>
