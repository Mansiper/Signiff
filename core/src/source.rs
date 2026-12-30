//! What is being reviewed.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The description of a source; `git::DiffSource` resolves it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceSpec {
    /// A GitHub pull request.
    Pr { number: u64 },
    /// A local branch against its base (default: the repo default branch).
    Branch {
        branch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
    },
    /// A commit range.
    Range { base_sha: String, head_sha: String },
    /// A git worktree.
    Worktree {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
    },
    /// Uncommitted changes of the repository.
    Uncommitted {
        #[serde(default = "default_true")]
        include_untracked: bool,
    },
}

fn default_true() -> bool {
    true
}

impl Default for SourceSpec {
    fn default() -> Self {
        Self::Uncommitted {
            include_untracked: true,
        }
    }
}

impl SourceSpec {
    /// Whether both belong to one review. The base of a branch or worktree only says what it is
    /// compared with.
    pub fn same_review(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Branch { branch: a, .. }, Self::Branch { branch: b, .. }) => a == b,
            (Self::Worktree { path: a, .. }, Self::Worktree { path: b, .. }) => a == b,
            _ => self == other,
        }
    }
}
