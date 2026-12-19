<script lang="ts" module>
  import { allKinds, type Filters, type Order } from "./display";

  /** What the user chose in each tab, kept while the app runs. */
  interface TabView {
    order?: Order;
    showWhitespace: boolean;
    filters: Filters;
  }
  const tabs = new Map<number, TabView>();
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import { m } from "./paraglide/messages.js";
  import {
    counts,
    isSignificantRow,
    isStepRow,
    neighbour,
    progress,
    rowOf,
    rows,
    sections,
    treeCompare,
    type Kind,
    type Row,
  } from "./display";
  import { getSettings, saveSettings } from "./settings";
  import ActionBar from "./ActionBar.svelte";
  import FeedbackHistory from "./FeedbackHistory.svelte";
  import HunkDiff from "./HunkDiff.svelte";
  import SendBackDialog from "./SendBackDialog.svelte";
  import {
    getChanges,
    getRevision,
    isWebLink,
    loadRevision,
    newVersion,
    openLink,
    setComment,
    setViewed,
    type DiffFile,
    type FeedbackKind,
    type Hunk,
    type Review,
    type Revision,
  } from "./reviews";

  interface Props {
    review: Review;
    /** Called when the tab's progress or state changes. */
    onviewed: () => void;
  }
  let { review, onviewed }: Props = $props();

  let revision = $state<Revision | null>(null);
  let selected = $state<number>();
  /** The changes between two revisions, shown instead of the review. */
  let compare = $state<{ from: number; to?: number; files: DiffFile[] }>();
  let moved = $state(false);
  let error = $state("");
  let linkError = $state("");
  let loaded = $state(false);
  let expanded = $state<Record<string, boolean>>({});
  // The default comes from the settings; a switch in the toolbar changes the setting itself.
  let split = $state(false);
  let cursor = $state<string>();
  let pane = $state<HTMLElement>();
  /** Text of the inline comments being written; a key means that hunk is being edited. */
  let drafts = $state<Record<string, string>>({});
  let sendBack = $state<FeedbackKind>();

  // The component is recreated for every tab, so the initial value is enough.
  // svelte-ignore state_referenced_locally
  const tab = tabs.get(review.id) ?? { showWhitespace: false, filters: { ...allKinds } };
  // svelte-ignore state_referenced_locally
  tabs.set(review.id, tab);
  let chosenOrder = $state(tab.order);
  let showWhitespace = $state(tab.showWhitespace);
  let filters = $state({ ...tab.filters });
  $effect(() => {
    Object.assign(tab, { order: chosenOrder, showWhitespace, filters: { ...filters } });
  });

  const files = $derived(revision?.files ?? []);
  const steps = $derived(revision?.reading_order ?? []);
  const order = $derived<Order>(steps.length === 0 ? "tree" : (chosenOrder ?? "reading"));
  const list = $derived(sections(files, steps, order, showWhitespace, filters));
  const diffRows = $derived(rows(list, revision?.groups ?? []));
  const count = $derived(counts(files, showWhitespace));
  const viewed = $derived(progress(files, showWhitespace));
  const commentCount = $derived(
    files.reduce((total, file) => total + file.hunks.filter((hunk) => hunk.comment).length, 0),
  );
  const sendable = $derived(
    !!revision && !["merged", "reverted", "closed"].includes(review.state),
  );
  const isOld = $derived(!!revision && revision.number !== revision.revisions.at(-1)?.number);
  const compared = $derived(sections(compare?.files ?? [], [], "tree", showWhitespace, allKinds));

  const kinds: [Kind, () => string][] = [
    ["significant", m.significant],
    ["refactor", m.refactor],
    ["unexplained", m.unexplained],
  ];
  const noiseLabel = {
    lock: m.noise_lock,
    generated: m.noise_generated,
    binary: m.noise_binary,
    ignored: m.noise_ignored,
  };

  // Reload for a new revision or another choice in the selector, not for every refresh of
  // the inbox: that would rebuild the diff under the user.
  const id = $derived(review.id);
  const version = $derived(`${review.revision}:${review.updated_at}`);
  let request = 0;
  $effect(() => {
    void version;
    load(id, selected);
  });

  async function load(id: number, number?: number) {
    const current = ++request;
    try {
      const [next, head] = await Promise.all([getRevision(id, number), newVersion(id)]);
      if (current !== request) return;
      revision = next;
      moved = head !== null;
      error = "";
    } catch (e) {
      if (current !== request) return;
      error = String(e);
    }
    loaded = true;
  }

  async function checkMoved() {
    try {
      moved = (await newVersion(review.id)) !== null;
    } catch {
      // The load error, if any, is already shown.
    }
  }

  async function loadNewRevision() {
    try {
      await loadRevision(review.id);
      selected = undefined;
      compare = undefined;
      moved = false;
      onviewed();
    } catch (e) {
      error = String(e);
    }
  }

  /** An action changed the repository or the review. */
  function changed() {
    selected = undefined;
    compare = undefined;
    onviewed();
    checkMoved();
  }

  async function showChanges(from: number, to?: number) {
    try {
      const changed = await getChanges(review.id, from, to);
      const plain = changed.map((file) => ({
        ...file,
        hunks: file.hunks.map((hunk) => ({ ...hunk, annotation: null, viewed: false })),
      }));
      compare = { from, to, files: plain };
      error = "";
    } catch (e) {
      error = String(e);
    }
  }

  function select(number: number) {
    compare = undefined;
    const latest = revision?.revisions.at(-1)?.number;
    selected = number === latest ? undefined : number;
  }

  async function follow(link: string) {
    try {
      await openLink(link);
    } catch (e) {
      linkError = String(e);
    }
  }

  async function toggleViewed(hunk: Hunk) {
    hunk.viewed = !hunk.viewed;
    try {
      await setViewed(review.id, revision!.number, hunk.id, hunk.viewed);
      onviewed();
    } catch (e) {
      hunk.viewed = !hunk.viewed;
      error = String(e);
    }
  }

  async function saveComment(hunk: Hunk) {
    const text = drafts[hunk.id].trim() || null;
    try {
      await setComment(review.id, revision!.number, hunk.id, text);
      hunk.comment = text;
      delete drafts[hunk.id];
    } catch (e) {
      error = String(e);
    }
  }

  async function removeComment(hunk: Hunk) {
    try {
      await setComment(review.id, revision!.number, hunk.id, null);
      hunk.comment = null;
    } catch (e) {
      error = String(e);
    }
  }

  /** The feedback is saved: the comments in it are gone from the hunks. */
  async function sent() {
    await load(review.id, selected);
    changed();
  }

  /** An unverified refactor is open until the user closes it. */
  const isOpen = (key: string, warning = false) => expanded[key] ?? warning;

  const mappingText = (mapping: [string, string][]) =>
    mapping.map(([from, to]) => `${from} → ${to}`).join(", ");

  function jump(hunkId: string | undefined, path: string) {
    const key = hunkId
      ? rowOf(diffRows, hunkId)
      : diffRows.find((row) => "file" in row && row.file.path === path)?.key;
    if (!key) return;
    expanded[key] = true;
    const target = [...pane!.querySelectorAll<HTMLElement>("[data-row]")].find(
      (element) => element.dataset.row === key,
    );
    target?.scrollIntoView?.({ block: "start" });
  }

  const fileName = (path: string) => path.split("/").pop()!;
  const folderName = (path: string) => path.split("/").slice(0, -1).join("/");
  const title = (file: DiffFile) =>
    file.old_path ? `${file.old_path} → ${file.path}` : file.path;

  async function setSplit(value: boolean) {
    split = value;
    try {
      const settings = await getSettings();
      if (settings) await saveSettings({ ...settings, split_view: value });
    } catch (e) {
      error = String(e);
    }
  }

  onMount(() => {
    getSettings().then(
      (settings) => (split = settings?.split_view ?? false),
      () => {},
    );
  });

  /** Moves the keyboard cursor to a row and brings it into view. */
  function goTo(row: Row | undefined) {
    if (!row) return;
    cursor = row.key;
    if (row.type === "hunk") expanded[row.key] = true;
    const target = [...pane!.querySelectorAll<HTMLElement>("[data-row]")].find(
      (element) => element.dataset.row === row.key,
    );
    target?.scrollIntoView?.({ block: "start" });
  }

  function keydown(event: KeyboardEvent) {
    const target = event.target instanceof Element ? event.target : null;
    if (
      event.ctrlKey ||
      event.metaKey ||
      event.altKey ||
      sendBack ||
      !pane ||
      compare ||
      target?.closest("input, textarea, select, [contenteditable], dialog")
    ) {
      return;
    }
    switch (event.key) {
      case "j":
        goTo(neighbour(diffRows, isSignificantRow, cursor, 1));
        break;
      case "k":
        goTo(neighbour(diffRows, isSignificantRow, cursor, -1));
        break;
      case "n":
        goTo(neighbour(diffRows, isStepRow, cursor, 1));
        break;
      case "v": {
        const row = diffRows.find((r) => r.key === cursor);
        if (row?.type === "hunk") toggleViewed(row.hunk);
        break;
      }
      case "r":
        // The action bar owns the rules for when a review can be marked reviewed.
        document
          .querySelector<HTMLButtonElement>('[data-action="mark_reviewed"]:not(:disabled)')
          ?.click();
        break;
    }
  }
</script>

<svelte:window onfocus={checkMoved} onkeydown={keydown} />

{#snippet hunkView(hunk: Hunk, annotated: boolean)}
  <div class="hunk" class:unexplained={annotated && !hunk.annotation}>
    <div class="code">
      <div class="range">{hunk.header}</div>
      <HunkDiff {hunk} {split} />
    </div>
    {#if annotated}
      <aside class="annotation">
        {#if hunk.annotation}
          <p class="what">{hunk.annotation.what}</p>
          {#if hunk.annotation.why}
            <p class="why">{hunk.annotation.why}</p>
          {/if}
          {#if hunk.annotation.from_previous}
            <p class="muted">{m.from_previous()}</p>
          {/if}
          {@const check = hunk.annotation.verification}
          {#if check?.status === "format"}
            <p class="verified">{m.verified_format()}</p>
          {:else if check?.status === "moved"}
            <p class="verified">
              {(check.direction === "to" ? m.verified_moved_to : m.verified_moved_from)({
                path: check.path,
              })}
              <button class="link" onclick={() => jump(check.hunk_id, check.path)}>
                {m.go_to_hunk()}
              </button>
            </p>
          {:else if check?.status === "rename"}
            <p class="verified">{m.verified_rename({ mapping: mappingText(check.mapping) })}</p>
          {:else if check?.status === "unverified"}
            <p class="label warning-text">{m.unverified()}</p>
          {:else if check?.status === "unsupported"}
            <p class="muted">{m.unsupported()}</p>
          {/if}
        {:else}
          <p class="label">{m.no_explanation()}</p>
        {/if}
        <label>
          <input type="checkbox" checked={hunk.viewed} onchange={() => toggleViewed(hunk)} />
          {m.viewed()}
        </label>
        {#if hunk.id in drafts}
          <textarea
            rows="3"
            aria-label={m.comment_label({ header: hunk.header })}
            bind:value={drafts[hunk.id]}
          ></textarea>
          <button onclick={() => saveComment(hunk)}>{m.comment_save()}</button>
          <button onclick={() => delete drafts[hunk.id]}>{m.cancel()}</button>
        {:else if hunk.comment}
          <p class="mine">{hunk.comment}</p>
          <button onclick={() => (drafts[hunk.id] = hunk.comment ?? "")}>{m.comment_edit()}</button>
          <button onclick={() => removeComment(hunk)}>{m.comment_remove()}</button>
        {:else}
          <button onclick={() => (drafts[hunk.id] = "")}>{m.comment_add()}</button>
        {/if}
      </aside>
    {/if}
  </div>
{/snippet}

{#snippet collapsed(key: string, label: string, note: string, warning = false)}
  {@const open = isOpen(key, warning)}
  <button
    class="collapsed"
    class:warning
    aria-expanded={open}
    onclick={() => (expanded[key] = !open)}
  >
    <span aria-hidden="true">{open ? "▾" : "▸"}</span>
    <span>{label}</span>
    <span class="muted">{note}</span>
  </button>
{/snippet}

{#snippet changeList(entries: (typeof list)[number]["files"])}
  {#each entries as { file, hunks }, index (file.path)}
    {#if order === "tree" && folderName(file.path) && (index === 0 || folderName(entries[index - 1].file.path) !== folderName(file.path))}
      <li class="folder">{folderName(file.path)}/</li>
    {/if}
    <li class:nested={order === "tree" && folderName(file.path)}>
      <button class="link" title={title(file)} onclick={() => jump(hunks[0]?.id, file.path)}>
        {order === "tree" ? fileName(file.path) : file.path}
      </button>
      {#each hunks as hunk (hunk.id)}
        <button
          class="dot {hunk.annotation?.kind ?? 'unexplained'}"
          class:seen={hunk.viewed}
          aria-label="{file.path} {hunk.header}"
          title={hunk.annotation?.what ?? m.no_explanation()}
          onclick={() => jump(hunk.id, file.path)}
        ></button>
      {/each}
    </li>
  {/each}
{/snippet}

<article>
  <header>
    <h1>{review.title}</h1>
    <p class="summary">{review.summary}</p>
    <p class="meta">
      {#if review.link && isWebLink(review.link)}
        <!-- The whole address is the label: the user sees where it goes. -->
        <button class="url link" onclick={() => follow(review.link!)}>{review.link}</button>
      {:else if review.link}
        <span class="url">{review.link}</span>
      {/if}
      {#if review.agent_name}<span>{review.agent_name}</span>{/if}
      <time>{new Date(review.updated_at * 1000).toLocaleString()}</time>
      {#if revision}
        <label>
          {m.revision()}
          <select
            value={revision.number}
            onchange={(event) => select(Number(event.currentTarget.value))}
          >
            {#each revision.revisions as item (item.number)}
              <option value={item.number}>{item.number} · {item.head_sha.slice(0, 7)}</option>
            {/each}
          </select>
        </label>
        {#if revision.number > 1}
          <button onclick={() => showChanges(revision!.number - 1, revision!.number)}>
            {m.since_previous()}
          </button>
        {/if}
      {/if}
    </p>
    {#if moved && revision}
      <p class="banner" role="status">
        {m.new_version()}
        <button onclick={() => showChanges(revision!.revisions.at(-1)!.number)}>
          {m.show_changes()}
        </button>
        <button onclick={loadNewRevision}>{m.load_revision()}</button>
      </p>
    {/if}
    {#if error}
      <p class="error" role="alert">{m.load_failed()} {error}</p>
    {/if}
    {#if linkError}
      <p class="error" role="alert">{m.link_failed()} {linkError}</p>
    {/if}
  </header>

  {#if revision}
    <div class="toolbar">
      {#if !compare}
        {#each kinds as [kind, label] (kind)}
          <button
            class="filter {kind}"
            aria-pressed={filters[kind]}
            onclick={() => (filters[kind] = !filters[kind])}
          >
            {label()} {count[kind]}
          </button>
        {/each}
        <span>{m.progress({ viewed: viewed.viewed, total: viewed.total })}</span>
      {/if}
      <label>
        <input type="checkbox" bind:checked={showWhitespace} />
        {m.show_whitespace()}
      </label>
      {#if sendable}
        <button
          class="send-back"
          disabled={isOld}
          title={isOld ? m.latest_revision_only() : undefined}
          onclick={() => (sendBack = "comments")}
        >
          {commentCount ? m.send_back_count({ count: commentCount }) : m.send_back()}
        </button>
      {/if}
      <span class="switch">
        <button aria-pressed={!split} onclick={() => setSplit(false)}>{m.unified()}</button>
        <button aria-pressed={split} onclick={() => setSplit(true)}>{m.split()}</button>
      </span>
    </div>

    {#if compare}
      <div class="diffs compare">
        <p class="banner">
          {compare.to
            ? m.comparing_revisions({ from: compare.from, to: compare.to })
            : m.comparing_current({ from: compare.from })}
          <button onclick={() => (compare = undefined)}>{m.back()}</button>
        </p>
        {#each compared.flatMap((section) => section.files) as { file, hunks } (file.path)}
          {#if file.noise || hunks.length === 0}
            {@render collapsed(
              `compare-${file.path}`,
              title(file),
              file.noise ? noiseLabel[file.noise]() : m.no_content_changes(),
            )}
          {:else}
            <h2>{title(file)}</h2>
          {/if}
          {#if (!file.noise && hunks.length) || expanded[`compare-${file.path}`]}
            {#each hunks as hunk (hunk.id)}
              {@render hunkView(hunk, false)}
            {/each}
          {/if}
        {:else}
          <p class="muted">{m.nothing_to_show()}</p>
        {/each}
      </div>
    {:else}
      <div class="body">
        <nav aria-label={m.changes()}>
          {#if steps.length}
            <span class="switch">
              <button aria-pressed={order === "reading"} onclick={() => (chosenOrder = "reading")}>
                {m.reading_order()}
              </button>
              <button aria-pressed={order === "tree"} onclick={() => (chosenOrder = "tree")}>
                {m.directory_tree()}
              </button>
            </span>
          {/if}
          {#each list as section, index (index)}
            {#if order === "reading"}
              <h3>
                {section.step
                  ? `${section.step.number}. ${section.step.title}`
                  : m.other_changes()}
              </h3>
              {#if section.step?.note}<p class="muted">{section.step.note}</p>{/if}
            {/if}
            <ul>{@render changeList(section.files)}</ul>
          {/each}
        </nav>

        <div class="diffs" bind:this={pane}>
          {#each diffRows as row (row.key)}
            <section data-row={row.key} class:cursor={cursor === row.key}>
              {#if row.type === "step"}
                <h2 class="step">
                  {row.number ? `${row.number}. ${row.title}` : m.other_changes()}
                </h2>
                {#if row.note}<p class="muted">{row.note}</p>{/if}
              {:else if row.type === "file"}
                <h2>{title(row.file)}</h2>
              {:else if row.type === "hunk"}
                {@render hunkView(row.hunk, true)}
              {:else if row.type === "refactor"}
                {@render collapsed(
                  row.key,
                  row.title,
                  row.places > 1 ? m.places({ count: row.places }) : "",
                  row.warning,
                )}
                {#if isOpen(row.key, row.warning)}
                  {#each row.members as { file, hunk } (hunk.id)}
                    <p class="muted path">{file.path}</p>
                    {@render hunkView(hunk, true)}
                  {/each}
                {/if}
              {:else}
                {@render collapsed(
                  row.key,
                  title(row.file),
                  row.file.noise
                    ? noiseLabel[row.file.noise]()
                    : row.file.status === "renamed"
                      ? m.renamed()
                      : m.no_content_changes(),
                )}
                {#if expanded[row.key]}
                  {#each row.hunks as hunk (hunk.id)}
                    {@render hunkView(hunk, true)}
                  {/each}
                {/if}
              {/if}
            </section>
          {:else}
            <p class="muted">{m.nothing_to_show()}</p>
          {/each}
        </div>
      </div>
    {/if}
  {:else if loaded && !error}
    <p class="muted notice">{m.no_diff()}</p>
  {/if}

  <FeedbackHistory {review} />

  {#if sendBack && revision}
    <SendBackDialog
      {review}
      revision={revision.number}
      kind={sendBack}
      onsent={sent}
      onclose={() => (sendBack = undefined)}
    />
  {/if}

  <ActionBar
    {review}
    revision={revision?.number ?? 0}
    old={isOld}
    onchanged={changed}
    onload={loadNewRevision}
    onhandoff={() => (sendBack = "conflict")}
  />
</article>

<style>
  section.cursor {
    outline: 2px solid #0969da66;
    outline-offset: 2px;
  }

  article {
    display: flex;
    flex-direction: column;
    min-height: 0;
    flex: 1;
  }

  header,
  .toolbar,
  .notice {
    padding: 0 20px;
  }

  h1 {
    font-size: 18px;
    margin: 10px 0 4px;
  }

  h2 {
    font-size: 13px;
    margin: 16px 0 6px;
    overflow-wrap: anywhere;
  }

  h2.step {
    font-size: 15px;
  }

  h3 {
    font-size: 13px;
    margin: 10px 0 2px;
  }

  .summary,
  h1,
  h3,
  .url,
  .what,
  .why,
  .collapsed span,
  nav p {
    overflow-wrap: anywhere;
  }

  .summary,
  .what,
  .why {
    white-space: pre-wrap;
  }

  .meta,
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    align-items: center;
  }

  .meta {
    font-size: 12px;
    margin: 4px 0;
  }

  span.url {
    user-select: all;
  }

  button.url {
    color: var(--link);
    text-decoration: underline;
  }

  .toolbar {
    padding-block: 6px;
    border-block: 1px solid #8884;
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

  button[aria-pressed="true"] {
    background: #8884;
  }

  .banner {
    background: #bf87002a;
    border-radius: 4px;
    padding: 4px 8px;
  }

  .body {
    display: flex;
    min-height: 0;
    flex: 1;
  }

  nav {
    flex: 0 0 240px;
    overflow: auto;
    padding: 8px 12px;
    border-right: 1px solid #8884;
  }

  ul {
    list-style: none;
    margin: 4px 0;
    padding: 0;
  }

  li {
    overflow-wrap: anywhere;
  }

  .nested {
    padding-left: 12px;
  }

  .folder {
    opacity: 0.7;
  }

  button.link {
    border: 0;
    padding: 0;
    text-align: left;
  }

  button.dot {
    width: 10px;
    height: 10px;
    padding: 0;
    margin-left: 3px;
    border-radius: 50%;
    border: 2px solid #0969da;
    background: #0969da;
  }

  button.dot.refactor {
    border-color: #8888;
    background: #8888;
  }

  button.dot.unexplained {
    border-color: #bf8700;
    background: #bf8700;
  }

  button.dot.seen {
    background: none;
  }

  .diffs {
    flex: 1;
    min-width: 0;
    overflow: auto;
    padding: 0 12px 40px;
  }

  .hunk {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 260px;
    border: 1px solid #8884;
    border-radius: 4px;
    margin-bottom: 8px;
  }

  .compare .hunk {
    grid-template-columns: minmax(0, 1fr);
  }

  .hunk.unexplained {
    border-color: #bf8700;
    box-shadow: inset 3px 0 #bf8700;
  }

  .code {
    min-width: 0;
  }

  .range,
  .path {
    font: 11px ui-monospace, monospace;
    opacity: 0.6;
    padding: 2px 6px;
  }

  .annotation {
    border-left: 1px solid #8884;
    padding: 4px 10px;
    font-size: 13px;
  }

  .annotation p {
    margin: 2px 0 6px;
  }

  .why {
    opacity: 0.8;
  }

  .annotation textarea {
    display: block;
    box-sizing: border-box;
    width: 100%;
    margin-bottom: 4px;
    font: inherit;
  }

  .mine {
    border-left: 2px solid #bf8700;
    padding-left: 6px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .send-back {
    margin-left: auto;
  }

  .label {
    color: #bf8700;
    font-weight: 600;
  }

  .warning-text {
    color: var(--warn);
  }

  .verified {
    color: #1a7f37;
  }

  .collapsed.warning {
    border-color: var(--warn);
    color: var(--warn);
  }

  .collapsed {
    display: flex;
    gap: 8px;
    width: 100%;
    margin-bottom: 8px;
    padding: 4px 8px;
    text-align: left;
    opacity: 0.8;
  }

  .muted {
    opacity: 0.6;
  }

  .error {
    color: #d1242f;
  }
</style>
