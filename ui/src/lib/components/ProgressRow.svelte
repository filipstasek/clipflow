<script lang="ts">
  import type { TaskInfo } from "../types";
  import { call } from "../api";
  import Icon from "../Icon.svelte";
  let { task, compact = false }: { task: TaskInfo | undefined; compact?: boolean } = $props();
</script>

{#if task && (task.state === "running" || task.state === "queued")}
  <div class="pr" class:compact>
    <div class="row">
      <span class="small" class:muted={compact}>{task.message}</span>
      <span class="spacer"></span>
      {#if !compact}<span class="mono muted">{Math.round(task.progress * 100)}%</span>{/if}
      <button class="btn sm ghost" title="Cancel" onclick={() => call("cancel_task", { id: task.id })}>{#if !compact}<Icon name="x" size={14} />{/if} Cancel</button>
    </div>
    <div class="progress"><div style="width:{task.progress * 100}%"></div></div>
  </div>
{/if}

<style>
  .pr { display: flex; flex-direction: column; gap: 6px; padding: 10px 12px; background: var(--panel-2); border: 1px solid var(--border); border-radius: var(--radius-sm); }
  .pr.compact { padding: 0; background: none; border: 0; gap: 4px; flex-direction: column-reverse; }
</style>
