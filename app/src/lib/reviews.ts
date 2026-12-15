import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { m } from "./paraglide/messages.js";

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
}

export const listReviews = () => invoke<Review[]>("list_reviews");

/** Calls `refresh` whenever `signiff-mcp` reports a new review. Returns the unsubscribe. */
export const onReviewsChanged = (refresh: () => void) => listen("reviews-changed", refresh);

/** The last part of a local path; `owner/name` stays whole. */
export function repoName(repo: string): string {
  const isPath = repo.startsWith("/") || repo.includes("\\") || /^[A-Za-z]:/.test(repo);
  return isPath ? (repo.split(/[\\/]/).filter(Boolean).pop() ?? repo) : repo;
}

export function sourceLabel(source: Source): string {
  switch (source.kind) {
    case "pr":
      return m.source_pr({ number: source.number });
    case "branch":
      return m.source_branch({ branch: source.branch });
    case "range":
      return m.source_range({ base: source.base_sha.slice(0, 7), head: source.head_sha.slice(0, 7) });
    case "worktree":
      return m.source_worktree();
    case "uncommitted":
      return m.source_uncommitted();
  }
}
