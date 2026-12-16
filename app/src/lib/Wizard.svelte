<script lang="ts">
  import { onMount } from "svelte";
  import { m } from "./paraglide/messages.js";
  import SnippetWriter from "./SnippetWriter.svelte";
  import {
    getOnboarding,
    mcpClock,
    mcpSeen,
    pollUntil,
    registerClone,
    saveSettings,
    storeGithubToken,
    type AgentId,
    type Onboarding,
    type Settings,
  } from "./settings";

  interface Props {
    settings: Settings;
    ondone: (settings: Settings) => void;
  }
  let { settings, ondone }: Props = $props();

  const TOTAL = 5;
  const names: Record<AgentId, () => string> = {
    claude_code: m.agent_claude_code,
    codex: m.agent_codex,
    cursor: m.agent_cursor,
    other: m.agent_other,
  };

  let step = $state(1);
  let info = $state<Onboarding>();
  let chosen = $state<AgentId[]>([]);
  let snippet = $state("");
  // svelte-ignore state_referenced_locally
  let channels = $state({ ...settings.feedback_channels });
  let copied = $state("");
  let test = $state<"idle" | "waiting" | "connected" | "timeout">("idle");
  let token = $state("");
  let github = $state(false);
  let githubNote = $state("");
  let cloneName = $state("");
  let clonePath = $state("");
  let cloneNote = $state("");
  let error = $state("");

  onMount(() => {
    getOnboarding().then(
      (i) => {
        info = i;
        snippet = i.snippet;
        github = i.github;
      },
      (e) => (error = String(e)),
    );
  });

  const picked = $derived(info?.agents.filter((a) => chosen.includes(a.agent)) ?? []);

  async function copy(text: string, key: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = key;
    } catch (e) {
      error = String(e);
    }
  }

  async function testConnection() {
    error = "";
    test = "waiting";
    try {
      const since = await mcpClock();
      test = (await pollUntil(() => mcpSeen(since), 1000, 60_000)) ? "connected" : "timeout";
    } catch (e) {
      test = "idle";
      error = String(e);
    }
  }

  async function storeToken() {
    try {
      await storeGithubToken(token);
      token = "";
      github = true;
      githubNote = m.github_stored();
    } catch (e) {
      error = String(e);
    }
  }

  async function register() {
    try {
      await registerClone(cloneName.trim(), clonePath.trim());
      cloneNote = m.clone_registered();
      error = "";
    } catch (e) {
      error = String(e);
    }
  }

  async function finish() {
    const next = { ...settings, feedback_channels: channels, onboarded: true };
    try {
      await saveSettings(next);
      ondone(next);
    } catch (e) {
      error = String(e);
    }
  }

  async function skip() {
    try {
      const next = { ...settings, onboarded: true };
      await saveSettings(next);
      ondone(next);
    } catch (e) {
      error = String(e);
    }
  }
</script>

<section class="wizard">
  <h1>{m.wizard_title()}</h1>
  <p class="muted">{m.wizard_step({ step, total: TOTAL })}</p>

  {#if step === 1}
    <h2>{m.wizard_agents_title()}</h2>
    {#each info?.agents ?? [] as { agent } (agent)}
      <label><input type="checkbox" value={agent} bind:group={chosen} /> {names[agent]()}</label>
    {/each}
  {:else if step === 2}
    <h2>{m.wizard_mcp_title()}</h2>
    {#each picked as { agent, mcp } (agent)}
      <h3>{names[agent]()}</h3>
      {#if mcp.command}
        <p>{m.mcp_run_command()}</p>
        <pre>{mcp.command}</pre>
        <button onclick={() => copy(mcp.command!, `${agent}-command`)}>
          {copied === `${agent}-command` ? m.copied() : m.copy()}
        </button>
      {/if}
      {#if mcp.config}
        <p>{m.mcp_or_config({ file: mcp.config_file ?? "" })}</p>
        <pre>{mcp.config}</pre>
        <button onclick={() => copy(mcp.config!, `${agent}-config`)}>
          {copied === `${agent}-config` ? m.copied() : m.copy()}
        </button>
      {/if}
    {/each}
    <p>
      <button onclick={testConnection} disabled={test === "waiting"}>{m.test_connection()}</button>
    </p>
    {#if test === "waiting"}<p role="status">{m.test_waiting()}</p>{/if}
    {#if test === "connected"}<p role="status">{m.test_connected()}</p>{/if}
    {#if test === "timeout"}<p role="status">{m.test_timeout()}</p>{/if}
  {:else if step === 3}
    <h2>{m.wizard_snippet_title()}</h2>
    {#if info}
      <SnippetWriter agents={picked.length ? picked : info.agents} bind:snippet />
    {/if}
  {:else if step === 4}
    <h2>{m.wizard_channels_title()}</h2>
    <label><input type="checkbox" bind:checked={channels.queue} /> {m.channel_queue()}</label>
    <label>
      <input type="checkbox" bind:checked={channels.copy_prompt} />
      {m.channel_copy_prompt()}
    </label>
    <label>
      <input type="checkbox" bind:checked={channels.pr_comment} />
      {m.channel_pr_comment()}
    </label>
  {:else}
    <h2>{m.wizard_github_title()}</h2>
    <p>{github ? m.github_signed_in() : m.github_signed_out()}</p>
    {#if !github}
      <label>
        {m.github_token()}
        <input type="password" bind:value={token} autocomplete="off" />
      </label>
      <button disabled={!token.trim()} onclick={storeToken}>{m.github_store()}</button>
    {/if}
    {#if githubNote}<p role="status">{githubNote}</p>{/if}
    <h3>{m.clone_title()}</h3>
    <label>{m.clone_name()} <input type="text" bind:value={cloneName} /></label>
    <label>{m.clone_path()} <input type="text" bind:value={clonePath} /></label>
    <button disabled={!cloneName.trim() || !clonePath.trim()} onclick={register}>
      {m.clone_register()}
    </button>
    {#if cloneNote}<p role="status">{cloneNote}</p>{/if}
  {/if}

  {#if error}<p class="error" role="alert">{error}</p>{/if}

  <div class="buttons">
    {#if step > 1}<button onclick={() => step--}>{m.previous()}</button>{/if}
    {#if step < TOTAL}
      <button onclick={() => step++}>{m.next()}</button>
    {:else}
      <button onclick={finish}>{m.finish()}</button>
    {/if}
    <button onclick={skip}>{m.skip()}</button>
  </div>
</section>

<style>
  .wizard {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 0 20px 20px;
    max-width: 640px;
    overflow: auto;
  }
  pre {
    margin: 0;
    padding: 6px;
    border: 1px solid #8886;
    overflow: auto;
    font: 12px/1.4 ui-monospace, monospace;
  }
  input[type="text"],
  input[type="password"] {
    display: block;
    width: 100%;
    box-sizing: border-box;
  }
  .buttons {
    display: flex;
    gap: 8px;
  }
  .muted {
    opacity: 0.7;
    margin: 0;
  }
  .error {
    color: #d1242f;
  }
</style>
