//! Publishing and listing reviews.

use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::Serialize;

use crate::source::DiffSource;

#[derive(Debug, Clone)]
pub struct NewReview {
    /// Absolute path of a clone, or `owner/name`.
    pub repo: String,
    pub source: DiffSource,
    pub title: String,
    pub summary: String,
    pub link: Option<String>,
    pub agent_name: Option<String>,
}

/// A row of the inbox, as the UI shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Review {
    pub id: i64,
    pub repo: String,
    pub source: serde_json::Value,
    pub title: String,
    pub summary: String,
    pub link: Option<String>,
    pub agent_name: Option<String>,
    pub state: String,
    pub updated_at: i64,
}

enum RepoRef {
    LocalPath(String),
    Remote(String),
}

impl RepoRef {
    fn parse(repo: &str) -> Result<Self> {
        let repo = repo.trim();
        if Path::new(repo).is_absolute() {
            // Rebuilt from components so that `/a/b`, `/a/b/` and `\` vs `/` are one repo.
            let path: PathBuf = Path::new(repo)
                .components()
                .filter(|c| *c != Component::CurDir)
                .collect();
            return Ok(Self::LocalPath(path.to_string_lossy().into_owned()));
        }
        let valid_part = |part: &str| {
            !matches!(part, "" | "." | "..")
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        match repo.split_once('/') {
            Some((owner, name)) if valid_part(owner) && valid_part(name) => {
                Ok(Self::Remote(repo.to_owned()))
            }
            _ => bail!("`repo` must be an absolute path or `owner/name`, got {repo:?}"),
        }
    }
}

/// Saves a review. The same `repo` + `source` updates the existing one instead of adding a tab.
pub fn publish(conn: &mut Connection, review: &NewReview) -> Result<i64> {
    let title = review.title.trim();
    let summary = review.summary.trim();
    if title.is_empty() {
        bail!("`task.title` is required");
    }
    if summary.is_empty() {
        bail!("`task.summary` is required");
    }
    let repo = RepoRef::parse(&review.repo)?;
    let source = serde_json::to_string(&review.source)?;
    let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (column, value) = match &repo {
        RepoRef::LocalPath(path) => ("local_path", path),
        RepoRef::Remote(name) => ("remote", name),
    };
    tx.execute(
        &format!("INSERT INTO repos ({column}) VALUES (?1) ON CONFLICT ({column}) DO NOTHING"),
        [value],
    )?;
    let repo_id: i64 = tx.query_row(
        &format!("SELECT id FROM repos WHERE {column} = ?1"),
        [value],
        |row| row.get(0),
    )?;
    let id = tx.query_row(
        "INSERT INTO reviews (repo_id, source_json, task_title, task_summary, task_link,
                              agent_name, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
         ON CONFLICT (repo_id, source_json) DO UPDATE SET
             task_title = excluded.task_title,
             task_summary = excluded.task_summary,
             task_link = excluded.task_link,
             agent_name = excluded.agent_name,
             updated_at = excluded.updated_at
         RETURNING id",
        params![
            repo_id,
            source,
            title,
            summary,
            review.link,
            review.agent_name,
            now
        ],
        |row| row.get(0),
    )?;
    tx.commit()?;
    Ok(id)
}

/// All reviews, newest first.
pub fn list(conn: &Connection) -> Result<Vec<Review>> {
    let mut statement = conn.prepare(
        "SELECT r.id, COALESCE(p.local_path, p.remote), r.source_json, r.task_title,
                r.task_summary, r.task_link, r.agent_name, r.state, r.updated_at
         FROM reviews r JOIN repos p ON p.id = r.repo_id
         ORDER BY r.updated_at DESC, r.id DESC",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(Review {
            id: row.get(0)?,
            repo: row.get(1)?,
            source: serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or_default(),
            title: row.get(3)?,
            summary: row.get(4)?,
            link: row.get(5)?,
            agent_name: row.get(6)?,
            state: row.get(7)?,
            updated_at: row.get(8)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn review(repo: &str, title: &str) -> NewReview {
        NewReview {
            repo: repo.into(),
            source: DiffSource::Branch {
                branch: "feature/x".into(),
                base: None,
            },
            title: title.into(),
            summary: "Why it was needed".into(),
            link: None,
            agent_name: Some("claude-code".into()),
        }
    }

    #[test]
    fn same_repo_and_source_stay_one_review() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(dir.path()).unwrap();
        let repo = dir.path().to_str().unwrap();

        let first = publish(&mut conn, &review(repo, "First")).unwrap();
        let second = publish(&mut conn, &review(&format!("{repo}/"), "Second")).unwrap();
        let other = publish(&mut conn, &review("owner/name", "Other")).unwrap();

        assert_eq!(first, second);
        assert_ne!(first, other);
        let reviews = list(&conn).unwrap();
        assert_eq!(reviews.len(), 2);
        let updated = reviews.iter().find(|r| r.id == first).unwrap();
        assert_eq!(updated.title, "Second");
        assert_eq!(updated.state, "unread");
        assert_eq!(updated.source["kind"], "branch");
    }

    #[test]
    fn rejects_bad_input() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(dir.path()).unwrap();

        assert!(publish(&mut conn, &review("owner/name", "  ")).is_err());
        assert!(publish(&mut conn, &review("relative/path/here", "T")).is_err());
        assert!(publish(&mut conn, &review("../name", "T")).is_err());
        assert!(list(&conn).unwrap().is_empty());
    }
}
