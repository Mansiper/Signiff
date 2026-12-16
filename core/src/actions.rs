//! What the user can do from a tab, safely: every change is checked first, backed up under
//! `refs/signiff/backup/`, recorded in `actions` and can be undone. Only the app calls this.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use git2::build::CheckoutBuilder;
use git2::{Delta, Oid, Repository, Signature};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::git;
use crate::publish;
use crate::repos;
use crate::rewrite::{self, Conflict, MergeMethod, Rewrite};
use crate::source::SourceSpec;
use crate::worktrees::{self, DirtyTree, Stash};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    /// `remember` makes `method` the default of the repo.
    Merge {
        method: MergeMethod,
        #[serde(default)]
        remove_worktree: bool,
        #[serde(default)]
        remember: bool,
    },
    Rebase,
    DeleteBranch,
    Revert,
    Commit,
    Discard,
    MarkReviewed,
    Close,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Self::Merge { .. } => "merge",
            Self::Rebase => "rebase",
            Self::DeleteBranch => "delete_branch",
            Self::Revert => "revert",
            Self::Commit => "commit",
            Self::Discard => "discard",
            Self::MarkReviewed => "mark_reviewed",
            Self::Close => "close",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub action: Action,
    /// The revision the user is looking at.
    #[serde(default)]
    pub revision: i64,
    /// The branch the confirmation named: the action is refused if it would act on another.
    #[serde(default)]
    pub target: Option<String>,
    /// Stash uncommitted changes and continue.
    #[serde(default)]
    pub stash: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    Done {
        /// Changes were stashed to get here.
        stashed: bool,
    },
    /// Nothing was done: these working trees have changes.
    Dirty { trees: Vec<DirtyTree> },
    /// Nothing was done: the source moved past the reviewed revision.
    Moved,
    /// Nothing was done.
    Conflict { conflict: Conflict },
}

/// The action bar of a tab.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Bar {
    pub actions: Vec<&'static str>,
    /// The reviewed branch.
    pub branch: Option<String>,
    /// The branch `actions` act on: the base of a branch, else the one checked out.
    pub target: Option<String>,
    pub range: Option<String>,
    pub merge_method: MergeMethod,
    /// The source is a worktree that can be removed after a merge.
    pub removable_worktree: Option<String>,
    pub undo: Option<Entry>,
    /// Newest first.
    pub history: Vec<Entry>,
    /// The conflict that stopped the last action.
    pub conflict: Option<Conflict>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub id: i64,
    pub kind: String,
    pub target: String,
    /// `done`, `undone`, `conflict`, `failed` or `pending` (interrupted).
    pub result: String,
    pub backup_ref: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Move {
    branch: String,
    from: Option<String>,
    to: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Removed {
    name: String,
    path: PathBuf,
    branch: String,
    tip: String,
}

/// `actions.params_json`: what `undo` needs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    previous_state: String,
    target: String,
    moves: Vec<Move>,
    stashes: Vec<Stash>,
    removed: Option<Removed>,
    /// Commits keeping the index, and the files, from before a commit or discard.
    index: Option<String>,
    work: Option<String>,
    conflict: Option<Conflict>,
}

struct Review {
    id: i64,
    repo_id: i64,
    path: Option<PathBuf>,
    source: SourceSpec,
    state: String,
    title: String,
    summary: String,
}

impl Review {
    fn load(conn: &Connection, id: i64) -> Result<Self> {
        let (repo_id, path, source, state, title, summary) = conn.query_row(
            "SELECT p.id, p.local_path, r.source_json, r.state, r.task_title, r.task_summary
             FROM reviews r JOIN repos p ON p.id = r.repo_id WHERE r.id = ?1",
            [id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )?;
        Ok(Self {
            id,
            repo_id,
            path: path.map(PathBuf::from),
            source: serde_json::from_str(&source)?,
            state,
            title,
            summary,
        })
    }

    fn path(&self) -> Result<&Path> {
        self.path
            .as_deref()
            .context("no local clone of this repo is known")
    }

    fn git(&self) -> Result<Repository> {
        git::open(self.path()?)
    }

    /// The worktree of a worktree source, while it exists.
    fn worktree(&self) -> Option<PathBuf> {
        match &self.source {
            SourceSpec::Worktree { path, .. } => {
                Some(PathBuf::from(path)).filter(|path| path.exists())
            }
            _ => None,
        }
    }

    fn base(&self) -> Option<&str> {
        match &self.source {
            SourceSpec::Branch { base, .. } | SourceSpec::Worktree { base, .. } => base.as_deref(),
            _ => None,
        }
    }
}

/// The last worktree removal that has not been undone.
fn removal(conn: &Connection, review_id: i64) -> Result<Option<Removed>> {
    let records: Vec<String> = conn
        .prepare(
            "SELECT params_json FROM actions
             WHERE review_id = ?1 AND result = 'done' ORDER BY id DESC",
        )?
        .query_map([review_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(records
        .iter()
        .find_map(|json| serde_json::from_str::<Record>(json).ok()?.removed))
}

/// The local branch under review, for branch and worktree sources.
fn source_branch(conn: &Connection, review: &Review) -> Result<Option<String>> {
    Ok(match &review.source {
        SourceSpec::Branch { branch, .. } => Some(branch.clone()),
        SourceSpec::Worktree { .. } => match review.worktree() {
            Some(path) => worktrees::current_branch(&git::open(&path)?),
            None => removal(conn, review.id)?.map(|removed| removed.branch),
        },
        _ => None,
    })
}

/// The local branch a reviewed branch is merged into.
fn base_branch(repo: &Repository, base: Option<&str>) -> Result<String> {
    let name = match base {
        Some(base) => base.to_owned(),
        None => git::default_branch(repo)?,
    };
    let short = name
        .trim_start_matches("refs/heads/")
        .trim_start_matches("refs/remotes/")
        .to_owned();
    [Some(short.as_str()), short.strip_prefix("origin/")]
        .into_iter()
        .flatten()
        .find(|name| worktrees::tip(repo, name).is_some())
        .map(str::to_owned)
        .with_context(|| format!("the base {name:?} is not a local branch"))
}

/// Whether the source is no longer what the revision `number` showed.
fn moved(conn: &Connection, review: &Review, number: i64) -> Result<bool> {
    let (latest, base, head): (i64, String, String) = conn
        .query_row(
            "SELECT number, base_sha, head_sha FROM revisions
             WHERE review_id = ?1 ORDER BY number DESC LIMIT 1",
            [review.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .context("this review has no diff")?;
    if number != latest {
        return Ok(true);
    }
    let repo = review.git()?;
    Ok(match &review.source {
        SourceSpec::Range { .. } | SourceSpec::Pr { .. } => false,
        SourceSpec::Worktree { .. } if review.worktree().is_none() => {
            let removed = removal(conn, review.id)?.context("the worktree is gone")?;
            worktrees::tip(&repo, &removed.branch).map(|id| id.to_string()) != Some(removed.tip)
        }
        source => {
            let now = source.diff_source()?.snapshot(&repo)?;
            now.head.to_string() != head
                || matches!(source, SourceSpec::Uncommitted { .. }) && now.base.to_string() != base
        }
    })
}

/// Whether the working tree has changes a commit or discard would take.
fn has_changes(review: &Review) -> Result<bool> {
    let repo = review.git()?;
    let now = review.source.diff_source()?.snapshot(&repo)?;
    Ok(repo.find_object(now.base, None)?.peel_to_tree()?.id() != now.head)
}

/// The commits a revert takes back: a range, or a merged pull request (the first parent of its
/// merge commit up to the merge commit).
fn reverted_range(conn: &Connection, review: &Review) -> Result<Option<(String, String)>> {
    match &review.source {
        SourceSpec::Range { base_sha, head_sha } => Ok(Some((base_sha.clone(), head_sha.clone()))),
        SourceSpec::Pr { .. } => Ok(conn
            .query_row(
                "SELECT base_sha, head_sha, merged_by_agent FROM revisions
                 WHERE review_id = ?1 ORDER BY number DESC LIMIT 1",
                [review.id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, bool>(2)?)),
            )
            .optional()?
            .filter(|(_, _, merged)| *merged)
            .map(|(base, head, _)| (base, head))),
        _ => Ok(None),
    }
}

/// The source actions that make sense right now.
fn source_actions(conn: &Connection, review: &Review, bar: &mut Bar) -> Result<()> {
    if matches!(review.state.as_str(), "closed" | "reverted") {
        return Ok(());
    }
    let latest: Option<i64> = conn.query_row(
        "SELECT MAX(number) FROM revisions WHERE review_id = ?1",
        [review.id],
        |row| row.get(0),
    )?;
    if latest.is_none() {
        return Ok(());
    }
    let repo = review.git()?;
    match &review.source {
        // Open pull requests are acted on through the host (`pr::run_action`).
        SourceSpec::Pr { .. } | SourceSpec::Range { .. } => {
            let Some((base_sha, head_sha)) = reverted_range(conn, review)? else {
                return Ok(());
            };
            bar.target = worktrees::current_branch(&repo);
            let short = |sha: &str| sha.chars().take(7).collect::<String>();
            bar.range = Some(format!("{}..{}", short(&base_sha), short(&head_sha)));
            if bar.target.is_some() {
                bar.actions.push("revert");
            }
        }
        SourceSpec::Uncommitted { .. } => {
            bar.target = worktrees::current_branch(&repo);
            if bar.target.is_some() && has_changes(review)? {
                bar.actions.extend(["commit", "discard"]);
            }
        }
        SourceSpec::Branch { .. } | SourceSpec::Worktree { .. } => {
            bar.branch = source_branch(conn, review)?;
            let Some(branch) = bar.branch.clone() else {
                return Ok(());
            };
            let Some(head) = worktrees::tip(&repo, &branch) else {
                return Ok(());
            };
            let base = base_branch(&repo, review.base()).ok();
            bar.target = base.clone();
            if let Some(base) = base.filter(|base| *base != branch)
                && let Some(onto) = worktrees::tip(&repo, &base)
                && review.state != "merged"
            {
                if onto != head && !repo.graph_descendant_of(onto, head)? {
                    bar.actions.push("merge");
                }
                if onto != head && !repo.graph_descendant_of(head, onto)? {
                    bar.actions.push("rebase");
                }
                if let Some(path) = review.worktree() {
                    bar.removable_worktree =
                        linked_name(&repo, &path)?.map(|_| path.to_string_lossy().into_owned());
                }
            }
            if worktrees::checkouts(&repo, &branch)?.is_empty() {
                bar.actions.push("delete_branch");
            }
        }
    }
    Ok(())
}

/// A conflict that stopped an action, with the action, for handing it to the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    pub action: String,
    pub target: String,
    #[serde(flatten)]
    pub conflict: Conflict,
}

/// The conflict that stopped the last action, while that is still the last thing done.
pub fn handoff(conn: &Connection, review_id: i64) -> Result<Option<Handoff>> {
    let Some(last) = history(conn, review_id)?.into_iter().next() else {
        return Ok(None);
    };
    if last.result != "conflict" {
        return Ok(None);
    }
    Ok(record(conn, last.id)?.conflict.map(|conflict| Handoff {
        action: last.kind,
        target: last.target,
        conflict,
    }))
}

pub fn bar(conn: &Connection, review_id: i64) -> Result<Bar> {
    let review = Review::load(conn, review_id)?;
    let mut bar = Bar {
        merge_method: repos::merge_method(conn, review.repo_id)?,
        history: history(conn, review_id)?,
        ..Bar::default()
    };
    // A repo that is gone or odd must not take the tab's other buttons with it.
    if source_actions(conn, &review, &mut bar).is_err() {
        bar.actions.clear();
    }
    if !matches!(
        review.state.as_str(),
        "reviewed" | "merged" | "reverted" | "closed"
    ) {
        bar.actions.push("mark_reviewed");
    }
    if !matches!(review.state.as_str(), "merged" | "reverted" | "closed") {
        bar.actions.push("close");
    }
    bar.undo = bar
        .history
        .iter()
        .find(|e| e.result == "done")
        .filter(|e| !is_remote(&e.kind))
        .cloned();
    if let Some(last) = bar.history.first()
        && last.result == "conflict"
    {
        bar.conflict = record(conn, last.id)?.conflict;
    }
    Ok(bar)
}

fn history(conn: &Connection, review_id: i64) -> Result<Vec<Entry>> {
    Ok(conn
        .prepare(
            "SELECT id, kind, params_json, result, backup_ref, created_at FROM actions
             WHERE review_id = ?1 ORDER BY id DESC",
        )?
        .query_map([review_id], |row| {
            let record: Record =
                serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or_default();
            Ok(Entry {
                id: row.get(0)?,
                kind: row.get(1)?,
                target: record.target,
                result: row.get(3)?,
                backup_ref: row.get(4)?,
                created_at: row.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn record(conn: &Connection, action_id: i64) -> Result<Record> {
    let json: String = conn.query_row(
        "SELECT params_json FROM actions WHERE id = ?1",
        [action_id],
        |row| row.get(0),
    )?;
    Ok(serde_json::from_str(&json)?)
}

fn insert(conn: &Connection, review_id: i64, kind: &str, record: &Record) -> Result<i64> {
    conn.execute(
        "INSERT INTO actions (review_id, kind, params_json, result, created_at)
         VALUES (?1, ?2, ?3, 'pending', unixepoch())",
        params![review_id, kind, serde_json::to_string(record)?],
    )?;
    Ok(conn.last_insert_rowid())
}

fn finish(
    conn: &Connection,
    action_id: i64,
    result: &str,
    record: &Record,
    error: Option<String>,
) -> Result<()> {
    conn.execute(
        "UPDATE actions SET result = ?2, params_json = ?3, error = ?4 WHERE id = ?1",
        params![action_id, result, serde_json::to_string(record)?, error],
    )?;
    Ok(())
}

pub(crate) fn set_state(conn: &Connection, review_id: i64, state: &str) -> Result<()> {
    conn.execute(
        "UPDATE reviews SET state = ?2 WHERE id = ?1",
        params![review_id, state],
    )?;
    Ok(())
}

/// Records an action that was done on the host (a pull request), which Undo cannot reach.
pub(crate) fn log(
    conn: &Connection,
    review_id: i64,
    kind: &str,
    target: &str,
    previous_state: &str,
    error: Option<String>,
) -> Result<()> {
    let record = Record {
        previous_state: previous_state.to_owned(),
        target: target.to_owned(),
        ..Record::default()
    };
    let id = insert(conn, review_id, kind, &record)?;
    let result = if error.is_some() { "failed" } else { "done" };
    finish(conn, id, result, &record, error)
}

pub(crate) fn repo_id(conn: &Connection, review_id: i64) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT repo_id FROM reviews WHERE id = ?1",
        [review_id],
        |row| row.get(0),
    )?)
}

/// Done on the host: nothing local to take back.
fn is_remote(kind: &str) -> bool {
    kind.starts_with("pr_")
}

fn signature(repo: &Repository) -> Result<Signature<'static>> {
    repo.signature()
        .context("set user.name and user.email in git")
}

/// The name of the linked worktree at `path`; `None` for the main working tree.
fn linked_name(repo: &Repository, path: &Path) -> Result<Option<String>> {
    let wanted = path.canonicalize()?;
    Ok(worktrees::linked(repo)?
        .into_iter()
        .find(|(_, path)| path.canonicalize().is_ok_and(|p| p == wanted))
        .map(|(name, _)| name))
}

/// Keeps a commit in the repo, so that the index of a working tree can be restored.
fn keep(repo: &Repository, tree: Oid, parent: Oid) -> Result<String> {
    let signature = signature(repo)?;
    let parent = repo.find_commit(parent).ok();
    let id = repo.commit(
        None,
        &signature,
        &signature,
        "signiff backup",
        &repo.find_tree(tree)?,
        &parent.iter().collect::<Vec<_>>(),
    )?;
    Ok(id.to_string())
}

/// What an action is going to do, worked out without changing anything.
struct Plan {
    record: Record,
    /// Working trees that must be clean.
    trees: Vec<PathBuf>,
    remove: Option<Removed>,
    /// The new state of the review, if it changes.
    state: Option<&'static str>,
}

enum Planned {
    Ready(Box<Plan>),
    Conflict(Conflict),
}

fn plan(conn: &Connection, review: &Review, request: &Request) -> Result<Planned> {
    let repo = review.git()?;
    let mut plan = Plan {
        record: Record {
            previous_state: review.state.clone(),
            ..Record::default()
        },
        trees: Vec::new(),
        remove: None,
        state: None,
    };
    // The branch the confirmation has to name.
    let confirmed = |name: &str| {
        if request.target.as_deref() != Some(name) {
            bail!("the target is now {name}: check and confirm again");
        }
        Ok(())
    };
    let current = || worktrees::current_branch(&repo).context("check out a branch first");
    let commit_id = |id: Option<Oid>| id.map(|id| id.to_string());

    match request.action {
        Action::Merge { .. } | Action::Rebase => {
            let branch = source_branch(conn, review)?.context("there is no branch to act on")?;
            let head = worktrees::tip(&repo, &branch)
                .with_context(|| format!("no local branch {branch:?}"))?;
            let base = base_branch(&repo, review.base())?;
            if base == branch {
                bail!("{branch} is the base itself");
            }
            confirmed(&base)?;
            let onto = worktrees::tip(&repo, &base).context("the base branch is gone")?;
            let labels = (base.as_str(), branch.as_str());
            let signature = signature(&repo)?;
            let (moved_branch, from, result) = match request.action {
                Action::Merge {
                    method,
                    remove_worktree,
                    ..
                } => {
                    let message = match method {
                        MergeMethod::Squash => format!("{}\n\n{}\n", review.title, review.summary),
                        _ => format!("Merge branch '{branch}' into {base}\n\n{}\n", review.title),
                    };
                    if remove_worktree {
                        let path = review
                            .worktree()
                            .context("there is no worktree to remove")?;
                        let name = linked_name(&repo, &path)?
                            .context("the main working tree cannot be removed")?;
                        let worktree = worktrees::main_repo(&repo)?.find_worktree(&name)?;
                        if matches!(worktree.is_locked()?, git2::WorktreeLockStatus::Locked(_)) {
                            bail!("the worktree {name} is locked");
                        }
                        plan.remove = Some(Removed {
                            name,
                            path,
                            branch: branch.clone(),
                            tip: head.to_string(),
                        });
                    }
                    plan.state = Some("merged");
                    let result =
                        rewrite::merge(&repo, onto, head, method, &message, &signature, labels)?;
                    (base.clone(), onto, result)
                }
                _ => {
                    let result = rewrite::rebase(&repo, head, onto, &signature, labels)?;
                    (branch.clone(), head, result)
                }
            };
            let to = match result {
                Rewrite::Done(to) => to,
                Rewrite::Conflict(conflict) => return Ok(Planned::Conflict(conflict)),
            };
            plan.trees = worktrees::checkouts(&repo, &base)?;
            plan.trees.extend(worktrees::checkouts(&repo, &branch)?);
            plan.trees.extend(review.worktree());
            plan.record.target = base;
            plan.record.moves.push(Move {
                branch: moved_branch,
                from: commit_id(Some(from)),
                to: commit_id(Some(to)),
            });
        }
        Action::DeleteBranch => {
            let branch = source_branch(conn, review)?.context("there is no branch to delete")?;
            confirmed(&branch)?;
            let head = worktrees::tip(&repo, &branch)
                .with_context(|| format!("no local branch {branch:?}"))?;
            if let Some(path) = worktrees::checkouts(&repo, &branch)?.first() {
                bail!("{branch} is checked out in {}", path.display());
            }
            plan.state = (review.state != "merged").then_some("closed");
            plan.record.target.clone_from(&branch);
            plan.record.moves.push(Move {
                branch,
                from: commit_id(Some(head)),
                to: None,
            });
        }
        Action::Revert => {
            let (base_sha, head_sha) = reverted_range(conn, review)?
                .context("only a commit range or a merged pull request can be reverted")?;
            let branch = current()?;
            confirmed(&branch)?;
            let tip = worktrees::tip(&repo, &branch).context("the branch has no commits")?;
            let base = repo.revparse_single(&base_sha)?.peel_to_commit()?.id();
            let head = repo.revparse_single(&head_sha)?.peel_to_commit()?.id();
            let message = format!(
                "Revert \"{}\"\n\nThis reverts {base}..{head}.\n",
                review.title
            );
            let range = "the reviewed commits";
            let result = rewrite::revert(
                &repo,
                tip,
                base,
                head,
                &message,
                &signature(&repo)?,
                (&branch, range),
            )?;
            let to = match result {
                Rewrite::Done(to) => to,
                Rewrite::Conflict(conflict) => return Ok(Planned::Conflict(conflict)),
            };
            plan.trees = worktrees::checkouts(&repo, &branch)?;
            plan.state = Some("reverted");
            plan.record.target.clone_from(&branch);
            plan.record.moves.push(Move {
                branch,
                from: commit_id(Some(tip)),
                to: commit_id(Some(to)),
            });
        }
        Action::Commit | Action::Discard => {
            let branch = current()?;
            confirmed(&branch)?;
            if !has_changes(review)? {
                bail!("there is nothing uncommitted");
            }
            let tip = worktrees::tip(&repo, &branch);
            let tree = review.source.diff_source()?.snapshot(&repo)?.head;
            let mut index = repo.index()?;
            index.read(false)?;
            let parent = tip.unwrap_or(Oid::ZERO_SHA1);
            plan.record.index = Some(keep(&repo, index.write_tree()?, parent)?);
            plan.record.target.clone_from(&branch);
            if request.action == Action::Commit {
                let signature = signature(&repo)?;
                let parents = tip.map(|id| repo.find_commit(id)).transpose()?;
                let commit = repo.commit(
                    None,
                    &signature,
                    &signature,
                    &format!("{}\n", review.title),
                    &repo.find_tree(tree)?,
                    &parents.iter().collect::<Vec<_>>(),
                )?;
                plan.state = Some("reviewed");
                plan.record.moves.push(Move {
                    branch,
                    from: commit_id(tip),
                    to: commit_id(Some(commit)),
                });
            } else {
                let tip = tip.context("there is no commit to go back to")?;
                plan.record.work = Some(keep(&repo, tree, tip)?);
                plan.state = Some("closed");
            }
        }
        Action::MarkReviewed | Action::Close => bail!("not a git action"),
    }
    plan.trees.sort();
    plan.trees.dedup();
    Ok(Planned::Ready(Box::new(plan)))
}

/// The dirty ones among `trees`; all of them must be between git operations.
fn check_trees(trees: &[PathBuf]) -> Result<Vec<DirtyTree>> {
    let mut found = Vec::new();
    for path in trees {
        worktrees::ensure_idle(path)?;
        let files = worktrees::dirty(path)?;
        if !files.is_empty() {
            found.push(DirtyTree {
                path: path.to_string_lossy().into_owned(),
                files,
            });
        }
    }
    Ok(found)
}

fn stash_all(dirty: &[DirtyTree], message: &str) -> Result<Vec<Stash>> {
    let mut stashes = Vec::new();
    for tree in dirty {
        match worktrees::stash(Path::new(&tree.path), message) {
            Ok(stash) => stashes.push(stash),
            Err(error) => {
                unstash_all(&stashes)?;
                return Err(error);
            }
        }
    }
    Ok(stashes)
}

/// Newest first, so that several stashes of one tree come back in order.
fn unstash_all(stashes: &[Stash]) -> Result<()> {
    stashes.iter().rev().try_for_each(worktrees::unstash)
}

/// Creates `refs/signiff/backup/<review>/<timestamp>/…` for everything about to change.
fn back_up(repo: &Repository, review_id: i64, refs: &[(String, String)]) -> Result<Option<String>> {
    if refs.is_empty() {
        return Ok(None);
    }
    let mut stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let prefix = loop {
        let prefix = format!("refs/signiff/backup/{review_id}/{stamp}");
        if repo
            .references_glob(&format!("{prefix}/*"))?
            .next()
            .is_none()
        {
            break prefix;
        }
        stamp += 1;
    };
    for (name, id) in refs {
        repo.reference(
            &format!("{prefix}/{name}"),
            Oid::from_str(id)?,
            false,
            "signiff: backup",
        )?;
    }
    Ok(Some(prefix))
}

fn oid(id: &Option<String>) -> Result<Option<Oid>> {
    Ok(id.as_deref().map(Oid::from_str).transpose()?)
}

fn tree_of(repo: &Repository, commit: &str) -> Result<Oid> {
    Ok(repo.find_commit(Oid::from_str(commit)?)?.tree_id())
}

/// Sets the index of a working tree without touching its files.
fn set_index(repo: &Repository, tree: Oid) -> Result<()> {
    let mut index = repo.index()?;
    index.read_tree(&repo.find_tree(tree)?)?;
    index.write()?;
    Ok(())
}

/// Moves a branch and leaves the files alone: a commit, or the undo of one.
fn set_branch(repo: &Repository, branch: &str, from: Option<Oid>, to: Option<Oid>) -> Result<()> {
    if worktrees::tip(repo, branch) != from {
        bail!("{branch} moved meanwhile");
    }
    let name = format!("refs/heads/{branch}");
    match (from, to) {
        (Some(from), Some(to)) => {
            repo.reference_matching(&name, to, true, from, "signiff: commit")?;
        }
        (None, Some(to)) => {
            repo.reference(&name, to, false, "signiff: commit")?;
        }
        (Some(_), None) => repo.find_reference(&name)?.delete()?,
        (None, None) => {}
    }
    Ok(())
}

/// Puts the working tree back to `HEAD`, removing only what the backup `work` holds.
fn discard(repo: &Repository, work: &str) -> Result<()> {
    let head = repo.head()?.peel_to_tree()?;
    let work = repo.find_commit(Oid::from_str(work)?)?.tree()?;
    let diff = repo.diff_tree_to_tree(Some(&head), Some(&work), None)?;
    set_index(repo, head.id())?;
    let root = repo.workdir().context("no working tree")?;
    let mut restore = CheckoutBuilder::new();
    restore.force().disable_pathspec_match(true);
    let mut restoring = false;
    // New files go first: one may be where a deleted folder has to come back.
    for delta in diff.deltas().filter(|d| d.status() == Delta::Added) {
        let path = delta.new_file().path().context("a change without a path")?;
        std::fs::remove_file(root.join(path))
            .with_context(|| format!("cannot remove {}", path.display()))?;
        let mut parent = path.parent();
        while let Some(dir) = parent.filter(|p| !p.as_os_str().is_empty()) {
            if std::fs::remove_dir(root.join(dir)).is_err() {
                break;
            }
            parent = dir.parent();
        }
    }
    for delta in diff.deltas().filter(|d| d.status() != Delta::Added) {
        let path = delta.old_file().path().context("a change without a path")?;
        restore.path(path);
        restoring = true;
    }
    if restoring {
        repo.checkout_index(None, Some(&mut restore))?;
    }
    Ok(())
}

fn apply(review: &Review, plan: &mut Plan, kind: Action) -> Result<()> {
    let repo = review.git()?;
    match kind {
        Action::Commit => {
            for step in &plan.record.moves {
                let to = oid(&step.to)?.context("a commit without a result")?;
                set_branch(&repo, &step.branch, oid(&step.from)?, Some(to))?;
                set_index(&repo, repo.find_commit(to)?.tree_id())?;
            }
        }
        Action::Discard => {
            let work = plan
                .record
                .work
                .as_deref()
                .context("nothing was backed up")?;
            discard(&repo, work)?;
        }
        _ => {
            for step in &plan.record.moves {
                worktrees::move_branch(&repo, &step.branch, oid(&step.from)?, oid(&step.to)?)?;
            }
        }
    }
    Ok(())
}

/// Runs an action. Anything but `Outcome::Done` means the repo was left as it was.
pub fn run(
    conn: &mut Connection,
    review_id: i64,
    request: &Request,
    sensitive_globs: &[String],
) -> Result<Outcome> {
    let review = Review::load(conn, review_id)?;
    let kind = request.action.name();

    if matches!(request.action, Action::MarkReviewed | Action::Close) {
        let record = Record {
            previous_state: review.state.clone(),
            ..Record::default()
        };
        let id = insert(conn, review_id, kind, &record)?;
        let state = match request.action {
            Action::Close => "closed",
            _ => "reviewed",
        };
        set_state(conn, review_id, state)?;
        finish(conn, id, "done", &record, None)?;
        return Ok(Outcome::Done { stashed: false });
    }

    if moved(conn, &review, request.revision)? {
        return Ok(Outcome::Moved);
    }
    let mut plan = match plan(conn, &review, request)? {
        Planned::Ready(plan) => *plan,
        Planned::Conflict(conflict) => {
            let record = Record {
                previous_state: review.state.clone(),
                target: request.target.clone().unwrap_or_default(),
                conflict: Some(conflict.clone()),
                ..Record::default()
            };
            let id = insert(conn, review_id, kind, &record)?;
            finish(conn, id, "conflict", &record, None)?;
            return Ok(Outcome::Conflict { conflict });
        }
    };
    let dirty = check_trees(&plan.trees)?;
    if !dirty.is_empty() {
        if !request.stash {
            return Ok(Outcome::Dirty { trees: dirty });
        }
        plan.record.stashes = stash_all(&dirty, &format!("signiff: before {kind}"))?;
    }

    // Recorded before anything moves, so that an interrupted action leaves a trace.
    let id = insert(conn, review_id, kind, &plan.record)?;
    let repo = review.git()?;
    let mut refs: Vec<(String, String)> = Vec::new();
    for step in &plan.record.moves {
        if let Some(from) = &step.from {
            refs.push((format!("heads/{}", step.branch), from.clone()));
        }
    }
    if matches!(request.action, Action::Merge { .. })
        && let Some(branch) = source_branch(conn, &review)?
        && let Some(tip) = worktrees::tip(&repo, &branch)
    {
        refs.push((format!("heads/{branch}"), tip.to_string()));
    }
    for (name, commit) in [
        ("index", &plan.record.index),
        ("worktree", &plan.record.work),
    ] {
        if let Some(commit) = commit {
            refs.push((name.to_owned(), commit.clone()));
        }
    }
    let applied = back_up(&repo, review.id, &refs).and_then(|backup| {
        conn.execute(
            "UPDATE actions SET backup_ref = ?2 WHERE id = ?1",
            params![id, backup],
        )?;
        apply(&review, &mut plan, request.action)
    });
    if let Err(error) = applied {
        // A discard can stop halfway: it stays undoable, which brings every file back.
        if request.action == Action::Discard {
            finish(conn, id, "done", &plan.record, Some(format!("{error:#}")))?;
            return Err(error.context("discard stopped halfway: Undo restores the files"));
        }
        let restored = unstash_all(&plan.record.stashes);
        finish(conn, id, "failed", &plan.record, Some(format!("{error:#}")))?;
        restored?;
        return Err(error);
    }

    let mut removal_failed = None;
    if let Some(removed) = plan.remove.take() {
        match worktrees::remove(&repo, &removed.name) {
            Ok(()) => plan.record.removed = Some(removed),
            Err(error) => removal_failed = Some(error),
        }
    }
    finish(conn, id, "done", &plan.record, None)?;
    if let Some(state) = plan.state {
        set_state(conn, review_id, state)?;
    }
    if let Action::Merge {
        method,
        remember: true,
        ..
    } = request.action
    {
        repos::set_merge_method(conn, review.repo_id, method)?;
    }
    if request.action == Action::Rebase {
        // Should this fail, the tab still offers the new version.
        let _ = publish::reload(conn, review_id, sensitive_globs);
    }
    if let Some(error) = removal_failed {
        return Err(error.context("merged, but the worktree could not be removed"));
    }
    Ok(Outcome::Done {
        stashed: !plan.record.stashes.is_empty(),
    })
}

/// Takes the latest action back, if nothing has changed what it left.
pub fn undo(
    conn: &mut Connection,
    review_id: i64,
    action_id: i64,
    stash: bool,
    sensitive_globs: &[String],
) -> Result<Outcome> {
    let review = Review::load(conn, review_id)?;
    let latest: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, kind FROM actions WHERE review_id = ?1 AND result = 'done'
             ORDER BY id DESC LIMIT 1",
            [review_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((_, kind)) = latest.filter(|(id, _)| *id == action_id) else {
        bail!("only the latest action can be undone");
    };
    if is_remote(&kind) {
        bail!("a change made on GitHub cannot be undone from here");
    }
    let record = record(conn, action_id)?;

    let mut stashed = false;
    if !record.moves.is_empty() || record.work.is_some() {
        let repo = review.git()?;
        for step in &record.moves {
            if worktrees::tip(&repo, &step.branch) != oid(&step.to)? {
                bail!(
                    "{} has changed since: undoing would lose that work",
                    step.branch
                );
            }
        }
        match kind.as_str() {
            "commit" => {
                let index = record.index.as_deref().context("no backup of the index")?;
                for step in &record.moves {
                    set_branch(&repo, &step.branch, oid(&step.to)?, oid(&step.from)?)?;
                }
                set_index(&repo, tree_of(&repo, index)?)?;
            }
            "discard" => {
                let work = record.work.as_deref().context("no backup of the files")?;
                let index = record.index.as_deref().context("no backup of the index")?;
                let work = repo.find_commit(Oid::from_str(work)?)?;
                if repo.head()?.peel_to_commit()?.id() != work.parent_id(0)? {
                    bail!("there are new commits: restoring the files would undo them");
                }
                let path = repo.workdir().context("no working tree")?.to_path_buf();
                let dirty = check_trees(&[path])?;
                if !dirty.is_empty() {
                    if !stash {
                        return Ok(Outcome::Dirty { trees: dirty });
                    }
                    stash_all(&dirty, "signiff: before undo")?;
                    stashed = true;
                }
                let mut options = CheckoutBuilder::new();
                options.safe();
                repo.checkout_tree(work.tree()?.as_object(), Some(&mut options))?;
                set_index(&repo, tree_of(&repo, index)?)?;
            }
            _ => {
                let mut trees = Vec::new();
                for step in &record.moves {
                    trees.extend(worktrees::checkouts(&repo, &step.branch)?);
                }
                if let Some(removed) = &record.removed
                    && removed.path.exists()
                {
                    bail!(
                        "{} exists again: move it away first",
                        removed.path.display()
                    );
                }
                let dirty = check_trees(&trees)?;
                if !dirty.is_empty() {
                    if !stash {
                        return Ok(Outcome::Dirty { trees: dirty });
                    }
                    stash_all(&dirty, "signiff: before undo")?;
                    stashed = true;
                }
                for step in &record.moves {
                    worktrees::move_branch(&repo, &step.branch, oid(&step.to)?, oid(&step.from)?)?;
                }
                if let Some(removed) = &record.removed {
                    worktrees::add(&repo, &removed.name, &removed.path, &removed.branch)?;
                }
            }
        }
    }

    conn.execute(
        "UPDATE actions SET result = 'undone' WHERE id = ?1",
        [action_id],
    )?;
    set_state(conn, review_id, &record.previous_state)?;
    if kind == "rebase" {
        let _ = publish::reload(conn, review_id, sensitive_globs);
    }
    // What the action itself had stashed comes back with its undo.
    unstash_all(&record.stashes).context("undone")?;
    Ok(Outcome::Done { stashed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::publish::{NewReview, ReadingStep, publish};
    use crate::testing::TestRepo;
    use crate::view;

    struct Fixture {
        _data: tempfile::TempDir,
        conn: Connection,
        repo: TestRepo,
        id: i64,
    }

    fn repository() -> TestRepo {
        let repo = TestRepo::new();
        let mut config = repo.open().config().unwrap();
        config.set_str("user.name", "Test").unwrap();
        config.set_str("user.email", "test@example.com").unwrap();
        repo.commit_file("a.txt", "a\n");
        repo
    }

    /// `feature` adds `f.txt`; `main`, which stays checked out, adds `m.txt`.
    fn diverged() -> TestRepo {
        let repo = repository();
        repo.checkout_new("feature");
        repo.commit_file("f.txt", "f\n");
        repo.checkout("main");
        repo.commit_file("m.txt", "m\n");
        repo
    }

    fn published(repo: TestRepo, source: SourceSpec) -> Fixture {
        let data = tempfile::tempdir().unwrap();
        let mut conn = db::open(data.path()).unwrap();
        let review = NewReview {
            repo: repo.path().to_str().unwrap().into(),
            source,
            title: "Add f".into(),
            summary: "Why".into(),
            reading_order: vec![ReadingStep {
                title: "Step".into(),
                note: None,
                files: vec!["f.txt".into()],
                hunk_ids: Vec::new(),
            }],
            ..NewReview::default()
        };
        let id = publish(&mut conn, &review, &[]).unwrap().review_id;
        Fixture {
            _data: data,
            conn,
            repo,
            id,
        }
    }

    fn branch(repo: TestRepo) -> Fixture {
        let source = SourceSpec::Branch {
            branch: "feature".into(),
            base: None,
        };
        published(repo, source)
    }

    fn uncommitted() -> Fixture {
        let repo = repository();
        repo.write("a.txt", "changed\n");
        repo.write("new/b.txt", "new\n");
        published(repo, SourceSpec::default())
    }

    impl Fixture {
        fn act(&mut self, action: Action) -> Outcome {
            self.act_with(action, false)
        }

        fn act_with(&mut self, action: Action, stash: bool) -> Outcome {
            let bar = self.bar();
            let target = match action {
                Action::DeleteBranch => bar.branch,
                _ => bar.target,
            };
            let revision = view::revision(&self.conn, self.id, None, &[])
                .unwrap()
                .map_or(0, |r| r.number);
            let request = Request {
                action,
                revision,
                target,
                stash,
            };
            run(&mut self.conn, self.id, &request, &[]).unwrap()
        }

        fn undo(&mut self) -> Outcome {
            let action = self.bar().undo.unwrap().id;
            undo(&mut self.conn, self.id, action, false, &[]).unwrap()
        }

        fn bar(&self) -> Bar {
            bar(&self.conn, self.id).unwrap()
        }

        fn state(&self) -> String {
            Review::load(&self.conn, self.id).unwrap().state
        }

        fn tip(&self, branch: &str) -> Option<Oid> {
            worktrees::tip(&self.repo.open(), branch)
        }

        fn read(&self, file: &str) -> Option<String> {
            std::fs::read_to_string(self.repo.path().join(file)).ok()
        }

        fn status(&self) -> Vec<(String, &'static str)> {
            worktrees::dirty(self.repo.path())
                .unwrap()
                .into_iter()
                .map(|f| (f.path, f.status))
                .collect()
        }

        fn backups(&self) -> Vec<Oid> {
            self.repo
                .open()
                .references_glob("refs/signiff/backup/*")
                .unwrap()
                .map(|r| r.unwrap().target().unwrap())
                .collect()
        }
    }

    const DONE: Outcome = Outcome::Done { stashed: false };

    fn merge(method: MergeMethod) -> Action {
        Action::Merge {
            method,
            remove_worktree: false,
            remember: false,
        }
    }

    #[test]
    fn every_merge_method_updates_the_base_and_can_be_undone() {
        for method in [MergeMethod::Merge, MergeMethod::Squash, MergeMethod::Rebase] {
            let mut test = branch(diverged());
            let (main, feature) = (test.tip("main").unwrap(), test.tip("feature").unwrap());

            assert_eq!(test.act(merge(method)), DONE, "{method:?}");

            assert_eq!(test.read("f.txt").as_deref(), Some("f\n"));
            assert_eq!(test.status(), []);
            assert_eq!(test.tip("feature"), Some(feature));
            assert_eq!(test.state(), "merged");
            assert!(test.backups().contains(&main) && test.backups().contains(&feature));

            assert_eq!(test.undo(), DONE);

            assert_eq!(test.tip("main"), Some(main));
            assert_eq!(test.read("f.txt"), None);
            assert_eq!(test.status(), []);
            assert_eq!(test.state(), "unread");
        }
    }

    #[test]
    fn a_conflict_leaves_the_repo_unchanged_and_is_kept_for_the_view() {
        let repo = repository();
        repo.checkout_new("feature");
        repo.commit_file("a.txt", "feature\n");
        repo.checkout("main");
        repo.commit_file("a.txt", "main\n");
        let mut test = branch(repo);
        test.repo.write("untouched.txt", "wip\n");
        let (main, feature) = (test.tip("main"), test.tip("feature"));

        for action in [merge(MergeMethod::Merge), Action::Rebase] {
            // Even with "stash and continue": nothing is stashed for an action that cannot run.
            let Outcome::Conflict { conflict } = test.act_with(action, true) else {
                panic!("{action:?} did not conflict");
            };

            assert_eq!(conflict.files[0].path, "a.txt");
            assert_eq!(test.bar().conflict, Some(conflict));
        }

        assert_eq!((test.tip("main"), test.tip("feature")), (main, feature));
        assert_eq!(test.read("a.txt").as_deref(), Some("main\n"));
        assert_eq!(test.status(), [("untouched.txt".into(), "new")]);
        assert_eq!(test.backups(), []);
        assert_eq!(test.bar().undo, None);
    }

    #[test]
    fn a_dirty_tree_stops_the_action_until_stashed() {
        let mut test = branch(diverged());
        test.repo.write("a.txt", "wip\n");
        let main = test.tip("main");

        let Outcome::Dirty { trees } = test.act(merge(MergeMethod::Merge)) else {
            panic!("not stopped");
        };

        assert_eq!(trees[0].files[0].path, "a.txt");
        assert_eq!(test.tip("main"), main);

        let outcome = test.act_with(merge(MergeMethod::Merge), true);

        assert_eq!(outcome, Outcome::Done { stashed: true });
        assert_eq!(test.read("a.txt").as_deref(), Some("a\n"));

        test.undo();

        assert_eq!(test.read("a.txt").as_deref(), Some("wip\n"));
        assert_eq!(test.tip("main"), main);
    }

    #[test]
    fn a_moved_branch_blocks_until_the_new_revision_is_loaded() {
        let mut test = branch(diverged());
        test.repo.checkout("feature");
        test.repo.commit_file("g.txt", "g\n");
        test.repo.checkout("main");

        assert_eq!(test.act(merge(MergeMethod::Merge)), Outcome::Moved);
        publish::reload(&mut test.conn, test.id, &[]).unwrap();
        assert_eq!(test.act(merge(MergeMethod::Merge)), DONE);

        assert_eq!(test.read("g.txt").as_deref(), Some("g\n"));
    }

    #[test]
    fn a_confirmation_that_named_another_target_is_refused() {
        let mut test = branch(diverged());
        let request = Request {
            action: merge(MergeMethod::Merge),
            revision: 1,
            target: Some("release".into()),
            stash: false,
        };

        assert!(run(&mut test.conn, test.id, &request, &[]).is_err());
    }

    #[test]
    fn rebase_loads_the_new_revision_and_undo_brings_the_old_head_back() {
        let mut test = branch(diverged());
        let feature = test.tip("feature");

        assert_eq!(test.act(Action::Rebase), DONE);

        let view = view::revision(&test.conn, test.id, None, &[])
            .unwrap()
            .unwrap();
        assert_eq!(view.number, 2);
        assert_eq!(view.reading_order[0].files, ["f.txt"]);
        assert_ne!(test.tip("feature"), feature);
        assert_eq!(test.act(merge(MergeMethod::Merge)), DONE);
        test.undo();

        test.undo();

        assert_eq!(test.tip("feature"), feature);
    }

    #[test]
    fn undo_is_refused_once_the_branch_has_moved_on() {
        let mut test = branch(diverged());
        test.act(merge(MergeMethod::Merge));
        test.repo.commit_file("later.txt", "l\n");
        let main = test.tip("main");
        let action = test.bar().undo.unwrap().id;

        let result = undo(&mut test.conn, test.id, action, false, &[]);

        assert!(result.is_err());
        assert_eq!(test.tip("main"), main);
    }

    #[test]
    fn a_deleted_branch_comes_back() {
        let mut test = branch(diverged());
        let feature = test.tip("feature");

        assert_eq!(test.act(Action::DeleteBranch), DONE);
        let deleted = test.tip("feature");
        test.undo();

        assert_eq!(deleted, None);
        assert_eq!(test.tip("feature"), feature);
    }

    #[test]
    fn merging_a_worktree_can_remove_it_and_undo_recreates_it() {
        let repo = diverged();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wt");
        worktrees::add(&repo.open(), "wt", &path, "feature").unwrap();
        let source = SourceSpec::Worktree {
            path: path.to_str().unwrap().into(),
            base: None,
        };
        let mut test = published(repo, source);
        let main = test.tip("main");
        assert!(test.bar().removable_worktree.is_some());

        let outcome = test.act(Action::Merge {
            method: MergeMethod::Squash,
            remove_worktree: true,
            remember: true,
        });

        assert_eq!(outcome, DONE);
        assert!(!path.exists());
        assert_eq!(test.bar().actions, ["delete_branch"]);
        assert_eq!(test.bar().merge_method, MergeMethod::Squash);
        test.act(Action::DeleteBranch);
        test.undo();

        test.undo();

        assert!(path.join("f.txt").exists());
        assert_eq!(test.tip("main"), main);
    }

    #[test]
    fn a_commit_range_is_reverted_on_the_checked_out_branch() {
        let repo = repository();
        let base = repo.open().head().unwrap().target().unwrap();
        let head = repo.commit_file("f.txt", "f\n");
        let source = SourceSpec::Range {
            base_sha: base.to_string(),
            head_sha: head.to_string(),
        };
        let mut test = published(repo, source);

        assert_eq!(test.act(Action::Revert), DONE);
        let reverted = test.read("f.txt");
        let state = test.state();
        test.undo();

        assert_eq!((reverted, state.as_str()), (None, "reverted"));
        assert_eq!(test.tip("main"), Some(head));
        assert_eq!(test.read("f.txt").as_deref(), Some("f\n"));
    }

    #[test]
    fn commit_uses_the_task_title_and_undo_leaves_the_changes_uncommitted() {
        let mut test = uncommitted();
        let head = test.tip("main");
        let status = test.status();

        assert_eq!(test.act(Action::Commit), DONE);

        let git = test.repo.open();
        let commit = git.find_commit(test.tip("main").unwrap()).unwrap();
        assert_eq!(commit.message().unwrap(), "Add f\n");
        assert_eq!(test.status(), []);
        test.undo();

        assert_eq!(test.tip("main"), head);
        assert_eq!(test.status(), status);
    }

    #[test]
    fn discard_removes_the_changes_and_undo_restores_them() {
        let mut test = uncommitted();
        let status = test.status();

        assert_eq!(test.act(Action::Discard), DONE);

        assert_eq!(test.status(), []);
        assert_eq!(test.read("a.txt").as_deref(), Some("a\n"));
        assert!(!test.repo.path().join("new").exists());
        assert_eq!(test.state(), "closed");
        test.undo();

        assert_eq!(test.status(), status);
        assert_eq!(test.read("a.txt").as_deref(), Some("changed\n"));
        assert_eq!(test.read("new/b.txt").as_deref(), Some("new\n"));
    }

    #[test]
    fn discard_is_blocked_when_the_files_changed_after_the_review() {
        let mut test = uncommitted();
        test.repo.write("a.txt", "newer\n");

        assert_eq!(test.act(Action::Discard), Outcome::Moved);
        assert_eq!(test.read("a.txt").as_deref(), Some("newer\n"));
    }

    #[test]
    fn mark_reviewed_and_close_are_states_that_can_be_undone() {
        let mut test = branch(diverged());

        test.act(Action::MarkReviewed);
        let reviewed = test.state();
        test.act(Action::Close);
        let closed = test.bar();
        test.undo();
        test.undo();

        assert_eq!(reviewed, "reviewed");
        assert!(closed.actions.is_empty());
        assert_eq!(test.state(), "unread");
    }
}
