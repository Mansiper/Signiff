<script lang="ts">
  import { onMount } from "svelte";
  import { m } from "./lib/paraglide/messages.js";
  import {
    listReviews,
    markOpened,
    onReviewsChanged,
    repoName,
    type Review,
    type Source,
  } from "./lib/reviews";
  import ReviewPane from "./lib/ReviewPane.svelte";

  let reviews = $state<Review[]>([]);
  let selectedId = $state<number>();
  let error = $state("");
  let loaded = $state(false);

  const finished = (review: Review) =>
    ["reviewed", "merged", "reverted", "closed"].includes(review.state);
  /** Showing the finished tabs instead of the inbox. */
  let archive = $state(false);
  const archived = $derived(reviews.filter(finished).length);
  // A tab finished just now stays until the user leaves it, with its undo at hand.
  const shown = $derived(reviews.filter((r) => r.id === selectedId || finished(r) === archive));
  // The open tab stays open when new reviews arrive above it.
  const selected = $derived(reviews.find((r) => r.id === selectedId) ?? shown[0]);

  function toggleArchive() {
    archive = !archive;
    selectedId = reviews.find((r) => finished(r) === archive)?.id;
  }

  async function refresh() {
    try {
      reviews = await listReviews();
      selectedId ??= reviews.find((r) => finished(r) === archive)?.id;
      error = "";
    } catch (e) {
      error = String(e);
    }
    loaded = true;
  }

  /** Takes the unread dot from a tab the user is looking at. */
  async function open(review: Review | undefined) {
    if (review?.state !== "unread") return;
    try {
      await markOpened(review.id);
      await refresh();
    } catch (e) {
      error = String(e);
    }
  }

  async function focused() {
    // A missed notification is caught up as soon as the user returns.
    await refresh();
    await open(selected);
  }

  onMount(() => {
    // Started hidden in the tray, nothing has been seen yet.
    refresh().then(() => {
      if (document.hasFocus()) open(selected);
    });
    const unlisten = onReviewsChanged(refresh);
    return () => void unlisten.then((stop) => stop());
  });

  function sourceBadge(source: Source): string {
    switch (source.kind) {
      case "pr":
        return m.source_pr({ number: source.number });
      case "branch":
        return m.source_branch();
      case "worktree":
        return m.source_worktree();
      case "range":
        return m.source_range();
      case "uncommitted":
        return m.source_uncommitted();
    }
  }

  const stateLabels: Record<string, () => string> = {
    unread: m.state_unread,
    in_review: m.state_in_review,
    reviewed: m.state_reviewed,
    merged: m.state_merged,
    reverted: m.state_reverted,
    closed: m.state_closed,
    sent_back: m.state_sent_back,
  };
</script>

<svelte:window onfocus={focused} />

<!-- Agent text is untrusted: it is only ever rendered as plain text. -->
<main>
  {#if error}
    <p class="error" role="alert">{m.load_failed()} {error}</p>
  {/if}

  {#if archived || archive}
    <button class="archive" aria-pressed={archive} onclick={toggleArchive}>
      {m.archive({ count: archived })}
    </button>
  {/if}

  {#if selected}
    <div class="tabs" role="tablist" aria-label={m.inbox()}>
      {#each shown as review (review.id)}
        <button
          role="tab"
          aria-selected={review.id === selected.id}
          onclick={() => {
            selectedId = review.id;
            open(review);
          }}
        >
          <span class="repo">
            {#if review.state === "unread"}<span class="unread" aria-hidden="true">●</span>{/if}
            {repoName(review.repo)}
          </span>
          <span class="title">{review.title}</span>
          <span class="badges">
            <span class="badge">{sourceBadge(review.source)}</span>
            <span class="badge">{stateLabels[review.state]?.() ?? review.state}</span>
            {#if review.significant}
              <span title={m.progress({ viewed: review.viewed, total: review.significant })}>
                {review.viewed} / {review.significant}
              </span>
            {/if}
          </span>
        </button>
      {/each}
    </div>

    {#key selected.id}
      <ReviewPane review={selected} onviewed={refresh} />
    {/key}
  {:else if loaded && !error}
    <div class="empty">
      <h1>{m.empty_title()}</h1>
      <p>{m.empty_hint()}</p>
    </div>
  {/if}
</main>

<style>
  :global(body) {
    margin: 0;
    font: 14px/1.4 system-ui, sans-serif;
    color-scheme: light dark;
  }

  main {
    display: flex;
    flex-direction: column;
    height: 100vh;
  }

  .tabs {
    display: flex;
    flex: none;
    overflow-x: auto;
    border-bottom: 1px solid #8886;
  }

  button {
    display: flex;
    flex-direction: column;
    flex: 0 0 220px;
    padding: 6px 10px;
    border: 0;
    border-right: 1px solid #8884;
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  button[aria-selected="true"] {
    background: #8883;
  }

  button.archive {
    flex: none;
    align-self: flex-end;
    padding: 2px 10px;
    border: 0;
    font-size: 12px;
  }

  .repo,
  .title {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .repo,
  .badges {
    font-size: 12px;
    opacity: 0.7;
  }

  .badges {
    display: flex;
    gap: 6px;
  }

  .badge {
    border: 1px solid #8886;
    border-radius: 4px;
    padding: 0 4px;
  }

  .unread {
    color: #0969da;
  }

  .empty,
  .error {
    padding: 0 20px;
  }

  h1 {
    font-size: 18px;
  }

  .empty {
    text-align: center;
    margin-top: 20vh;
  }

  .error {
    color: #d1242f;
  }
</style>
