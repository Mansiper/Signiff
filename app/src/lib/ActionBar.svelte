<script lang="ts">
  import { m } from "./paraglide/messages.js";
  import ConflictView from "./ConflictView.svelte";
  import {
    actionBar,
    isWebLink,
    openLink,
    prStatus,
    runAction,
    runPrAction,
    undoAction,
    type Action,
    type ActionBarState,
    type ActionKind,
    type DirtyTree,
    type HistoryEntry,
    type MergeMethod,
    type Outcome,
    type PrAction,
    type PrActionKind,
    type PrOutcome,
    type PrStatus,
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
    /** The reviewed branch, once the bar knows it (`null` for sources without one). */
    onbranch?: (branch: string | null) => void;
  }
  let { review, revision, old, onchanged, onload, onhandoff, onbranch }: Props = $props();

  const labels: Record<ActionKind, () => string> = {
    merge: m.action_merge,
    rebase: m.action_rebase,
    delete_branch: m.action_delete_branch,
    revert: m.action_revert,
    commit: m.action_commit,
    discard: m.action_discard,
    mark_reviewed: m.action_mark_reviewed,
    close: m.action_close,
    pr_merge: m.action_pr_merge,
    pr_update_branch: m.action_pr_update_branch,
    pr_close: m.action_pr_close,
    pr_revert_pr: m.action_pr_revert_pr,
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
  const prStates: Record<PrStatus["pr"]["state"], () => string> = {
    open: m.pr_open,
    closed: m.pr_closed,
    merged: m.pr_merged,
  };
  const cis: Record<PrStatus["ci"], () => string> = {
    none: m.ci_none,
    pending: m.ci_pending,
    failing: m.ci_failing,
    passing: m.ci_passing,
  };
  const stateOnly: ActionKind[] = ["mark_reviewed", "close"];
  const confirmed: ActionKind[] = ["merge", "rebase", "delete_branch", "revert", "discard"];

  /** What is waiting for the user's answer. */
  type Pending =
    | { type: "confirm"; kind: ActionKind }
    | { type: "pr"; kind: PrActionKind }
    | { type: "undo"; entry: HistoryEntry }
    | { type: "dirty"; trees: DirtyTree[]; retry: () => void };

  let bar = $state<ActionBarState>();
  /** The "more" menu closes on a click anywhere else, on Esc and after a choice in it. */
  let menuOpen = $state(false);
  let menu = $state<HTMLDetailsElement>();
  function outside(event: MouseEvent) {
    if (menuOpen && menu && !menu.contains(event.target as Node)) menuOpen = false;
  }
  let pending = $state<Pending>();
  let busy = $state(false);
  let notice = $state<"stashed" | "moved">();
  let error = $state("");
  let method = $state<MergeMethod>("merge");
  let remember = $state(false);
  let removeWorktree = $state(false);
  let pr = $state<PrStatus>();
  let prError = $state("");
  /** How a merged pull request is reverted: a commit here, or a pull request on GitHub. */
  let revertMode = $state<"local" | "pr">("local");

  const id = $derived(review.id);
  $effect(() => onbranch?.(bar?.branch ?? null));
  const isPr = $derived(review.source.kind === "pr");
  /** The few actions shown as buttons; the rest wait in the "more" menu. */
  const shownKinds: ActionKind[] = ["mark_reviewed", "commit", "merge"];
  const listed = $derived(
    bar ? bar.actions.filter((kind) => !(isPr && (kind === "revert" || kind === "close"))) : [],
  );
  const visible = $derived(shownKinds.filter((kind) => listed.includes(kind)));
  const hidden = $derived(listed.filter((kind) => !shownKinds.includes(kind)));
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
    if (review.source.kind === "pr") {
      try {
        pr = await prStatus(reviewId);
        prError = "";
      } catch (e) {
        pr = undefined;
        prError = String(e);
      }
    }
  }

  /** The buttons of the pull request itself, which GitHub carries out. */
  const prKinds = $derived.by((): PrActionKind[] => {
    if (!pr) return [];
    if (pr.pr.state !== "open") return [];
    const kinds: PrActionKind[] = ["pr_merge"];
    if (pr.pr.mergeable_state === "behind") kinds.push("pr_update_branch");
    kinds.push("pr_close");
    return kinds;
  });
  const merged = $derived(pr?.pr.state === "merged");

  function choosePr(kind: PrActionKind) {
    notice = undefined;
    error = "";
    method = bar?.merge_method ?? "merge";
    remember = false;
    pending = { type: "pr", kind };
  }

  function buildPr(kind: PrActionKind): PrAction {
    switch (kind) {
      case "pr_merge":
        return { kind: "merge", method, remember };
      case "pr_update_branch":
        return { kind: "update_branch" };
      case "pr_close":
        return { kind: "close" };
      default:
        return { kind: "revert_pr" };
    }
  }

  async function performPr(kind: PrActionKind) {
    const action = buildPr(kind);
    pending = undefined;
    notice = undefined;
    error = "";
    busy = true;
    try {
      const result: PrOutcome = await runPrAction(review.id, {
        action,
        revision,
        target: pr?.pr.base_ref ?? null,
      });
      if (result.outcome === "moved") notice = "moved";
      else if (result.outcome === "blocked") error = result.reason;
      else {
        revertUrl = result.url ?? "";
        onchanged();
      }
    } catch (e) {
      error = String(e);
      onchanged();
    }
    await refresh(review.id);
    busy = false;
  }

  /** The pull request a revert opened. */
  let revertUrl = $state("");

  function revert() {
    if (revertMode === "pr") choosePr("pr_revert_pr");
    else choose("revert");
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
      : ({ kind } as Action);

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

  function prQuestion(kind: PrActionKind): string {
    const names = { number: String(pr?.pr.number ?? ""), base: pr?.pr.base_ref ?? "" };
    switch (kind) {
      case "pr_merge":
        return m.confirm_pr_merge({ ...names, method: methods[method]() });
      case "pr_update_branch":
        return m.confirm_pr_update_branch(names);
      case "pr_close":
        return m.confirm_pr_close(names);
      default:
        return m.confirm_pr_revert(names);
    }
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

<svelte:window
  onfocus={() => refresh(review.id)}
  onclick={outside}
  onkeydown={(event) => event.key === "Escape" && (menuOpen = false)}
/>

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
      {:else if pending.type === "pr"}
        {@const kind = pending.kind}
        <p id="question">{prQuestion(kind)}</p>
        {#if kind === "pr_merge"}
          <label>
            {m.method()}
            <select bind:value={method}>
              {#each Object.entries(methods) as [value, label] (value)}
                <option {value}>{label()}</option>
              {/each}
            </select>
          </label>
          <label><input type="checkbox" bind:checked={remember} /> {m.remember_method()}</label>
        {/if}
        <p>
          <button onclick={() => performPr(kind)}>{m.confirm()}</button>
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

  {#if revertUrl}
    <p class="notice" role="status">
      {m.revert_pr_opened()}
      {#if isWebLink(revertUrl)}
        <button onclick={() => openLink(revertUrl)}>{revertUrl}</button>
      {:else}
        {revertUrl}
      {/if}
    </p>
  {/if}
  {#if isPr}
    <p class="notice pr" aria-label={m.pr_status()}>
      {#if pr}
        <span>{m.pr_state({ number: String(pr.pr.number), state: prStates[pr.pr.state]() })}</span>
        · <span>{m.pr_ci({ ci: cis[pr.ci]() })}</span>
        {#if pr.protection.protected}
          · <span>{m.pr_protected({ base: pr.pr.base_ref })}</span>
        {/if}
        {#if pr.pr.state === "open" && !pr.merge.allowed && pr.merge.reason}
          · <span class="blocked" role="status">{m.pr_merge_blocked({ reason: pr.merge.reason })}</span>
        {/if}
      {:else if prError}
        <span class="error" role="alert">{m.pr_unavailable({ error: prError })}</span>
      {:else}
        {m.pr_loading()}
      {/if}
    </p>
  {/if}

  <footer aria-label={m.actions()}>
    {#each prKinds.filter((kind) => kind === "pr_merge") as kind (kind)}
      {@const blocked = !pr?.merge.allowed}
      <button
        class="primary"
        disabled={busy || old || blocked}
        title={old ? m.latest_revision_only() : blocked ? (pr?.merge.reason ?? undefined) : undefined}
        onclick={() => choosePr(kind)}
      >
        {labels[kind]()}
      </button>
    {/each}
    {#each visible as kind (kind)}
      <button
        data-action={kind}
        disabled={busy || (old && !stateOnly.includes(kind))}
        title={old && !stateOnly.includes(kind)
          ? m.latest_revision_only()
          : kind === "mark_reviewed"
            ? `${labels[kind]()} (r)`
            : undefined}
        onclick={() => choose(kind)}
      >
        {labels[kind]()}
      </button>
    {/each}
    <details class="more" bind:open={menuOpen} bind:this={menu}>
      <summary aria-label={m.actions()} title={m.actions()}>⋯</summary>
      <div class="menu" onclick={() => setTimeout(() => (menuOpen = false))} role="presentation">
        {#each prKinds.filter((kind) => kind !== "pr_merge") as kind (kind)}
          <button
            disabled={busy || old}
            title={old ? m.latest_revision_only() : undefined}
            onclick={() => choosePr(kind)}
          >
            {labels[kind]()}
          </button>
        {/each}
        {#if merged || (isPr && bar.actions.includes("revert"))}
          <select aria-label={m.revert_how()} bind:value={revertMode} disabled={busy}>
            <option value="local">{m.revert_local()}</option>
            <option value="pr">{m.revert_as_pr()}</option>
          </select>
          <button
            disabled={busy || old || !(revertMode === "local" ? bar.actions.includes("revert") : merged)}
            title={old ? m.latest_revision_only() : undefined}
            onclick={revert}
          >
            {m.action_revert_pr_merge()}
          </button>
        {/if}
        {#each hidden as kind (kind)}
          <button
            data-action={kind}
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
          <details class="history">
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
      </div>
    </details>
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
    justify-content: flex-end;
  }

  footer button[data-action="commit"],
  footer button[data-action="merge"],
  footer button.primary {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--on-accent);
  }

  footer > button,
  summary {
    padding: 9px 18px;
  }

  .more {
    position: relative;
    margin: 0;
    max-height: none;
    overflow: visible;
  }

  .more > summary {
    list-style: none;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--surface);
    cursor: pointer;
    line-height: 1.45;
  }

  .more > summary::-webkit-details-marker {
    display: none;
  }

  .menu {
    position: absolute;
    right: 0;
    z-index: 10;
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 6px;
    min-width: 220px;
    margin-top: 6px;
    padding: 8px;
    border: 1px solid var(--border-strong);
    border-radius: 12px;
    background: var(--bg);
    box-shadow: 0 8px 24px #0006;
  }

  .menu button {
    text-align: left;
  }

  .history {
    max-height: 30vh;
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

  .dialog {
    max-height: 40vh;
    overflow: auto;
    padding: 4px 16px;
    margin-top: 8px;
    border: 1px solid var(--border-strong);
    border-radius: 12px;
    background: var(--surface);
  }

  .dialog label {
    display: block;
    margin-bottom: 4px;
  }

  .notice {
    margin: 6px 0 0;
    text-align: right;
  }

  details {
    text-align: left;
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
    color: var(--danger);
  }

  .pr {
    font-size: 13px;
  }

  .blocked {
    color: var(--warn);
  }
</style>
