//! Pruning at startup: archived reviews and `refs/signiff/backup/*` refs past the retention period.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use git2::Repository;
use rusqlite::{Connection, OptionalExtension};

const DAY: i64 = 24 * 60 * 60;
const FINISHED: &str = "('reviewed', 'merged', 'reverted', 'closed')";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pruned {
    pub reviews: usize,
    pub refs: usize,
}

/// Deletes a review for good, whatever its state: its rows and its `keep` and `backup` refs
/// (so no Undo of its actions is left). Returns the number of refs removed.
pub fn delete_review(conn: &Connection, id: i64) -> Result<usize> {
    let path: Option<Option<String>> = conn
        .query_row(
            "SELECT p.local_path FROM reviews r JOIN repos p ON p.id = r.repo_id WHERE r.id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    remove(conn, id, path.flatten())
}

fn remove(conn: &Connection, id: i64, path: Option<String>) -> Result<usize> {
    let mut refs = 0;
    if let Some(repo) = path.and_then(|path| Repository::open(path).ok()) {
        refs += delete_refs(&repo, &format!("refs/signiff/keep/{id}/*"), |_| true);
        refs += delete_refs(&repo, &format!("refs/signiff/backup/{id}/*"), |_| true);
    }
    // Revisions, annotations, feedback and actions go with it (`ON DELETE CASCADE`).
    conn.execute("DELETE FROM reviews WHERE id = ?1", [id])?;
    Ok(refs)
}

/// Prunes everything older than `days` (0 keeps everything). A repo that is gone is skipped.
pub fn prune(conn: &Connection, days: u32) -> Result<Pruned> {
    let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
    prune_at(conn, days, now)
}

fn prune_at(conn: &Connection, days: u32, now: i64) -> Result<Pruned> {
    if days == 0 {
        return Ok(Pruned::default());
    }
    let cutoff = now - i64::from(days) * DAY;
    let mut pruned = Pruned::default();

    let mut old = conn.prepare(&format!(
        "SELECT r.id, p.local_path FROM reviews r JOIN repos p ON p.id = r.repo_id
         WHERE r.state IN {FINISHED} AND r.updated_at < ?1"
    ))?;
    let old: Vec<(i64, Option<String>)> = old
        .query_map([cutoff], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, path) in old {
        pruned.refs += remove(conn, id, path)?;
        pruned.reviews += 1;
    }

    // Backups of reviews that stay are old too once their stamp (milliseconds) is past.
    let mut paths = conn.prepare("SELECT local_path FROM repos WHERE local_path IS NOT NULL")?;
    let paths: Vec<String> = paths
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for path in paths {
        if let Ok(repo) = Repository::open(path) {
            pruned.refs += delete_refs(&repo, "refs/signiff/backup/*", |name| {
                backup_stamp(name).is_some_and(|millis| millis / 1000 < cutoff)
            });
        }
    }
    Ok(pruned)
}

/// The timestamp in `refs/signiff/backup/<review>/<millis>/…`.
fn backup_stamp(name: &str) -> Option<i64> {
    name.strip_prefix("refs/signiff/backup/")?
        .split('/')
        .nth(1)?
        .parse()
        .ok()
}

fn delete_refs(repo: &Repository, glob: &str, wanted: impl Fn(&str) -> bool) -> usize {
    let Ok(refs) = repo.references_glob(glob) else {
        return 0;
    };
    let names: Vec<String> = refs
        .filter_map(|r| r.ok().and_then(|r| r.name().ok().map(str::to_owned)))
        .filter(|name| wanted(name))
        .collect();
    names
        .iter()
        .filter(|name| {
            repo.find_reference(name)
                .and_then(|mut r| r.delete())
                .is_ok()
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::publish::{NewReview, publish};
    use crate::testing::TestRepo;

    fn review(conn: &mut Connection, repo: &TestRepo, title: &str, file: &str) -> i64 {
        repo.write(file, "x\n");
        let new = NewReview {
            repo: repo.path().to_string_lossy().into_owned(),
            title: title.into(),
            summary: "s".into(),
            ..NewReview::default()
        };
        publish(conn, &new, &[]).unwrap().review_id
    }

    fn set(conn: &Connection, id: i64, state: &str, updated_at: i64) {
        conn.execute(
            "UPDATE reviews SET state = ?2, updated_at = ?3 WHERE id = ?1",
            rusqlite::params![id, state, updated_at],
        )
        .unwrap();
    }

    fn count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM reviews", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn prunes_old_finished_reviews_with_their_refs_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(dir.path()).unwrap();
        // One repo per review: the same uncommitted source would reuse the review.
        let repos: Vec<TestRepo> = (0..3)
            .map(|_| {
                let repo = TestRepo::new();
                repo.commit_file("a.txt", "a\n");
                repo
            })
            .collect();
        let [old, recent, open] = [("old", 0), ("recent", 1), ("open", 2)]
            .map(|(title, i)| review(&mut conn, &repos[i], title, "b.txt"));
        let now = 1_000 * DAY;
        set(&conn, old, "merged", now - 91 * DAY);
        set(&conn, recent, "merged", now - 89 * DAY);
        set(&conn, open, "in_review", now - 400 * DAY);
        let gits: Vec<_> = repos.iter().map(TestRepo::open).collect();
        // Publishing pinned base and head of every review already.
        let keep = |id: i64| format!("refs/signiff/keep/{id}/1/head");
        for (id, git) in [(old, &gits[0]), (recent, &gits[1])] {
            let head = git.head().unwrap().target().unwrap();
            git.reference(&keep(id), head, true, "test").unwrap();
        }

        let pruned = prune_at(&conn, 90, now).unwrap();

        assert_eq!(
            pruned,
            Pruned {
                reviews: 1,
                refs: 2
            }
        );
        assert_eq!(count(&conn), 2);
        assert!(gits[0].find_reference(&keep(old)).is_err());
        assert!(gits[1].find_reference(&keep(recent)).is_ok());
    }

    #[test]
    fn deletes_one_review_of_any_state_with_its_refs() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(dir.path()).unwrap();
        let repos: Vec<TestRepo> = (0..2)
            .map(|_| {
                let repo = TestRepo::new();
                repo.commit_file("a.txt", "a\n");
                repo
            })
            .collect();
        let [gone, kept] = [("gone", 0), ("kept", 1)]
            .map(|(title, i)| review(&mut conn, &repos[i], title, "b.txt"));
        let gits: Vec<_> = repos.iter().map(TestRepo::open).collect();
        let keep = |id: i64| format!("refs/signiff/keep/{id}/1/head");
        for (id, git) in [(gone, &gits[0]), (kept, &gits[1])] {
            let head = git.head().unwrap().target().unwrap();
            git.reference(&keep(id), head, true, "test").unwrap();
        }

        assert_eq!(delete_review(&conn, gone).unwrap(), 2);

        assert_eq!(count(&conn), 1);
        assert!(gits[0].find_reference(&keep(gone)).is_err());
        assert!(gits[1].find_reference(&keep(kept)).is_ok());
        // A review that is already gone is not an error.
        assert_eq!(delete_review(&conn, gone).unwrap(), 0);
    }

    #[test]
    fn prunes_old_backup_refs_of_any_review() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(dir.path()).unwrap();
        let repo = TestRepo::new();
        repo.commit_file("a.txt", "a\n");
        let id = review(&mut conn, &repo, "open", "b.txt");
        let git = repo.open();
        let head = git.head().unwrap().target().unwrap();
        let now = 1_000 * DAY;
        let stamp = |days: i64| (now - days * DAY) * 1000;
        for (days, name) in [(100, "old"), (10, "new")] {
            let r = format!("refs/signiff/backup/{id}/{}/{name}", stamp(days));
            git.reference(&r, head, true, "test").unwrap();
        }

        let pruned = prune_at(&conn, 90, now).unwrap();

        assert_eq!(
            pruned,
            Pruned {
                reviews: 0,
                refs: 1
            }
        );
        let left: Vec<_> = git
            .references_glob("refs/signiff/backup/*")
            .unwrap()
            .collect();
        assert_eq!(left.len(), 1);
    }

    #[test]
    fn zero_days_keeps_everything() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(dir.path()).unwrap();
        let repo = TestRepo::new();
        repo.commit_file("a.txt", "a\n");
        let id = review(&mut conn, &repo, "old", "b.txt");
        set(&conn, id, "closed", 0);
        assert_eq!(prune_at(&conn, 0, 1_000 * DAY).unwrap(), Pruned::default());
        assert_eq!(count(&conn), 1);
    }
}
