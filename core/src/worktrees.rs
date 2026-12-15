//! Working trees around an action: dirty check, stash, and moving a branch together with
//! every working tree that has it checked out.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use git2::build::CheckoutBuilder;
use git2::{Oid, Repository, RepositoryState, StashFlags, Status, StatusOptions};
use serde::{Deserialize, Serialize};

use crate::git;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DirtyFile {
    pub path: String,
    /// `new`, `modified`, `deleted`, `renamed` or `conflicted`.
    pub status: &'static str,
}

/// A working tree with changes an action must not touch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DirtyTree {
    pub path: String,
    pub files: Vec<DirtyFile>,
}

/// Changes of one working tree put away by an action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stash {
    pub path: PathBuf,
    pub id: String,
}

/// The repository that owns the branches, seen from its own working tree.
pub fn main_repo(repo: &Repository) -> Result<Repository> {
    git::open(repo.commondir())
}

/// The branch checked out in a working tree; `None` if the head is detached.
pub fn current_branch(repo: &Repository) -> Option<String> {
    let head = repo.find_reference("HEAD").ok()?;
    let target = head.symbolic_target().ok()??;
    target.strip_prefix("refs/heads/").map(str::to_owned)
}

/// Names and paths of the linked worktrees.
pub fn linked(repo: &Repository) -> Result<Vec<(String, PathBuf)>> {
    let main = main_repo(repo)?;
    let mut found = Vec::new();
    for name in main.worktrees()?.iter() {
        let Ok(Some(name)) = name else { continue };
        let worktree = main.find_worktree(name)?;
        if worktree.path().exists() {
            found.push((name.to_owned(), worktree.path().to_path_buf()));
        }
    }
    Ok(found)
}

/// Every working tree that has `branch` checked out.
pub fn checkouts(repo: &Repository, branch: &str) -> Result<Vec<PathBuf>> {
    let main = main_repo(repo)?;
    let mut paths: Vec<PathBuf> = main.workdir().map(Path::to_path_buf).into_iter().collect();
    paths.extend(linked(repo)?.into_iter().map(|(_, path)| path));
    Ok(paths
        .into_iter()
        .filter(|path| {
            git::open(path).is_ok_and(|repo| current_branch(&repo).as_deref() == Some(branch))
        })
        .collect())
}

/// Refuses to work in the middle of a merge, rebase or the like.
pub fn ensure_idle(path: &Path) -> Result<()> {
    if git::open(path)?.state() != RepositoryState::Clean {
        bail!(
            "{} is in the middle of a merge or rebase: finish or abort it first",
            path.display()
        );
    }
    Ok(())
}

pub fn dirty(path: &Path) -> Result<Vec<DirtyFile>> {
    let repo = git::open(path)?;
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false);
    let statuses = repo.statuses(Some(&mut options))?;
    Ok(statuses
        .iter()
        .map(|entry| {
            let status = entry.status();
            let status = if status.is_conflicted() {
                "conflicted"
            } else if status.intersects(Status::WT_NEW | Status::INDEX_NEW) {
                "new"
            } else if status.intersects(Status::WT_DELETED | Status::INDEX_DELETED) {
                "deleted"
            } else if status.intersects(Status::WT_RENAMED | Status::INDEX_RENAMED) {
                "renamed"
            } else {
                "modified"
            };
            DirtyFile {
                path: String::from_utf8_lossy(entry.path_bytes()).into_owned(),
                status,
            }
        })
        .collect())
}

/// Puts all changes of a working tree, untracked files included, into `git stash`.
pub fn stash(path: &Path, message: &str) -> Result<Stash> {
    let mut repo = git::open(path)?;
    let signature = repo
        .signature()
        .context("set user.name and user.email in git")?;
    let id = repo.stash_save(&signature, message, Some(StashFlags::INCLUDE_UNTRACKED))?;
    Ok(Stash {
        path: path.to_path_buf(),
        id: id.to_string(),
    })
}

/// Brings stashed changes back and drops the stash. On failure the stash is kept.
pub fn unstash(stash: &Stash) -> Result<()> {
    let mut repo = git::open(&stash.path)?;
    let wanted = Oid::from_str(&stash.id)?;
    let mut found = None;
    repo.stash_foreach(|index, _, id| {
        if *id == wanted {
            found = Some(index);
        }
        found.is_none()
    })?;
    // Gone: the user has already taken it back.
    let Some(index) = found else { return Ok(()) };
    let mut options = git2::StashApplyOptions::new();
    options.reinstantiate_index();
    repo.stash_apply(index, Some(&mut options))
        .context("cannot reapply the stashed changes: they stay in `git stash list`")?;
    repo.stash_drop(index)?;
    Ok(())
}

/// Makes the working tree and index of `path` match `commit`, refusing to overwrite changes.
fn checkout(path: &Path, commit: Oid) -> Result<()> {
    let repo = git::open(path)?;
    let tree = repo.find_commit(commit)?.tree()?;
    let mut options = CheckoutBuilder::new();
    options.safe();
    repo.checkout_tree(tree.as_object(), Some(&mut options))
        .with_context(|| format!("cannot update the files in {}", path.display()))?;
    Ok(())
}

/// The commit a branch points at, if it exists.
pub fn tip(repo: &Repository, branch: &str) -> Option<Oid> {
    let branch = repo.find_branch(branch, git2::BranchType::Local).ok()?;
    branch.get().target()
}

/// Moves a branch from `from` to `to` (`None`: it does not exist) and brings the working
/// trees that have it along. Fails if the branch is no longer at `from`.
pub fn move_branch(
    repo: &Repository,
    branch: &str,
    from: Option<Oid>,
    to: Option<Oid>,
) -> Result<()> {
    if tip(repo, branch) != from {
        bail!("{branch} moved meanwhile");
    }
    let name = format!("refs/heads/{branch}");
    let message = "signiff";
    match (from, to) {
        (Some(from), Some(to)) => {
            let trees = checkouts(repo, branch)?;
            for path in &trees {
                checkout(path, to)?;
            }
            if let Err(error) = repo.reference_matching(&name, to, true, from, message) {
                for path in &trees {
                    checkout(path, from)?;
                }
                return Err(error.into());
            }
        }
        (Some(_), None) => {
            if let Some(path) = checkouts(repo, branch)?.first() {
                bail!("{branch} is checked out in {}", path.display());
            }
            repo.find_reference(&name)?.delete()?;
        }
        (None, Some(to)) => {
            repo.reference(&name, to, false, message)?;
        }
        (None, None) => {}
    }
    Ok(())
}

/// Removes a linked worktree with everything in its folder.
pub fn remove(repo: &Repository, name: &str) -> Result<()> {
    let mut options = git2::WorktreePruneOptions::new();
    options.valid(true).working_tree(true);
    main_repo(repo)?
        .find_worktree(name)?
        .prune(Some(&mut options))?;
    Ok(())
}

/// Recreates a removed worktree with `branch` checked out.
pub fn add(repo: &Repository, name: &str, path: &Path, branch: &str) -> Result<()> {
    let main = main_repo(repo)?;
    let reference = main.find_reference(&format!("refs/heads/{branch}"))?;
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&reference));
    main.worktree(name, path, Some(&options))
        .with_context(|| format!("cannot recreate the worktree at {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    fn repo() -> TestRepo {
        let repo = TestRepo::new();
        repo.commit_file("a.txt", "a\n");
        repo
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn stash_and_back_restores_tracked_and_untracked_changes() {
        let repo = repo();
        repo.open()
            .config()
            .unwrap()
            .set_str("user.name", "Test")
            .unwrap();
        repo.open()
            .config()
            .unwrap()
            .set_str("user.email", "test@example.com")
            .unwrap();
        repo.write("a.txt", "changed\n");
        repo.write("new.txt", "n\n");
        let found: Vec<_> = dirty(repo.path())
            .unwrap()
            .into_iter()
            .map(|f| (f.path, f.status))
            .collect();

        let stashed = stash(repo.path(), "test").unwrap();
        let clean = dirty(repo.path()).unwrap();
        unstash(&stashed).unwrap();

        assert_eq!(
            found,
            [("a.txt".into(), "modified"), ("new.txt".into(), "new")]
        );
        assert_eq!(clean, []);
        assert_eq!(read(&repo.path().join("a.txt")), "changed\n");
        assert_eq!(read(&repo.path().join("new.txt")), "n\n");
    }

    #[test]
    fn moving_a_branch_updates_the_worktree_that_has_it() {
        let repo = repo();
        let first = repo.open().head().unwrap().target().unwrap();
        repo.checkout_new("feature");
        let second = repo.commit_file("b.txt", "b\n");
        repo.checkout("main");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wt");
        let git = repo.open();
        add(&git, "wt", &path, "feature").unwrap();

        move_branch(&git, "feature", Some(second), Some(first)).unwrap();

        assert!(!path.join("b.txt").exists());
        assert_eq!(dirty(&path).unwrap(), []);
        assert_eq!(tip(&git, "feature"), Some(first));
    }

    #[test]
    fn a_checked_out_branch_is_not_deleted_and_a_stale_move_is_refused() {
        let repo = repo();
        let head = repo.open().head().unwrap().target().unwrap();
        let next = repo.commit_file("b.txt", "b\n");
        let git = repo.open();

        assert!(move_branch(&git, "main", Some(next), None).is_err());
        assert!(move_branch(&git, "main", Some(head), Some(next)).is_err());
        assert_eq!(tip(&git, "main"), Some(next));
    }

    #[test]
    fn a_removed_worktree_can_be_recreated() {
        let repo = repo();
        repo.checkout_new("feature");
        repo.commit_file("b.txt", "b\n");
        repo.checkout("main");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wt");
        let git = repo.open();
        add(&git, "wt", &path, "feature").unwrap();

        remove(&git, "wt").unwrap();
        let removed = !path.exists();
        add(&git, "wt", &path, "feature").unwrap();

        assert!(removed);
        assert_eq!(read(&path.join("b.txt")), "b\n");
    }
}
