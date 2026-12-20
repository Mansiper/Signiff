<script lang="ts">
  import { m } from "./paraglide/messages.js";

  interface Props {
    onback: () => void;
  }
  let { onback }: Props = $props();

  const keys: [string, () => string][] = [
    ["j", m.hk_next_significant],
    ["k", m.hk_prev_significant],
    ["n", m.hk_next_step],
    ["Alt+←  /  Alt+→", m.hk_prev_next_step],
    ["v", m.hk_viewed],
    ["f", m.hk_fullscreen],
    ["r", m.hk_reviewed],
    ["t", m.hk_next_tab],
    ["Ctrl+Tab  /  Ctrl+Shift+Tab", m.hk_switch_tab],
    ["Ctrl+W", m.hk_close_tab],
    ["Ctrl +  /  Ctrl −  /  Ctrl 0", m.hk_zoom],
    ["Ctrl+S", m.hk_save],
    ["Esc", m.hk_escape],
  ];
</script>

<section class="hotkeys">
  <h1>{m.hotkeys_title()}</h1>
  <table>
    <tbody>
      {#each keys as [key, label] (key)}
        <tr><td><kbd>{key}</kbd></td><td>{label()}</td></tr>
      {/each}
    </tbody>
  </table>
  <p><button title="{m.hotkeys_back()} (Esc)" onclick={onback}>{m.hotkeys_back()}</button></p>
</section>

<style>
  .hotkeys {
    max-width: 640px;
    padding: 0 20px 20px;
    overflow: auto;
  }
  td {
    padding: 4px 16px 4px 0;
  }
  kbd {
    padding: 1px 6px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    white-space: nowrap;
  }
</style>
