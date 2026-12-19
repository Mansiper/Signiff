<script lang="ts">
  import { m } from "./paraglide/messages.js";
  import { applySnippet, planSnippet, type AgentId, type Plan, type Target } from "./settings";

  interface Props {
    /** Agents the user can pick from. */
    agents: { agent: AgentId; global_file: string | null; snippet_installed?: boolean }[];
    snippet: string;
    /** Only projects ("Add to project…"). */
    projectOnly?: boolean;
    /** Show the note that only the marked block is touched (the wizard says it itself). */
    hint?: boolean;
    /** A shorter text box, for the fixed-size wizard window. */
    compact?: boolean;
  }
  let { agents, snippet = $bindable(), projectOnly = false, hint = true, compact = false }: Props = $props();

  const names: Record<AgentId, () => string> = {
    claude_code: m.agent_claude_code,
    codex: m.agent_codex,
    cursor: m.agent_cursor,
    other: m.agent_other,
  };

  // svelte-ignore state_referenced_locally
  let agent = $state<AgentId>(agents[0]?.agent ?? "claude_code");
  // svelte-ignore state_referenced_locally
  let scope = $state<"global" | "project">(projectOnly ? "project" : "global");
  let projectPath = $state("");
  let plan = $state<Plan>();
  let removing = $state(false);
  let written = $state("");
  let error = $state("");

  const globalFile = $derived(agents.find((a) => a.agent === agent)?.global_file ?? null);
  const target = $derived<Target>(
    scope === "global" ? { scope: "global" } : { scope: "project", path: projectPath.trim() },
  );
  // What this session wrote or removed beats what the wizard found at the start.
  let changed = $state<Partial<Record<AgentId, boolean>>>({});
  const installed = $derived(
    changed[agent] ?? agents.find((a) => a.agent === agent)?.snippet_installed ?? false,
  );
  const ready = $derived(scope === "global" ? !!globalFile : !!projectPath.trim());

  async function show(remove: boolean) {
    error = written = "";
    removing = remove;
    try {
      plan = await planSnippet(agent, target, remove ? null : snippet);
    } catch (e) {
      plan = undefined;
      error = String(e);
    }
  }

  async function write() {
    if (!plan) return;
    try {
      await applySnippet(plan);
      written = m.snippet_written({ file: plan.path });
      if (scope === "global") changed[agent] = !removing;
      plan = undefined;
    } catch (e) {
      error = String(e);
    }
  }

  // A diff for another file or text is not what the user confirmed.
  $effect(() => {
    void [agent, scope, projectPath, snippet];
    plan = undefined;
  });
</script>

<div class="writer">
  <label>
    <select bind:value={agent} aria-label={m.snippet_where()}>
      {#each agents as { agent: id } (id)}
        <option value={id}>{names[id]()}</option>
      {/each}
    </select>
  </label>
  <!-- In the fixed wizard window the diff takes the text box's place: the diff shows the text. -->
  {#if !(compact && plan)}
    <label>
      {m.snippet_label()}
      <textarea rows={compact ? 14 : 10} class:fit={compact} bind:value={snippet}></textarea>
    </label>
  {/if}
  {#if hint}<p class="muted">{m.snippet_only_block()}</p>{/if}

  {#if !projectOnly}
    <label>
      <input type="radio" value="global" bind:group={scope} disabled={!globalFile} />
      {globalFile ? m.snippet_global({ file: globalFile }) : m.snippet_global_none()}
    </label>
    <label>
      <input type="radio" value="project" bind:group={scope} />
      {m.snippet_project()}
    </label>
  {/if}
  {#if scope === "global" && installed}<p role="status">{m.snippet_installed({ file: globalFile ?? "" })}</p>{/if}
  {#if scope === "project"}
    <label>
      {m.snippet_project_path()}
      <input type="text" bind:value={projectPath} />
    </label>
  {/if}

  <div class="buttons">
    <button disabled={!ready} onclick={() => show(false)}>{m.snippet_show_diff()}</button>
    <button disabled={!ready} onclick={() => show(true)}>{m.snippet_remove()}</button>
  </div>

  {#if plan}
    {#if plan.before === plan.after}
      <p>{m.snippet_no_change()}</p>
    {:else}
      <pre class={["diff", compact && "fit"]} aria-label={plan.path}>{#each plan.diff as line}<span
            class={line.kind}>{line.kind === "added" ? "+" : line.kind === "removed" ? "-" : " "} {line.text}
</span>{/each}</pre>
      <button onclick={write}>
        {removing ? m.snippet_remove_write({ file: plan.path }) : m.snippet_write({ file: plan.path })}
      </button>
    {/if}
    {#if compact}<div><button onclick={() => (plan = undefined)}>{m.snippet_edit()}</button></div>{/if}
  {/if}
  {#if written}<p role="status">{written}</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

<style>
  .writer {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  textarea,
  input[type="text"] {
    display: block;
    width: 100%;
    box-sizing: border-box;
    font: 12px/1.4 ui-monospace, monospace;
  }
  .buttons {
    display: flex;
    gap: 8px;
  }
  .diff {
    margin: 0;
    padding: 6px;
    border: 1px solid var(--border-strong);
    overflow: auto;
    max-height: 150px;
    font: 12px/1.4 ui-monospace, monospace;
  }
  textarea.fit {
    field-sizing: content;
    font-size: 11px;
    line-height: 1.3;
    resize: none;
    overflow: hidden;
  }
  .diff.fit {
    max-height: none;
    overflow: hidden;
  }
  .diff span {
    display: block;
    white-space: pre-wrap;
  }
  .added {
    background: #2da44e33;
  }
  .removed {
    background: color-mix(in srgb, var(--danger) 20%, transparent);
  }
  .muted {
    opacity: 0.7;
    margin: 0;
  }
  .error {
    color: var(--danger);
  }
</style>
