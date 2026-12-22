import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";

export type Source =
  | { kind: "pr"; number: number }
  | { kind: "branch"; branch: string; base?: string }
  | { kind: "range"; base_sha: string; head_sha: string }
  | { kind: "worktree"; path: string; base?: string }
  | { kind: "uncommitted"; include_untracked: boolean };

export interface Review {
  id: number;
  repo: string;
  source: Source;
  title: string;
  summary: string;
  link: string | null;
  agent_name: string | null;
  state: string;
  updated_at: number;
  revision: number;
  significant: number;
  viewed: number;
  feedback_events: number;
}

export interface Annotation {
  kind: "significant" | "refactor";
  what: string;
  why: string | null;
  from_previous: boolean;
  /** What the check of a `refactor` claim found. */
  verification?: Verification | null;
}

export type Verification =
  | { status: "format" }
  | { status: "moved"; direction: "to" | "from"; path: string; hunk_id: string }
  | { status: "rename"; mapping: [string, string][] }
  | { status: "unverified" }
  | { status: "unsupported" };

export interface Hunk {
  id: string;
  old_start: number;
  old_lines: number;
  new_start: number;
  new_lines: number;
  header: string;
  text: string;
  whitespace_only?: boolean;
  annotation: Annotation | null;
  viewed: boolean;
  /** The user's inline comment, until it is sent back. */
  comment: string | null;
}

export interface DiffFile {
  path: string;
  old_path?: string | null;
  status: "added" | "deleted" | "modified" | "renamed";
  noise?: "lock" | "generated" | "binary" | "ignored" | null;
  hunks: Hunk[];
}

export interface Group {
  title: string;
  hunk_ids: string[];
}

export interface Step {
  title: string;
  files: string[];
  hunk_ids: string[];
}

export interface Revision {
  number: number;
  revisions: { number: number; base_sha: string; head_sha: string; created_at: number }[];
  files: DiffFile[];
  groups: Group[];
  reading_order: Step[];
}

export const listReviews = () => invoke<Review[]>("list_reviews");
/** Deletes a review from the database for good. */
export const deleteReview = (reviewId: number) => invoke<void>("delete_review", { reviewId });
export const markOpened = (reviewId: number) => invoke<void>("mark_opened", { reviewId });

/** `null` when the review has no diff. Without `number`, the latest revision. */
export const getRevision = (reviewId: number, number?: number) =>
  invoke<Revision | null>("get_revision", { reviewId, number });

export const setViewed = (reviewId: number, number: number, hunkId: string, viewed: boolean) =>
  invoke<void>("set_viewed", { reviewId, number, hunkId, viewed });

/** The new head SHA if the source moved since the latest revision. */
export const newVersion = (reviewId: number) => invoke<string | null>("new_version", { reviewId });

/** Changes from the head of revision `from` to the head of `to` (default: the source now). */
export const getChanges = (reviewId: number, from: number, to?: number) =>
  invoke<Omit<DiffFile, "annotation">[]>("get_changes", { reviewId, from, to });

/** Calls `refresh` whenever `signiff-mcp` reports a new review. Returns the unsubscribe. */
export const onReviewsChanged = (refresh: () => void) => listen("reviews-changed", refresh);
/** A click on a review's notification asks for that review. */
export const onOpenReview = (handler: (id: number) => void) =>
  listen<number>("open-review", (event) => handler(event.payload));

export type MergeMethod = "merge" | "squash" | "rebase";

export type ActionKind =
  | "merge"
  | "rebase"
  | "delete_branch"
  | "revert"
  | "commit"
  | "discard"
  | "mark_reviewed"
  | "close"
  | PrActionKind;

/** Done on GitHub: Undo cannot take them back. */
export type PrActionKind = "pr_merge" | "pr_update_branch" | "pr_close" | "pr_revert_pr";

export type Action =
  | { kind: "merge"; method: MergeMethod; remove_worktree: boolean; remember: boolean }
  | { kind: Exclude<ActionKind, "merge" | PrActionKind> };

export interface ActionRequest {
  action: Action;
  /** The revision on screen. */
  revision: number;
  /** The branch the confirmation named. */
  target: string | null;
  stash: boolean;
}

export interface ConflictFile {
  path: string;
  binary: boolean;
  blocks: { ours: string | null; theirs: string | null }[];
}

export interface Conflict {
  base_sha: string;
  head_sha: string;
  ours_label: string;
  theirs_label: string;
  files: ConflictFile[];
}

export interface DirtyTree {
  path: string;
  files: { path: string; status: string }[];
}

export type Outcome =
  | { outcome: "done"; stashed: boolean }
  | { outcome: "dirty"; trees: DirtyTree[] }
  | { outcome: "moved" }
  | { outcome: "conflict"; conflict: Conflict };

export interface HistoryEntry {
  id: number;
  kind: ActionKind;
  target: string;
  result: "done" | "undone" | "conflict" | "failed" | "pending";
  backup_ref: string | null;
  created_at: number;
}

export type PrAction =
  | { kind: "merge"; method: MergeMethod; remember: boolean }
  | { kind: "update_branch" | "close" | "revert_pr" };

export interface PrRequest {
  action: PrAction;
  revision: number;
  /** The base branch the confirmation named. */
  target: string | null;
}

export type PrOutcome =
  | { outcome: "done"; url: string | null }
  | { outcome: "moved" }
  | { outcome: "blocked"; reason: string };

export interface PrStatus {
  pr: {
    number: number;
    title: string;
    state: "open" | "closed" | "merged";
    draft: boolean;
    url: string;
    base_ref: string;
    head_sha: string;
    mergeable_state: string;
  };
  ci: "none" | "pending" | "failing" | "passing";
  checks: { name: string; state: "passing" | "failing" | "pending" }[];
  protection: { protected: boolean; required_checks: string[] };
  /** Whether Merge is enabled, and if not, why. */
  merge: { allowed: boolean; reason: string | null };
}

export const prStatus = (reviewId: number) => invoke<PrStatus>("pr_status", { reviewId });
export const runPrAction = (reviewId: number, request: PrRequest) =>
  invoke<PrOutcome>("run_pr_action", { reviewId, request });

export interface ActionBarState {
  actions: ActionKind[];
  branch: string | null;
  target: string | null;
  range: string | null;
  merge_method: MergeMethod;
  removable_worktree: string | null;
  undo: HistoryEntry | null;
  history: HistoryEntry[];
  conflict: Conflict | null;
}

export const actionBar = (reviewId: number) => invoke<ActionBarState>("action_bar", { reviewId });
export const runAction = (reviewId: number, request: ActionRequest) =>
  invoke<Outcome>("run_action", { reviewId, request });
export const undoAction = (reviewId: number, actionId: number, stash: boolean) =>
  invoke<Outcome>("undo_action", { reviewId, actionId, stash });
/** Snapshots the source as it is now as a new revision. */
export const loadRevision = (reviewId: number) => invoke<void>("load_revision", { reviewId });

export const setComment = (
  reviewId: number,
  number: number,
  hunkId: string,
  text: string | null,
) => invoke<void>("set_comment", { reviewId, number, hunkId, text });

export type FeedbackKind = "comments" | "conflict";

export interface Channels {
  queue: boolean;
  copy_prompt: boolean;
  /** A comment on the pull request (GitHub sources). */
  pr_comment: boolean;
  /** With the comment, a review that asks for changes. */
  request_changes: boolean;
}

export interface FeedbackComment {
  hunk_id: string;
  path: string;
  header: string;
  text: string;
}

export interface FeedbackDraft {
  kind: FeedbackKind;
  body: string;
  comments: FeedbackComment[];
  /** The channels enabled for the repo. */
  channels: Channels;
}

export interface FeedbackRequest {
  kind: FeedbackKind;
  revision: number;
  body: string;
  comments: FeedbackComment[];
  channels: Channels;
  /** Use `channels` for this repo from now on. */
  remember: boolean;
}

export interface FeedbackEntry {
  id: number;
  kind: FeedbackKind;
  body: string;
  comments: FeedbackComment[];
  channels: Channels;
  state: "pending" | "delivered" | "handled";
  revision: number | null;
  note: string | null;
  created_at: number;
  delivered_at: number | null;
  handled_at: number | null;
}

export const feedbackDraft = (reviewId: number, number: number, kind: FeedbackKind) =>
  invoke<FeedbackDraft>("feedback_draft", { reviewId, number, kind });
/** The text that the copy channel would put on the clipboard. */
export const feedbackPreview = (reviewId: number, request: FeedbackRequest) =>
  invoke<string>("feedback_preview", { reviewId, request });
/** Saves the feedback; `prompt` is the text to copy if that channel was chosen. */
export const sendFeedback = (reviewId: number, request: FeedbackRequest) =>
  invoke<{ id: number; prompt: string | null }>("send_feedback", { reviewId, request });
/** Newest first. */
export const feedbackHistory = (reviewId: number) =>
  invoke<FeedbackEntry[]>("feedback_history", { reviewId });

/** Agent links are untrusted: only web addresses can be opened. */
export const isWebLink = (link: string) => /^https?:\/\//i.test(link);

/** Opens a web link in the user's browser. */
export const openLink = (link: string) => openUrl(link);

/** The last part of a local path; `owner/name` stays whole. */
export function repoName(repo: string): string {
  const isPath = repo.startsWith("/") || repo.includes("\\") || /^[A-Za-z]:/.test(repo);
  return isPath ? (repo.split(/[\\/]/).filter(Boolean).pop() ?? repo) : repo;
}

/** Lines `from..=to` of a file at the head of a revision, and the number of lines of the file. */
export const fileLines = (reviewId: number, number: number, path: string, from: number, to: number) =>
  invoke<{ lines: string[]; total: number }>("file_lines", { reviewId, number, path, from, to });
