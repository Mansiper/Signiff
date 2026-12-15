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
}

export interface Annotation {
  kind: "significant" | "refactor";
  what: string;
  why: string | null;
  from_previous: boolean;
}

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
}

export interface DiffFile {
  path: string;
  old_path?: string | null;
  status: "added" | "deleted" | "modified" | "renamed";
  noise?: "lock" | "generated" | "binary" | null;
  hunks: Hunk[];
}

export interface Group {
  title: string;
  hunk_ids: string[];
}

export interface Step {
  title: string;
  note: string | null;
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

export type MergeMethod = "merge" | "squash" | "rebase";

export type ActionKind =
  | "merge"
  | "rebase"
  | "delete_branch"
  | "revert"
  | "commit"
  | "discard"
  | "mark_reviewed"
  | "close";

export type Action =
  | { kind: "merge"; method: MergeMethod; remove_worktree: boolean; remember: boolean }
  | { kind: Exclude<ActionKind, "merge"> };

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

/** Agent links are untrusted: only web addresses can be opened. */
export const isWebLink = (link: string) => /^https?:\/\//i.test(link);

/** Opens a web link in the user's browser. */
export const openLink = (link: string) => openUrl(link);

/** The last part of a local path; `owner/name` stays whole. */
export function repoName(repo: string): string {
  const isPath = repo.startsWith("/") || repo.includes("\\") || /^[A-Za-z]:/.test(repo);
  return isPath ? (repo.split(/[\\/]/).filter(Boolean).pop() ?? repo) : repo;
}
