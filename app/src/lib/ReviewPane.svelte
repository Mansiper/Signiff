<script lang="ts" module>
  import { allKinds, bounds, extend, preview, room, truncate, wholeFile, type Filters, type More, type Order } from "./display";

  /** What the user chose in each tab, kept while the app runs. */
  interface TabView {
    order?: Order;
    bySteps?: boolean;
    showWhitespace: boolean;
    filters: Filters;
    /** Hunks (by ID) whose changes the user collapsed. */
    folded?: Record<string, boolean>;
  }
  const tabs = new Map<number, TabView>();
</script>

<script lang="ts">
  import { onMount, tick } from "svelte";
  import { m } from "./paraglide/messages.js";
  import {
    counts,
    isShown,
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
  import { sourceBadge, stateLabels } from "./badges";
  import ActionBar from "./ActionBar.svelte";
  import FeedbackHistory from "./FeedbackHistory.svelte";
  import HunkDiff from "./HunkDiff.svelte";
  import SendBackDialog from "./SendBackDialog.svelte";
  import {
    fileLines,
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
  /** The diff pane (every step and block of the review) fills the whole window; `f`, Esc. */
  let fullscreen = $state(false);
  let pane = $state<HTMLElement>();
  /** Text of the inline comments being written; a key means that hunk is being edited. */
  let drafts = $state<Record<string, string>>({});
  let sendBack = $state<FeedbackKind>();
  /** The reviewed branch, as the action bar reports it. */
  let branch = $state<string | null>(null);

  // The component is recreated for every tab, so the initial value is enough.
  // svelte-ignore state_referenced_locally
  const tab = tabs.get(review.id) ?? { showWhitespace: false, filters: { ...allKinds } };
  // svelte-ignore state_referenced_locally
  tabs.set(review.id, tab);
  let chosenOrder = $state(tab.order);
  let bySteps = $state(tab.bySteps ?? false);
  let stepNo = $state(0);
  let showWhitespace = $state(tab.showWhitespace);
  let filters = $state({ ...tab.filters });
  let folded = $state<Record<string, boolean>>({ ...tab.folded });
  /** Big files (by path) the user asked to see in full. */
  let shownAll = $state<Record<string, boolean>>({});
  $effect(() => {
    Object.assign(tab, { order: chosenOrder, bySteps, showWhitespace, filters: { ...filters }, folded: { ...folded } });
  });

  const files = $derived(revision?.files ?? []);
  const steps = $derived(revision?.reading_order ?? []);
  const order = $derived<Order>(steps.length === 0 ? "tree" : (chosenOrder ?? "reading"));
  const list = $derived(sections(files, steps, order, showWhitespace, filters));
  const diffRows = $derived(rows(list, revision?.groups ?? []));
  /** Where each step starts in `diffRows`; steps need the reading order. */
  const stepStarts = $derived(
    diffRows.flatMap((row, index) => (row.type === "step" ? [index] : [])),
  );
  const stepping = $derived(bySteps && order === "reading" && stepStarts.length > 0);
  const stepIndex = $derived(Math.min(stepNo, Math.max(stepStarts.length - 1, 0)));
  const shownRows = $derived(
    stepping ? diffRows.slice(stepStarts[stepIndex], stepStarts[stepIndex + 1]) : diffRows,
  );
  /** The file under the keyboard cursor, highlighted in the sidebar. */
  const activePath = $derived.by(() => {
    const row = diffRows.find((r) => r.key === cursor);
    return row && "file" in row ? row.file.path : undefined;
  });
  const stepRow = $derived(stepping ? diffRows[stepStarts[stepIndex]] : undefined);
  const count = $derived(counts(files, showWhitespace));
  const viewed = $derived(progress(files, showWhitespace));
  const commentCount = $derived(
    files.reduce((total, file) => total + file.hunks.filter((hunk) => hunk.comment).length, 0),
  );
  const sendable = $derived(
    !!revision && !["merged", "reverted", "closed"].includes(review.state),
  );
  /** Extra lines the user revealed around each hunk (by hunk ID), and the files they came from. */
  let more = $state<Record<string, More>>({});
  /** Length of each file, and the lines read so far (`lines[n - 1]` is line `n`; unread lines
   *  are gaps), so that only what is shown crosses from the app. */
  let totals = $state<Record<string, number>>({});
  let read = $state.raw<Record<string, string[]>>({});
  let wholeFiles = $state<Record<string, boolean>>({});
  /** Where a hunk sits in its file, to know how much room there is around it. */
  const placed = $derived(
    new Map(
      (revision?.files ?? []).flatMap((file) =>
        file.hunks.map((hunk, index) => [hunk.id, { file, index }] as const),
      ),
    ),
  );
  const STEP = 20;

  /** The hunks of big files that are not shown in full: how many lines of each are. */
  const cuts = $derived(
    new Map(
      (compare?.files ?? files).flatMap((file) => {
        const visible = file.hunks.filter((hunk) => isShown(hunk, showWhitespace));
        const cut = preview(visible);
        const hidden = visible
          .filter((hunk) => hunk.id in cut)
          .reduce((total, hunk) => total + hunk.text.split("\n").length - 1 - cut[hunk.id], 0);
        return Object.entries(cut).map(
          ([id, lines]) => [id, { path: file.path, lines, hidden }] as const,
        );
      }),
    ),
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
      more = {};
      totals = {};
      read = {};
      wholeFiles = {};
      moved = head !== null;
      error = "";
      if (next) void loadTotals(next, current);
    } catch (e) {
      if (current !== request) return;
      error = String(e);
    }
    loaded = true;
  }

  /** The length of every file whose context can be shown: it decides which buttons are there. */
  async function loadTotals(shownRevision: Revision, current: number) {
    const files = shownRevision.files.filter(canExpand);
    const found = await Promise.all(
      files.map((file) =>
        fileLines(review.id, shownRevision.number, file.path, 1, 0).then(
          (result) => (typeof result?.total === "number" ? ([file.path, result.total] as const) : undefined),
          () => undefined,
        ),
      ),
    );
    if (current !== request) return;
    for (const entry of found) if (entry) totals[entry[0]] = entry[1];
  }

  const canExpand = (file: DiffFile) =>
    file.status !== "deleted" && file.status !== "added" && !file.noise && file.hunks.length > 0;

  /** Reads lines `from..=to` of a file (the ones not read yet). */
  async function need(file: DiffFile, from: number, to: number) {
    const total = totals[file.path] ?? 0;
    const start = Math.max(1, from);
    const end = Math.min(total, to);
    const lines = read[file.path] ?? [];
    if (start > end || (lines[start - 1] !== undefined && lines[end - 1] !== undefined)) return;
    const result = await fileLines(review.id, revision!.number, file.path, start, end);
    result.lines.forEach((line, offset) => (lines[start - 1 + offset] = line));
    read = { ...read, [file.path]: lines };
  }

  function showMore(hunk: Hunk, side: "above" | "below") {
    return withContext(async () => {
      const { file, index } = placed.get(hunk.id)!;
      const free = room(file.hunks, index, more, totals[file.path] ?? 0)[side];
      const now = more[hunk.id] ?? { above: 0, below: 0 };
      const next = now[side] + Math.min(STEP, free);
      const { top, bottom } = bounds(hunk);
      if (side === "above") await need(file, top - next, top - 1);
      else await need(file, bottom + 1, bottom + next);
      more[hunk.id] = { ...now, [side]: next };
    });
  }

  function toggleWholeFile(file: DiffFile) {
    return withContext(async () => {
      if (wholeFiles[file.path]) {
        for (const hunk of file.hunks) delete more[hunk.id];
        wholeFiles[file.path] = false;
        return;
      }
      const total = totals[file.path] ?? 0;
      await need(file, 1, total);
      Object.assign(more, wholeFile(file.hunks, total));
      wholeFiles[file.path] = true;
    });
  }

  async function withContext(run: () => Promise<void>) {
    try {
      await run();
      error = "";
    } catch (e) {
      error = String(e);
    }
  }

  /** The hunk as shown: with the lines the user revealed around it. */
  function shown(hunk: Hunk) {
    const at = placed.get(hunk.id);
    const lines = at && read[at.file.path];
    return lines ? extend(hunk, lines, more[hunk.id]) : hunk;
  }

  /** For a cut hunk of a big file: its lines to show, and how many the whole file leaves out. */
  function cut(hunk: Hunk) {
    const at = cuts.get(hunk.id);
    if (!at || shownAll[at.path] || wholeFiles[at.path]) return undefined;
    return at;
  }

  /** Lines that can still be revealed around a hunk; nothing until the file's length is known. */
  function left(hunk: Hunk): More {
    const at = placed.get(hunk.id);
    const total = at && totals[at.file.path];
    if (!at || total === undefined || !canExpand(at.file)) return { above: 0, below: 0 };
    return room(at.file.hunks, at.index, more, total);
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
    if (hunkId) delete folded[hunkId];
    reveal(key);
  }

  /** Shows the step that holds a row (when reading by steps) and scrolls to the row. */
  async function reveal(key: string) {
    if (stepping) {
      const at = diffRows.findIndex((row) => row.key === key);
      const step = stepStarts.filter((start) => start <= at).length - 1;
      if (step >= 0 && step !== stepIndex) {
        stepNo = step;
        await tick();
      }
    }
    const target = [...(pane?.querySelectorAll<HTMLElement>("[data-row]") ?? [])].find(
      (element) => element.dataset.row === key,
    );
    target?.scrollIntoView?.({ block: "start" });
  }

  function goStep(step: number) {
    stepNo = Math.min(Math.max(step, 0), stepStarts.length - 1);
    cursor = undefined;
    pane?.scrollTo?.({ top: 0 });
  }

  /** Added and removed lines of a file, from the hunk text. */
  function stats(file: DiffFile) {
    let added = 0;
    let removed = 0;
    for (const hunk of file.hunks) {
      for (const line of hunk.text.split("\n")) {
        if (line.startsWith("+") && !line.startsWith("+++")) added++;
        else if (line.startsWith("-") && !line.startsWith("---")) removed++;
      }
    }
    return { added, removed };
  }

  const fileName = (path: string) => path.split("/").pop()!;
  const folderName = (path: string) => path.split("/").slice(0, -1).join("/");
  const title = (file: DiffFile) =>
    file.old_path ? `${file.old_path} → ${file.path}` : file.path;

  /** A click hides or shows a kind; with Alt only that kind is shown (again: all of them). */
  function filter(kind: Kind, only: boolean) {
    if (!only) {
      filters[kind] = !filters[kind];
      return;
    }
    const alone = kinds.every(([other]) => filters[other] === (other === kind));
    for (const [other] of kinds) filters[other] = alone ? true : other === kind;
  }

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
    reveal(row.key);
  }

  function keydown(event: KeyboardEvent) {
    const target = event.target instanceof Element ? event.target : null;
    if (
      event.key === "Escape" &&
      fullscreen &&
      !sendBack &&
      !target?.closest("input, textarea, select, [contenteditable], dialog")
    ) {
      fullscreen = false;
      return;
    }
    if (event.key === "Escape" && compare && !sendBack && !target?.closest("dialog")) {
      compare = undefined;
      return;
    }
    if (
      stepping &&
      event.altKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      !sendBack &&
      (event.key === "ArrowRight" || event.key === "ArrowLeft")
    ) {
      event.preventDefault();
      goStep(stepIndex + (event.key === "ArrowRight" ? 1 : -1));
      return;
    }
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
      case "f":
        fullscreen = !fullscreen;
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
    {#if annotated}
      <aside class="annotation">
        <svg class="bubble" viewBox="0 0 16 16" width="16" height="16" aria-hidden="true">
          <path
            d="M2.5 2.5h11v8h-6l-3 3v-3h-2z"
            fill="none"
            stroke="currentColor"
            stroke-width="1.3"
            stroke-linejoin="round"
          />
        </svg>
        <div>
          {#if hunk.annotation}
            <p class="what">{hunk.annotation.what}</p>
            {#if hunk.annotation.why}
              <p class="why">{hunk.annotation.why}</p>
            {/if}
            {#if hunk.annotation.from_previous}
              <p class="why">{m.from_previous()}</p>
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
              <p class="why">{m.unsupported()}</p>
            {/if}
          {:else}
            <p class="label">{m.no_explanation()}</p>
          {/if}
        </div>
      </aside>
    {/if}
    <div class="range">
      <span class="header">{hunk.header}</span>
      <span class="tools">
        <button
          class="fold"
          aria-expanded={!folded[hunk.id]}
          onclick={() => (folded[hunk.id] = !folded[hunk.id])}
        >
          <span aria-hidden="true">{folded[hunk.id] ? "▸" : "▾"}</span>
          {folded[hunk.id] ? m.expand_changes() : m.collapse_changes()}
        </button>
        {#if annotated}
          {#if !(hunk.id in drafts)}
            <button onclick={() => (drafts[hunk.id] = hunk.comment ?? "")}>
              {hunk.comment ? m.comment_edit() : m.comment_add()}
            </button>
          {/if}
          <label>
            <input type="checkbox" checked={hunk.viewed} onchange={() => toggleViewed(hunk)} />
            {m.viewed()}
          </label>
        {/if}
      </span>
  </div>
    {#if annotated}
      {#if hunk.id in drafts}
        <div class="note">
          <textarea
            rows="3"
            aria-label={m.comment_label({ header: hunk.header })}
            bind:value={drafts[hunk.id]}
          ></textarea>
          <button onclick={() => saveComment(hunk)}>{m.comment_save()}</button>
          <button onclick={() => delete drafts[hunk.id]}>{m.cancel()}</button>
        </div>
      {:else if hunk.comment}
        <div class="note">
          <p class="mine">{hunk.comment}</p>
          <button onclick={() => removeComment(hunk)}>{m.comment_remove()}</button>
        </div>
      {/if}
    {/if}
    {#if !folded[hunk.id]}
      {@const limit = cut(hunk)}
      {#if limit?.lines !== 0}
        {#if annotated && left(hunk).above > 0}
          <button class="more" onclick={() => showMore(hunk, "above")}>
            ↑ {m.show_above({ count: Math.min(STEP, left(hunk).above) })}
          </button>
        {/if}
        {@const view = shown(hunk)}
        <HunkDiff
          hunk={limit ? truncate(view, limit.lines + (more[hunk.id]?.above ?? 0)) : view}
          {split}
        />
      {/if}
      {#if limit}
        <button class="more big" onclick={() => (shownAll[limit.path] = true)}>
          {m.show_all_changes({ count: limit.hidden })}
        </button>
      {:else if annotated && left(hunk).below > 0}
        <button class="more" onclick={() => showMore(hunk, "below")}>
          ↓ {m.show_below({ count: Math.min(STEP, left(hunk).below) })}
        </button>
      {/if}
    {/if}
  </div>
{/snippet}

{#snippet toolbarItems()}
  {#if !compare}
    {#each kinds as [kind, label] (kind)}
      <button
        class="filter {kind}"
        aria-pressed={filters[kind]}
        title={m.filter_hint()}
        onclick={(event) => filter(kind, event.altKey)}
      >
        {label()} <span class="n">{count[kind]}</span>
      </button>
    {/each}
    <span class="progress">
      <progress max={viewed.total || 1} value={viewed.viewed}></progress>
      {m.progress({ viewed: viewed.viewed, total: viewed.total })}
    </span>
  {/if}
  {#if !compare}
    <button
      class="fullscreen-toggle"
      aria-pressed={fullscreen}
      title={fullscreen ? `${m.back()} (Esc)` : `${m.full_screen()} (F)`}
      onclick={() => (fullscreen = !fullscreen)}
    >
      {fullscreen ? m.back() : m.full_screen()}
    </button>
  {/if}
  {@render viewControls()}
{/snippet}

{#snippet viewControls()}
  <label class="whitespace">
    <input type="checkbox" bind:checked={showWhitespace} />
    {m.show_whitespace()}
  </label>
  {#if !compare && order === "reading" && steps.length}
    <span class="switch">
      <button aria-pressed={!bySteps} onclick={() => (bySteps = false)}>{m.mode_full()}</button>
      <button aria-pressed={bySteps} onclick={() => (bySteps = true)}>{m.mode_steps()}</button>
    </span>
  {/if}
  <span class="switch">
    <button aria-pressed={!split} onclick={() => setSplit(false)}>{m.unified()}</button>
    <button aria-pressed={split} onclick={() => setSplit(true)}>{m.split()}</button>
  </span>
{/snippet}

{#snippet fileHead(file: DiffFile)}
  {@const stat = stats(file)}
  <h2 class="filehead">
    <span class="fpath">
      {#if file.old_path}{file.old_path} → {/if}<span class="fdir">{folderName(file.path) ? `${folderName(file.path)}/` : ""}</span><strong>{fileName(file.path)}</strong>
    </span>
    <span class="stat"><span class="plus">+{stat.added}</span> <span class="minus">−{stat.removed}</span></span>
    {#if !compare && file.path in totals && canExpand(file)}
      <button class="whole" onclick={() => toggleWholeFile(file)}>
        {wholeFiles[file.path] ? m.show_only_changes() : m.show_whole_file()}
      </button>
    {/if}
  </h2>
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
    <li class:nested={order === "tree" && folderName(file.path)} class:active={file.path === activePath}>
      <button class="link" title={title(file)} onclick={() => jump(hunks[0]?.id, file.path)}>
        {#if order === "tree"}
          {fileName(file.path)}
        {:else}
          <strong>{fileName(file.path)}</strong>
          <span class="dir">{folderName(file.path)}</span>
        {/if}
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
    <div class="headrow">
      <div class="titles">
        <p class="meta">
          <span class="pill source">{sourceBadge(review.source)}</span>
          <span class="pill state">{stateLabels[review.state]?.() ?? review.state}</span>
          {#if review.link && isWebLink(review.link)}
            <!-- The whole address is the label: the user sees where it goes. -->
            <button class="url link" onclick={() => follow(review.link!)}>{review.link}</button>
          {:else if review.link}
            <span class="url">{review.link}</span>
          {/if}
          {#if review.agent_name}<span>{review.agent_name} ·</span>{/if}
          <time>{new Date(review.updated_at * 1000).toLocaleString()}</time>
        </p>
        <h1>{review.title}</h1>
        <p class="summary">{review.summary}</p>
        {#if revision}
          <p class="chips">
            <label class="chip">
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
            {#if branch}
              <span class="chip" title={m.branch()}>
                {m.branch()}
                <strong class="branch">{branch}</strong>
              </span>
            {/if}
            {#if revision.number > 1}
              <button class="chip" onclick={() => showChanges(revision!.number - 1, revision!.number)}>
                {m.since_previous()}
              </button>
            {/if}
          </p>
        {/if}
      </div>
      <div class="actions">
        {#if revision && sendable}
          <button
            class="send-back"
            disabled={isOld}
            title={isOld ? m.latest_revision_only() : undefined}
            onclick={() => (sendBack = "comments")}
          >
            {commentCount ? m.send_back_count({ count: commentCount }) : m.send_back()}
          </button>
        {/if}
        <ActionBar
          {review}
          revision={revision?.number ?? 0}
          old={isOld}
          onchanged={changed}
          onload={loadNewRevision}
          onhandoff={() => (sendBack = "conflict")}
          onbranch={(name) => (branch = name)}
        />
      </div>
    </div>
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
    <!-- In full screen the same items are in the pane's own bar. -->
    {#if !fullscreen}
      <div class="toolbar">
        {@render toolbarItems()}
      </div>
    {/if}

    {#if compare}
      <div class="diffs compare">
        <p class="banner">
          {compare.to
            ? m.comparing_revisions({ from: compare.from, to: compare.to })
            : m.comparing_current({ from: compare.from })}
          <button title="{m.back()} (Esc)" onclick={() => (compare = undefined)}>{m.back()}</button>
        </p>
        {#each compared.flatMap((section) => section.files) as { file, hunks } (file.path)}
          {#if file.noise || hunks.length === 0}
            {@render collapsed(
              `compare-${file.path}`,
              title(file),
              file.noise ? noiseLabel[file.noise]() : m.no_content_changes(),
            )}
          {:else}
            {@render fileHead(file)}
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
                {#if section.step}
                  <span class="num">{section.step.number}</span>
                  <span>{section.step.title}</span>
                {:else}
                  <span class="num"></span>
                  <span>{m.other_changes()}</span>
                {/if}
              </h3>
            {/if}
            <ul class:indent={order === "reading"}>{@render changeList(section.files)}</ul>
          {/each}
        </nav>

        <div class="diffs" class:fullscreen bind:this={pane}>
          {#if fullscreen}
            <div class="fullbar">
              {@render toolbarItems()}
            </div>
          {/if}
          {#if stepping && stepRow?.type === "step"}
            <div class="stepbar">
              <div>
                <p class="eyebrow">{m.step_of({ number: stepIndex + 1, total: stepStarts.length })}</p>
                <h2 class="step">{stepRow.title ?? m.other_changes()}</h2>
              </div>
              <span class="buttons">
                <button
                  title="{m.previous_step()} (Alt+←)"
                  disabled={stepIndex === 0}
                  onclick={() => goStep(stepIndex - 1)}
                >
                  {m.previous_step()}
                </button>
                <button
                  title="{m.next_step()} (Alt+→, n)"
                  disabled={stepIndex === stepStarts.length - 1}
                  onclick={() => goStep(stepIndex + 1)}
                >
                  {m.next_step()}
                </button>
              </span>
            </div>
          {/if}
          {#each shownRows as row (row.key)}
            <section data-row={row.key} class:cursor={cursor === row.key}>
              {#if row.type === "step"}
                {#if !stepping}
                  <h2 class="step">
                    {row.number ? `${row.number}. ${row.title}` : m.other_changes()}
                  </h2>
                {/if}
              {:else if row.type === "file"}
                {@render fileHead(row.file)}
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

</article>

<style>
  section.cursor {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
    border-radius: var(--radius);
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
    padding: 0 24px;
  }

  header {
    padding-bottom: 4px;
  }

  .headrow {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 24px;
    padding-top: 16px;
  }

  .titles {
    min-width: 0;
    flex: 1;
  }

  .actions {
    flex: 0 1 520px;
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    align-items: flex-start;
    gap: 8px;
    padding-top: 4px;
  }

  .actions .send-back {
    padding: 9px 18px;
    margin: 0;
  }

  .pill {
    padding: 2px 10px;
    border-radius: 999px;
    font-size: 12px;
    font-weight: 600;
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    color: var(--link);
  }

  .pill.source {
    background: color-mix(in srgb, var(--warn) 20%, transparent);
    color: var(--warn);
  }

  .chips {
    display: flex;
    gap: 10px;
    margin: 0 0 12px;
  }

  .chip {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    padding: 6px 14px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--muted);
  }

  .chip .branch {
    color: var(--text);
    font: 600 13px ui-monospace, "Cascadia Code", monospace;
  }

  .chip select {
    padding: 0;
    border: 0;
    background: none;
    color: var(--text);
    font-weight: 600;
  }

  .filehead {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin: 20px 0 10px;
    padding: 10px 16px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: var(--surface);
    font: 13px ui-monospace, "Cascadia Code", monospace;
  }

  .fdir {
    color: var(--muted);
  }

  .stat {
    flex: none;
  }

  .plus {
    color: #2da44e;
  }

  .minus {
    color: var(--muted);
  }

  .whitespace {
    margin-left: auto;
  }

  h1 {
    font-size: 24px;
    margin: 14px 0 6px;
  }

  h2 {
    font: 600 13px ui-monospace, "Cascadia Code", monospace;
    margin: 20px 0 8px;
    overflow-wrap: anywhere;
  }

  h2.step {
    font: 600 18px Inter, system-ui, sans-serif;
    margin: 0;
  }

  h3 {
    display: flex;
    gap: 0;
    font-size: 14px;
    margin: 16px 0 4px;
    padding: 0 8px;
  }

  .summary,
  h1,
  h3,
  .url,
  .what,
  .why,
  .collapsed span {
    overflow-wrap: anywhere;
  }

  .summary,
  .what,
  .why {
    white-space: pre-wrap;
  }

  .summary {
    color: var(--muted);
    max-width: 90ch;
    margin: 0 0 12px;
  }

  .meta,
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    align-items: center;
  }

  .meta {
    font-size: 13px;
    color: var(--muted);
    margin: 4px 0 8px;
  }

  span.url {
    user-select: all;
  }

  button.url {
    color: var(--link);
    text-decoration: underline;
    border: 0;
    padding: 0;
    background: none;
  }

  .toolbar {
    padding-block: 12px;
    margin-top: 8px;
    border-block: 1px solid var(--border);
  }

  .toolbar label,
  .progress {
    color: var(--muted);
    font-size: 13px;
  }

  .progress {
    display: flex;
    align-items: center;
    gap: 10px;
  }

  progress {
    width: 160px;
    height: 6px;
  }

  .switch {
    display: flex;
    gap: 2px;
    padding: 3px;
    border-radius: 10px;
    background: var(--surface);
  }

  .switch button {
    padding: 4px 14px;
    border: 0;
    border-radius: 7px;
    background: none;
    color: var(--muted);
  }

  .switch button[aria-pressed="true"] {
    background: var(--surface-2);
    color: var(--text);
  }

  .filter {
    padding: 6px 14px;
    border: 0;
    background: none;
    color: var(--muted);
  }

  .filter[aria-pressed="true"] {
    background: var(--surface-2);
    color: var(--text);
  }

  .banner {
    background: color-mix(in srgb, var(--warn) 18%, transparent);
    border-radius: var(--radius);
    padding: 6px 12px;
  }

  .body {
    display: flex;
    min-height: 0;
    flex: 1;
  }

  nav {
    flex: 0 0 280px;
    overflow: auto;
    padding: 12px 14px;
    border-right: 1px solid var(--border);
  }

  nav .switch {
    margin-bottom: 4px;
  }

  nav .switch button {
    flex: 1;
  }

  ul {
    list-style: none;
    margin: 2px 0;
    padding: 0;
  }

  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 5px;
    padding: 5px 8px;
    border-radius: var(--radius);
    overflow-wrap: anywhere;
  }

  li:hover {
    background: var(--surface);
  }

  li.active {
    background: var(--surface-2);
  }

  ul.indent li {
    padding-left: 36px;
  }

  .num {
    flex: none;
    width: 28px;
    color: var(--muted);
    font-weight: 400;
  }

  .n {
    margin-left: 4px;
    color: var(--muted);
  }

  .filter[aria-pressed="true"] .n {
    color: var(--text);
  }

  .filter.unexplained .n {
    color: var(--warn);
  }

  li:not(.folder) > button.link {
    flex: 1 1 100%;
    min-width: 0;
  }

  .nested {
    margin-left: 12px;
  }

  .folder {
    color: var(--muted);
  }

  button.link {
    border: 0;
    padding: 0;
    background: none;
    text-align: left;
  }

  button.link:hover {
    background: none;
  }

  .dir {
    color: var(--muted);
    font-size: 12px;
  }

  button.dot {
    flex: none;
    width: 10px;
    height: 10px;
    padding: 0;
    border-radius: 50%;
    border: 2px solid var(--accent);
    background: var(--accent);
  }

  button.dot.refactor {
    border-color: var(--muted);
    background: var(--muted);
  }

  button.dot.unexplained {
    border-color: var(--warn);
    background: var(--warn);
  }

  button.dot.seen {
    background: none;
  }

  .diffs {
    flex: 1;
    min-width: 0;
    overflow: auto;
    padding: 20px 24px 48px;
  }

  .diffs.fullscreen {
    position: fixed;
    inset: 0;
    z-index: 50;
    background: var(--bg);
  }

  .fullbar {
    position: sticky;
    /* The pane's own top padding is 20px: the bar sits flush with the window. */
    top: -20px;
    z-index: 51;
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    align-items: center;
    margin: -20px -24px 16px;
    padding: 12px 24px;
    border-bottom: 1px solid var(--border);
    background: var(--bg);
  }

  .fullbar label,
  .fullbar .progress {
    color: var(--muted);
    font-size: 13px;
  }

  .stepbar {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 16px;
    margin-bottom: 16px;
  }

  .eyebrow {
    margin: 0 0 2px;
    font-size: 12px;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }

  .stepbar .buttons {
    display: flex;
    gap: 8px;
  }

  .hunk {
    border: 1px solid var(--border);
    border-radius: 12px;
    margin-bottom: 14px;
    overflow: hidden;
    background: var(--bg);
  }

  .hunk.unexplained {
    border-color: var(--warn);
  }

  .annotation {
    display: flex;
    gap: 12px;
    padding: 12px 16px;
    background: color-mix(in srgb, var(--accent) 9%, var(--bg));
  }

  .bubble {
    flex: none;
    margin-top: 2px;
    color: var(--accent);
  }

  .annotation p {
    margin: 0;
  }

  .what {
    font-size: 15px;
  }

  .why {
    color: var(--muted);
  }

  .range {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 6px 12px 6px 16px;
    border-block: 1px solid var(--border);
    background: var(--surface);
  }

  .header,
  .path {
    font: 12px ui-monospace, "Cascadia Code", monospace;
    color: var(--muted);
  }

  .path {
    padding: 2px 6px;
  }

  .tools {
    display: flex;
    align-items: center;
    gap: 12px;
    font-size: 13px;
  }

  .tools button {
    padding: 3px 12px;
  }

  .tools label {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--muted);
  }

  .more,
  .whole {
    padding: 2px 10px;
    font-size: 12px;
    color: var(--muted);
  }

  .more {
    display: block;
    width: 100%;
    border: 0;
    border-radius: 0;
    text-align: left;
    background: var(--surface);
  }

  .note {
    padding: 10px 16px;
    border-bottom: 1px solid var(--border);
  }

  .note textarea {
    display: block;
    box-sizing: border-box;
    width: 100%;
    margin-bottom: 6px;
  }

  .mine {
    border-left: 2px solid var(--warn);
    margin: 0 0 6px;
    padding-left: 8px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .label {
    color: var(--warn);
    font-weight: 600;
  }

  .warning-text {
    color: var(--warn);
  }

  .verified {
    color: #2da44e;
  }

  .collapsed.warning {
    border-color: var(--warn);
    color: var(--warn);
  }

  .collapsed {
    display: flex;
    gap: 8px;
    width: 100%;
    margin-bottom: 12px;
    padding: 8px 14px;
    text-align: left;
    color: var(--muted);
  }

  .muted {
    color: var(--muted);
  }

  .error {
    color: var(--danger);
  }
</style>
