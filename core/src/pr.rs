//! GitHub pull requests as a diff source and the actions on them.
//!
//! The diff is computed locally like any other: `sync` fetches the PR and pins its two sides
//! under `refs/signiff/pr/<n>/`, which `PrSource` then reads. Only metadata, CI and the
//! actions go through the host.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use git2::{Oid, Repository};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::actions;
use crate::git::{self, DiffSource, Snapshot};
use crate::github::{self, GitHub, HostProvider, Pr, PrState, Status};
use crate::publish;
use crate::repos::{self, RepoRef};
use crate::rewrite::MergeMethod;
use crate::source::SourceSpec;

fn pin_name(number: u64, part: &str) -> String {
    format!("refs/signiff/pr/{number}/{part}")
}

/// Reads the sides `sync` pinned.
pub struct PrSource {
    pub number: u64,
}

impl DiffSource for PrSource {
    fn snapshot(&self, repo: &Repository) -> Result<Snapshot> {
        let read = |part: &str| {
            repo.refname_to_id(&pin_name(self.number, part))
                .with_context(|| format!("PR #{} has not been fetched yet", self.number))
        };
        Ok(Snapshot {
            base: read("base")?,
            head: read("head")?,
        })
    }
}

/// Whether the pinned PR was merged: its sides are then the first parent of the merge commit
/// and the merge commit.
pub fn is_merged(repo: &Repository, number: u64) -> bool {
    repo.refname_to_id(&pin_name(number, "merge")).is_ok()
}

/// Pins the two sides of a PR, which must be in `repo` already.
pub fn pin(repo: &Repository, pr: &Pr) -> Result<()> {
    let commit = |sha: &str| -> Result<git2::Commit<'_>> {
        repo.find_commit(Oid::from_str(sha)?)
            .with_context(|| format!("commit {sha} is not in the clone"))
    };
    let (base, head) = if pr.state == PrState::Merged {
        let merge = commit(
            pr.merge_commit_sha
                .as_deref()
                .context("GitHub did not say which commit merged the PR")?,
        )?;
        let first = merge
            .parent_id(0)
            .context("the merge commit has no parent")?;
        repo.reference(
            &pin_name(pr.number, "merge"),
            merge.id(),
            true,
            "signiff: merged PR",
        )?;
        (first, merge.id())
    } else {
        let head = commit(&pr.head_sha)?.id();
        // What GitHub shows: the changes since the branch left the base.
        let base = commit(&pr.base_sha)?.id();
        let base = repo.merge_base(base, head).unwrap_or(base);
        if let Ok(mut marker) = repo.find_reference(&pin_name(pr.number, "merge")) {
            marker.delete()?;
        }
        (base, head)
    };
    for (part, id) in [("base", base), ("head", head)] {
        repo.reference(&pin_name(pr.number, part), id, true, "signiff: PR")?;
    }
    Ok(())
}

fn run_git(path: &Path, args: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        // Never wait for a password nobody can type.
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context("cannot run git")?;
    if !output.status.success() {
        bail!(
            "git {} failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// Fetches the PR head and its base branch. The network goes through the `git` command, which
/// has the user's credentials; `git2` here has no transport.
fn fetch(path: &Path, remote: &str, pr: &Pr) -> Result<()> {
    let head = format!(
        "+refs/pull/{0}/head:{1}",
        pr.number,
        pin_name(pr.number, "fetched")
    );
    let base = format!(
        "+refs/heads/{0}:refs/signiff/pr/{1}/base-branch",
        pr.base_ref, pr.number
    );
    run_git(
        path,
        &["fetch", "--quiet", "--no-tags", remote, &head, &base],
    )
}

/// The remote to fetch from: `origin`, unless that is another GitHub repo (a fork).
fn remote_for(path: &Path, name: &str) -> String {
    match repos::origin_name(path) {
        Some(origin) if origin != name => format!("https://github.com/{name}.git"),
        _ => "origin".to_owned(),
    }
}

/// Where a clone made for `owner/name` goes.
pub fn clone_dir(data_dir: &Path, name: &str) -> PathBuf {
    data_dir.join("clones").join(name)
}

/// The local clone of `owner/name`: a registered one, else a new one in the cache dir.
pub fn local_clone(conn: &Connection, data_dir: &Path, name: &str) -> Result<PathBuf> {
    if let Ok(path) = repos::local_path(conn, &RepoRef::Remote(name.to_owned())) {
        return Ok(path);
    }
    let dir = clone_dir(data_dir, name);
    if !dir.exists() {
        std::fs::create_dir_all(dir.parent().context("no parent directory")?)?;
        let output = Command::new("git")
            .args(["clone", "--quiet"])
            .arg(format!("https://github.com/{name}.git"))
            .arg(&dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .context("cannot run git")?;
        if !output.status.success() {
            bail!(
                "cannot clone {name}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
    }
    repos::set_clone(conn, name, &dir)?;
    Ok(dir)
}

/// `owner/name` of `repo`, which is that or the path of a clone.
fn name_of(repo: &str) -> Result<String> {
    match RepoRef::parse(repo)? {
        RepoRef::Remote(name) => Ok(name),
        RepoRef::LocalPath(path) => repos::origin_name(Path::new(&path))
            .with_context(|| format!("{path} has no GitHub `origin`: pass `owner/name`")),
    }
}

/// Brings the local clone up to date with a PR and pins what a diff needs.
pub fn sync(
    conn: &Connection,
    data_dir: &Path,
    host: &dyn HostProvider,
    repo: &str,
    number: u64,
) -> Result<Pr> {
    let name = name_of(repo)?;
    let path = match RepoRef::parse(repo)? {
        RepoRef::LocalPath(path) => PathBuf::from(path),
        RepoRef::Remote(_) => local_clone(conn, data_dir, &name)?,
    };
    let pr = host.pr(&name, number)?;
    fetch(&path, &remote_for(&path, &name), &pr)?;
    pin(&git::open(&path)?, &pr)?;
    Ok(pr)
}

/// For a source that needs the network before it can be read; nothing for the others.
pub fn prepare(
    conn: &Connection,
    data_dir: &Path,
    host: impl FnOnce() -> Result<Box<dyn HostProvider>>,
    repo: &str,
    source: &SourceSpec,
) -> Result<()> {
    if let SourceSpec::Pr { number } = source {
        sync(conn, data_dir, host()?.as_ref(), repo, *number)?;
    }
    Ok(())
}

/// `prepare` with GitHub.
pub fn prepare_github(
    conn: &Connection,
    data_dir: &Path,
    repo: &str,
    source: &SourceSpec,
) -> Result<()> {
    prepare(
        conn,
        data_dir,
        || Ok(Box::new(GitHub::connect()?)),
        repo,
        source,
    )
}

/// What a review of a PR is about.
struct Target {
    name: String,
    number: u64,
    state: String,
}

fn target(conn: &Connection, review_id: i64) -> Result<Target> {
    let (remote, path, source, state): (Option<String>, Option<String>, String, String) = conn
        .query_row(
            "SELECT p.remote, p.local_path, r.source_json, r.state
             FROM reviews r JOIN repos p ON p.id = r.repo_id WHERE r.id = ?1",
            [review_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
    let SourceSpec::Pr { number } = serde_json::from_str(&source)? else {
        bail!("this review is not a pull request");
    };
    let name = remote
        .or_else(|| path.and_then(|path| repos::origin_name(Path::new(&path))))
        .context("this repo has no GitHub name")?;
    Ok(Target {
        name,
        number,
        state,
    })
}

/// Fetches the PR of a review again, to see if it moved.
pub fn sync_review(
    conn: &Connection,
    data_dir: &Path,
    host: &dyn HostProvider,
    review_id: i64,
) -> Result<Pr> {
    let target = target(conn, review_id)?;
    sync(conn, data_dir, host, &target.name, target.number)
}

/// Whether a review is of a pull request.
pub fn is_pr(conn: &Connection, review_id: i64) -> Result<bool> {
    let source: String = conn.query_row(
        "SELECT source_json FROM reviews WHERE id = ?1",
        [review_id],
        |row| row.get(0),
    )?;
    Ok(matches!(
        serde_json::from_str(&source)?,
        SourceSpec::Pr { .. }
    ))
}

/// Looks at a PR on GitHub again, so that the tab can tell if it moved; nothing for the
/// reviews of anything else.
pub fn refresh_github(conn: &Connection, data_dir: &Path, review_id: i64) -> Result<()> {
    if is_pr(conn, review_id)? {
        sync_review(conn, data_dir, &GitHub::connect()?, review_id)?;
    }
    Ok(())
}

/// The header of a tab: CI, mergeability, protection.
pub fn status(conn: &Connection, host: &dyn HostProvider, review_id: i64) -> Result<Status> {
    let target = target(conn, review_id)?;
    github::status(host, &target.name, target.number)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrAction {
    /// `remember` makes `method` the default of the repo.
    Merge {
        method: MergeMethod,
        #[serde(default)]
        remember: bool,
    },
    /// Rebases the PR branch on its base.
    UpdateBranch,
    Close,
    /// Opens a PR that reverts this one, once it is merged.
    RevertPr,
}

impl PrAction {
    fn name(self) -> &'static str {
        match self {
            Self::Merge { .. } => "pr_merge",
            Self::UpdateBranch => "pr_update_branch",
            Self::Close => "pr_close",
            Self::RevertPr => "pr_revert_pr",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct PrRequest {
    pub action: PrAction,
    /// The revision the user is looking at.
    #[serde(default)]
    pub revision: i64,
    /// The base branch the confirmation named: refused if the PR now targets another.
    #[serde(default)]
    pub target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PrOutcome {
    Done {
        /// The PR a revert opened.
        url: Option<String>,
    },
    /// Nothing was done: the PR moved past the reviewed revision.
    Moved,
    /// Nothing was done: the host does not allow it.
    Blocked { reason: String },
}

fn latest_head(conn: &Connection, review_id: i64) -> Result<(i64, String)> {
    conn.query_row(
        "SELECT number, head_sha FROM revisions WHERE review_id = ?1 ORDER BY number DESC LIMIT 1",
        [review_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()?
    .context("this review has no diff")
}

/// Runs an action on the PR itself. Remote changes cannot be undone from here.
pub fn run_action(
    conn: &mut Connection,
    data_dir: &Path,
    host: &dyn HostProvider,
    review_id: i64,
    request: &PrRequest,
    sensitive_globs: &[String],
) -> Result<PrOutcome> {
    let target = target(conn, review_id)?;
    if matches!(target.state.as_str(), "reverted" | "closed") {
        bail!("this review is {}", target.state);
    }
    let kind = request.action.name();
    let status = github::status(host, &target.name, target.number)?;
    let pr = &status.pr;

    let (latest, reviewed) = latest_head(conn, review_id)?;
    if request.action != PrAction::RevertPr
        && (request.revision != latest || reviewed != pr.head_sha)
    {
        // Let the tab offer the new version.
        let _ = sync(conn, data_dir, host, &target.name, target.number);
        return Ok(PrOutcome::Moved);
    }
    if request.action != PrAction::RevertPr && request.target.as_deref() != Some(&pr.base_ref) {
        bail!(
            "the PR now targets {}: check and confirm again",
            pr.base_ref
        );
    }
    let blocked = |reason: &str| -> Result<PrOutcome> {
        Ok(PrOutcome::Blocked {
            reason: reason.to_owned(),
        })
    };
    match request.action {
        PrAction::Merge { .. } if !status.merge.allowed => {
            return blocked(
                status
                    .merge
                    .reason
                    .as_deref()
                    .unwrap_or("Merging is not allowed."),
            );
        }
        PrAction::UpdateBranch | PrAction::Close if pr.state != PrState::Open => {
            return blocked("The pull request is not open.");
        }
        PrAction::UpdateBranch if pr.mergeable_state != "behind" => {
            return blocked("The branch is already up to date.");
        }
        PrAction::RevertPr if pr.state != PrState::Merged => {
            return blocked("Only a merged pull request can be reverted.");
        }
        _ => {}
    }

    let result = match request.action {
        PrAction::Merge { method, .. } => host
            .merge(&target.name, target.number, method, &pr.head_sha)
            .map(|()| None),
        PrAction::UpdateBranch => host
            .update_branch(&target.name, target.number, &pr.head_sha)
            .map(|()| None),
        PrAction::Close => host.close(&target.name, target.number).map(|()| None),
        PrAction::RevertPr => host.create_revert_pr(&target.name, target.number).map(Some),
    };
    let shown = result
        .as_ref()
        .ok()
        .cloned()
        .flatten()
        .unwrap_or_else(|| pr.base_ref.clone());
    actions::log(
        conn,
        review_id,
        kind,
        &shown,
        &target.state,
        result.as_ref().err().map(|error| format!("{error:#}")),
    )?;
    let url = result?;

    match request.action {
        PrAction::Merge { method, remember } => {
            actions::set_state(conn, review_id, "merged")?;
            if remember {
                let repo_id = actions::repo_id(conn, review_id)?;
                repos::set_merge_method(conn, repo_id, method)?;
            }
            // The merged PR has its own diff (and can be reverted): offer it, ignore failure.
            let _ = sync(conn, data_dir, host, &target.name, target.number)
                .and_then(|_| publish::reload(conn, review_id, sensitive_globs));
        }
        PrAction::UpdateBranch => {
            // The branch moved on the host: the tab gets the rebased revision.
            let _ = sync(conn, data_dir, host, &target.name, target.number)
                .and_then(|_| publish::reload(conn, review_id, sensitive_globs));
        }
        PrAction::Close => actions::set_state(conn, review_id, "closed")?,
        PrAction::RevertPr => actions::set_state(conn, review_id, "reverted")?,
    }
    Ok(PrOutcome::Done { url })
}

/// Posts feedback on the PR: a comment, and optionally a review asking for changes.
pub fn post_feedback(
    conn: &Connection,
    host: &dyn HostProvider,
    review_id: i64,
    text: &str,
    request_changes: bool,
) -> Result<()> {
    let target = target(conn, review_id)?;
    let (_, head) = latest_head(conn, review_id)?;
    if request_changes {
        host.request_changes(&target.name, target.number, text, &head)
    } else {
        host.comment(&target.name, target.number, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::github::fake::{Fake, open_pr};
    use crate::publish::NewReview;
    use crate::testing::TestRepo;

    /// A "GitHub": a bare repo with `main`, a PR branch, and `refs/pull/7/head`.
    struct Remote {
        _dir: tempfile::TempDir,
        clone: TestRepo,
        base: String,
        head: String,
    }

    fn remote() -> Remote {
        let dir = tempfile::tempdir().unwrap();
        let origin = TestRepo::at(dir.path());
        Repository::init_opts(
            dir.path(),
            git2::RepositoryInitOptions::new().initial_head("main"),
        )
        .unwrap();
        let base = origin.commit_file("a.txt", "a\n");
        let repo = origin.open();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Test").unwrap();
        config.set_str("user.email", "test@example.com").unwrap();
        origin.checkout_new("feature");
        let head = origin.commit_file("a.txt", "a\nb\n");
        repo.reference("refs/pull/7/head", head, true, "pr")
            .unwrap();
        origin.checkout("main");

        // The user's clone has not seen the PR.
        let clone_dir = tempfile::tempdir().unwrap();
        let clone = TestRepo::at(clone_dir.keep().as_path());
        let cloned = Repository::clone(dir.path().to_str().unwrap(), clone.path()).unwrap();
        let mut config = cloned.config().unwrap();
        config.set_str("user.name", "Test").unwrap();
        config.set_str("user.email", "test@example.com").unwrap();
        Remote {
            _dir: dir,
            clone,
            base: base.to_string(),
            head: head.to_string(),
        }
    }

    #[test]
    fn syncing_pins_the_pr_sides_for_the_diff_source() {
        let remote = remote();
        let repo = remote.clone.open();
        let pr = open_pr(&remote.base, &remote.head);
        assert!(PrSource { number: 7 }.snapshot(&repo).is_err());

        fetch(remote.clone.path(), "origin", &pr).unwrap();
        pin(&repo, &pr).unwrap();
        let snapshot = PrSource { number: 7 }.snapshot(&repo).unwrap();
        assert_eq!(snapshot.base.to_string(), remote.base);
        assert_eq!(snapshot.head.to_string(), remote.head);
        assert!(!is_merged(&repo, 7));
    }

    #[test]
    fn a_merged_pr_is_the_first_parent_of_the_merge_commit_and_the_merge_commit() {
        let remote = remote();
        // Merge on the "host": a merge commit on main.
        let origin = TestRepo::at(remote._dir.path());
        let repo = origin.open();
        let main = repo
            .find_commit(Oid::from_str(&remote.base).unwrap())
            .unwrap();
        let feature = repo
            .find_commit(Oid::from_str(&remote.head).unwrap())
            .unwrap();
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();
        let merge = repo
            .commit(
                Some("refs/heads/main"),
                &sig,
                &sig,
                "Merge PR 7",
                &feature.tree().unwrap(),
                &[&main, &feature],
            )
            .unwrap();
        let mut pr = open_pr(&remote.base, &remote.head);
        pr.state = PrState::Merged;
        pr.merge_commit_sha = Some(merge.to_string());

        fetch(remote.clone.path(), "origin", &pr).unwrap();
        let clone = remote.clone.open();
        pin(&clone, &pr).unwrap();
        let snapshot = PrSource { number: 7 }.snapshot(&clone).unwrap();
        assert_eq!(snapshot.base.to_string(), remote.base);
        assert_eq!(snapshot.head, merge);
        assert!(is_merged(&clone, 7));
    }

    #[test]
    fn a_pr_without_a_merge_commit_cannot_be_pinned_as_merged() {
        let remote = remote();
        let mut pr = open_pr(&remote.base, &remote.head);
        pr.state = PrState::Merged;
        assert!(pin(&remote.clone.open(), &pr).is_err());
    }

    #[test]
    fn a_registered_clone_is_used_and_never_cloned_again() {
        let remote = remote();
        let data = tempfile::tempdir().unwrap();
        let conn = db::open(data.path()).unwrap();
        repos::find_or_add(
            &conn,
            &RepoRef::LocalPath(remote.clone.path().to_string_lossy().into_owned()),
        )
        .unwrap();
        // No origin on GitHub: the clone has no name, so register it under one.
        conn.execute(
            "UPDATE repos SET remote = 'owner/name' WHERE local_path IS NOT NULL",
            [],
        )
        .unwrap();
        let path = local_clone(&conn, data.path(), "owner/name").unwrap();
        assert_eq!(
            PathBuf::from(repos::normalize_path(&path.to_string_lossy())),
            PathBuf::from(repos::normalize_path(
                &remote.clone.path().to_string_lossy()
            ))
        );
        assert!(!clone_dir(data.path(), "owner/name").exists());
    }

    #[test]
    fn only_pull_requests_need_the_network() {
        let data = tempfile::tempdir().unwrap();
        let conn = db::open(data.path()).unwrap();
        let never = || -> Result<Box<dyn HostProvider>> { panic!("no host needed") };
        let source = SourceSpec::Branch {
            branch: "x".into(),
            base: None,
        };
        prepare(&conn, data.path(), never, "owner/name", &source).unwrap();
    }

    struct Tab {
        data: tempfile::TempDir,
        conn: Connection,
        remote: Remote,
        id: i64,
    }

    /// A published PR review whose clone is `remote.clone`, named `owner/name`.
    fn tab() -> Tab {
        let remote = remote();
        let data = tempfile::tempdir().unwrap();
        let mut conn = db::open(data.path()).unwrap();
        repos::find_or_add(
            &conn,
            &RepoRef::LocalPath(remote.clone.path().to_string_lossy().into_owned()),
        )
        .unwrap();
        conn.execute("UPDATE repos SET remote = 'owner/name'", [])
            .unwrap();
        let host = Fake::new(open_pr(&remote.base, &remote.head));
        sync(&conn, data.path(), &host, "owner/name", 7).unwrap();
        let published = publish::publish(
            &mut conn,
            &NewReview {
                repo: "owner/name".into(),
                source: SourceSpec::Pr { number: 7 },
                title: "Add things".into(),
                summary: "Adds b".into(),
                ..NewReview::default()
            },
            &[],
        )
        .unwrap();
        Tab {
            data,
            conn,
            remote,
            id: published.review_id,
        }
    }

    fn request(action: PrAction) -> PrRequest {
        PrRequest {
            action,
            revision: 1,
            target: Some("main".into()),
        }
    }

    fn run(tab: &mut Tab, host: &Fake, action: PrAction) -> Result<PrOutcome> {
        run_action(
            &mut tab.conn,
            tab.data.path(),
            host,
            tab.id,
            &request(action),
            &[],
        )
    }

    fn state(tab: &Tab) -> String {
        tab.conn
            .query_row("SELECT state FROM reviews WHERE id = ?1", [tab.id], |r| {
                r.get(0)
            })
            .unwrap()
    }

    #[test]
    fn a_published_pr_has_a_revision_with_the_pr_sides() {
        let tab = tab();
        let (base, head): (String, String) = tab
            .conn
            .query_row(
                "SELECT base_sha, head_sha FROM revisions WHERE review_id = ?1",
                [tab.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (base, head),
            (tab.remote.base.clone(), tab.remote.head.clone())
        );
    }

    #[test]
    fn merging_asks_the_host_with_the_reviewed_head_and_remembers_the_method() {
        let mut tab = tab();
        let host = Fake::new(open_pr(&tab.remote.base, &tab.remote.head));
        let action = PrAction::Merge {
            method: MergeMethod::Squash,
            remember: true,
        };
        assert_eq!(
            run(&mut tab, &host, action).unwrap(),
            PrOutcome::Done { url: None }
        );
        assert_eq!(
            host.calls(),
            [format!("merge 7 Squash {}", tab.remote.head)]
        );
        assert_eq!(state(&tab), "merged");
        let repo_id = actions::repo_id(&tab.conn, tab.id).unwrap();
        assert_eq!(
            repos::merge_method(&tab.conn, repo_id).unwrap(),
            MergeMethod::Squash
        );
    }

    #[test]
    fn merging_is_refused_with_the_reason_when_protection_blocks_it() {
        let mut tab = tab();
        let mut pr = open_pr(&tab.remote.base, &tab.remote.head);
        pr.mergeable_state = "blocked".into();
        let host = Fake::new(pr);
        let action = PrAction::Merge {
            method: MergeMethod::Merge,
            remember: false,
        };
        let PrOutcome::Blocked { reason } = run(&mut tab, &host, action).unwrap() else {
            panic!("should be blocked");
        };
        assert!(reason.contains("Branch protection"), "{reason}");
        assert!(host.calls().is_empty());
        assert_eq!(state(&tab), "unread");
    }

    #[test]
    fn a_pr_that_moved_is_not_acted_on() {
        let mut tab = tab();
        let host = Fake::new(open_pr(&tab.remote.base, "f".repeat(40).as_str()));
        assert_eq!(
            run(&mut tab, &host, PrAction::Close).unwrap(),
            PrOutcome::Moved
        );
        assert!(host.calls().is_empty());
    }

    #[test]
    fn the_confirmed_base_must_still_be_the_base() {
        let mut tab = tab();
        let host = Fake::new(open_pr(&tab.remote.base, &tab.remote.head));
        let mut asked = request(PrAction::Close);
        asked.target = Some("develop".into());
        let error = run_action(&mut tab.conn, tab.data.path(), &host, tab.id, &asked, &[]);
        assert!(error.unwrap_err().to_string().contains("targets main"));
        assert!(host.calls().is_empty());
    }

    #[test]
    fn closing_closes_the_pr_and_the_review() {
        let mut tab = tab();
        let host = Fake::new(open_pr(&tab.remote.base, &tab.remote.head));
        run(&mut tab, &host, PrAction::Close).unwrap();
        assert_eq!(host.calls(), ["close 7"]);
        assert_eq!(state(&tab), "closed");
    }

    #[test]
    fn a_host_failure_is_logged_and_leaves_the_review_alone() {
        let mut tab = tab();
        let host = Fake::new(open_pr(&tab.remote.base, &tab.remote.head));
        *host.fail.borrow_mut() = Some("GitHub: nope".into());
        assert!(run(&mut tab, &host, PrAction::Close).is_err());
        assert_eq!(state(&tab), "unread");
        let (result, error): (String, String) = tab
            .conn
            .query_row("SELECT result, error FROM actions", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(result, "failed");
        assert!(error.contains("nope"));
    }

    #[test]
    fn updating_a_branch_that_is_not_behind_is_refused() {
        let mut tab = tab();
        let host = Fake::new(open_pr(&tab.remote.base, &tab.remote.head));
        let outcome = run(&mut tab, &host, PrAction::UpdateBranch).unwrap();
        assert!(matches!(outcome, PrOutcome::Blocked { .. }));

        host.pr.borrow_mut().mergeable_state = "behind".into();
        run(&mut tab, &host, PrAction::UpdateBranch).unwrap();
        assert_eq!(
            host.calls(),
            [format!("update_branch 7 {}", tab.remote.head)]
        );
        assert_eq!(state(&tab), "unread");
    }

    #[test]
    fn only_a_merged_pr_can_be_reverted_on_github() {
        let mut tab = tab();
        let host = Fake::new(open_pr(&tab.remote.base, &tab.remote.head));
        let asked = PrRequest {
            action: PrAction::RevertPr,
            revision: 1,
            target: None,
        };
        let outcome = run_action(&mut tab.conn, tab.data.path(), &host, tab.id, &asked, &[]);
        assert!(matches!(outcome.unwrap(), PrOutcome::Blocked { .. }));

        host.pr.borrow_mut().state = PrState::Merged;
        let outcome = run_action(&mut tab.conn, tab.data.path(), &host, tab.id, &asked, &[]);
        assert_eq!(
            outcome.unwrap(),
            PrOutcome::Done {
                url: Some("https://github.com/owner/name/pull/8".into())
            }
        );
        assert_eq!(state(&tab), "reverted");
    }

    #[test]
    fn feedback_is_posted_as_a_comment_or_as_a_review() {
        let tab = tab();
        let host = Fake::new(open_pr(&tab.remote.base, &tab.remote.head));
        post_feedback(&tab.conn, &host, tab.id, "fix it", false).unwrap();
        post_feedback(&tab.conn, &host, tab.id, "fix it", true).unwrap();
        assert_eq!(
            host.calls(),
            [
                "comment 7 fix it".to_owned(),
                format!("request_changes 7 {} fix it", tab.remote.head)
            ]
        );
    }

    /// The PR branch gets a new commit on the "host".
    fn push_to_pr(tab: &Tab) -> String {
        let origin = TestRepo::at(tab.remote._dir.path());
        origin.checkout("feature");
        let head = origin.commit_file("a.txt", "a\nb\nc\n");
        origin
            .open()
            .reference("refs/pull/7/head", head, true, "pr")
            .unwrap();
        origin.checkout("main");
        head.to_string()
    }

    #[test]
    fn a_new_commit_on_the_pr_is_a_new_version_and_then_a_new_revision() {
        let mut tab = tab();
        assert_eq!(crate::view::new_version(&tab.conn, tab.id).unwrap(), None);

        let head = push_to_pr(&tab);
        let host = Fake::new(open_pr(&tab.remote.base, &head));
        sync_review(&tab.conn, tab.data.path(), &host, tab.id).unwrap();
        assert_eq!(
            crate::view::new_version(&tab.conn, tab.id).unwrap(),
            Some(head.clone())
        );

        publish::reload(&mut tab.conn, tab.id, &[]).unwrap();
        assert_eq!(crate::view::new_version(&tab.conn, tab.id).unwrap(), None);
        let revisions: i64 = tab
            .conn
            .query_row("SELECT COUNT(*) FROM revisions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(revisions, 2);
    }

    #[test]
    fn a_pr_that_was_updated_by_the_host_is_not_acted_on_from_the_old_revision() {
        let mut tab = tab();
        let head = push_to_pr(&tab);
        let host = Fake::new(open_pr(&tab.remote.base, &head));
        let outcome = run(&mut tab, &host, PrAction::Close).unwrap();
        assert_eq!(outcome, PrOutcome::Moved);
        // It was fetched on the way, so the tab can offer it.
        assert_eq!(
            crate::view::new_version(&tab.conn, tab.id).unwrap(),
            Some(head)
        );
    }

    fn merge_on_host(tab: &Tab) -> Pr {
        let origin = TestRepo::at(tab.remote._dir.path());
        let repo = origin.open();
        let main = repo
            .find_commit(Oid::from_str(&tab.remote.base).unwrap())
            .unwrap();
        let feature = repo
            .find_commit(Oid::from_str(&tab.remote.head).unwrap())
            .unwrap();
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();
        let merge = repo
            .commit(
                Some("refs/heads/main"),
                &sig,
                &sig,
                "Merge PR 7",
                &feature.tree().unwrap(),
                &[&main, &feature],
            )
            .unwrap();
        let mut pr = open_pr(&tab.remote.base, &tab.remote.head);
        pr.state = PrState::Merged;
        pr.merge_commit_sha = Some(merge.to_string());
        pr
    }

    #[test]
    fn a_pr_merged_by_the_agent_can_be_reverted_with_a_local_commit() {
        let mut tab = tab();
        let host = Fake::new(merge_on_host(&tab));
        sync_review(&tab.conn, tab.data.path(), &host, tab.id).unwrap();
        publish::reload(&mut tab.conn, tab.id, &[]).unwrap();
        // The clone is behind: it fast-forwards to what the host merged, as a user would.
        run_git(
            tab.remote.clone.path(),
            &["pull", "--quiet", "origin", "main"],
        )
        .unwrap();

        let bar = actions::bar(&tab.conn, tab.id).unwrap();
        assert!(bar.actions.contains(&"revert"), "{:?}", bar.actions);
        assert_eq!(bar.target.as_deref(), Some("main"));

        let request = actions::Request {
            action: actions::Action::Revert,
            revision: 2,
            target: Some("main".into()),
            stash: false,
        };
        let outcome = actions::run(&mut tab.conn, tab.id, &request, &[]).unwrap();
        assert_eq!(outcome, actions::Outcome::Done { stashed: false });
        let clone = tab.remote.clone.open();
        let tip = clone.head().unwrap().peel_to_commit().unwrap();
        assert!(tip.message().unwrap().starts_with("Revert"));
        // Back to the state before the PR.
        let content = std::fs::read_to_string(tab.remote.clone.path().join("a.txt")).unwrap();
        assert_eq!(content.replace("\r\n", "\n"), "a\n");
        assert_eq!(state(&tab), "reverted");
    }

    #[test]
    fn an_open_pr_offers_no_local_revert() {
        let tab = tab();
        let bar = actions::bar(&tab.conn, tab.id).unwrap();
        assert!(!bar.actions.contains(&"revert"));
    }

    fn feedback_request(channels: crate::settings::Channels) -> crate::feedback::Request {
        crate::feedback::Request {
            kind: crate::feedback::Kind::Comments,
            revision: 1,
            body: "Please fix the b".into(),
            comments: Vec::new(),
            channels,
            remember: false,
        }
    }

    fn pr_channel(request_changes: bool) -> crate::settings::Channels {
        crate::settings::Channels {
            queue: false,
            copy_prompt: false,
            pr_comment: true,
            request_changes,
        }
    }

    #[test]
    fn the_pr_comment_channel_posts_then_records_the_feedback() {
        let mut tab = tab();
        let host = Fake::new(open_pr(&tab.remote.base, &tab.remote.head));
        let channels = pr_channel(true);
        let id = tab.id;
        let post = |text: &str, request_changes: bool| {
            let conn = db::open(tab.data.path()).unwrap();
            post_feedback(&conn, &host, id, text, request_changes)
        };
        crate::feedback::send_with(
            &mut tab.conn,
            id,
            &feedback_request(channels),
            channels,
            Some(&post),
        )
        .unwrap();

        let calls = host.calls();
        assert_eq!(calls.len(), 1);
        assert!(
            calls[0].starts_with(&format!("request_changes 7 {}", tab.remote.head)),
            "{calls:?}"
        );
        assert!(calls[0].contains("Please fix the b"));
        let entries = crate::feedback::history(&tab.conn, id).unwrap();
        assert_eq!(entries.len(), 1);
        // Posted is delivered: nothing waits in the queue.
        assert_eq!(entries[0].state, "delivered");
        assert_eq!(state(&tab), "sent_back");
    }

    #[test]
    fn nothing_is_saved_when_the_host_refuses_the_comment() {
        let mut tab = tab();
        let host = Fake::new(open_pr(&tab.remote.base, &tab.remote.head));
        *host.fail.borrow_mut() = Some("GitHub: no".into());
        let channels = pr_channel(false);
        let id = tab.id;
        let post = |text: &str, request_changes: bool| {
            let conn = db::open(tab.data.path()).unwrap();
            post_feedback(&conn, &host, id, text, request_changes)
        };
        let sent = crate::feedback::send_with(
            &mut tab.conn,
            id,
            &feedback_request(channels),
            channels,
            Some(&post),
        );
        assert!(sent.is_err());
        assert!(crate::feedback::history(&tab.conn, id).unwrap().is_empty());
        assert_eq!(state(&tab), "unread");
    }

    #[test]
    fn a_pr_can_always_be_commented_on_but_nothing_else_can() {
        let mut tab = tab();
        let host = Fake::new(open_pr(&tab.remote.base, &tab.remote.head));
        let channels = pr_channel(false);
        let id = tab.id;
        // Not enabled in the settings: a PR can still get a comment.
        let off = crate::settings::Channels::default();
        let post = |text: &str, request_changes: bool| {
            let conn = db::open(tab.data.path()).unwrap();
            post_feedback(&conn, &host, id, text, request_changes)
        };
        let request = feedback_request(channels);
        crate::feedback::send_with(&mut tab.conn, id, &request, off, Some(&post)).unwrap();
        assert_eq!(host.calls().len(), 1);

        // A local review has no pull request to comment on.
        let local = TestRepo::new();
        local.commit_file("a.txt", "a\n");
        local.write("a.txt", "a\nb\n");
        let published = publish::publish(
            &mut tab.conn,
            &NewReview {
                repo: local.path().to_string_lossy().into_owned(),
                title: "Local".into(),
                summary: "Local".into(),
                ..NewReview::default()
            },
            &[],
        )
        .unwrap();
        let never = |_: &str, _: bool| -> Result<()> { panic!("must not post") };
        let error = crate::feedback::send_with(
            &mut tab.conn,
            published.review_id,
            &request,
            off,
            Some(&never),
        );
        assert!(error.unwrap_err().to_string().contains("not enabled"));
    }
}
