<script lang="ts">
  import { m } from "./paraglide/messages.js";
  import type { Conflict } from "./reviews";

  interface Props {
    conflict: Conflict;
    /** Opens the send-back dialog for this conflict; without it there is no button. */
    onhandoff?: () => void;
    handoffDisabled?: boolean;
  }
  let { conflict, onhandoff, handoffDisabled = false }: Props = $props();
  const short = (sha: string) => sha.slice(0, 7);
</script>

<!-- File content is untrusted: it is only ever rendered as plain text. -->
<section aria-label={m.conflict_title()}>
  <p class="title">{m.conflict_title()}</p>
  <p class="muted">
    {m.conflict_shas({ base: short(conflict.base_sha), head: short(conflict.head_sha) })}
  </p>
  {#if onhandoff}
    <p>
      <button disabled={handoffDisabled} onclick={onhandoff}>{m.handoff()}</button>
    </p>
  {/if}
  {#each conflict.files as file (file.path)}
    <h3>{file.path}</h3>
    {#if file.binary}
      <p class="muted">{m.conflict_binary()}</p>
    {/if}
    {#each file.blocks as block, index (index)}
      <div class="sides">
        {#each [[conflict.ours_label, block.ours], [conflict.theirs_label, block.theirs]] as [label, text], side (side)}
          <div>
            <p class="muted">{label}</p>
            <pre>{text ?? m.conflict_deleted()}</pre>
          </div>
        {/each}
      </div>
    {/each}
  {/each}
</section>

<style>
  section {
    max-height: 40vh;
    overflow: auto;
    padding: 0 20px;
    border-top: 2px solid var(--danger);
  }

  .title {
    font-weight: 600;
  }

  h3 {
    font-size: 13px;
    margin: 8px 0 4px;
    overflow-wrap: anywhere;
  }

  p {
    margin: 4px 0;
  }

  .sides {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
  }

  pre {
    margin: 0 0 8px;
    padding: 4px 6px;
    overflow: auto;
    background: var(--surface-2);
    font: 12px ui-monospace, monospace;
  }

  button {
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: none;
    color: inherit;
    font: inherit;
    cursor: pointer;
  }

  button:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .muted {
    opacity: 0.6;
    font-size: 12px;
  }
</style>
