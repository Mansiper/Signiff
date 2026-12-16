//! The SQLite database shared by the app and every `signiff-mcp` process.

use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail};
use rusqlite::{Connection, TransactionBehavior};

pub const FILE_NAME: &str = "signiff.db";

/// Versioned SQL; the index + 1 is the `user_version` it produces. Append only.
const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_initial.sql"),
    include_str!("../migrations/0002_revisions.sql"),
    include_str!("../migrations/0003_feedback.sql"),
    include_str!("../migrations/0004_verification.sql"),
];

/// Opens the database in `data_dir` and brings its schema up to date.
pub fn open(data_dir: &Path) -> Result<Connection> {
    let mut conn = Connection::open(data_dir.join(FILE_NAME))?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn migrate(conn: &mut Connection) -> Result<()> {
    // Immediate: two processes starting at once must not run the same migration.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: u32 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let version = version as usize;
    let latest = u32::try_from(MIGRATIONS.len())?;
    if version > MIGRATIONS.len() {
        bail!("the database was created by a newer version of Signiff");
    }
    for sql in &MIGRATIONS[version..] {
        tx.execute_batch(sql)?;
    }
    tx.pragma_update(None, "user_version", latest)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_schema_once() {
        let dir = tempfile::tempdir().unwrap();
        drop(open(dir.path()).unwrap());
        let conn = open(dir.path()).unwrap();

        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();

        assert_eq!(
            tables,
            [
                "actions",
                "annotations",
                "feedback",
                "groups",
                "hunk_views",
                "repos",
                "reviews",
                "revisions"
            ]
        );
    }

    #[test]
    fn rejects_a_newer_database() {
        let dir = tempfile::tempdir().unwrap();
        open(dir.path())
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(open(dir.path()).is_err());
    }
}
