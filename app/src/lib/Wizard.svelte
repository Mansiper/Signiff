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
  const stepNames = [m.step_agents, m.step_connect, m.step_instructions, m.step_feedback, m.step_github];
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
        // Agents that are already set up start ticked.
        chosen = i.agents.filter((a) => a.snippet_installed).map((a) => a.agent);
      },
      (e) => (error = String(e)),
    );
  });

  const picked = $derived(info?.agents.filter((a) => chosen.includes(a.agent)) ?? []);
  // Step 2 shows one agent at a time, so that it fits the window without scrolling.
  let mcpAgent = $state<AgentId>();
  const current = $derived(picked.find((a) => a.agent === mcpAgent) ?? picked[0]);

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
  <p class="muted">{m.wizard_step({ step, total: TOTAL, name: stepNames[step - 1]() })}</p>

  {#if step === 1}
    <h2>{m.wizard_agents_title()}</h2>
    <p class="help">{m.wizard_agents_help()}</p>
    {#each info?.agents ?? [] as { agent, snippet_installed } (agent)}
      <label>
        <input type="checkbox" value={agent} bind:group={chosen} />
        {names[agent]()}
        {#if snippet_installed}<span class="muted">({m.agent_done()})</span>{/if}
      </label>
    {/each}
  {:else if step === 2}
    <h2>{m.wizard_mcp_title()}</h2>
    <p class="help">{picked.length ? m.wizard_mcp_help() : m.wizard_mcp_none()}</p>
    {#if info?.mcp_seen}<p class="muted">{m.mcp_seen_before()}</p>{/if}
    {#if picked.length > 1}
      <div class="buttons">
        {#each picked as { agent } (agent)}
          <button aria-pressed={current?.agent === agent} onclick={() => (mcpAgent = agent)}>
            {names[agent]()}
          </button>
        {/each}
      </div>
    {/if}
    {#if current}
      {@const agent = current.agent}
      {@const mcp = current.mcp}
      {#if mcp.command}
        <p>{m.mcp_run_command()}</p>
        <pre>{mcp.command}</pre>
        <div>
          <button onclick={() => copy(mcp.command!, `${agent}-command`)}>
            {copied === `${agent}-command` ? m.copied() : m.copy()}
          </button>
        </div>
      {/if}
      {#if mcp.config}
        <p>{m.mcp_or_config({ file: mcp.config_file ?? "" })}</p>
        <pre>{mcp.config}</pre>
        <div>
          <button onclick={() => copy(mcp.config!, `${agent}-config`)}>
            {copied === `${agent}-config` ? m.copied() : m.copy()}
          </button>
        </div>
      {/if}
    {/if}
    <p>
      <button onclick={testConnection} disabled={test === "waiting"}>{m.test_connection()}</button>
    </p>
    {#if test === "waiting"}<p role="status">{m.test_waiting()}</p>{/if}
    {#if test === "connected"}<p role="status">{m.test_connected()}</p>{/if}
    {#if test === "timeout"}<p role="status">{m.test_timeout()}</p>{/if}
  {:else if step === 3}
    <h2>{m.wizard_snippet_title()}</h2>
    <p class="help">{m.wizard_snippet_help()}</p>
    {#if info}
      <SnippetWriter agents={picked.length ? picked : info.agents} bind:snippet hint={false} compact />
    {/if}
  {:else if step === 4}
    <h2>{m.wizard_channels_title()}</h2>
    <p class="help">{m.wizard_channels_help()}</p>
    <label><input type="checkbox" bind:checked={channels.queue} /> {m.wizard_channel_queue()}</label>
    <label>
      <input type="checkbox" bind:checked={channels.copy_prompt} />
      {m.wizard_channel_copy()}
    </label>
    <label>
      <input type="checkbox" bind:checked={channels.pr_comment} />
      {m.wizard_channel_pr()}
    </label>
  {:else}
    <h2>{m.wizard_github_title()}</h2>
    <p class="help">{m.wizard_github_help()}</p>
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
    {#if info?.clones.length}
      <p class="muted">
        {m.clones_known()}
        {info.clones.map(([name]) => name).join(", ")}
      </p>
    {/if}
    <label>{m.clone_name()} <input type="text" bind:value={cloneName} /></label>
    <label>{m.clone_path()} <input type="text" bind:value={clonePath} /></label>
    <button disabled={!cloneName.trim() || !clonePath.trim()} onclick={register}>
      {m.clone_register()}
    </button>
    {#if cloneNote}<p role="status">{cloneNote}</p>{/if}
  {/if}

  {#if error}<p class="error" role="alert">{error}</p>{/if}

  <div class="buttons nav">
    {#if step > 1}<button onclick={() => step--}>{m.previous()}</button>{/if}
    {#if step < TOTAL}
      <button class="primary" onclick={() => step++}>{m.next()}</button>
    {:else}
      <button class="primary" onclick={finish}>{m.finish()}</button>
    {/if}
    <button onclick={skip}>{m.skip()}</button>
  </div>
</section>

<style>
  /* Made to fit the usual window; a smaller one scrolls. */
  .wizard {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 0 20px 16px;
    max-width: 720px;
    min-height: 0;
    overflow: auto;
  }
  .wizard :global(h1),
  .wizard :global(h2),
  .wizard :global(h3) {
    margin: 4px 0;
  }
  .help {
    margin: 0;
    opacity: 0.85;
  }
  pre {
    margin: 0;
    padding: 6px;
    border: 1px solid var(--border-strong);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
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
  /* Bigger buttons, so that the next step is easy to find. */
  button {
    padding: 8px 18px;
    border: 1px solid var(--border-strong);
    border-radius: 12px;
    background: var(--surface);
    color: inherit;
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }
  button:hover:not(:disabled) {
    background: var(--hover);
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  button[aria-pressed="true"] {
    border-color: var(--accent);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .nav {
    margin-top: 8px;
  }
  .nav button {
    min-width: 120px;
    padding: 12px 28px;
    font-size: 16px;
  }
  button.primary {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--on-accent);
  }
  button.primary:hover:not(:disabled) {
    background: var(--accent);
    filter: brightness(1.12);
  }
  .muted {
    opacity: 0.7;
    margin: 0;
  }
  .error {
    color: var(--danger);
  }
</style>
