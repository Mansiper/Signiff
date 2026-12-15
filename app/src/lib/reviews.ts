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

/** Agent links are untrusted: only web addresses can be opened. */
export const isWebLink = (link: string) => /^https?:\/\//i.test(link);

/** Opens a web link in the user's browser. */
export const openLink = (link: string) => openUrl(link);

/** The last part of a local path; `owner/name` stays whole. */
export function repoName(repo: string): string {
  const isPath = repo.startsWith("/") || repo.includes("\\") || /^[A-Za-z]:/.test(repo);
  return isPath ? (repo.split(/[\\/]/).filter(Boolean).pop() ?? repo) : repo;
}
