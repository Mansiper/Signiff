//! Merge, squash, rebase and revert, computed in memory: they only create objects, so a
//! conflict leaves every branch and working tree as it was.

use anyhow::{Context, Result, bail};
use git2::{
    Commit, Index, IndexEntry, MergeFileInput, MergeFileOptions, Oid, Repository, Signature, Sort,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeMethod {
    #[default]
    Merge,
    Squash,
    Rebase,
}

/// One place where the two sides disagree. A side that deleted the file has no text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictBlock {
    pub ours: Option<String>,
    pub theirs: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictFile {
    pub path: String,
    /// Its sides cannot be shown.
    pub binary: bool,
    pub blocks: Vec<ConflictBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    /// What was being merged into (or rebased onto, or reverted on).
    pub base_sha: String,
    /// What was being merged, rebased or reverted.
    pub head_sha: String,
    /// Names of the two sides, as `ours` and `theirs` of the blocks.
    pub ours_label: String,
    pub theirs_label: String,
    pub files: Vec<ConflictFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rewrite {
    /// The new tip.
    Done(Oid),
    Conflict(Conflict),
}

/// Longer than git's, so that file content is not mistaken for a marker.
const MARKER_SIZE: u16 = 32;

/// Merges `head` into `onto` and returns the new tip of the target branch.
pub fn merge(
    repo: &Repository,
    onto: Oid,
    head: Oid,
    method: MergeMethod,
    message: &str,
    signature: &Signature,
    labels: (&str, &str),
) -> Result<Rewrite> {
    if onto == head || repo.graph_descendant_of(onto, head)? {
        bail!(
            "nothing to merge: {} already contains {}",
            labels.0,
            labels.1
        );
    }
    if method == MergeMethod::Rebase {
        return rebase(repo, head, onto, signature, labels);
    }
    let ours = repo.find_commit(onto)?;
    let theirs = repo.find_commit(head)?;
    let mut index = repo.merge_commits(&ours, &theirs, None)?;
    if index.has_conflicts() {
        return conflict(repo, &index, onto, head, labels);
    }
    let parents: &[&Commit] = match method {
        MergeMethod::Squash => &[&ours],
        _ => &[&ours, &theirs],
    };
    let tree = repo.find_tree(index.write_tree_to(repo)?)?;
    let commit = repo.commit(None, signature, signature, message, &tree, parents)?;
    Ok(Rewrite::Done(commit))
}

/// Replays the commits of `head` that `onto` does not have on top of `onto`. Like git, it
/// drops merge commits and commits that become empty.
pub fn rebase(
    repo: &Repository,
    head: Oid,
    onto: Oid,
    committer: &Signature,
    labels: (&str, &str),
) -> Result<Rewrite> {
    if onto == head || repo.graph_descendant_of(head, onto)? {
        bail!("{} is already up to date with {}", labels.1, labels.0);
    }
    let mut walk = repo.revwalk()?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)?;
    walk.push(head)?;
    walk.hide(onto)?;
    let mut tip = repo.find_commit(onto)?;
    for id in walk {
        let commit = repo.find_commit(id?)?;
        if commit.parent_count() > 1 {
            continue;
        }
        let mut index = repo.cherrypick_commit(&commit, &tip, 0, None)?;
        if index.has_conflicts() {
            return conflict(repo, &index, onto, head, labels);
        }
        let tree = index.write_tree_to(repo)?;
        if tree == tip.tree_id() {
            continue;
        }
        let message = String::from_utf8_lossy(commit.message_bytes()).into_owned();
        let id = repo.commit(
            None,
            &commit.author(),
            committer,
            &message,
            &repo.find_tree(tree)?,
            &[&tip],
        )?;
        tip = repo.find_commit(id)?;
    }
    Ok(Rewrite::Done(tip.id()))
}

/// One commit on top of `tip` that takes out everything between `base` and `head`.
pub fn revert(
    repo: &Repository,
    tip: Oid,
    base: Oid,
    head: Oid,
    message: &str,
    signature: &Signature,
    labels: (&str, &str),
) -> Result<Rewrite> {
    if tip != head && !repo.graph_descendant_of(tip, head)? {
        bail!("{} does not contain the reviewed commits", labels.0);
    }
    let ours = repo.find_commit(tip)?;
    let mut index = repo.merge_trees(
        &repo.find_commit(head)?.tree()?,
        &ours.tree()?,
        &repo.find_commit(base)?.tree()?,
        None,
    )?;
    if index.has_conflicts() {
        return conflict(repo, &index, tip, head, labels);
    }
    let tree = index.write_tree_to(repo)?;
    if tree == ours.tree_id() {
        bail!(
            "nothing to revert: {} no longer has these changes",
            labels.0
        );
    }
    let tree = repo.find_tree(tree)?;
    let commit = repo.commit(None, signature, signature, message, &tree, &[&ours])?;
    Ok(Rewrite::Done(commit))
}

fn conflict(
    repo: &Repository,
    index: &Index,
    base: Oid,
    head: Oid,
    (ours_label, theirs_label): (&str, &str),
) -> Result<Rewrite> {
    let mut files = Vec::new();
    for entry in index.conflicts()? {
        let entry = entry?;
        let path = entry
            .our
            .as_ref()
            .or(entry.their.as_ref())
            .or(entry.ancestor.as_ref())
            .map(|e| String::from_utf8_lossy(&e.path).into_owned())
            .context("a conflict without a path")?;
        files.push(conflict_file(
            repo,
            path,
            entry.ancestor.as_ref(),
            entry.our.as_ref(),
            entry.their.as_ref(),
        )?);
    }
    Ok(Rewrite::Conflict(Conflict {
        base_sha: base.to_string(),
        head_sha: head.to_string(),
        ours_label: ours_label.to_owned(),
        theirs_label: theirs_label.to_owned(),
        files,
    }))
}

fn conflict_file(
    repo: &Repository,
    path: String,
    ancestor: Option<&IndexEntry>,
    ours: Option<&IndexEntry>,
    theirs: Option<&IndexEntry>,
) -> Result<ConflictFile> {
    // `None` for a missing side; a submodule has no blob and counts as binary.
    let mut binary = false;
    let mut read = |entry: Option<&IndexEntry>| -> Option<Vec<u8>> {
        let blob = entry.map(|e| repo.find_blob(e.id));
        match blob {
            Some(Ok(blob)) => {
                binary |= blob.is_binary();
                Some(blob.content().to_vec())
            }
            Some(Err(_)) => {
                binary = true;
                None
            }
            None => None,
        }
    };
    let (ancestor, ours, theirs) = (read(ancestor), read(ours), read(theirs));
    let text = |side: &Vec<u8>| String::from_utf8_lossy(side).into_owned();
    let blocks = match (&ours, &theirs) {
        _ if binary => Vec::new(),
        (Some(ours), Some(theirs)) => {
            let mut base = MergeFileInput::new();
            base.content(ancestor.as_deref().unwrap_or_default());
            let mut left = MergeFileInput::new();
            left.content(ours);
            let mut right = MergeFileInput::new();
            right.content(theirs);
            let mut options = MergeFileOptions::new();
            options.marker_size(MARKER_SIZE);
            let merged = git2::merge_file(&base, &left, &right, Some(&mut options))?;
            blocks(&String::from_utf8_lossy(merged.content()))
        }
        _ => vec![ConflictBlock {
            ours: ours.as_ref().map(text),
            theirs: theirs.as_ref().map(text),
        }],
    };
    Ok(ConflictFile {
        path,
        binary,
        blocks,
    })
}

/// The two sides of every marked region of a merged file.
fn blocks(merged: &str) -> Vec<ConflictBlock> {
    let marker = |c: char| c.to_string().repeat(MARKER_SIZE.into());
    let (start, middle, end) = (marker('<'), marker('='), marker('>'));
    let mut blocks = Vec::new();
    let mut current: Option<(String, String, bool)> = None;
    for line in merged.split_inclusive('\n') {
        if line.starts_with(&start) {
            current = Some((String::new(), String::new(), false));
        } else if let Some((ours, theirs, second)) = &mut current {
            if line.starts_with(&middle) {
                *second = true;
            } else if line.starts_with(&end) {
                blocks.push(ConflictBlock {
                    ours: Some(std::mem::take(ours)),
                    theirs: Some(std::mem::take(theirs)),
                });
                current = None;
            } else if *second {
                theirs.push_str(line);
            } else {
                ours.push_str(line);
            }
        }
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    /// `main` and `feature` each with one commit of their own.
    fn diverged(main: (&str, &str), feature: (&str, &str)) -> (TestRepo, Oid, Oid) {
        let repo = TestRepo::new();
        repo.commit_file("a.txt", "1\n2\n3\n");
        repo.checkout_new("feature");
        let head = repo.commit_file(feature.0, feature.1);
        repo.checkout("main");
        let onto = repo.commit_file(main.0, main.1);
        (repo, onto, head)
    }

    fn signature() -> Signature<'static> {
        Signature::now("Test", "test@example.com").unwrap()
    }

    fn done(result: Rewrite) -> Oid {
        match result {
            Rewrite::Done(id) => id,
            Rewrite::Conflict(conflict) => panic!("{conflict:?}"),
        }
    }

    fn files(repo: &Repository, commit: Oid) -> Vec<String> {
        let tree = repo.find_commit(commit).unwrap().tree().unwrap();
        tree.iter().map(|e| e.name().unwrap().to_owned()).collect()
    }

    fn run(repo: &TestRepo, onto: Oid, head: Oid, method: MergeMethod) -> Rewrite {
        let git = repo.open();
        merge(
            &git,
            onto,
            head,
            method,
            "m",
            &signature(),
            ("main", "feature"),
        )
        .unwrap()
    }

    #[test]
    fn each_method_shapes_history() {
        let (repo, onto, head) = diverged(("m.txt", "m\n"), ("f.txt", "f\n"));
        let git = repo.open();

        for (method, parents) in [
            (MergeMethod::Merge, vec![onto, head]),
            (MergeMethod::Squash, vec![onto]),
            (MergeMethod::Rebase, vec![onto]),
        ] {
            let tip = done(run(&repo, onto, head, method));

            let commit = git.find_commit(tip).unwrap();
            assert_eq!(
                commit.parent_ids().collect::<Vec<_>>(),
                parents,
                "{method:?}"
            );
            assert_eq!(files(&git, tip), ["a.txt", "f.txt", "m.txt"]);
        }
    }

    #[test]
    fn a_conflict_reports_both_sides_and_moves_nothing() {
        let (repo, onto, head) = diverged(("a.txt", "1\nmain\n3\n"), ("a.txt", "1\nfeature\n3\n"));

        for method in [MergeMethod::Merge, MergeMethod::Squash, MergeMethod::Rebase] {
            let Rewrite::Conflict(conflict) = run(&repo, onto, head, method) else {
                panic!("{method:?} did not conflict");
            };

            assert_eq!(conflict.base_sha, onto.to_string());
            assert_eq!(conflict.head_sha, head.to_string());
            assert_eq!(conflict.files[0].path, "a.txt");
            assert_eq!(
                conflict.files[0].blocks,
                [ConflictBlock {
                    ours: Some("main\n".into()),
                    theirs: Some("feature\n".into()),
                }]
            );
        }
        assert_eq!(repo.open().head().unwrap().target(), Some(onto));
    }

    #[test]
    fn a_deleted_side_has_no_text() {
        let repo = TestRepo::new();
        repo.commit_file("a.txt", "a\n");
        repo.checkout_new("feature");
        let head = repo.commit_file("a.txt", "changed\n");
        repo.checkout("main");
        std::fs::remove_file(repo.path().join("a.txt")).unwrap();
        let onto = repo.commit();

        let Rewrite::Conflict(conflict) = run(&repo, onto, head, MergeMethod::Merge) else {
            panic!("no conflict");
        };

        assert_eq!(conflict.files[0].blocks[0].ours, None);
        assert_eq!(
            conflict.files[0].blocks[0].theirs.as_deref(),
            Some("changed\n")
        );
    }

    #[test]
    fn merging_a_contained_branch_is_refused() {
        let (repo, onto, _) = diverged(("m.txt", "m\n"), ("f.txt", "f\n"));
        let git = repo.open();
        let parent = git.find_commit(onto).unwrap().parent_id(0).unwrap();

        let result = merge(
            &git,
            onto,
            parent,
            MergeMethod::Merge,
            "m",
            &signature(),
            ("a", "b"),
        );

        assert!(result.is_err());
    }

    #[test]
    fn revert_takes_out_the_range_and_keeps_later_work() {
        let repo = TestRepo::new();
        let base = repo.commit_file("a.txt", "a\n");
        repo.commit_file("b.txt", "b\n");
        let head = repo.commit_file("c.txt", "c\n");
        let tip = repo.commit_file("d.txt", "d\n");
        let git = repo.open();

        let reverted = done(
            revert(
                &git,
                tip,
                base,
                head,
                "Revert",
                &signature(),
                ("main", "range"),
            )
            .unwrap(),
        );

        assert_eq!(files(&git, reverted), ["a.txt", "d.txt"]);
        assert_eq!(
            git.find_commit(reverted).unwrap().parent_id(0).unwrap(),
            tip
        );
    }
}
