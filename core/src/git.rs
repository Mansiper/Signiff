//! Local git: the diff sources, resolved with `git2` to the two objects to compare.

use std::path::Path;

use anyhow::{Context, Result, bail};
use git2::{ErrorCode, IndexAddOption, Oid, Repository};

use crate::source::SourceSpec;

/// The two sides of a diff: commits, or trees for a snapshot of uncommitted work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub base: Oid,
    pub head: Oid,
}

/// Something that can be reviewed.
pub trait DiffSource {
    /// What to compare right now. `repo` is the local clone.
    fn snapshot(&self, repo: &Repository) -> Result<Snapshot>;
}

impl SourceSpec {
    pub fn diff_source(&self) -> Result<Box<dyn DiffSource + '_>> {
        Ok(match self {
            Self::Pr { number } => Box::new(crate::pr::PrSource { number: *number }),
            Self::Branch { branch, base } => Box::new(Branch {
                branch,
                base: base.as_deref(),
            }),
            Self::Range { base_sha, head_sha } => Box::new(Range { base_sha, head_sha }),
            Self::Worktree { path, base } => Box::new(Worktree {
                path: Path::new(path),
                base: base.as_deref(),
            }),
            Self::Uncommitted { include_untracked } => Box::new(Uncommitted {
                include_untracked: *include_untracked,
            }),
        })
    }
}

pub fn open(path: &Path) -> Result<Repository> {
    Repository::open(path).with_context(|| format!("no git repository at {}", path.display()))
}

struct Branch<'a> {
    branch: &'a str,
    base: Option<&'a str>,
}

impl DiffSource for Branch<'_> {
    fn snapshot(&self, repo: &Repository) -> Result<Snapshot> {
        let head = repo
            .find_branch(self.branch, git2::BranchType::Local)
            .with_context(|| format!("no local branch {:?}", self.branch))?
            .get()
            .peel_to_commit()?
            .id();
        let base = merge_base_with(repo, head, self.base)?;
        Ok(Snapshot { base, head })
    }
}

struct Range<'a> {
    base_sha: &'a str,
    head_sha: &'a str,
}

impl DiffSource for Range<'_> {
    fn snapshot(&self, repo: &Repository) -> Result<Snapshot> {
        Ok(Snapshot {
            base: commit(repo, self.base_sha)?,
            head: commit(repo, self.head_sha)?,
        })
    }
}

struct Worktree<'a> {
    path: &'a Path,
    base: Option<&'a str>,
}

impl DiffSource for Worktree<'_> {
    fn snapshot(&self, repo: &Repository) -> Result<Snapshot> {
        let worktree = open(self.path)?;
        if worktree.commondir().canonicalize()? != repo.commondir().canonicalize()? {
            bail!("{} is not a worktree of this repo", self.path.display());
        }
        let commit = worktree.head()?.peel_to_commit()?;
        let base = merge_base_with(&worktree, commit.id(), self.base)?;
        let tree = working_tree(&worktree, true)?;
        let head = if tree == commit.tree_id() {
            commit.id()
        } else {
            tree
        };
        Ok(Snapshot { base, head })
    }
}

struct Uncommitted {
    include_untracked: bool,
}

impl DiffSource for Uncommitted {
    fn snapshot(&self, repo: &Repository) -> Result<Snapshot> {
        let base = match repo.head() {
            Ok(head) => head.peel_to_commit()?.id(),
            // No commit yet: everything is new.
            Err(error) if error.code() == ErrorCode::UnbornBranch => {
                repo.treebuilder(None)?.write()?
            }
            Err(error) => return Err(error.into()),
        };
        let head = working_tree(repo, self.include_untracked)?;
        Ok(Snapshot { base, head })
    }
}

/// Writes the working tree and index as a tree object. The index on disk is not touched.
fn working_tree(repo: &Repository, include_untracked: bool) -> Result<Oid> {
    if repo.is_bare() {
        bail!("the repository has no working tree");
    }
    let mut index = repo.index()?;
    index.read(false)?;
    if index.has_conflicts() {
        bail!("the repository has unresolved conflicts");
    }
    if include_untracked {
        index.add_all(["*"], IndexAddOption::DEFAULT, None)?;
    }
    // Changes and deletions of tracked files.
    index.update_all(["*"], None)?;
    Ok(index.write_tree_to(repo)?)
}

fn commit(repo: &Repository, spec: &str) -> Result<Oid> {
    let object = repo
        .revparse_single(spec)
        .with_context(|| format!("unknown revision {spec:?}"))?;
    Ok(object.peel_to_commit()?.id())
}

/// Merge-base of `head` and the base branch (default: the repo default branch).
fn merge_base_with(repo: &Repository, head: Oid, base: Option<&str>) -> Result<Oid> {
    if let Some(base) = base {
        let tip = commit(repo, base)?;
        return repo
            .merge_base(head, tip)
            .with_context(|| format!("no common history with {base:?}"));
    }
    let name = default_branch(repo)?;
    // The local and the remote-tracking branch can both lag behind: take the closer merge-base.
    let mut best: Option<Oid> = None;
    for reference in [
        format!("refs/heads/{name}"),
        format!("refs/remotes/origin/{name}"),
    ] {
        let Ok(tip) = commit(repo, &reference) else {
            continue;
        };
        let Ok(base) = repo.merge_base(head, tip) else {
            continue;
        };
        best = Some(match best {
            Some(best) if !repo.graph_descendant_of(base, best)? => best,
            _ => base,
        });
    }
    best.with_context(|| format!("no common history with the default branch {name:?}"))
}

pub(crate) fn default_branch(repo: &Repository) -> Result<String> {
    if let Ok(origin) = repo.find_reference("refs/remotes/origin/HEAD")
        && let Ok(Some(target)) = origin.symbolic_target()
        && let Some(name) = target.strip_prefix("refs/remotes/origin/")
    {
        return Ok(name.to_owned());
    }
    let configured = repo.config()?.get_string("init.defaultBranch").ok();
    ["main", "master"]
        .into_iter()
        .map(str::to_owned)
        .chain(configured)
        .find(|name| {
            repo.find_branch(name, git2::BranchType::Local).is_ok()
                || commit(repo, &format!("refs/remotes/origin/{name}")).is_ok()
        })
        .context("cannot tell the default branch: pass `base`")
}

/// Keeps a revision's objects alive after `git gc`, branch deletion or rebase.
pub fn pin(repo: &Repository, name: &str, snapshot: Snapshot) -> Result<()> {
    for (side, id) in [("base", snapshot.base), ("head", snapshot.head)] {
        repo.reference(
            &format!("refs/signiff/keep/{name}/{side}"),
            id,
            true,
            "signiff: reviewed revision",
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    fn snapshot(repo: &TestRepo, spec: &SourceSpec) -> Snapshot {
        spec.diff_source().unwrap().snapshot(&repo.open()).unwrap()
    }

    fn paths(repo: &TestRepo, snapshot: Snapshot) -> Vec<String> {
        crate::diff::compute(&repo.open(), snapshot, &[])
            .unwrap()
            .into_iter()
            .map(|file| file.path)
            .collect()
    }

    fn uncommitted(include_untracked: bool) -> SourceSpec {
        SourceSpec::Uncommitted { include_untracked }
    }

    #[test]
    fn branch_is_compared_with_its_merge_base() {
        let repo = TestRepo::new();
        let fork = repo.commit_file("a.txt", "a\n");
        repo.checkout_new("feature");
        let tip = repo.commit_file("b.txt", "b\n");
        repo.checkout("main");
        repo.commit_file("c.txt", "c\n");

        let result = snapshot(
            &repo,
            &SourceSpec::Branch {
                branch: "feature".into(),
                base: None,
            },
        );

        assert_eq!((result.base, result.head), (fork, tip));
        assert_eq!(paths(&repo, result), ["b.txt"]);
    }

    #[test]
    fn a_stale_local_default_branch_does_not_widen_the_diff() {
        let repo = TestRepo::new();
        repo.commit_file("a.txt", "a\n");
        let upstream = repo.commit_file("b.txt", "b\n");
        repo.open()
            .reference("refs/remotes/origin/main", upstream, true, "")
            .unwrap();
        repo.checkout_new("feature");
        repo.commit_file("c.txt", "c\n");
        repo.checkout("main");
        repo.reset_hard("HEAD~1");

        let result = snapshot(
            &repo,
            &SourceSpec::Branch {
                branch: "feature".into(),
                base: None,
            },
        );

        assert_eq!(result.base, upstream);
    }

    #[test]
    fn branch_accepts_an_explicit_base() {
        let repo = TestRepo::new();
        repo.commit_file("a.txt", "a\n");
        repo.checkout_new("develop");
        let develop = repo.commit_file("b.txt", "b\n");
        repo.checkout_new("feature");
        repo.commit_file("c.txt", "c\n");

        let result = snapshot(
            &repo,
            &SourceSpec::Branch {
                branch: "feature".into(),
                base: Some("develop".into()),
            },
        );

        assert_eq!(result.base, develop);
    }

    #[test]
    fn range_compares_the_two_commits() {
        let repo = TestRepo::new();
        let first = repo.commit_file("a.txt", "a\n");
        repo.commit_file("b.txt", "b\n");
        let third = repo.commit_file("c.txt", "c\n");

        let result = snapshot(
            &repo,
            &SourceSpec::Range {
                base_sha: first.to_string(),
                head_sha: third.to_string(),
            },
        );

        assert_eq!(paths(&repo, result), ["b.txt", "c.txt"]);
    }

    #[test]
    fn uncommitted_includes_untracked_and_deleted_files_and_leaves_the_index() {
        let repo = TestRepo::new();
        repo.commit_file("kept.txt", "a\n");
        repo.commit_file("gone.txt", "a\n");
        repo.write("kept.txt", "b\n");
        repo.write("new.txt", "n\n");
        std::fs::remove_file(repo.path().join("gone.txt")).unwrap();
        let index = std::fs::read(repo.path().join(".git/index")).unwrap();

        let all = snapshot(&repo, &uncommitted(true));
        let tracked = snapshot(&repo, &uncommitted(false));

        assert_eq!(paths(&repo, all), ["gone.txt", "kept.txt", "new.txt"]);
        assert_eq!(paths(&repo, tracked), ["gone.txt", "kept.txt"]);
        assert_eq!(
            std::fs::read(repo.path().join(".git/index")).unwrap(),
            index
        );
    }

    #[test]
    fn uncommitted_works_before_the_first_commit() {
        let repo = TestRepo::new();
        repo.write("a.txt", "a\n");

        let result = snapshot(&repo, &uncommitted(true));

        assert_eq!(paths(&repo, result), ["a.txt"]);
    }

    #[test]
    fn worktree_includes_commits_and_uncommitted_changes() {
        let repo = TestRepo::new();
        let fork = repo.commit_file("a.txt", "a\n");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wt");
        repo.open().worktree("wt", &path, None).unwrap();
        let worktree = TestRepo::at(&path);
        worktree.commit_file("committed.txt", "c\n");
        worktree.write("pending.txt", "p\n");

        let result = snapshot(
            &repo,
            &SourceSpec::Worktree {
                path: path.to_str().unwrap().into(),
                base: None,
            },
        );

        assert_eq!(result.base, fork);
        assert_eq!(paths(&repo, result), ["committed.txt", "pending.txt"]);
    }

    #[test]
    fn worktree_of_another_repo_is_rejected() {
        let repo = TestRepo::new();
        repo.commit_file("a.txt", "a\n");
        let other = TestRepo::new();
        other.commit_file("a.txt", "a\n");
        let spec = SourceSpec::Worktree {
            path: other.path().to_str().unwrap().into(),
            base: None,
        };

        let result = spec.diff_source().unwrap().snapshot(&repo.open());

        assert!(result.is_err());
    }
}
