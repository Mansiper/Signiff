//! The inbox.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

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
    /// Latest revision number; 0 when there is no diff.
    pub revision: i64,
    /// Significant hunks of the latest revision, and how many of them are viewed.
    pub significant: i64,
    pub viewed: i64,
    /// Grows with every change of the feedback sent back (sent, delivered, handled).
    pub feedback_events: i64,
}

/// All reviews, newest first.
pub fn list(conn: &Connection) -> Result<Vec<Review>> {
    let mut statement = conn.prepare(
        "SELECT r.id, COALESCE(p.local_path, p.remote), r.source_json, r.task_title,
                r.task_summary, r.task_link, r.agent_name, r.state, r.updated_at,
                COALESCE(v.number, 0),
                COUNT(a.id),
                COUNT(h.viewed_at),
                (SELECT COUNT(*) + COUNT(delivered_at) + COUNT(handled_at)
                 FROM feedback WHERE review_id = r.id)
         FROM reviews r
         JOIN repos p ON p.id = r.repo_id
         LEFT JOIN revisions v ON v.review_id = r.id AND v.number =
             (SELECT MAX(number) FROM revisions WHERE review_id = r.id)
         LEFT JOIN annotations a ON a.revision_id = v.id AND a.kind = 'significant'
         LEFT JOIN hunk_views h ON h.revision_id = v.id AND h.hunk_id = a.hunk_id
         GROUP BY r.id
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
            revision: row.get(9)?,
            significant: row.get(10)?,
            viewed: row.get(11)?,
            feedback_events: row.get(12)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// What an agent polling for the outcome of a review needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    pub review_id: i64,
    /// `unread`, `in_review`, `reviewed`, `merged`, `reverted`, `closed` or `sent_back`.
    pub state: String,
    pub title: String,
    /// Latest revision number; 0 when there is no diff.
    pub revision: i64,
    pub updated_at: i64,
    /// Feedback the agent has not handled yet.
    pub open_feedback: i64,
}

pub fn status(conn: &Connection, review_id: i64) -> Result<Option<Status>> {
    Ok(conn
        .query_row(
            "SELECT r.state, r.task_title, r.updated_at,
                    COALESCE((SELECT MAX(number) FROM revisions WHERE review_id = r.id), 0),
                    (SELECT COUNT(*) FROM feedback WHERE review_id = r.id AND state != 'handled')
             FROM reviews r WHERE r.id = ?1",
            [review_id],
            |row| {
                Ok(Status {
                    review_id,
                    state: row.get(0)?,
                    title: row.get(1)?,
                    updated_at: row.get(2)?,
                    revision: row.get(3)?,
                    open_feedback: row.get(4)?,
                })
            },
        )
        .optional()?)
}

/// The user has opened the tab: it is no longer unread.
pub fn mark_opened(conn: &Connection, review_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE reviews SET state = 'in_review' WHERE id = ?1 AND state = 'unread'",
        [review_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::publish::{NewReview, publish};
    use crate::testing::TestRepo;

    /// A repo with one uncommitted change, and a task about it.
    fn new_review() -> (TestRepo, NewReview) {
        let repo = TestRepo::new();
        repo.commit_file("a.txt", "a\n");
        repo.write("a.txt", "a\nb\n");
        let review = NewReview {
            repo: repo.path().to_string_lossy().into_owned(),
            title: "First".into(),
            summary: "Why".into(),
            ..NewReview::default()
        };
        (repo, review)
    }

    #[test]
    fn opening_reads_a_tab_and_republishing_keeps_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(dir.path()).unwrap();
        let (_repo, mut review) = new_review();
        let id = publish(&mut conn, &review, &[]).unwrap().review_id;

        mark_opened(&conn, id).unwrap();
        review.title = "Second".into();
        publish(&mut conn, &review, &[]).unwrap();

        let reviews = list(&conn).unwrap();
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0].title, "Second");
        assert_eq!(reviews[0].state, "in_review");
        assert_eq!(reviews[0].revision, 2);
    }

    #[test]
    fn status_tells_the_state_and_knows_no_other_review() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::open(dir.path()).unwrap();
        let (_repo, review) = new_review();
        let id = publish(&mut conn, &review, &[]).unwrap().review_id;
        mark_opened(&conn, id).unwrap();

        let status = status(&conn, id).unwrap().unwrap();

        assert_eq!((status.state.as_str(), status.revision), ("in_review", 1));
        assert_eq!(status.open_feedback, 0);
        assert_eq!(super::status(&conn, id + 1).unwrap(), None);
    }
}
