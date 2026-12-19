import { m } from "./paraglide/messages.js";
import type { Source } from "./reviews";

export function sourceBadge(source: Source): string {
  switch (source.kind) {
    case "pr":
      return m.source_pr({ number: source.number });
    case "branch":
      return m.source_branch();
    case "worktree":
      return m.source_worktree();
    case "range":
      return m.source_range();
    case "uncommitted":
      return m.source_uncommitted();
  }
}

export const stateLabels: Record<string, () => string> = {
  unread: m.state_unread,
  in_review: m.state_in_review,
  reviewed: m.state_reviewed,
  merged: m.state_merged,
  reverted: m.state_reverted,
  closed: m.state_closed,
  sent_back: m.state_sent_back,
};
