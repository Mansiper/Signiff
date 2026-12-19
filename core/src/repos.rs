//! What `repo` means, and the registry of local clones (`repos` table).

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use git2::Repository;
use rusqlite::{Connection, OptionalExtension, params};

use crate::rewrite::MergeMethod;
use crate::settings::Channels;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoRef {
    /// Absolute path of a local clone, used as is.
    LocalPath(String),
    /// `owner/name`, mapped to a clone through the registry.
    Remote(String),
}

impl RepoRef {
    pub fn parse(repo: &str) -> Result<Self> {
        let repo = repo.trim();
        if Path::new(repo).is_absolute() {
            return Ok(Self::LocalPath(normalize_path(repo)));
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

/// Rebuilt from components so that `/a/b`, `/a/b/` and `\` vs `/` are one path.
pub fn normalize_path(path: &str) -> String {
    let path: PathBuf = Path::new(path)
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    path.to_string_lossy().into_owned()
}

/// The local clone to compute diffs in.
pub fn local_path(conn: &Connection, repo: &RepoRef) -> Result<PathBuf> {
    match repo {
        RepoRef::LocalPath(path) => Ok(PathBuf::from(path)),
        RepoRef::Remote(name) => {
            let path: Option<String> = conn
                .query_row(
                    "SELECT local_path FROM repos WHERE remote = ?1 AND local_path IS NOT NULL",
                    [name],
                    |row| row.get(0),
                )
                .optional()?;
            path.map(PathBuf::from).with_context(|| {
                format!("no local clone of {name} is known yet: pass its absolute path as `repo`")
            })
        }
    }
}

/// The id of the repo's row, adding it if needed. A clone is registered under the
/// `owner/name` of its `origin`, so that later calls may use that name.
pub fn find_or_add(conn: &Connection, repo: &RepoRef) -> Result<i64> {
    let (column, value) = match repo {
        RepoRef::LocalPath(path) => ("local_path", path),
        RepoRef::Remote(name) => ("remote", name),
    };
    conn.execute(
        &format!("INSERT INTO repos ({column}) VALUES (?1) ON CONFLICT ({column}) DO NOTHING"),
        [value],
    )?;
    let id = conn.query_row(
        &format!("SELECT id FROM repos WHERE {column} = ?1"),
        [value],
        |row| row.get(0),
    )?;
    if let RepoRef::LocalPath(path) = repo
        && let Some(name) = origin_name(Path::new(path))
    {
        // The first clone of a remote keeps the name.
        conn.execute(
            "UPDATE repos SET remote = ?1
             WHERE id = ?2 AND NOT EXISTS (SELECT 1 FROM repos WHERE remote = ?1)",
            params![name, id],
        )?;
    }
    Ok(id)
}

/// Registers `path` as the clone of `owner/name`, filling in a repo that was only named.
pub fn set_clone(conn: &Connection, name: &str, path: &Path) -> Result<()> {
    let path = normalize_path(&path.to_string_lossy());
    let named = conn.execute(
        "UPDATE repos SET local_path = ?2 WHERE remote = ?1 AND local_path IS NULL",
        params![name, path],
    )?;
    if named == 0 {
        find_or_add(conn, &RepoRef::LocalPath(path))?;
    }
    Ok(())
}

/// `set_clone` for the wizard: `name` must be `owner/name` and `path` a git repository.
pub fn register_clone(conn: &Connection, name: &str, path: &Path) -> Result<()> {
    let RepoRef::Remote(name) = RepoRef::parse(name)? else {
        bail!("{name:?} is not `owner/name`");
    };
    Repository::open(path)
        .with_context(|| format!("{} is not a git repository", path.display()))?;
    set_clone(conn, &name, path)
}

/// Repositories named `owner/name` that have a registered clone, as (name, path).
pub fn clones(conn: &Connection) -> Result<Vec<(String, String)>> {
    let mut statement = conn.prepare(
        "SELECT remote, local_path FROM repos \
         WHERE remote IS NOT NULL AND local_path IS NOT NULL ORDER BY remote",
    )?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// How the user wants branches of this repo merged.
pub fn merge_method(conn: &Connection, repo_id: i64) -> Result<MergeMethod> {
    let settings: String = conn.query_row(
        "SELECT settings_json FROM repos WHERE id = ?1",
        [repo_id],
        |row| row.get(0),
    )?;
    let settings: serde_json::Value = serde_json::from_str(&settings).unwrap_or_default();
    Ok(serde_json::from_value(settings["merge_method"].clone()).unwrap_or_default())
}

/// The channels of this repo, if the user chose them for it.
pub fn feedback_channels(conn: &Connection, repo_id: i64) -> Result<Option<Channels>> {
    let settings: String = conn.query_row(
        "SELECT settings_json FROM repos WHERE id = ?1",
        [repo_id],
        |row| row.get(0),
    )?;
    let settings: serde_json::Value = serde_json::from_str(&settings).unwrap_or_default();
    Ok(serde_json::from_value(settings["feedback_channels"].clone()).ok())
}

pub fn set_feedback_channels(conn: &Connection, repo_id: i64, channels: Channels) -> Result<()> {
    conn.execute(
        "UPDATE repos SET settings_json = json_set(settings_json, '$.feedback_channels', json(?2))
         WHERE id = ?1",
        params![repo_id, serde_json::to_string(&channels)?],
    )?;
    Ok(())
}

/// Extra globs of files this repo wants collapsed like lock files.
pub fn noise_globs(conn: &Connection, repo_id: i64) -> Result<Vec<String>> {
    let settings: String = conn.query_row(
        "SELECT settings_json FROM repos WHERE id = ?1",
        [repo_id],
        |row| row.get(0),
    )?;
    let settings: serde_json::Value = serde_json::from_str(&settings).unwrap_or_default();
    Ok(serde_json::from_value(settings["noise_globs"].clone()).unwrap_or_default())
}

pub fn set_noise_globs(conn: &Connection, repo_id: i64, globs: &[String]) -> Result<()> {
    conn.execute(
        "UPDATE repos SET settings_json = json_set(settings_json, '$.noise_globs', json(?2))
         WHERE id = ?1",
        params![repo_id, serde_json::to_string(globs)?],
    )?;
    Ok(())
}

pub fn set_merge_method(conn: &Connection, repo_id: i64, method: MergeMethod) -> Result<()> {
    conn.execute(
        "UPDATE repos SET settings_json = json_set(settings_json, '$.merge_method', ?2)
         WHERE id = ?1",
        params![repo_id, serde_json::to_value(method)?.as_str()],
    )?;
    Ok(())
}

pub(crate) fn origin_name(path: &Path) -> Option<String> {
    let repo = Repository::open(path).ok()?;
    let origin = repo.find_remote("origin").ok()?;
    remote_name(origin.url().ok()?)
}

/// `owner/name` of a remote URL (`https://host/owner/name.git`, `git@host:owner/name`).
fn remote_name(url: &str) -> Option<String> {
    let url = url.trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let path = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?.1,
        None => url.split_once(':')?.1,
    };
    match RepoRef::parse(path) {
        Ok(RepoRef::Remote(name)) => Some(name),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::testing::TestRepo;

    #[test]
    fn registers_only_real_clones_of_named_repos() {
        let dir = tempfile::tempdir().unwrap();
        let conn = db::open(dir.path()).unwrap();
        let repo = TestRepo::new();

        assert!(register_clone(&conn, "owner/name", dir.path()).is_err());
        assert!(register_clone(&conn, "not a name", repo.path()).is_err());
        // A repo named by an agent before there was a clone gets one.
        find_or_add(&conn, &RepoRef::Remote("owner/name".into())).unwrap();
        register_clone(&conn, "owner/name", repo.path()).unwrap();

        let found = local_path(&conn, &RepoRef::Remote("owner/name".into())).unwrap();
        assert_eq!(clones(&conn).unwrap().len(), 1);
        assert_eq!(clones(&conn).unwrap()[0].0, "owner/name");
        assert_eq!(
            found,
            PathBuf::from(normalize_path(&repo.path().to_string_lossy()))
        );
    }

    #[test]
    fn reads_owner_and_name_from_remote_urls() {
        assert_eq!(
            remote_name("https://github.com/owner/name.git").as_deref(),
            Some("owner/name")
        );
        assert_eq!(
            remote_name("git@github.com:owner/name").as_deref(),
            Some("owner/name")
        );
        assert_eq!(remote_name("C:\\code\\name"), None);
    }

    #[test]
    fn a_used_clone_is_found_by_its_remote_name() {
        let data = tempfile::tempdir().unwrap();
        let conn = db::open(data.path()).unwrap();
        let repo = TestRepo::new();
        repo.open()
            .remote("origin", "https://github.com/owner/name.git")
            .unwrap();
        let name = RepoRef::parse("owner/name").unwrap();
        assert!(local_path(&conn, &name).is_err());

        let path = RepoRef::parse(repo.path().to_str().unwrap()).unwrap();
        find_or_add(&conn, &path).unwrap();

        assert_eq!(
            local_path(&conn, &name).unwrap(),
            local_path(&conn, &path).unwrap()
        );
    }

    #[test]
    fn rejects_relative_paths() {
        assert!(RepoRef::parse("relative/path/here").is_err());
        assert!(RepoRef::parse("../name").is_err());
    }
}
