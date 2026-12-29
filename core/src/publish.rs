//! Publishing a review: validation against the real diff, revisions and carry-over.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use git2::{Oid, Repository};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::diff::{self, DIFF_VERSION, FileDiff, Hunk};
use crate::feedback;
use crate::git::{self, Snapshot};
use crate::pr;
use crate::repos::{self, RepoRef};
use crate::source::SourceSpec;
use crate::verify::{self, Verification};

#[derive(Debug, Clone, Default)]
pub struct NewReview {
    /// Absolute path of a clone, or `owner/name`.
    pub repo: String,
    pub source: SourceSpec,
    pub title: String,
    pub summary: String,
    pub link: Option<String>,
    pub agent_name: Option<String>,
    pub annotations: Vec<NewAnnotation>,
    /// Annotations by file (or by line): the usual way, no hunk IDs needed.
    pub file_annotations: Vec<FileAnnotation>,
    pub groups: Vec<NewGroup>,
    pub reading_order: Vec<ReadingStep>,
    pub merged_by_agent: bool,
    /// Feedback of this review that the revision addresses.
    pub feedback_ids: Vec<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Changes behaviour: needs a short `what` and a `why`.
    Significant,
    /// No behaviour change: `what` exactly was done.
    Refactor,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Significant => "significant",
            Self::Refactor => "refactor",
        }
    }

    pub fn from_db(value: &str) -> Self {
        match value {
            "refactor" => Self::Refactor,
            _ => Self::Significant,
        }
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct NewAnnotation {
    pub hunk_id: String,
    pub kind: Kind,
    /// What changed.
    pub what: String,
    /// Required for `significant`; must not repeat `what`.
    pub why: Option<String>,
}

/// An annotation for a whole file, or for the hunk that holds one line of it. It needs no hunk
/// ID, so the agent does not have to read the diff. For a hunk, an annotation by `hunk_id` beats
/// one by `line`, which beats one for the whole file.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct FileAnnotation {
    /// Path as in the diff.
    pub path: String,
    /// A line (of the new file, or of the old one for removed lines): only the hunk with it.
    /// Without it, every hunk of the file that has no more specific annotation.
    pub line: Option<u32>,
    pub kind: Kind,
    /// What changed.
    pub what: String,
    /// Required for `significant`; must not repeat `what`.
    pub why: Option<String>,
}

/// One refactor spread over many hunks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NewGroup {
    pub title: String,
    pub hunk_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReadingStep {
    pub title: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub hunk_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Coverage {
    pub annotated: usize,
    pub total: usize,
    pub unexplained_hunk_ids: Vec<String>,
    /// The same hunks as `path:first-last` (new lines), so a missing note can be added by file
    /// and line without reading the diff.
    pub unexplained_where: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Published {
    pub review_id: i64,
    pub revision: i64,
    pub coverage: Coverage,
    pub warnings: Vec<String>,
}

/// The agent annotated hunks that are not in the diff: it can retry with `valid`.
#[derive(Debug)]
pub struct UnknownHunks {
    pub unknown: Vec<String>,
    pub valid: Vec<String>,
}

impl fmt::Display for UnknownHunks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown hunk IDs: {}", self.unknown.join(", "))
    }
}

impl std::error::Error for UnknownHunks {}

/// The diff of a source as it is now.
pub fn current_diff(
    conn: &Connection,
    repo: &str,
    source: &SourceSpec,
    sensitive_globs: &[String],
) -> Result<(Snapshot, Vec<FileDiff>)> {
    let path = repos::local_path(conn, &RepoRef::parse(repo)?)?;
    let git = git::open(&path)?;
    let snapshot = source.diff_source()?.snapshot(&git)?;
    let files = diff::compute(&git, snapshot, sensitive_globs)?;
    repos::find_or_add(
        conn,
        &RepoRef::LocalPath(path.to_string_lossy().into_owned()),
    )?;
    Ok((snapshot, files))
}

/// Saves a review. The same `repo` + `source` adds a revision instead of a second tab; a branch
/// or worktree stays the same source whatever base it is compared with.
pub fn publish(
    conn: &mut Connection,
    review: &NewReview,
    sensitive_globs: &[String],
) -> Result<Published> {
    save(conn, review, sensitive_globs, false)
}

/// Adds a revision of the source as it is now, asked for by the user rather than the agent:
/// annotations and reading order come from the previous revision.
pub fn reload(conn: &mut Connection, review_id: i64, sensitive_globs: &[String]) -> Result<i64> {
    let (repo, source, title, summary, link, agent_name) = conn.query_row(
        "SELECT p.local_path, r.source_json, r.task_title, r.task_summary, r.task_link,
                r.agent_name
         FROM reviews r JOIN repos p ON p.id = r.repo_id WHERE r.id = ?1",
        [review_id],
        |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, String>(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        },
    )?;
    let review = NewReview {
        repo: repo.context("no local clone of this repo is known")?,
        source: serde_json::from_str(&source)?,
        title,
        summary,
        link,
        agent_name,
        ..NewReview::default()
    };
    Ok(save(conn, &review, sensitive_globs, true)?.revision)
}

fn save(
    conn: &mut Connection,
    review: &NewReview,
    sensitive_globs: &[String],
    keep_order: bool,
) -> Result<Published> {
    if review.title.trim().is_empty() {
        bail!("`task.title` is required");
    }
    if review.summary.trim().is_empty() {
        bail!("`task.summary` is required");
    }
    validate_text(review)?;
    let repo = RepoRef::parse(&review.repo)?;
    let source = match &review.source {
        SourceSpec::Worktree { path, base } => SourceSpec::Worktree {
            path: repos::normalize_path(path),
            base: base.clone(),
        },
        other => other.clone(),
    };

    let path = repos::local_path(conn, &repo)?;
    let git = git::open(&path)?;
    let snapshot = source.diff_source()?.snapshot(&git)?;
    let files = diff::compute(&git, snapshot, sensitive_globs)?;
    let expanded = expand_file_annotations(review, &files)?;
    let review = &expanded;
    let mut warnings = check_against_diff(review, &files)?;
    // A pull request that is merged is reviewed as what the merge brought in.
    let merged_by_agent = review.merged_by_agent
        || matches!(source, SourceSpec::Pr { number } if pr::is_merged(&git, number));

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let repo_id = repos::find_or_add(
        &tx,
        &RepoRef::LocalPath(path.to_string_lossy().into_owned()),
    )?;
    let (review_id, existed) = upsert_review(&tx, repo_id, &source, review)?;
    let previous = Previous::load(&tx, &git, review_id, sensitive_globs)?;
    let number = previous.as_ref().map_or(0, |p| p.number) + 1;
    tx.execute(
        "INSERT INTO revisions
             (review_id, number, base_sha, head_sha, merged_by_agent, created_at, diff_version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            review_id,
            number,
            snapshot.base.to_string(),
            snapshot.head.to_string(),
            merged_by_agent,
            now()?,
            DIFF_VERSION,
        ],
    )?;
    let revision_id = tx.last_insert_rowid();

    let hunks: Vec<(&str, &Hunk)> = files
        .iter()
        .flat_map(|file| file.hunks.iter().map(move |h| (file.path.as_str(), h)))
        .collect();
    let matches = previous
        .as_ref()
        .map(|p| p.matches(&hunks))
        .unwrap_or_default();
    let merged = merge_annotations(review, &hunks, previous.as_ref(), &matches);
    let reading_order = match &previous {
        Some(previous) if keep_order => previous.reading_order(&tx, &matches)?,
        _ => review.reading_order.clone(),
    };
    let claims: HashSet<&str> = hunks
        .iter()
        .map(|(_, h)| h.id.as_str())
        .filter(|id| {
            merged
                .annotations
                .get(*id)
                .is_some_and(|a| a.kind == Kind::Refactor)
        })
        .collect();
    let verdicts = verify::verify_claims(&git, snapshot, &files, &claims, &merged.groups)?;
    for (path, hunk) in &hunks {
        if verdicts.get(&hunk.id).is_some_and(Verification::failed) {
            warnings.push(format!(
                "Hunk {} ({path}) is labelled refactor, but that could not be verified: \
                 behaviour may have changed. Label it significant, or split the refactor from \
                 the change.",
                hunk.id
            ));
        }
    }
    store(&tx, revision_id, &reading_order, &merged, &verdicts)?;

    if let Some(previous) = &previous {
        for (id, old_id) in &matches {
            tx.execute(
                "INSERT INTO hunk_views (revision_id, hunk_id, viewed_at, comment)
                 SELECT ?1, ?2, viewed_at, comment FROM hunk_views
                 WHERE revision_id = ?3 AND hunk_id = ?4",
                params![revision_id, id, previous.revision_id, old_id],
            )?;
        }
    }

    // A tab the user has read returns to unread only if something that matters changed.
    let changed = match &previous {
        Some(previous) => previous.significant_change(&hunks, &merged, &matches),
        None => existed,
    };
    if changed {
        tx.execute(
            "UPDATE reviews SET state = 'unread' WHERE id = ?1",
            [review_id],
        )?;
    }

    warnings.extend(address_feedback(&tx, review_id, review, keep_order)?);

    git::pin(&git, &format!("{review_id}/{number}"), snapshot)?;
    tx.commit()?;

    let missing: Vec<&(&str, &Hunk)> = hunks
        .iter()
        .filter(|(_, h)| !merged.annotations.contains_key(h.id.as_str()))
        .collect();
    let unexplained: Vec<String> = missing.iter().map(|(_, h)| h.id.clone()).collect();
    let unexplained_where: Vec<String> = missing
        .iter()
        .map(|(path, h)| format!("{path}:{}", hunk_lines(h)))
        .collect();
    Ok(Published {
        review_id,
        revision: number,
        coverage: Coverage {
            annotated: hunks.len() - unexplained.len(),
            total: hunks.len(),
            unexplained_hunk_ids: unexplained,
            unexplained_where,
        },
        warnings,
    })
}

/// The agent answered: feedback it names is handled, and a review sent back has news. A
/// revision the user loads themselves answers nothing.
fn address_feedback(
    conn: &Connection,
    review_id: i64,
    review: &NewReview,
    by_user: bool,
) -> Result<Vec<String>> {
    if by_user {
        return Ok(Vec::new());
    }
    conn.execute(
        "UPDATE reviews SET state = 'unread' WHERE id = ?1 AND state = 'sent_back'",
        [review_id],
    )?;
    let handled = feedback::handle(conn, Some(review_id), &review.feedback_ids, None)?;
    Ok(handled
        .unknown
        .iter()
        .map(|id| format!("`feedback_ids`: no feedback {id} for this review"))
        .collect())
}

/// `first-last` of the new side (the old side for a pure deletion).
fn hunk_lines(hunk: &Hunk) -> String {
    let (start, count) = if hunk.new_lines > 0 {
        (hunk.new_start, hunk.new_lines)
    } else {
        (hunk.old_start, hunk.old_lines)
    };
    format!("{start}-{}", start + count.saturating_sub(1))
}

/// Turns annotations by file or line into annotations by hunk, for the hunks the agent did not
/// annotate by ID (and, for a whole file, not by line either).
fn expand_file_annotations(review: &NewReview, files: &[FileDiff]) -> Result<NewReview> {
    let mut out = review.clone();
    out.file_annotations.clear();
    let mut taken: HashSet<String> = review
        .annotations
        .iter()
        .map(|a| a.hunk_id.clone())
        .collect();
    let find = |path: &str| -> Result<&FileDiff> {
        files.iter().find(|f| f.path == path).with_context(|| {
            let valid: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
            format!(
                "`file_annotations` names a file that is not in the diff: {path} (files: {})",
                valid.join(", ")
            )
        })
    };
    let annotation = |hunk_id: &str, a: &FileAnnotation| NewAnnotation {
        hunk_id: hunk_id.to_owned(),
        kind: a.kind,
        what: a.what.clone(),
        why: a.why.clone(),
    };
    for a in review.file_annotations.iter().filter(|a| a.line.is_some()) {
        let line = a.line.unwrap_or_default();
        let file = find(&a.path)?;
        let inside = |start: u32, count: u32| start <= line && line < start + count;
        let hunk = file
            .hunks
            .iter()
            .find(|h| inside(h.new_start, h.new_lines))
            .or_else(|| file.hunks.iter().find(|h| inside(h.old_start, h.old_lines)))
            .with_context(|| {
                let ranges: Vec<String> = file.hunks.iter().map(hunk_lines).collect();
                format!(
                    "no hunk of {} holds line {line} (hunks: {})",
                    a.path,
                    ranges.join(", ")
                )
            })?;
        if taken.insert(hunk.id.clone()) {
            out.annotations.push(annotation(&hunk.id, a));
        }
    }
    for a in review.file_annotations.iter().filter(|a| a.line.is_none()) {
        for hunk in &find(&a.path)?.hunks {
            if taken.insert(hunk.id.clone()) {
                out.annotations.push(annotation(&hunk.id, a));
            }
        }
    }
    Ok(out)
}

/// What can be rejected without looking at the diff.
fn validate_text(review: &NewReview) -> Result<()> {
    // Case, spacing and punctuation do not make `why` say something new.
    let meaning = |text: &str| -> String {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let mut seen_files = HashSet::new();
    for a in &review.file_annotations {
        let name = match a.line {
            Some(line) => format!("{}:{line}", a.path),
            None => a.path.clone(),
        };
        if !seen_files.insert((&a.path, a.line)) {
            bail!("{name} is annotated twice");
        }
        if a.what.trim().is_empty() {
            bail!("`what` is required ({name})");
        }
        if a.kind == Kind::Significant {
            let why = a.why.as_deref().unwrap_or_default();
            if why.trim().is_empty() {
                bail!("`why` is required for a significant change ({name})");
            }
            if meaning(why) == meaning(&a.what) {
                bail!("`why` must not repeat `what` ({name})");
            }
        }
    }
    let mut seen = HashSet::new();
    for annotation in &review.annotations {
        let id = &annotation.hunk_id;
        if !seen.insert(id) {
            bail!("hunk {id} is annotated twice");
        }
        if annotation.what.trim().is_empty() {
            bail!("`what` is required (hunk {id})");
        }
        if annotation.kind == Kind::Significant {
            let why = annotation.why.as_deref().unwrap_or_default();
            if why.trim().is_empty() {
                bail!("`why` is required for a significant change (hunk {id})");
            }
            if meaning(why) == meaning(&annotation.what) {
                bail!("`why` must not repeat `what` (hunk {id})");
            }
        }
    }
    if review.groups.iter().any(|g| g.title.trim().is_empty()) {
        bail!("every group needs a `title`");
    }
    if review
        .reading_order
        .iter()
        .any(|s| s.title.trim().is_empty())
    {
        bail!("every reading step needs a `title`");
    }
    Ok(())
}

/// Rejects unknown hunk IDs and returns warnings for the agent.
fn check_against_diff(review: &NewReview, files: &[FileDiff]) -> Result<Vec<String>> {
    let valid: Vec<String> = files
        .iter()
        .flat_map(|file| file.hunks.iter().map(|h| h.id.clone()))
        .collect();
    let known: HashSet<&str> = valid.iter().map(String::as_str).collect();
    let mut unknown: Vec<String> = review
        .annotations
        .iter()
        .map(|a| &a.hunk_id)
        .chain(review.groups.iter().flat_map(|g| &g.hunk_ids))
        .chain(review.reading_order.iter().flat_map(|s| &s.hunk_ids))
        .filter(|id| !known.contains(id.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    unknown.dedup();
    if !unknown.is_empty() {
        return Err(UnknownHunks { unknown, valid }.into());
    }

    let mut warnings = Vec::new();
    if files.is_empty() {
        warnings.push("The diff is empty.".to_owned());
    }
    for file in review.reading_order.iter().flat_map(|s| &s.files) {
        if !files.iter().any(|f| &f.path == file) {
            warnings.push(format!(
                "`reading_order` names a file that is not in the diff: {file}"
            ));
        }
    }
    Ok(warnings)
}

/// Returns the review id and whether it already existed.
fn upsert_review(
    conn: &Connection,
    repo_id: i64,
    source: &SourceSpec,
    review: &NewReview,
) -> Result<(i64, bool)> {
    let json = serde_json::to_string(source)?;
    // The exact source first, then the latest review of it with another base.
    let found = conn
        .prepare(
            "SELECT id, source_json FROM reviews WHERE repo_id = ?1
             ORDER BY source_json = ?2 DESC, updated_at DESC, id DESC",
        )?
        .query_map(params![repo_id, json], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .find(|(_, stored)| {
            serde_json::from_str::<SourceSpec>(stored).is_ok_and(|s| s.same_review(source))
        });
    let existed = found.is_some();
    if let Some((id, stored)) = found
        && stored != json
    {
        conn.execute(
            "UPDATE reviews SET source_json = ?1 WHERE id = ?2",
            params![json, id],
        )?;
    }
    let source = json;
    let id = conn.query_row(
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
            review.title.trim(),
            review.summary.trim(),
            review.link,
            review.agent_name,
            now()?
        ],
        |row| row.get(0),
    )?;
    Ok((id, existed))
}

#[derive(Debug, Clone)]
struct Annotation {
    kind: Kind,
    what: String,
    why: Option<String>,
    from_previous: bool,
}

#[derive(Default)]
struct Merged {
    /// By hunk id.
    annotations: HashMap<String, Annotation>,
    groups: Vec<NewGroup>,
}

/// The revision before the one being published.
struct Previous {
    revision_id: i64,
    number: i64,
    annotations: HashMap<String, Annotation>,
    groups: Vec<NewGroup>,
    /// Empty when the old objects are gone: then only equal IDs match.
    files: Vec<FileDiff>,
}

impl Previous {
    fn load(
        conn: &Connection,
        git: &Repository,
        review_id: i64,
        sensitive_globs: &[String],
    ) -> Result<Option<Self>> {
        let row = conn
            .query_row(
                "SELECT id, number, base_sha, head_sha FROM revisions
                 WHERE review_id = ?1 ORDER BY number DESC LIMIT 1",
                [review_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((revision_id, number, base, head)) = row else {
            return Ok(None);
        };
        let annotations = conn
            .prepare("SELECT hunk_id, kind, what, why FROM annotations WHERE revision_id = ?1")?
            .query_map([revision_id], |row| {
                Ok((
                    row.get(0)?,
                    Annotation {
                        kind: Kind::from_db(&row.get::<_, String>(1)?),
                        what: row.get(2)?,
                        why: row.get(3)?,
                        from_previous: true,
                    },
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let groups = crate::view::refactor_groups(conn, revision_id)?;
        let files = Oid::from_str(&base)
            .and_then(|base| Oid::from_str(&head).map(|head| Snapshot { base, head }))
            .ok()
            .and_then(|snapshot| diff::compute(git, snapshot, sensitive_globs).ok())
            .unwrap_or_default();
        Ok(Some(Self {
            revision_id,
            number,
            annotations,
            groups,
            files,
        }))
    }

    /// The previous reading order, naming the hunks that continue its hunks.
    fn reading_order(
        &self,
        conn: &Connection,
        matches: &HashMap<String, String>,
    ) -> Result<Vec<ReadingStep>> {
        let mut steps = crate::view::reading_order(conn, self.revision_id)?;
        for step in &mut steps {
            step.hunk_ids = step
                .hunk_ids
                .iter()
                .filter_map(|old| matches.iter().find(|(_, o)| *o == old))
                .map(|(new, _)| new.clone())
                .collect();
        }
        Ok(steps)
    }

    /// Which previous hunk each new hunk continues: the same ID, or else the same text in
    /// the same file (the ID changes whenever anything else in the file does).
    fn matches(&self, hunks: &[(&str, &Hunk)]) -> HashMap<String, String> {
        let old: Vec<(&str, &Hunk)> = self
            .files
            .iter()
            .flat_map(|file| file.hunks.iter().map(move |h| (file.path.as_str(), h)))
            .collect();
        let mut taken = HashSet::new();
        let mut matches = HashMap::new();
        for (_, hunk) in hunks {
            let id = hunk.id.as_str();
            if self.annotations.contains_key(id) || old.iter().any(|(_, h)| h.id == id) {
                taken.insert(id);
                matches.insert(hunk.id.clone(), hunk.id.clone());
            }
        }
        for (path, hunk) in hunks {
            if matches.contains_key(&hunk.id) {
                continue;
            }
            let found = old.iter().find(|(old_path, h)| {
                old_path == path && h.text == hunk.text && !taken.contains(h.id.as_str())
            });
            if let Some((_, old_hunk)) = found {
                taken.insert(old_hunk.id.as_str());
                matches.insert(hunk.id.clone(), old_hunk.id.clone());
            }
        }
        matches
    }

    /// Whether a significant or unexplained hunk appeared, or a significant one is gone.
    /// Refactor and whitespace-only changes do not count.
    fn significant_change(
        &self,
        hunks: &[(&str, &Hunk)],
        merged: &Merged,
        matches: &HashMap<String, String>,
    ) -> bool {
        let important = |annotation: Option<&Annotation>, hunk: &Hunk| match annotation {
            Some(annotation) => annotation.kind == Kind::Significant,
            None => !hunk.whitespace_only,
        };
        let old: HashMap<&str, &Hunk> = self
            .files
            .iter()
            .flat_map(|file| file.hunks.iter().map(|h| (h.id.as_str(), h)))
            .collect();

        let appeared = hunks.iter().any(|(_, hunk)| {
            important(merged.annotations.get(&hunk.id), hunk)
                && !matches.get(&hunk.id).is_some_and(|old_id| {
                    old.get(old_id.as_str())
                        .is_none_or(|h| important(self.annotations.get(old_id), h))
                })
        });
        let kept: HashSet<&String> = matches.values().collect();
        let disappeared = self
            .annotations
            .iter()
            .any(|(id, a)| a.kind == Kind::Significant && !kept.contains(id));
        appeared || disappeared
    }
}

/// The agent's annotations, plus those of unchanged hunks it did not annotate again.
fn merge_annotations(
    review: &NewReview,
    hunks: &[(&str, &Hunk)],
    previous: Option<&Previous>,
    matches: &HashMap<String, String>,
) -> Merged {
    let mut merged = Merged {
        annotations: review
            .annotations
            .iter()
            .map(|a| {
                let annotation = Annotation {
                    kind: a.kind,
                    what: a.what.trim().to_owned(),
                    why: a.why.as_deref().map(str::trim).map(str::to_owned),
                    from_previous: false,
                };
                (a.hunk_id.clone(), annotation)
            })
            .collect(),
        groups: review.groups.clone(),
    };
    let Some(previous) = previous else {
        return merged;
    };
    for (_, hunk) in hunks {
        let Some(old_id) = matches.get(&hunk.id) else {
            continue;
        };
        if merged.annotations.contains_key(&hunk.id) {
            continue;
        }
        let Some(annotation) = previous.annotations.get(old_id) else {
            continue;
        };
        merged
            .annotations
            .insert(hunk.id.clone(), annotation.clone());

        let group = previous.groups.iter().find(|g| g.hunk_ids.contains(old_id));
        if let Some(group) = group
            && !merged.groups.iter().any(|g| g.hunk_ids.contains(&hunk.id))
        {
            match merged.groups.iter_mut().find(|g| g.title == group.title) {
                Some(existing) => existing.hunk_ids.push(hunk.id.clone()),
                None => merged.groups.push(NewGroup {
                    title: group.title.clone(),
                    hunk_ids: vec![hunk.id.clone()],
                }),
            }
        }
    }
    merged
}

fn store(
    conn: &Connection,
    revision_id: i64,
    reading_order: &[ReadingStep],
    merged: &Merged,
    verdicts: &HashMap<String, Verification>,
) -> Result<()> {
    let mut group_of = HashMap::new();
    for (index, group) in merged.groups.iter().enumerate() {
        conn.execute(
            "INSERT INTO groups (revision_id, kind, title, order_index, members_json)
             VALUES (?1, 'refactor_group', ?2, ?3, ?4)",
            params![
                revision_id,
                group.title.trim(),
                index as i64,
                json!({ "hunk_ids": group.hunk_ids }).to_string()
            ],
        )?;
        let group_id = conn.last_insert_rowid();
        for id in &group.hunk_ids {
            group_of.insert(id.as_str(), group_id);
        }
    }
    for (index, step) in reading_order.iter().enumerate() {
        conn.execute(
            "INSERT INTO groups (revision_id, kind, title, order_index, members_json)
             VALUES (?1, 'reading_step', ?2, ?3, ?4)",
            params![
                revision_id,
                step.title.trim(),
                index as i64,
                json!({ "files": step.files, "hunk_ids": step.hunk_ids }).to_string()
            ],
        )?;
    }
    for (id, annotation) in &merged.annotations {
        let (verification, detail) = match verdicts.get(id).map(Verification::to_db) {
            Some((verification, detail)) => (Some(verification), detail),
            None => (None, None),
        };
        conn.execute(
            "INSERT INTO annotations
                 (revision_id, hunk_id, kind, what, why, group_id, from_previous,
                  verification, verification_detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                revision_id,
                id,
                annotation.kind.as_str(),
                annotation.what,
                annotation.why,
                group_of.get(id.as_str()),
                annotation.from_previous,
                verification,
                detail,
            ],
        )?;
    }
    Ok(())
}

fn now() -> Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;
    use crate::{db, reviews, view};

    struct Setup {
        data: tempfile::TempDir,
        repo: TestRepo,
        conn: Connection,
    }

    /// `main` with two long files, and `feature` changing one line of each.
    fn setup() -> Setup {
        let data = tempfile::tempdir().unwrap();
        let conn = db::open(data.path()).unwrap();
        let repo = TestRepo::new();
        repo.write("a.txt", numbered());
        repo.write("b.txt", numbered());
        repo.commit();
        repo.checkout_new("feature");
        repo.write("a.txt", numbered().replace("line 2\n", "two\n"));
        repo.write("b.txt", numbered().replace("line 2\n", "deux\n"));
        repo.commit();
        Setup { data, repo, conn }
    }

    #[test]
    fn another_base_of_the_same_branch_adds_a_revision() {
        let mut setup = setup();
        let mut review = setup.review(Vec::new());
        let first = setup.publish(&review).unwrap();
        review.source = SourceSpec::Branch {
            branch: "feature".into(),
            base: Some("main".into()),
        };

        let second = setup.publish(&review).unwrap();

        assert_eq!(second.review_id, first.review_id);
        assert_eq!(second.revision, 2);
        assert_eq!(reviews::list(&setup.conn).unwrap().len(), 1);
    }

    fn numbered() -> String {
        (1..=40).map(|n| format!("line {n}\n")).collect()
    }

    impl Setup {
        fn review(&self, annotations: Vec<NewAnnotation>) -> NewReview {
            NewReview {
                repo: self.repo.path().to_str().unwrap().into(),
                source: SourceSpec::Branch {
                    branch: "feature".into(),
                    base: None,
                },
                title: "Title".into(),
                summary: "Why it was needed".into(),
                annotations,
                ..NewReview::default()
            }
        }

        fn ids(&self) -> Vec<String> {
            let review = self.review(Vec::new());
            let (_, files) = current_diff(&self.conn, &review.repo, &review.source, &[]).unwrap();
            files
                .iter()
                .flat_map(|f| f.hunks.iter().map(|h| h.id.clone()))
                .collect()
        }

        fn publish(&mut self, review: &NewReview) -> Result<Published> {
            publish(&mut self.conn, review, &[])
        }

        fn state(&self) -> String {
            reviews::list(&self.conn).unwrap().remove(0).state
        }

        fn set_state(&self, state: &str) {
            self.conn
                .execute("UPDATE reviews SET state = ?1", [state])
                .unwrap();
        }
    }

    fn significant(id: &str) -> NewAnnotation {
        NewAnnotation {
            hunk_id: id.into(),
            kind: Kind::Significant,
            what: "Changes the second line".into(),
            why: Some("The task asked for it".into()),
        }
    }

    fn refactor(id: &str) -> NewAnnotation {
        NewAnnotation {
            hunk_id: id.into(),
            kind: Kind::Refactor,
            what: "Renamed".into(),
            why: None,
        }
    }

    #[test]
    fn stores_a_revision_and_reports_coverage() {
        let mut setup = setup();
        let ids = setup.ids();

        let published = setup
            .publish(&setup.review(vec![significant(&ids[0])]))
            .unwrap();

        assert_eq!(published.revision, 1);
        assert_eq!(published.coverage.annotated, 1);
        assert_eq!(published.coverage.total, 2);
        assert_eq!(published.coverage.unexplained_hunk_ids, [ids[1].clone()]);
        assert_eq!(published.coverage.unexplained_where.len(), 1);
        assert!(published.coverage.unexplained_where[0].contains(':'));
        assert!(
            setup
                .repo
                .open()
                .find_reference(&format!("refs/signiff/keep/{}/1/head", published.review_id))
                .is_ok()
        );
    }

    fn file_note(path: &str, line: Option<u32>, what: &str) -> FileAnnotation {
        FileAnnotation {
            path: path.into(),
            line,
            kind: Kind::Significant,
            what: what.into(),
            why: Some("The task asked for it".into()),
        }
    }

    #[test]
    fn a_note_for_a_file_covers_its_hunks_and_a_hunk_note_wins() {
        let mut setup = setup();
        let ids = setup.ids();
        let mut review = setup.review(vec![refactor(&ids[0])]);
        review.file_annotations = vec![
            file_note("a.txt", None, "Second line of a"),
            file_note("b.txt", None, "Second line of b"),
        ];

        let published = setup.publish(&review).unwrap();

        assert_eq!(published.coverage.annotated, 2);
        let kinds: Vec<String> = setup
            .conn
            .prepare("SELECT hunk_id, kind FROM annotations ORDER BY hunk_id")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(kinds.len(), 2);
        assert!(
            kinds.contains(&"refactor".to_owned()),
            "the hunk's own note stays"
        );
        assert!(
            kinds.contains(&"significant".to_owned()),
            "the file's note fills the other"
        );
    }

    #[test]
    fn a_note_with_a_line_beats_the_note_for_the_file() {
        let mut setup = setup();
        let mut review = setup.review(Vec::new());
        review.file_annotations = vec![
            file_note("a.txt", None, "Whole file"),
            file_note("a.txt", Some(2), "Only this line"),
            file_note("b.txt", None, "Whole file"),
        ];

        setup.publish(&review).unwrap();

        let what: String = setup
            .conn
            .query_row(
                "SELECT what FROM annotations WHERE what = 'Only this line'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(what, "Only this line");
        let count: i64 = setup
            .conn
            .query_row("SELECT COUNT(*) FROM annotations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn a_note_for_an_unknown_file_or_line_is_rejected() {
        let mut setup = setup();
        let mut review = setup.review(Vec::new());
        review.file_annotations = vec![file_note("nope.txt", None, "Missing")];
        let error = setup.publish(&review).unwrap_err().to_string();
        assert!(
            error.contains("nope.txt") && error.contains("a.txt"),
            "{error}"
        );

        review.file_annotations = vec![file_note("a.txt", Some(39), "Far away")];
        let error = setup.publish(&review).unwrap_err().to_string();
        assert!(error.contains("hunks: "), "{error}");

        review.file_annotations = vec![
            file_note("a.txt", None, "Once"),
            file_note("a.txt", None, "Twice"),
        ];
        assert!(setup.publish(&review).is_err());
    }

    #[test]
    fn unknown_hunk_ids_are_rejected_with_the_valid_ones() {
        let mut setup = setup();
        let ids = setup.ids();

        let error = setup
            .publish(&setup.review(vec![significant("h_0000000000000000")]))
            .unwrap_err();

        let unknown = error.downcast_ref::<UnknownHunks>().unwrap();
        assert_eq!(unknown.unknown, ["h_0000000000000000"]);
        assert_eq!(unknown.valid, ids);
        assert!(reviews::list(&setup.conn).unwrap().is_empty());
    }

    #[test]
    fn significant_needs_a_why_that_says_more_than_what() {
        let mut setup = setup();
        let ids = setup.ids();
        for why in [None, Some(" "), Some("changes the SECOND line.")] {
            let mut annotation = significant(&ids[0]);
            annotation.why = why.map(str::to_owned);

            assert!(
                setup.publish(&setup.review(vec![annotation])).is_err(),
                "{why:?}"
            );
        }
    }

    #[test]
    fn rejects_missing_task_text() {
        let mut setup = setup();
        let mut review = setup.review(Vec::new());
        review.title = "  ".into();

        assert!(setup.publish(&review).is_err());
    }

    #[test]
    fn unchanged_hunks_keep_their_annotation_and_viewed_mark() {
        let mut setup = setup();
        let ids = setup.ids();
        let id = setup
            .publish(&setup.review(vec![significant(&ids[0]), refactor(&ids[1])]))
            .unwrap()
            .review_id;
        view::set_viewed(&setup.conn, id, 1, &ids[0], true).unwrap();
        // Another change far away in `a.txt` gives all its hunks new IDs.
        setup.repo.write(
            "a.txt",
            numbered()
                .replace("line 2\n", "two\n")
                .replace("line 30\n", "thirty\n"),
        );
        setup.repo.commit();

        let published = setup.publish(&setup.review(Vec::new())).unwrap();

        assert_eq!(published.review_id, id);
        assert_eq!(published.revision, 2);
        assert_eq!(published.coverage.annotated, 2);
        assert_eq!(published.coverage.total, 3);
        let view = view::revision(&setup.conn, id, None, &[]).unwrap().unwrap();
        let first = &view.files[0].hunks[0];
        assert_ne!(first.hunk.id, ids[0]);
        assert!(first.viewed);
        assert!(first.annotation.as_ref().unwrap().from_previous);
        assert_eq!(view.revisions.len(), 2);
    }

    #[test]
    fn a_read_tab_returns_to_unread_only_for_significant_changes() {
        let mut setup = setup();
        let ids = setup.ids();
        setup
            .publish(&setup.review(vec![significant(&ids[0]), refactor(&ids[1])]))
            .unwrap();
        setup.set_state("reviewed");

        // A refactor-only revision.
        setup
            .repo
            .write("b.txt", numbered().replace("line 2\n", "zwei\n"));
        setup.repo.commit();
        let new_ids = setup.ids();
        setup
            .publish(&setup.review(vec![refactor(&new_ids[1])]))
            .unwrap();
        assert_eq!(setup.state(), "reviewed");

        // The significant hunk changes.
        setup
            .repo
            .write("a.txt", numbered().replace("line 2\n", "dos\n"));
        setup.repo.commit();
        let new_ids = setup.ids();
        setup
            .publish(&setup.review(vec![significant(&new_ids[0])]))
            .unwrap();
        assert_eq!(setup.state(), "unread");
    }

    #[test]
    fn whitespace_only_revisions_keep_the_state() {
        let mut setup = setup();
        let ids = setup.ids();
        setup
            .publish(&setup.review(vec![significant(&ids[0]), refactor(&ids[1])]))
            .unwrap();
        setup.set_state("reviewed");
        setup.repo.write(
            "a.txt",
            numbered()
                .replace("line 2\n", "two\n")
                .replace("line 30\n", "line  30\n"),
        );
        setup.repo.commit();

        setup.publish(&setup.review(Vec::new())).unwrap();

        assert_eq!(setup.state(), "reviewed");
    }

    #[test]
    fn a_pull_request_that_was_not_fetched_is_not_published() {
        let mut setup = setup();
        let mut review = setup.review(Vec::new());
        review.repo = setup.repo.path().to_string_lossy().into_owned();
        review.source = SourceSpec::Pr { number: 4 };

        let error = setup.publish(&review).unwrap_err();

        assert!(
            error.to_string().contains("has not been fetched"),
            "{error:#}"
        );
        drop(setup.data);
    }

    fn range(repo: &TestRepo) -> SourceSpec {
        let git = repo.open();
        let head = git.head().unwrap().peel_to_commit().unwrap();
        SourceSpec::Range {
            base_sha: head.parent_id(0).unwrap().to_string(),
            head_sha: head.id().to_string(),
        }
    }

    /// A Rust file whose one function changes as `after`; returns the hunk ID.
    fn rust_change(setup: &mut Setup, after: &str) -> String {
        setup.repo.checkout("main");
        setup.repo.checkout_new("rust");
        setup
            .repo
            .commit_file("lib.rs", "fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n");
        setup.repo.commit_file("lib.rs", after);
        let source = range(&setup.repo);
        let repo = setup.repo.path().to_str().unwrap();
        let (_, files) = current_diff(&setup.conn, repo, &source, &[]).unwrap();
        files[0].hunks[0].id.clone()
    }

    fn rust_review(setup: &Setup, id: &str) -> NewReview {
        NewReview {
            source: range(&setup.repo),
            ..setup.review(vec![refactor(id)])
        }
    }

    #[test]
    fn a_behaviour_change_labelled_refactor_is_unverified_and_warned_about() {
        let mut setup = setup();
        let id = rust_change(
            &mut setup,
            "fn add(a: i32, b: i32) -> i32 {\n    a - b\n}\n",
        );

        let published = setup.publish(&rust_review(&setup, &id)).unwrap();

        assert_eq!(published.warnings.len(), 1, "{:?}", published.warnings);
        assert!(published.warnings[0].contains(&id));
        let view = view::revision(&setup.conn, published.review_id, None, &[])
            .unwrap()
            .unwrap();
        let annotation = view.files[0].hunks[0].annotation.as_ref().unwrap();
        assert_eq!(annotation.verification, Some(Verification::Unverified));
    }

    #[test]
    fn a_verified_refactor_has_no_warning_and_shows_its_proof() {
        let mut setup = setup();
        let id = rust_change(
            &mut setup,
            "fn sum(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
        );

        let published = setup.publish(&rust_review(&setup, &id)).unwrap();

        assert!(published.warnings.is_empty(), "{:?}", published.warnings);
        let view = view::revision(&setup.conn, published.review_id, None, &[])
            .unwrap()
            .unwrap();
        let annotation = view.files[0].hunks[0].annotation.as_ref().unwrap();
        assert_eq!(
            annotation.verification,
            Some(Verification::Rename {
                mapping: vec![("add".into(), "sum".into())]
            })
        );
    }

    #[test]
    fn refactors_in_unsupported_files_are_not_warned_about() {
        let mut setup = setup();
        let ids = setup.ids();

        let published = setup
            .publish(&setup.review(vec![refactor(&ids[0])]))
            .unwrap();

        assert!(published.warnings.is_empty());
        let view = view::revision(&setup.conn, published.review_id, None, &[])
            .unwrap()
            .unwrap();
        let hunk = &view.files[0].hunks[0];
        assert_eq!(
            hunk.annotation.as_ref().unwrap().verification,
            Some(Verification::Unsupported)
        );
    }
}
