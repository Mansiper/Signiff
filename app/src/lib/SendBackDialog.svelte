<script lang="ts">
  import { m } from "./paraglide/messages.js";
  import {
    feedbackDraft,
    feedbackPreview,
    sendFeedback,
    type Channels,
    type FeedbackComment,
    type FeedbackKind,
    type FeedbackRequest,
    type Review,
  } from "./reviews";

  interface Props {
    review: Review;
    /** The revision on screen: the latest. */
    revision: number;
    kind: FeedbackKind;
    /** The feedback is saved (and copied, if that was chosen). */
    onsent: () => void;
    onclose: () => void;
  }
  let { review, revision, kind, onsent, onclose }: Props = $props();

  let enabled = $state<Channels>();
  let chosen = $state<Channels>({
    queue: false,
    copy_prompt: false,
    pr_comment: false,
    request_changes: false,
  });
  let body = $state("");
  let comments = $state<FeedbackComment[]>([]);
  let remember = $state(false);
  let preview = $state("");
  let error = $state("");
  let busy = $state(false);
  /** Saved, but the clipboard refused: the dialog stays for the user to copy by hand. */
  let copyError = $state("");

  const request = $derived<FeedbackRequest>({
    kind,
    revision,
    body,
    comments: comments.map((comment) => ({ ...comment })),
    channels: { ...chosen },
    remember,
  });
  const isPr = $derived(review.source.kind === "pr");
  const ready = $derived(
    !!enabled && (chosen.queue || chosen.copy_prompt || (isPr && chosen.pr_comment)),
  );

  $effect(() => {
    const id = review.id;
    feedbackDraft(id, revision, kind).then(
      (draft) => {
        enabled = draft.channels;
        chosen = { ...draft.channels };
        body = draft.body;
        comments = draft.comments;
      },
      (e) => (error = String(e)),
    );
  });

  // The preview is what the copy channel would paste: what the user typed, as it will be sent.
  let asked = 0;
  $effect(() => {
    if (!enabled) return;
    const current = ++asked;
    feedbackPreview(review.id, request).then(
      (text) => {
        if (current === asked) preview = text;
      },
      (e) => {
        if (current === asked) error = String(e);
      },
    );
  });

  async function send() {
    busy = true;
    error = "";
    try {
      const sent = await sendFeedback(review.id, request);
      if (sent.prompt) {
        try {
          await navigator.clipboard.writeText(sent.prompt);
        } catch (e) {
          copyError = String(e);
          preview = sent.prompt;
          onsent();
          return;
        }
      }
      onsent();
      onclose();
    } catch (e) {
      error = `${m.send_back_failed()} ${e}`;
    } finally {
      busy = false;
    }
  }
</script>

<!-- Everything shown here is the user's own text or the agent's: plain text only. -->
<section class="dialog" aria-label={kind === "conflict" ? m.send_back_conflict_title() : m.send_back_title()}>
  <p class="title">{kind === "conflict" ? m.send_back_conflict_title() : m.send_back_title()}</p>

  {#if kind === "comments"}
    <fieldset>
      <legend>{m.send_back_comments()}</legend>
      {#each comments as comment (comment.hunk_id)}
        <label>
          <span class="muted">{comment.path} {comment.header}</span>
          <textarea
            rows="2"
            aria-label={m.comment_label({ header: `${comment.path} ${comment.header}` })}
            bind:value={comment.text}
            disabled={!!copyError}
          ></textarea>
        </label>
      {:else}
        <p class="muted">{m.send_back_no_comments()}</p>
      {/each}
    </fieldset>
  {/if}

  <label>
    {m.send_back_note()}
    <textarea rows="3" bind:value={body} disabled={!!copyError}></textarea>
  </label>

  {#if enabled}
    <fieldset>
      <legend>{m.send_back_channels()}</legend>
      {#if !enabled.queue && !enabled.copy_prompt && !isPr}
        <p class="muted">{m.channels_none()}</p>
      {/if}
      {#if enabled.queue}
        <label><input type="checkbox" bind:checked={chosen.queue} /> {m.channel_queue()}</label>
      {/if}
      {#if enabled.copy_prompt}
        <label>
          <input type="checkbox" bind:checked={chosen.copy_prompt} />
          {m.channel_copy()}
        </label>
      {/if}
      {#if isPr}
        <label>
          <input type="checkbox" bind:checked={chosen.pr_comment} />
          {m.channel_pr_comment()}
        </label>
        {#if chosen.pr_comment}
          <label class="nested">
            <input type="checkbox" bind:checked={chosen.request_changes} />
            {m.channel_request_changes()}
          </label>
        {/if}
      {/if}
      <label>
        <input type="checkbox" bind:checked={remember} />
        {m.channels_remember()}
      </label>
    </fieldset>
  {/if}

  <p class="muted">{m.send_back_preview()}</p>
  <pre aria-label={m.send_back_preview()}>{preview}</pre>

  {#if error}
    <p class="error" role="alert">{error}</p>
  {/if}
  {#if copyError}
    <p class="error" role="alert">{m.send_back_copy_failed({ error: copyError })}</p>
  {/if}
  <p>
    {#if !copyError}
      <button disabled={busy || !ready} onclick={send}>{m.send_back_send()}</button>
      <button onclick={onclose}>{m.cancel()}</button>
    {:else}
      <button onclick={onclose}>{m.send_back_close()}</button>
    {/if}
  </p>
</section>

<style>
  .nested {
    margin-left: 20px;
  }

  .dialog {
    max-height: 50vh;
    overflow: auto;
    padding: 0 20px;
    border-top: 2px solid var(--warn);
  }

  .title {
    font-weight: 600;
  }

  fieldset {
    margin: 0 0 8px;
    padding: 4px 8px;
    border: 1px solid var(--border);
  }

  label {
    display: block;
    margin-bottom: 4px;
  }

  textarea {
    display: block;
    box-sizing: border-box;
    width: 100%;
    font: inherit;
  }

  pre {
    max-height: 20vh;
    margin: 0 0 8px;
    padding: 4px 6px;
    overflow: auto;
    background: var(--surface-2);
    font: 12px ui-monospace, monospace;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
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

  .muted {
    opacity: 0.6;
    font-size: 12px;
  }

  .error {
    color: var(--danger);
  }
</style>
