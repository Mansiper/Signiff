<script lang="ts">
  import { m } from "./paraglide/messages.js";
  import icon from "./icon.png";
  import { openLink } from "./reviews";

  interface Props {
    onclose: () => void;
  }
  let { onclose }: Props = $props();

  const DONATE = "https://buymeacoffee.com/mansiper";
  const GITHUB = "https://github.com/Mansiper/Signiff";

  let error = $state("");
  async function follow(link: string) {
    try {
      await openLink(link);
      error = "";
    } catch (e) {
      error = `${m.link_failed()} ${e}`;
    }
  }
</script>

<svelte:window onkeydown={(event) => event.key === "Escape" && onclose()} />

<section class="about">
  <header>
    <h1>{m.about_title()}</h1>
    <img class="icon" src={icon} alt="" />
  </header>
  <p>{m.about_text()}</p>
  <p class="links">
    <button class="primary" onclick={() => follow(DONATE)}>{m.about_donate()}</button>
    <button onclick={() => follow(GITHUB)}>{m.about_github()}</button>
  </p>
  <p class="muted">{m.about_license()}</p>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <p><button title="{m.close()} (Esc)" onclick={onclose}>{m.close()}</button></p>
</section>

<style>
  .about {
    max-width: 560px;
    padding: 0 24px 24px;
  }
  header {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  h1 {
    margin: 0;
  }
  .icon {
    height: 1.2em;
    width: auto;
    font-size: 2em;
    border-radius: 20%;
  }
  .links {
    display: flex;
    gap: 10px;
  }
  .primary {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--on-accent);
  }
  .muted {
    color: var(--muted);
    font-size: 13px;
  }
  .error {
    color: var(--danger);
  }
</style>
