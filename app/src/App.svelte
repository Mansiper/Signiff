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
  import Settings from "./lib/Settings.svelte";
  import Wizard from "./lib/Wizard.svelte";
  import { watchForSmokeTest } from "./lib/smoke";
  import { sortReviews, type SortKey } from "./lib/display";
  import { appProblems, getSettings, searchReviews, type Settings as UserSettings } from "./lib/settings";

  let reviews = $state<Review[]>([]);
  let selectedId = $state<number>();
  let error = $state("");
  let loaded = $state(false);

  const finished = (review: Review) =>
    ["reviewed", "merged", "reverted", "closed"].includes(review.state);
  /** Showing the finished tabs instead of the inbox. */
  let archive = $state(false);
  const archived = $derived(reviews.filter(finished).length);

  let screen = $state<"reviews" | "settings" | "wizard">("reviews");
  let settings = $state<UserSettings>();
  /** Tabs, or the sortable list of everything in the inbox. */
  let view = $state<"tabs" | "list">("tabs");
  let sort = $state<SortKey>("time");
  let query = $state("");
  /** Ids matching the search, or undefined without a search. */
  let hits = $state<Set<number>>();

  // The newest search wins, whatever order the answers come in.
  let searches = 0;
  $effect(() => {
    const text = query.trim();
    const mine = ++searches;
    if (!text) {
      hits = undefined;
      return;
    }
    searchReviews(text).then(
      (ids) => mine === searches && (hits = new Set(ids)),
      (e) => mine === searches && (error = String(e)),
    );
  });

  // A tab finished just now stays until the user leaves it, with its undo at hand.
  const shown = $derived(
    sortReviews(
      reviews.filter(
        (r) =>
          (r.id === selectedId && !hits) ||
          (finished(r) === archive && (!hits || hits.has(r.id))),
      ),
      view === "list" ? sort : "time",
    ),
  );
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

  /** Tabs follow the list's order; the keys step through them. */
  function nextTab() {
    if (shown.length < 2) return;
    const at = shown.findIndex((r) => r.id === selected?.id);
    const next = shown[(at + 1) % shown.length];
    selectedId = next.id;
    open(next);
  }

  function keydown(event: KeyboardEvent) {
    const target = event.target instanceof Element ? event.target : null;
    if (
      event.ctrlKey ||
      event.metaKey ||
      event.altKey ||
      screen !== "reviews" ||
      target?.closest("input, textarea, select, [contenteditable], dialog")
    ) {
      return;
    }
    if (event.key === "t") nextTab();
  }

  $effect(() => {
    document.documentElement.dataset.theme = settings?.theme ?? "system";
  });

  let problems = $state<string[]>([]);
  let showProblems = $state(false);

  onMount(() => {
    appProblems().then((list) => (problems = list ?? []), () => {});
    watchForSmokeTest().catch(() => {});
    getSettings().then(
      (loaded) => {
        settings = loaded ?? undefined;
        if (loaded && !loaded.onboarded) screen = "wizard";
      },
      () => {},
    );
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

<svelte:window onfocus={focused} onkeydown={keydown} />

<!-- Agent text is untrusted: it is only ever rendered as plain text. -->
<main>
  {#if error}
    <p class="error" role="alert">{m.load_failed()} {error}</p>
  {/if}

  {#if screen === "wizard" && settings}
    <Wizard
      {settings}
      ondone={(next) => {
        settings = next;
        screen = "reviews";
      }}
    />
  {:else if screen === "settings" && settings}
    <Settings
      {settings}
      onsaved={(next) => (settings = next)}
      onwizard={() => (screen = "wizard")}
      onclose={() => (screen = "reviews")}
    />
  {:else}
  <div class="top">
    {#if archive}
      <input
        type="search"
        placeholder={m.search_archive()}
        aria-label={m.search_archive()}
        bind:value={query}
      />
    {/if}
    <span class="switch">
      <button class="plain" aria-pressed={view === "tabs"} onclick={() => (view = "tabs")}>
        {m.view_tabs()}
      </button>
      <button class="plain" aria-pressed={view === "list"} onclick={() => (view = "list")}>
        {m.view_list()}
      </button>
    </span>
    {#if archived || archive}
      <button class="plain archive" aria-pressed={archive} onclick={toggleArchive}>
        {m.archive({ count: archived })}
      </button>
    {/if}
    {#if problems.length}
      <button
        class="plain"
        aria-label={m.problems_icon()}
        title={m.problems_icon()}
        onclick={() => (showProblems = !showProblems)}>⚠</button>
    {/if}
    {#if settings}
      <button class="plain" onclick={() => (screen = "settings")}>{m.settings()}</button>
    {/if}
  </div>
  {#if showProblems}
    <section class="problems" role="alert">
      <strong>{m.problems_title()}</strong>
      {#each problems as problem}<p>{problem}</p>{/each}
      <button class="plain" onclick={() => (showProblems = false)}>{m.problems_close()}</button>
    </section>
  {/if}

  {#if view === "list" && shown.length}
    <table class="list">
      <thead>
        <tr>
          <th><button class="plain" aria-pressed={sort === "time"} onclick={() => (sort = "time")}>{m.sort_time()}</button></th>
          <th><button class="plain" aria-pressed={sort === "repo"} onclick={() => (sort = "repo")}>{m.sort_repo()}</button></th>
          <th>{m.column_title()}</th>
          <th>{m.column_source()}</th>
          <th><button class="plain" aria-pressed={sort === "state"} onclick={() => (sort = "state")}>{m.sort_state()}</button></th>
        </tr>
      </thead>
      <tbody>
        {#each shown as review (review.id)}
          <tr
            class:current={review.id === selected?.id}
            tabindex="0"
            onclick={() => {
              selectedId = review.id;
              view = "tabs";
              open(review);
            }}
            onkeydown={(event) => {
              if (event.key === "Enter") {
                selectedId = review.id;
                view = "tabs";
                open(review);
              }
            }}
          >
            <td>{new Date(review.updated_at * 1000).toLocaleString()}</td>
            <td>{repoName(review.repo)}</td>
            <td>
              {#if review.state === "unread"}<span class="unread" aria-hidden="true">●</span>{/if}
              {review.title}
            </td>
            <td>{sourceBadge(review.source)}</td>
            <td>{stateLabels[review.state]?.() ?? review.state}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {:else if hits && shown.length === 0}
    <p class="empty-search">{m.search_none()}</p>
  {:else if selected && shown.length}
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
  {/if}
</main>

<style>
  :global(body) {
    margin: 0;
    font: 14px/1.4 system-ui, sans-serif;
  }

  /* Themes: `data-theme` is set on <html> from the settings; the diff colours follow them. */
  :global(:root) {
    color-scheme: light dark;
    --link: #0969da;
    --danger: #d1242f;
    --warn: #9a6700;
    --accent: #3a72b0;
    --on-accent: #fff;
    --add-mark: rgba(51, 153, 51, 0.55);
    --del-mark: rgba(204, 51, 51, 0.55);
    --add-line: rgba(51, 153, 51, 0.1);
    --add-word: rgba(51, 153, 51, 0.25);
    --del-line: rgba(204, 51, 51, 0.1);
    --del-word: rgba(204, 51, 51, 0.25);
  }
  :global(:root[data-theme="light"]) {
    color-scheme: light;
  }
  :global(:root[data-theme="dark"]) {
    color-scheme: dark;
    --link: #58a6ff;
    --danger: #ff7b72;
    --warn: #d4a72c;
    --accent: #2f5f9e;
  }
  @media (prefers-color-scheme: dark) {
    :global(:root[data-theme="system"]) {
      --link: #58a6ff;
      --danger: #ff7b72;
      --warn: #d4a72c;
      --accent: #2f5f9e;
    }
  }
  :global(:root[data-theme="high_contrast"]) {
    color-scheme: dark;
    --link: #71b7ff;
    --danger: #ff9492;
    --warn: #f2cc60;
    --accent: #71b7ff;
    --on-accent: #000;
    --add-mark: rgba(51, 153, 51, 0.9);
    --del-mark: rgba(204, 51, 51, 0.9);
    --add-line: rgba(51, 153, 51, 0.25);
    --add-word: rgba(51, 153, 51, 0.55);
    --del-line: rgba(204, 51, 51, 0.25);
    --del-word: rgba(204, 51, 51, 0.55);
  }
  :global(:root[data-theme="high_contrast"] body) {
    background: #000;
    color: #fff;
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

  .top {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: flex-end;
    gap: 6px;
    padding: 2px 10px;
  }

  .top input[type="search"] {
    margin-right: auto;
  }

  button.plain {
    flex: none;
    padding: 2px 10px;
    border: 0;
    font-size: 12px;
  }

  button.plain[aria-pressed="true"] {
    background: #8883;
  }

  .switch {
    display: flex;
  }

  .list {
    width: 100%;
    border-collapse: collapse;
    overflow: auto;
  }

  .list th,
  .list td {
    padding: 4px 10px;
    text-align: left;
    border-bottom: 1px solid #8884;
  }

  .list tbody tr {
    cursor: pointer;
  }

  .list tr.current {
    background: #8883;
  }

  .empty-search {
    padding: 0 20px;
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
    color: var(--danger);
  }
  .problems {
    margin: 4px 0;
    padding: 6px 10px;
    border: 1px solid var(--danger);
  }
  .problems p {
    margin: 4px 0;
    white-space: pre-wrap;
  }
</style>
