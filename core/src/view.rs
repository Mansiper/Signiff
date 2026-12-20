//! What the UI shows of one review: a revision's diff with annotations, and newer changes.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use anyhow::{Context, Result};
use git2::Oid;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use crate::diff::{self, FileDiff, FileStatus, Hunk, Noise};
use crate::git::{self, Snapshot};
use crate::publish::{Kind, NewGroup, ReadingStep};
use crate::repos;
use crate::source::SourceSpec;
use crate::verify::Verification;

#[derive(Debug, Clone, Serialize)]
pub struct RevisionInfo {
    pub number: i64,
    pub base_sha: String,
    pub head_sha: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Annotation {
    pub kind: Kind,
    pub what: String,
    pub why: Option<String>,
    pub from_previous: bool,
    /// What the check of a `refactor` claim found.
    pub verification: Option<Verification>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ViewHunk {
    #[serde(flatten)]
    pub hunk: Hunk,
    pub annotation: Option<Annotation>,
    pub viewed: bool,
    /// The user's inline comment, not yet sent back.
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ViewFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub noise: Option<Noise>,
    pub hunks: Vec<ViewHunk>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RevisionView {
    pub number: i64,
    /// All revisions, oldest first.
    pub revisions: Vec<RevisionInfo>,
    pub files: Vec<ViewFile>,
    pub groups: Vec<NewGroup>,
    pub reading_order: Vec<ReadingStep>,
}

/// A revision (default: the latest). `None` for a review without one.
pub fn revision(
    conn: &Connection,
    review_id: i64,
    number: Option<i64>,
    sensitive_globs: &[String],
) -> Result<Option<RevisionView>> {
    let revisions = revisions(conn, review_id)?;
    let Some(latest) = revisions.last() else {
        return Ok(None);
    };
    let number = number.unwrap_or(latest.number);
    let info = find(&revisions, number)?;
    let revision_id = revision_id(conn, review_id, number)?;

    let git = git::open(&repo_path(conn, review_id)?)?;
    let mut files = diff::compute(&git, info.snapshot()?, sensitive_globs)?;
    let repo_id: i64 = conn.query_row(
        "SELECT repo_id FROM reviews WHERE id = ?1",
        [review_id],
        |row| row.get(0),
    )?;
    diff::mark_ignored(&mut files, &repos::noise_globs(conn, repo_id)?);
    let mut annotations = annotations(conn, revision_id)?;
    let viewed: HashSet<String> = conn
        .prepare("SELECT hunk_id FROM hunk_views WHERE revision_id = ?1 AND viewed_at NOT NULL")?
        .query_map([revision_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut comments: HashMap<String, String> = conn
        .prepare(
            "SELECT hunk_id, comment FROM hunk_views WHERE revision_id = ?1 AND comment NOT NULL",
        )?
        .query_map([revision_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let files = files
        .into_iter()
        .map(|file| ViewFile {
            path: file.path,
            old_path: file.old_path,
            status: file.status,
            noise: file.noise,
            hunks: file
                .hunks
                .into_iter()
                .map(|hunk| ViewHunk {
                    annotation: annotations.remove(&hunk.id),
                    viewed: viewed.contains(&hunk.id),
                    comment: comments.remove(&hunk.id),
                    hunk,
                })
                .collect(),
        })
        .collect();

    Ok(Some(RevisionView {
        number,
        groups: refactor_groups(conn, revision_id)?,
        revisions,
        files,
        reading_order: reading_order(conn, revision_id)?,
    }))
}

pub(crate) fn reading_order(conn: &Connection, revision_id: i64) -> Result<Vec<ReadingStep>> {
    Ok(conn
        .prepare(
            "SELECT title, note, members_json FROM groups
             WHERE revision_id = ?1 AND kind = 'reading_step' ORDER BY order_index",
        )?
        .query_map([revision_id], |row| {
            let members: Value =
                serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or_default();
            Ok(ReadingStep {
                title: row.get(0)?,
                note: row.get(1)?,
                files: strings(&members["files"]),
                hunk_ids: strings(&members["hunk_ids"]),
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn refactor_groups(conn: &Connection, revision_id: i64) -> Result<Vec<NewGroup>> {
    Ok(conn
        .prepare(
            "SELECT title, members_json FROM groups
             WHERE revision_id = ?1 AND kind = 'refactor_group' ORDER BY order_index",
        )?
        .query_map([revision_id], |row| {
            let members: Value =
                serde_json::from_str(&row.get::<_, String>(1)?).unwrap_or_default();
            Ok(NewGroup {
                title: row.get(0)?,
                hunk_ids: strings(&members["hunk_ids"]),
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// The changes between the head of revision `from` and the head of `to` (default: the source
/// as it is now).
pub fn changes(
    conn: &Connection,
    review_id: i64,
    from: i64,
    to: Option<i64>,
    sensitive_globs: &[String],
) -> Result<Vec<FileDiff>> {
    let revisions = revisions(conn, review_id)?;
    let base = find(&revisions, from)?.snapshot()?.head;
    let git = git::open(&repo_path(conn, review_id)?)?;
    let head = match to {
        Some(number) => find(&revisions, number)?.snapshot()?.head,
        None => {
            let source = source(conn, review_id)?;
            source.diff_source()?.snapshot(&git)?.head
        }
    };
    diff::compute(&git, Snapshot { base, head }, sensitive_globs)
}

/// Lines of a file as it is at the head of a revision.
#[derive(Debug, Clone, Serialize)]
pub struct FileLines {
    /// Lines `from..=to` (1-based, cut at the end of the file), without line endings.
    pub lines: Vec<String>,
    /// Number of lines of the whole file.
    pub total: u32,
}

/// Lines `from..=to` of `path` at the head of the revision: what the UI shows above or below a
/// hunk. The pinned commit is read, so the lines always match the hunk's numbers.
pub fn file_lines(
    conn: &Connection,
    review_id: i64,
    number: i64,
    path: &str,
    from: u32,
    to: u32,
) -> Result<FileLines> {
    let revisions = revisions(conn, review_id)?;
    let head = find(&revisions, number)?.snapshot()?.head;
    let git = git::open(&repo_path(conn, review_id)?)?;
    let tree = git.find_commit(head)?.tree()?;
    let entry = tree
        .get_path(std::path::Path::new(path))
        .with_context(|| format!("{path} is not in revision {number}"))?;
    let blob = git.find_blob(entry.id()).context("not a file")?;
    let text = std::str::from_utf8(blob.content()).context("not a text file")?;
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let total = lines.len() as u32;
    let start = from.max(1);
    let end = to.min(total);
    let lines = if start > end {
        Vec::new()
    } else {
        lines[start as usize - 1..end as usize]
            .iter()
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
            .collect()
    };
    Ok(FileLines { lines, total })
}

/// The head of the source if it moved since the latest revision. A source that is gone
/// (deleted branch or worktree) has no new version.
pub fn new_version(conn: &Connection, review_id: i64) -> Result<Option<String>> {
    let revisions = revisions(conn, review_id)?;
    let Some(latest) = revisions.last() else {
        return Ok(None);
    };
    let source = source(conn, review_id)?;
    let git = git::open(&repo_path(conn, review_id)?)?;
    let Ok(now) = source.diff_source().and_then(|s| s.snapshot(&git)) else {
        return Ok(None);
    };
    // Committing the reviewed changes empties the working tree: nothing new to look at.
    if matches!(source, SourceSpec::Uncommitted { .. })
        && git.find_object(now.base, None)?.peel_to_tree()?.id() == now.head
    {
        return Ok(None);
    }
    let head = now.head.to_string();
    Ok((head != latest.head_sha).then_some(head))
}

pub fn set_viewed(
    conn: &Connection,
    review_id: i64,
    number: i64,
    hunk_id: &str,
    viewed: bool,
) -> Result<()> {
    let revision_id = revision_id(conn, review_id, number)?;
    conn.execute(
        "INSERT INTO hunk_views (revision_id, hunk_id, viewed_at)
         VALUES (?1, ?2, CASE WHEN ?3 THEN unixepoch() END)
         ON CONFLICT (revision_id, hunk_id) DO UPDATE SET viewed_at = excluded.viewed_at",
        params![revision_id, hunk_id, viewed],
    )?;
    Ok(())
}

/// Sets the inline comment of a hunk; blank text removes it.
pub fn set_comment(
    conn: &Connection,
    review_id: i64,
    number: i64,
    hunk_id: &str,
    text: Option<&str>,
) -> Result<()> {
    let revision_id = revision_id(conn, review_id, number)?;
    let text = text.map(str::trim).filter(|text| !text.is_empty());
    conn.execute(
        "INSERT INTO hunk_views (revision_id, hunk_id, comment) VALUES (?1, ?2, ?3)
         ON CONFLICT (revision_id, hunk_id) DO UPDATE SET comment = excluded.comment",
        params![revision_id, hunk_id, text],
    )?;
    Ok(())
}

impl RevisionInfo {
    fn snapshot(&self) -> Result<Snapshot> {
        Ok(Snapshot {
            base: Oid::from_str(&self.base_sha)?,
            head: Oid::from_str(&self.head_sha)?,
        })
    }
}

fn revisions(conn: &Connection, review_id: i64) -> Result<Vec<RevisionInfo>> {
    Ok(conn
        .prepare(
            "SELECT number, base_sha, head_sha, created_at FROM revisions
             WHERE review_id = ?1 ORDER BY number",
        )?
        .query_map([review_id], |row| {
            Ok(RevisionInfo {
                number: row.get(0)?,
                base_sha: row.get(1)?,
                head_sha: row.get(2)?,
                created_at: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn find(revisions: &[RevisionInfo], number: i64) -> Result<&RevisionInfo> {
    revisions
        .iter()
        .find(|r| r.number == number)
        .with_context(|| format!("no revision {number}"))
}

fn revision_id(conn: &Connection, review_id: i64, number: i64) -> Result<i64> {
    conn.query_row(
        "SELECT id FROM revisions WHERE review_id = ?1 AND number = ?2",
        [review_id, number],
        |row| row.get(0),
    )
    .optional()?
    .with_context(|| format!("no revision {number}"))
}

fn repo_path(conn: &Connection, review_id: i64) -> Result<PathBuf> {
    let path: Option<String> = conn.query_row(
        "SELECT p.local_path FROM reviews r JOIN repos p ON p.id = r.repo_id WHERE r.id = ?1",
        [review_id],
        |row| row.get(0),
    )?;
    path.map(PathBuf::from)
        .context("no local clone of this repo is known")
}

fn source(conn: &Connection, review_id: i64) -> Result<SourceSpec> {
    let json: String = conn.query_row(
        "SELECT source_json FROM reviews WHERE id = ?1",
        [review_id],
        |row| row.get(0),
    )?;
    Ok(serde_json::from_str(&json)?)
}

fn annotations(conn: &Connection, revision_id: i64) -> Result<HashMap<String, Annotation>> {
    Ok(conn
        .prepare(
            "SELECT hunk_id, kind, what, why, from_previous, verification, verification_detail
             FROM annotations
             WHERE revision_id = ?1",
        )?
        .query_map([revision_id], |row| {
            Ok((
                row.get(0)?,
                Annotation {
                    kind: Kind::from_db(&row.get::<_, String>(1)?),
                    what: row.get(2)?,
                    why: row.get(3)?,
                    from_previous: row.get(4)?,
                    verification: Verification::from_db(
                        row.get::<_, Option<String>>(5)?.as_deref(),
                        row.get::<_, Option<String>>(6)?.as_deref(),
                    ),
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::publish::{NewReview, publish};
    use crate::testing::TestRepo;
    use crate::{db, reviews};

    fn published(source: SourceSpec, repo: &TestRepo, conn: &mut Connection) -> i64 {
        let review = NewReview {
            repo: repo.path().to_str().unwrap().into(),
            source,
            title: "T".into(),
            summary: "S".into(),
            reading_order: vec![ReadingStep {
                title: "Step".into(),
                note: Some("Note".into()),
                files: vec!["b.txt".into()],
                hunk_ids: Vec::new(),
            }],
            ..NewReview::default()
        };
        publish(conn, &review, &[]).unwrap().review_id
    }

    fn feature() -> TestRepo {
        let repo = TestRepo::new();
        repo.commit_file("a.txt", "a\n");
        repo.checkout_new("feature");
        repo.commit_file("b.txt", "b\n");
        repo
    }

    fn branch() -> SourceSpec {
        SourceSpec::Branch {
            branch: "feature".into(),
            base: None,
        }
    }

    #[test]
    fn file_lines_come_from_the_head_of_the_revision() {
        let data = tempfile::tempdir().unwrap();
        let mut conn = db::open(data.path()).unwrap();
        let repo = TestRepo::new();
        repo.commit_file("a.txt", "a\n");
        repo.checkout_new("feature");
        repo.commit_file("b.txt", "1\n2\r\n3\n");
        let id = published(branch(), &repo, &mut conn);

        let all = file_lines(&conn, id, 1, "b.txt", 1, 99).unwrap();
        assert_eq!(
            (all.lines, all.total),
            (vec!["1".into(), "2".into(), "3".into()], 3)
        );
        let part = file_lines(&conn, id, 1, "b.txt", 2, 2).unwrap();
        assert_eq!(part.lines, ["2"]);
        assert!(
            file_lines(&conn, id, 1, "b.txt", 5, 9)
                .unwrap()
                .lines
                .is_empty()
        );
        assert!(file_lines(&conn, id, 1, "gone.txt", 1, 2).is_err());
        assert!(file_lines(&conn, id, 7, "b.txt", 1, 2).is_err());
    }

    #[test]
    fn a_moved_branch_has_a_new_version_and_its_own_diff() {
        let data = tempfile::tempdir().unwrap();
        let mut conn = db::open(data.path()).unwrap();
        let repo = feature();
        let id = published(branch(), &repo, &mut conn);
        assert_eq!(new_version(&conn, id).unwrap(), None);

        let head = repo.commit_file("c.txt", "c\n").to_string();

        assert_eq!(new_version(&conn, id).unwrap(), Some(head));
        let files = changes(&conn, id, 1, None, &[]).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "c.txt");
    }

    #[test]
    fn a_revision_survives_its_branch() {
        let data = tempfile::tempdir().unwrap();
        let mut conn = db::open(data.path()).unwrap();
        let repo = feature();
        let id = published(branch(), &repo, &mut conn);
        repo.checkout("main");
        repo.open()
            .find_branch("feature", git2::BranchType::Local)
            .unwrap()
            .delete()
            .unwrap();

        let view = revision(&conn, id, None, &[]).unwrap().unwrap();

        assert_eq!(view.files[0].path, "b.txt");
        assert_eq!(view.reading_order[0].files, ["b.txt"]);
        assert_eq!(new_version(&conn, id).unwrap(), None);
    }

    #[test]
    fn committing_reviewed_changes_is_not_a_new_version() {
        let data = tempfile::tempdir().unwrap();
        let mut conn = db::open(data.path()).unwrap();
        let repo = feature();
        repo.write("c.txt", "c\n");
        let source = SourceSpec::Uncommitted {
            include_untracked: true,
        };
        let id = published(source, &repo, &mut conn);

        repo.commit();

        assert_eq!(new_version(&conn, id).unwrap(), None);
    }

    #[test]
    fn viewed_marks_count_towards_progress() {
        let data = tempfile::tempdir().unwrap();
        let mut conn = db::open(data.path()).unwrap();
        let repo = feature();
        let id = published(branch(), &repo, &mut conn);
        let view = revision(&conn, id, None, &[]).unwrap().unwrap();
        let hunk = view.files[0].hunks[0].hunk.id.clone();

        set_viewed(&conn, id, 1, &hunk, true).unwrap();
        let viewed = revision(&conn, id, None, &[]).unwrap().unwrap().files[0].hunks[0].viewed;
        set_viewed(&conn, id, 1, &hunk, false).unwrap();
        let cleared = revision(&conn, id, None, &[]).unwrap().unwrap().files[0].hunks[0].viewed;

        assert!(viewed);
        assert!(!cleared);
        assert_eq!(reviews::list(&conn).unwrap()[0].viewed, 0);
    }

    #[test]
    fn the_repos_own_noise_globs_collapse_files() {
        let data = tempfile::tempdir().unwrap();
        let mut conn = db::open(data.path()).unwrap();
        let repo = feature();
        let id = published(branch(), &repo, &mut conn);
        let noise =
            |conn: &Connection| revision(conn, id, None, &[]).unwrap().unwrap().files[0].noise;
        assert_eq!(noise(&conn), None);

        let repo_id: i64 = conn
            .query_row("SELECT repo_id FROM reviews", [], |row| row.get(0))
            .unwrap();
        repos::set_noise_globs(&conn, repo_id, &["*.txt".to_owned()]).unwrap();

        assert_eq!(noise(&conn), Some(Noise::Ignored));
    }
}
