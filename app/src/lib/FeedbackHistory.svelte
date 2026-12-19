<script lang="ts">
  import { m } from "./paraglide/messages.js";
  import { feedbackHistory, type FeedbackEntry, type Review } from "./reviews";

  let { review }: { review: Review } = $props();

  let entries = $state<FeedbackEntry[]>([]);
  let error = $state("");

  const kinds = { comments: m.feedback_kind_comments, conflict: m.feedback_kind_conflict };
  const states = {
    pending: m.feedback_state_pending,
    delivered: m.feedback_state_delivered,
    handled: m.feedback_state_handled,
  };

  // Every change of the feedback (sent, picked up, handled) changes `feedback_events`.
  const id = $derived(review.id);
  const events = $derived(review.feedback_events);
  let request = 0;
  $effect(() => {
    void events;
    const current = ++request;
    feedbackHistory(id).then(
      (list) => {
        if (current !== request) return;
        entries = list;
        error = "";
      },
      (e) => {
        if (current === request) error = String(e);
      },
    );
  });
</script>

{#if entries.length || error}
  <details class="feedback">
    <summary>{m.feedback_history({ count: entries.length })}</summary>
    {#if error}
      <p class="error" role="alert">{m.feedback_failed()} {error}</p>
    {/if}
    <!-- The note is written by the agent: plain text only. -->
    <ul>
      {#each entries as entry (entry.id)}
        <li>
          <span class="state {entry.state}">{states[entry.state]()}</span>
          · {kinds[entry.kind]()}
          {#if entry.revision}· {m.feedback_revision({ number: entry.revision })}{/if}
          · <time>{new Date(entry.created_at * 1000).toLocaleString()}</time>
          {#if entry.body}<p class="text">{entry.body}</p>{/if}
          {#each entry.comments as comment (comment.hunk_id)}
            <p class="text"><span class="muted">{comment.path} {comment.header}</span> {comment.text}</p>
          {/each}
          {#if entry.note}
            <p class="text"><span class="muted">{m.feedback_note()}</span> {entry.note}</p>
          {/if}
        </li>
      {/each}
    </ul>
  </details>
{/if}

<style>
  details {
    padding: 0 20px;
    font-size: 12px;
    max-height: 25vh;
    overflow: auto;
  }

  ul {
    margin: 4px 0;
    padding-left: 16px;
  }

  p {
    margin: 2px 0;
  }

  .text {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .state {
    font-weight: 600;
  }

  .state.handled {
    color: #1a7f37;
  }

  .state.pending {
    color: var(--warn);
  }

  .muted {
    opacity: 0.6;
  }

  .error {
    color: var(--danger);
  }
</style>
