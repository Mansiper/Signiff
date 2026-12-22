  <script lang="ts">
  import { applyCodeFont, clampSize, codeFont } from "./lib/codefont.svelte";
  import { sourceBadge, stateLabels } from "./lib/badges";
  import { onMount } from "svelte";
  import { m } from "./lib/paraglide/messages.js";
  import {
    listReviews,
    deleteReview,
    markOpened,
    onOpenReview, onReviewsChanged,
    repoName,
    runAction,
    type Review,
    type Source,
  } from "./lib/reviews";
  import About from "./lib/About.svelte";
  import ReviewPane from "./lib/ReviewPane.svelte";
  import icon from "./lib/icon.png";
  import Settings from "./lib/Settings.svelte";
  import Wizard from "./lib/Wizard.svelte";
  import { watchForSmokeTest } from "./lib/smoke";
  import { sortReviews, type SortKey } from "./lib/display";
  import { appProblems, getSettings, onUpdateAvailable, saveSettings, searchReviews, updateStatus, type Settings as UserSettings } from "./lib/settings";

  let reviews = $state<Review[]>([]);
  let selectedId = $state<number>();
  let error = $state("");
  let loaded = $state(false);

  const finished = (review: Review) =>
    ["reviewed", "merged", "reverted", "closed"].includes(review.state);
  /** Showing the finished tabs instead of the inbox. */
  let archive = $state(false);
  const archived = $derived(reviews.filter(finished).length);

  let screen = $state<"reviews" | "settings" | "wizard" | "about">("reviews");
  let settings = $state<UserSettings>();
  /** Tabs, or the sortable list of everything in the inbox. */
  let view = $state<"tabs" | "list">("tabs");
  let sort = $state<SortKey>("time");
  let query = $state("");
  /** The review in the list whose deletion waits for a second click. */
  let deleting = $state<number>();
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

  /** Closes a tab: a review the user only looked at is marked reviewed (it is in the archive,
   *  and Undo is in its action history); a tab that was just finished only goes away. */
  async function closeTab(review: Review) {
    const at = shown.findIndex((r) => r.id === review.id);
    const next = shown[at + 1] ?? shown[at - 1];
    try {
      if (!finished(review)) {
        await runAction(review.id, {
          action: { kind: "mark_reviewed" },
          revision: review.revision,
          target: null,
          stash: false,
        });
      }
      if (selected?.id === review.id) {
        selectedId = next?.id;
        open(next);
      }
      await refresh();
    } catch (e) {
      error = String(e);
    }
  }

  async function remove(review: Review) {
    deleting = undefined;
    try {
      await deleteReview(review.id);
      if (selectedId === review.id) selectedId = undefined;
      await refresh();
    } catch (e) {
      error = String(e);
    }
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

  /** Shows one review, wherever the user was; the first-run wizard is not left. */
  async function openReview(id: number) {
    await refresh();
    const review = reviews.find((r) => r.id === id);
    if (!review || screen === "wizard") return;
    screen = "reviews";
    view = "tabs";
    query = "";
    hits = undefined;
    archive = finished(review);
    selectedId = id;
    await open(review);
  }

  async function focused() {
    // A missed notification is caught up as soon as the user returns.
    await refresh();
    await open(selected);
  }

  /** Tabs follow the list's order; the keys step through them. */
  function nextTab(step = 1) {
    if (shown.length < 2) return;
    const at = shown.findIndex((r) => r.id === selected?.id);
    const next = shown[(at + step + shown.length) % shown.length];
    selectedId = next.id;
    open(next);
  }

  function keydown(event: KeyboardEvent) {
    if (zoomKey(event)) return;
    const target = event.target instanceof Element ? event.target : null;
    if (
      (event.ctrlKey || event.metaKey) &&
      !event.altKey &&
      event.key.toLowerCase() === "w" &&
      screen === "reviews" &&
      view === "tabs" &&
      !archive &&
      selected &&
      !target?.closest("input, textarea, select, [contenteditable], dialog")
    ) {
      event.preventDefault();
      closeTab(selected);
      return;
    }
    // Alt+Tab (and Ctrl+Tab) change the tab, Shift goes back. Windows keeps Alt+Tab for itself,
    // so there Ctrl+Tab is the one that reaches the app.
    if (
      event.key === "Tab" &&
      (event.altKey || event.ctrlKey) &&
      !(event.altKey && event.ctrlKey) &&
      !event.metaKey &&
      screen === "reviews" &&
      view === "tabs"
    ) {
      event.preventDefault();
      nextTab(event.shiftKey ? -1 : 1);
      return;
    }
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
    applyCodeFont(settings);
  });

  let zoomSave: ReturnType<typeof setTimeout> | undefined;
  /** Ctrl +/-/0 and Ctrl+wheel change the code size; the setting is saved after a pause. */
  function zoom(size: number) {
    const next = clampSize(size);
    if (next === codeFont.size) return;
    codeFont.size = next;
    clearTimeout(zoomSave);
    zoomSave = setTimeout(async () => {
      if (!settings) return;
      try {
        const saved = { ...settings, code_font_size: next };
        await saveSettings(saved);
        settings = saved;
      } catch (e) {
        error = String(e);
      }
    }, 400);
  }

  function zoomKey(event: KeyboardEvent): boolean {
    if (!(event.ctrlKey || event.metaKey) || event.altKey) return false;
    if (event.key === "+" || event.key === "=") zoom(codeFont.size + 1);
    else if (event.key === "-" || event.key === "_") zoom(codeFont.size - 1);
    else if (event.key === "0") zoom(12);
    else return false;
    event.preventDefault();
    return true;
  }

  $effect(() => {
    const wheel = (event: WheelEvent) => {
      if (!event.ctrlKey) return;
      event.preventDefault();
      zoom(codeFont.size + (event.deltaY < 0 ? 1 : -1));
    };
    window.addEventListener("wheel", wheel, { passive: false });
    return () => window.removeEventListener("wheel", wheel);
  });

  $effect(() => {
    document.documentElement.dataset.theme = settings?.theme ?? "system";
  });

  let problems = $state<string[]>([]);
  let showProblems = $state(false);
  let newVersion = $state<string>();

  onMount(() => {
    appProblems().then((list) => (problems = list ?? []), () => {});
    updateStatus().then((status) => (newVersion = status?.version ?? undefined), () => {});
    const unlistenUpdate = onUpdateAvailable((version) => (newVersion = version));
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
    const unlistenOpen = onOpenReview(openReview);
    return () => {
      void unlisten.then((stop) => stop());
      void unlistenOpen.then((stop) => stop());
      void unlistenUpdate.then((stop) => stop());
    };
  });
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
  {:else if screen === "about"}
    <About onclose={() => (screen = "reviews")} />
  {:else if screen === "settings" && settings}
    <Settings
      {settings}
      onsaved={(next) => (settings = next)}
      onwizard={() => (screen = "wizard")}
      onclose={() => (screen = "reviews")}
    />
  {:else}
  {@const showTabs =
    !(view === "list" && shown.length) && !(hits && shown.length === 0) && !!selected && shown.length > 0}
  <div class="top">
    {#if !showTabs && view !== "list"}
    <span class="brand">
      <img class="logo" src={icon} width="28" height="28" alt="" />
      <strong>{m.app_name()}</strong>
    </span>
    {/if}
    {#if showTabs}
    <div class="tabs" role="tablist" aria-label={m.inbox()}>
      {#each shown as review (review.id)}
        <div class="tab">
        <button
          role="tab"
          aria-selected={review.id === selected.id}
          onclick={() => {
            selectedId = review.id;
            open(review);
          }}
          onauxclick={(event) => {
            if (event.button === 1 && !archive) closeTab(review);
          }}
        >
          <span class="dot" class:on={review.state === "unread"} aria-hidden="true"></span>
          <span class="title">
            <span class="repo">{repoName(review.repo)} ·</span>
            {review.title}
          </span>
          {#if review.significant}
            <span class="count" title={m.progress({ viewed: review.viewed, total: review.significant })}>
              {review.viewed}/{review.significant}
            </span>
          {/if}
        </button>
        {#if !archive}
          <button
            class="close"
            aria-label="{m.close_tab()}: {review.title}"
            title="{m.close_tab_hint()} (Ctrl+W)"
            onclick={() => closeTab(review)}
          >
            ×
          </button>
        {/if}
        </div>
      {/each}
    </div>
    {/if}
    <span class="spacer"></span>
    {#if archive}
      <input
        type="search"
        placeholder={m.search_archive()}
        aria-label={m.search_archive()}
        bind:value={query}
      />
    {/if}
    <button
      class="plain icon"
      aria-label={view === "tabs" ? m.view_list() : m.view_tabs()}
      title={view === "tabs" ? m.view_list() : m.view_tabs()}
      onclick={() => (view = view === "tabs" ? "list" : "tabs")}
    >
      <svg viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
        <path d="M3 5h14M3 10h14M3 15h14" />
      </svg>
    </button>
    {#if archived || archive}
      <button class="plain archive" aria-pressed={archive} onclick={toggleArchive}>
        {m.archive({ count: archived })}
      </button>
    {/if}
    {#if newVersion}
      <button
        class="plain icon update"
        aria-label={m.update_icon({ version: newVersion })}
        title={m.update_icon_title({ version: newVersion })}
        onclick={() => (screen = "settings")}
      >
        <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M12 4v11M7 11l5 5 5-5M5 20h14" />
        </svg>
      </button>
    {/if}
    {#if problems.length}
      <button
        class="plain"
        aria-label={m.problems_icon()}
        title={m.problems_icon()}
        onclick={() => (showProblems = !showProblems)}>⚠</button>
    {/if}
    <button
      class="plain icon"
      aria-label={m.about()}
      title={m.about()}
      onclick={() => (screen = "about")}
    >
      <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true">
        <circle cx="12" cy="12" r="9" />
        <path d="M12 11v5" />
        <circle cx="12" cy="7.8" r="0.6" fill="currentColor" />
      </svg>
    </button>
    {#if settings}
      <button
        class="plain icon"
        aria-label={m.settings()}
        title={m.settings()}
        onclick={() => (screen = "settings")}
      >
        <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="3" />
          <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
        </svg>
      </button>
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
          <th></th>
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
            <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
            <td
              class="remove"
              onclick={(event) => event.stopPropagation()}
              onkeydown={(event) => event.stopPropagation()}
            >
              {#if deleting === review.id}
                <span class="muted">{m.delete_confirm()}</span>
                <button class="danger" onclick={() => remove(review)}>{m.delete_yes()}</button>
                <button onclick={() => (deleting = undefined)}>{m.cancel()}</button>
              {:else}
                <button title={m.delete_review_title()} onclick={() => (deleting = review.id)}>
                  {m.delete_review()}
                </button>
              {/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  {:else if hits && shown.length === 0}
    <p class="empty-search">{m.search_none()}</p>
  {:else if selected && shown.length}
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
    font: 14px/1.45 Inter, system-ui, "Segoe UI", sans-serif;
    background: var(--bg);
    color: var(--text);
  }

  /* Shared look: soft surfaces, thin borders, rounded controls. `:where` keeps these easy to
     override in a component. */
  :global(:where(button)) {
    padding: 6px 14px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--surface);
    color: inherit;
    font: inherit;
    cursor: pointer;
  }
  :global(:where(button:hover:not(:disabled))) {
    background: var(--hover);
  }
  :global(:where(button:disabled)) {
    opacity: 0.45;
    cursor: default;
  }
  :global(:where(input:not([type="checkbox"]):not([type="radio"]), select, textarea)) {
    padding: 5px 9px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--surface);
    color: inherit;
    font: inherit;
  }
  :global(:where(input[type="checkbox"], input[type="radio"], progress)) {
    accent-color: var(--accent);
  }
  :global(:where(dialog)) {
    border: 1px solid var(--border-strong);
    border-radius: 12px;
    background: var(--bg);
    color: var(--text);
  }
  :global(:where(dialog)::backdrop) {
    background: #0008;
  }
  :global(:focus-visible) {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  /* Themes: `data-theme` is set on <html> from the settings; the diff colours follow them. */
  :global(:root) {
    color-scheme: light dark;
    --link: #0969da;
    --danger: #d1242f;
    --warn: #9a6700;
    --accent: #3a72b0;
    --on-accent: #fff;
    --bg: light-dark(#ffffff, #0e1014);
    --surface: light-dark(#f6f8fa, #151820);
    --surface-2: light-dark(#eef1f5, #1b1f29);
    --border: light-dark(#e1e5ea, #232832);
    --border-strong: light-dark(#cdd3db, #343b48);
    --hover: light-dark(#e9edf2, #20242e);
    --text: light-dark(#1b1f24, #e8eaee);
    --muted: light-dark(#5d6775, #8d95a3);
    --radius: 8px;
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
    --accent: #5b8cff;
    --on-accent: #fff;
  }
  @media (prefers-color-scheme: dark) {
    :global(:root[data-theme="system"]) {
      --link: #58a6ff;
      --danger: #ff7b72;
      --warn: #d4a72c;
      --accent: #5b8cff;
    }
  }
  :global(:root[data-theme="high_contrast"]) {
    color-scheme: dark;
    --link: #71b7ff;
    --danger: #ff9492;
    --warn: #f2cc60;
    --accent: #71b7ff;
    --on-accent: #000;
    --bg: #000;
    --surface: #0d0d0d;
    --surface-2: #1a1a1a;
    --border: #5c5c5c;
    --border-strong: #8a8a8a;
    --hover: #262626;
    --text: #fff;
    --muted: #c4c4c4;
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
    flex: 0 1 auto;
    min-width: 0;
    gap: 8px;
    overflow-x: auto;
  }

  .tab {
    position: relative;
    display: flex;
    flex: 0 1 480px;
    min-width: 0;
  }

  .tabs [role="tab"] {
    display: flex;
    align-items: center;
    gap: 10px;
    flex: 1;
    min-width: 0;
    padding: 7px 34px 7px 14px;
    border: 1px solid transparent;
    border-radius: 6px;
    background: none;
    color: var(--muted);
    text-align: left;
  }

  .tabs .close {
    position: absolute;
    top: 50%;
    right: 6px;
    transform: translateY(-50%);
    width: 22px;
    height: 22px;
    padding: 0;
    border: 0;
    border-radius: 4px;
    background: none;
    color: var(--muted);
    font-size: 16px;
    line-height: 1;
  }

  .tabs .close:hover {
    background: var(--border);
    color: var(--text);
  }

  .tabs .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 10%;
    background: var(--border-strong);
  }

  .tabs .dot.on {
    background: var(--accent);
  }

  .tabs .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .tabs .count {
    flex: none;
    font-size: 12px;
  }

  .tabs button[aria-selected="true"] {
    background: color-mix(in srgb, var(--accent) 16%, var(--bg));
    border-color: var(--accent);
    color: var(--text);
    font-weight: 600;
    box-shadow: 0 1px 6px color-mix(in srgb, var(--accent) 30%, transparent);
  }

  .tabs button[aria-selected="true"] .dot {
    background: var(--accent);
  }

  .tabs button[aria-selected="false"]:hover {
    background: var(--surface);
  }

  .top {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: flex-start;
    gap: 6px;
    padding: 12px 20px;
    border-bottom: 1px solid var(--border);
  }

  .spacer {
    flex: 1;
  }

  .logo {
    border-radius: 7px;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-right: 12px;
    font-size: 16px;
  }

  .top input[type="search"] {
    width: 240px;
  }

  button.plain {
    flex: none;
    padding: 4px 12px;
    border: 0;
    background: none;
    color: var(--muted);
    font-size: 13px;
  }

  button.plain[aria-pressed="true"] {
    background: var(--surface-2);
    color: var(--text);
  }

  button.plain.icon.update {
    color: var(--accent);
  }
  button.plain.icon {
    padding: 6px;
    border-radius: 8px;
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
    border-bottom: 1px solid var(--border);
  }

  .list .remove {
    white-space: nowrap;
    text-align: right;
  }

  .list .remove button {
    padding: 2px 10px;
    font-size: 12px;
  }

  .list .remove .danger {
    border-color: var(--danger);
    color: var(--danger);
  }

  .list tbody tr {
    cursor: pointer;
  }

  .list tr.current {
    background: var(--hover);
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
  .unread {
    color: var(--accent);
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
    border-radius: var(--radius);
  }
  .problems p {
    margin: 4px 0;
    white-space: pre-wrap;
  }
</style>
