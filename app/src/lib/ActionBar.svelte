<script lang="ts">
  import { m } from "./paraglide/messages.js";
  import ConflictView from "./ConflictView.svelte";
  import {
    actionBar,
    runAction,
    undoAction,
    type Action,
    type ActionBarState,
    type ActionKind,
    type DirtyTree,
    type HistoryEntry,
    type MergeMethod,
    type Outcome,
    type Review,
  } from "./reviews";

  interface Props {
    review: Review;
    /** The revision on screen; 0 without a diff. */
    revision: number;
    /** An older revision is on screen: the repository cannot be acted on from it. */
    old: boolean;
    onchanged: () => void;
    onload: () => void;
    /** The user wants to hand the conflict to the agent. */
    onhandoff?: () => void;
  }
  let { review, revision, old, onchanged, onload, onhandoff }: Props = $props();

  const labels: Record<ActionKind, () => string> = {
    merge: m.action_merge,
    rebase: m.action_rebase,
    delete_branch: m.action_delete_branch,
    revert: m.action_revert,
    commit: m.action_commit,
    discard: m.action_discard,
    mark_reviewed: m.action_mark_reviewed,
    close: m.action_close,
  };
  const methods: Record<MergeMethod, () => string> = {
    merge: m.method_merge,
    squash: m.method_squash,
    rebase: m.method_rebase,
  };
  const results: Record<HistoryEntry["result"], () => string> = {
    done: m.result_done,
    undone: m.result_undone,
    conflict: m.result_conflict,
    failed: m.result_failed,
    pending: m.result_pending,
  };
  const stateOnly: ActionKind[] = ["mark_reviewed", "close"];
  const confirmed: ActionKind[] = ["merge", "rebase", "delete_branch", "revert", "discard"];

  /** What is waiting for the user's answer. */
  type Pending =
    | { type: "confirm"; kind: ActionKind }
    | { type: "undo"; entry: HistoryEntry }
    | { type: "dirty"; trees: DirtyTree[]; retry: () => void };

  let bar = $state<ActionBarState>();
  let pending = $state<Pending>();
  let busy = $state(false);
  let notice = $state<"stashed" | "moved">();
  let error = $state("");
  let method = $state<MergeMethod>("merge");
  let remember = $state(false);
  let removeWorktree = $state(false);

  const id = $derived(review.id);
  const version = $derived(`${review.state}:${review.revision}:${review.updated_at}`);
  $effect(() => {
    void version;
    refresh(id);
  });

  async function refresh(reviewId: number) {
    try {
      bar = await actionBar(reviewId);
    } catch (e) {
      error = String(e);
    }
  }

  function choose(kind: ActionKind) {
    notice = undefined;
    error = "";
    method = bar!.merge_method;
    remember = false;
    removeWorktree = false;
    if (confirmed.includes(kind)) pending = { type: "confirm", kind };
    else run(kind, false);
  }

  /** `target` is what the confirmation named, even if the bar has been reloaded since. */
  function run(kind: ActionKind, stash: boolean, target = targetOf(kind), action = build(kind)) {
    perform(
      () => runAction(review.id, { action, revision, target, stash }),
      () => run(kind, true, target, action),
    );
  }

  const targetOf = (kind: ActionKind) =>
    (kind === "delete_branch" ? bar!.branch : bar!.target) ?? null;

  const build = (kind: ActionKind): Action =>
    kind === "merge"
      ? { kind, method, remember, remove_worktree: removeWorktree }
      : { kind };

  function undo(entry: HistoryEntry, stash: boolean) {
    perform(
      () => undoAction(review.id, entry.id, stash),
      () => undo(entry, true),
    );
  }

  async function perform(call: () => Promise<Outcome>, retry: () => void) {
    pending = undefined;
    notice = undefined;
    error = "";
    busy = true;
    try {
      const result = await call();
      if (result.outcome === "dirty") {
        pending = { type: "dirty", trees: result.trees, retry };
      } else if (result.outcome === "moved") {
        notice = "moved";
      } else if (result.outcome === "done") {
        if (result.stashed) notice = "stashed";
        onchanged();
      }
    } catch (e) {
      error = String(e);
      onchanged();
    }
    await refresh(review.id);
    busy = false;
  }

  function question(kind: ActionKind): string {
    const { branch, target, range } = bar!;
    const names = { branch: branch ?? "", target: target ?? "" };
    switch (kind) {
      case "merge":
        return m.confirm_merge({ ...names, method: methods[method]() });
      case "rebase":
        return m.confirm_rebase(names);
      case "delete_branch":
        return m.confirm_delete(names);
      case "revert":
        return m.confirm_revert({ ...names, range: range ?? "" });
      default:
        return m.confirm_discard(names);
    }
  }
</script>

<svelte:window onfocus={() => refresh(review.id)} />

{#if bar}
  {#if bar.conflict}
    <ConflictView conflict={bar.conflict} {onhandoff} handoffDisabled={busy || old} />
  {/if}

  {#if pending}
    <div class="dialog" role="alertdialog" aria-labelledby="question">
      {#if pending.type === "confirm"}
        <p id="question">{question(pending.kind)}</p>
        {#if pending.kind === "merge"}
          <label>
            {m.method()}
            <select bind:value={method}>
              {#each Object.entries(methods) as [value, label] (value)}
                <option {value}>{label()}</option>
              {/each}
            </select>
          </label>
          <label><input type="checkbox" bind:checked={remember} /> {m.remember_method()}</label>
          {#if bar.removable_worktree}
            <label>
              <input type="checkbox" bind:checked={removeWorktree} />
              {m.remove_worktree({ path: bar.removable_worktree })}
            </label>
          {/if}
        {/if}
        {@const kind = pending.kind}
        <p>
          <button onclick={() => run(kind, false)}>{m.confirm()}</button>
          <button onclick={() => (pending = undefined)}>{m.cancel()}</button>
        </p>
      {:else if pending.type === "undo"}
        {@const entry = pending.entry}
        <p id="question">
          {entry.target
            ? m.confirm_undo({ action: labels[entry.kind](), target: entry.target })
            : m.confirm_undo_review({ action: labels[entry.kind]() })}
        </p>
        <p>
          <button onclick={() => undo(entry, false)}>{m.confirm()}</button>
          <button onclick={() => (pending = undefined)}>{m.cancel()}</button>
        </p>
      {:else}
        {@const retry = pending.retry}
        <p id="question">{m.dirty()}</p>
        {#each pending.trees as tree (tree.path)}
          <p class="path">{tree.path}</p>
          <ul>
            {#each tree.files as file (file.path)}
              <li>{file.status} {file.path}</li>
            {/each}
          </ul>
        {/each}
        <p class="muted">{m.dirty_hint()}</p>
        <p>
          <button onclick={retry}>{m.stash_and_continue()}</button>
          <button onclick={() => (pending = undefined)}>{m.cancel()}</button>
        </p>
      {/if}
    </div>
  {/if}

  {#if notice === "moved"}
    <p class="notice" role="status">
      {m.source_moved()}
      <button
        onclick={() => {
          notice = undefined;
          onload();
        }}
      >
        {m.load_revision()}
      </button>
    </p>
  {:else if notice === "stashed"}
    <p class="notice" role="status">{m.stashed()}</p>
  {/if}
  {#if error}
    <p class="notice error" role="alert">{error}</p>
  {/if}

  <footer aria-label={m.actions()}>
    {#each bar.actions as kind (kind)}
      <button
        disabled={busy || (old && !stateOnly.includes(kind))}
        title={old && !stateOnly.includes(kind) ? m.latest_revision_only() : undefined}
        onclick={() => choose(kind)}
      >
        {labels[kind]()}
      </button>
    {/each}
    {#if bar.undo}
      {@const entry = bar.undo}
      <button disabled={busy} onclick={() => (pending = { type: "undo", entry })}>
        {m.action_undo({ action: labels[entry.kind]() })}
      </button>
    {/if}
    {#if bar.history.length}
      <details>
        <summary>{m.history()}</summary>
        <ul>
          {#each bar.history as entry (entry.id)}
            <li>
              {new Date(entry.created_at * 1000).toLocaleString()} · {labels[entry.kind]()}
              {entry.target} · {results[entry.result]()}
              {#if entry.backup_ref}<code>{entry.backup_ref}</code>{/if}
            </li>
          {/each}
        </ul>
      </details>
    {/if}
  </footer>
{:else if error}
  <p class="notice error" role="alert">{error}</p>
{/if}

<style>
  footer {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
    padding: 6px 20px;
    border-top: 1px solid #8884;
  }

  button {
    border: 1px solid #8886;
    border-radius: 4px;
    background: none;
    color: inherit;
    font: inherit;
    cursor: pointer;
  }

  button:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .dialog {
    max-height: 40vh;
    overflow: auto;
    padding: 0 20px;
    border-top: 2px solid #bf8700;
  }

  .dialog label {
    display: block;
    margin-bottom: 4px;
  }

  .notice {
    margin: 4px 0;
    padding: 0 20px;
  }

  details {
    margin-left: auto;
    font-size: 12px;
    max-height: 20vh;
    overflow: auto;
  }

  details ul {
    margin: 4px 0;
  }

  code,
  .path,
  li {
    overflow-wrap: anywhere;
  }

  .muted {
    opacity: 0.6;
  }

  .error {
    color: #d1242f;
  }
</style>
