/** Test data. */
import type { Annotation, DiffFile, Hunk, Review, Revision } from "./reviews";

export const significant = (what = "Retries delivery"): Annotation => ({
  kind: "significant",
  what,
  why: "The provider drops calls",
  from_previous: false,
});

export const refactor = (
  what = "Renamed",
  verification: Annotation["verification"] = null,
): Annotation => ({
  kind: "refactor",
  what,
  why: null,
  from_previous: false,
  verification,
});

export const hunk = (id: string, annotation: Annotation | null = null): Hunk => ({
  id,
  old_start: 1,
  old_lines: 1,
  new_start: 1,
  new_lines: 1,
  header: "@@ -1,1 +1,1 @@",
  text: `-old ${id}\n+new ${id}\n`,
  annotation,
  viewed: false,
  comment: null,
});

export const file = (path: string, hunks: Hunk[], extra: Partial<DiffFile> = {}): DiffFile => ({
  path,
  status: "modified",
  hunks,
  ...extra,
});

export const revision = (files: DiffFile[], extra: Partial<Revision> = {}): Revision => ({
  number: 1,
  revisions: [{ number: 1, base_sha: "0".repeat(40), head_sha: "a".repeat(40), created_at: 0 }],
  files,
  groups: [],
  reading_order: [],
  ...extra,
});

export const review = (id: number, title: string, extra: Partial<Review> = {}): Review => ({
  id,
  repo: "C:\\code\\shop",
  source: { kind: "branch", branch: "feature/x" },
  title,
  summary: `Summary of ${title}`,
  link: null,
  agent_name: "claude-code",
  state: "unread",
  updated_at: 0,
  revision: 1,
  significant: 0,
  viewed: 0,
  feedback_events: 0,
  ...extra,
});
