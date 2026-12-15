<script lang="ts">
  import { onMount } from "svelte";
  import { m } from "./lib/paraglide/messages.js";
  import { listReviews, onReviewsChanged, repoName, sourceLabel, type Review } from "./lib/reviews";

  let reviews = $state<Review[]>([]);
  let selectedId = $state<number>();
  let error = $state("");
  let loaded = $state(false);

  // The open tab stays open when new reviews arrive above it.
  const selected = $derived(reviews.find((r) => r.id === selectedId) ?? reviews[0]);

  async function refresh() {
    try {
      reviews = await listReviews();
      selectedId ??= reviews[0]?.id;
      error = "";
    } catch (e) {
      error = String(e);
    }
    loaded = true;
  }

  onMount(() => {
    refresh();
    const unlisten = onReviewsChanged(refresh);
    return () => void unlisten.then((stop) => stop());
  });
</script>

<!-- A missed notification is caught up as soon as the user returns. -->
<svelte:window onfocus={refresh} />

<!-- Agent text is untrusted: it is only ever rendered as plain text. -->
<main>
  {#if error}
    <p class="error" role="alert">{m.load_failed()} {error}</p>
  {/if}

  {#if selected}
    <div class="tabs" role="tablist" aria-label={m.inbox()}>
      {#each reviews as review (review.id)}
        <button
          role="tab"
          aria-selected={review.id === selected.id}
          onclick={() => (selectedId = review.id)}
        >
          {#if review.state === "unread"}
            <span class="dot" role="img" aria-label={m.unread()}></span>
          {/if}
          <span class="repo">{repoName(review.repo)}</span>
          <span class="title">{review.title}</span>
          <span class="badge">{sourceLabel(review.source)}</span>
        </button>
      {/each}
    </div>

    <article>
      <header>
        <h1>{selected.title}</h1>
        <p class="summary">{selected.summary}</p>
        <p class="meta">
          <span>{selected.repo}</span>
          <span>{sourceLabel(selected.source)}</span>
          {#if selected.agent_name}<span>{m.agent()}: {selected.agent_name}</span>{/if}
          <time>{new Date(selected.updated_at * 1000).toLocaleString()}</time>
          {#if selected.link}<span>{selected.link}</span>{/if}
        </p>
      </header>
    </article>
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

  .tabs {
    display: flex;
    overflow-x: auto;
    border-bottom: 1px solid #8886;
  }

  button {
    display: grid;
    grid-template-columns: auto 1fr;
    column-gap: 6px;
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

  .dot {
    align-self: center;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: #2f81f7;
  }

  .repo,
  .title,
  .badge {
    grid-column: 2;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .repo,
  .badge,
  .meta {
    font-size: 12px;
    opacity: 0.7;
  }

  header,
  .empty,
  .error {
    padding: 0 20px;
  }

  h1 {
    font-size: 18px;
  }

  .summary,
  .title {
    overflow-wrap: anywhere;
  }

  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 14px;
  }

  .empty {
    text-align: center;
    margin-top: 20vh;
  }

  .error {
    color: #d1242f;
  }
</style>
