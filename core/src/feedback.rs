//! Feedback to the agent. MCP only lets the agent call us, so what the user wants changed is
//! stored here and reaches the agent through channels: the queue (`get_feedback`) or a prompt
//! the user copies. State: `pending` → `delivered` → `handled`.

use anyhow::{Context as _, Result, bail};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::actions::{self, Handoff};
use crate::repos::{self, RepoRef};
use crate::settings::Channels;
use crate::source::SourceSpec;
use crate::view;

/// What the feedback is about. `request_changes` comes with the GitHub channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Comments,
    Conflict,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Comments => "comments",
            Self::Conflict => "conflict",
        }
    }
}

/// An inline comment on a hunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub hunk_id: String,
    pub path: String,
    pub header: String,
    pub text: String,
}

/// What the dialog opens with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Draft {
    pub kind: Kind,
    pub body: String,
    pub comments: Vec<Comment>,
    /// The channels enabled for this repo.
    pub channels: Channels,
}

/// What the user decided in the dialog.
#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub kind: Kind,
    /// The revision on screen; it must be the latest.
    pub revision: i64,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub comments: Vec<Comment>,
    /// The channels to use now.
    pub channels: Channels,
    /// Use `channels` for this repo from now on.
    #[serde(default)]
    pub remember: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sent {
    pub id: i64,
    /// The text to copy, if the user chose that channel.
    pub prompt: Option<String>,
}

/// `feedback.context_json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Context {
    files: Vec<String>,
    base_sha: String,
    head_sha: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    comments: Vec<Comment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    conflict_markers: Option<Handoff>,
}

/// An item as `get_feedback` returns it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    pub id: i64,
    pub review_id: i64,
    pub kind: String,
    pub body: String,
    pub context: Value,
    pub created_at: i64,
}

/// A row of the history in a tab.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub id: i64,
    pub kind: String,
    pub body: String,
    pub comments: Vec<Comment>,
    pub channels: Channels,
    /// `pending`, `delivered` or `handled`.
    pub state: String,
    pub revision: Option<i64>,
    pub note: Option<String>,
    pub created_at: i64,
    pub delivered_at: Option<i64>,
    pub handled_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Handled {
    pub handled: Vec<i64>,
    /// Ids that do not exist (for this review).
    pub unknown: Vec<i64>,
}

/// What the text for the agent says about the task.
struct Facts {
    repo_id: i64,
    state: String,
    title: String,
    summary: String,
    link: Option<String>,
    source: SourceSpec,
    base_sha: String,
    head_sha: String,
    latest: i64,
}

fn facts(conn: &Connection, review_id: i64, number: i64) -> Result<Facts> {
    let (repo_id, state, title, summary, link, source, latest) = conn.query_row(
        "SELECT r.repo_id, r.state, r.task_title, r.task_summary, r.task_link, r.source_json,
                COALESCE((SELECT MAX(number) FROM revisions WHERE review_id = r.id), 0)
         FROM reviews r WHERE r.id = ?1",
        [review_id],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get::<_, String>(5)?,
                row.get(6)?,
            ))
        },
    )?;
    let (base_sha, head_sha) = conn
        .query_row(
            "SELECT base_sha, head_sha FROM revisions WHERE review_id = ?1 AND number = ?2",
            [review_id, number],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .with_context(|| format!("no revision {number}"))?;
    Ok(Facts {
        repo_id,
        state,
        title,
        summary,
        link,
        source: serde_json::from_str(&source)?,
        base_sha,
        head_sha,
        latest,
    })
}

/// The channels enabled for the repo of a review: its own choice, else the global one.
fn enabled(conn: &Connection, repo_id: i64, global: Channels) -> Result<Channels> {
    Ok(repos::feedback_channels(conn, repo_id)?.unwrap_or(global))
}

/// The PR channels belong to pull requests: always there for them (they are not chosen for
/// the agent but for the PR), never for anything else.
fn for_source(source: &SourceSpec, channels: Channels) -> Channels {
    let pr = matches!(source, SourceSpec::Pr { .. });
    Channels {
        pr_comment: pr && channels.pr_comment,
        request_changes: pr && channels.request_changes,
        ..channels
    }
}

/// A finished review has nothing left to send back, and only the latest revision is current.
fn check_open(facts: &Facts, number: i64) -> Result<()> {
    if matches!(facts.state.as_str(), "merged" | "reverted" | "closed") {
        bail!("this review is {}: nothing to send back", facts.state);
    }
    if number != facts.latest {
        bail!(
            "send back from the latest revision (revision {})",
            facts.latest
        );
    }
    Ok(())
}

/// The dialog's starting point. Comments come from the hunks, a conflict from the last action.
pub fn draft(
    conn: &Connection,
    review_id: i64,
    kind: Kind,
    number: i64,
    sensitive_globs: &[String],
    global: Channels,
) -> Result<Draft> {
    let facts = facts(conn, review_id, number)?;
    check_open(&facts, number)?;
    let channels = for_source(&facts.source, enabled(conn, facts.repo_id, global)?);
    let (body, comments) = match kind {
        Kind::Comments => {
            let revision = view::revision(conn, review_id, Some(number), sensitive_globs)?
                .context("this review has no diff")?;
            let comments = revision
                .files
                .into_iter()
                .flat_map(|file| {
                    let path = file.path;
                    file.hunks.into_iter().filter_map(move |hunk| {
                        Some(Comment {
                            path: path.clone(),
                            header: hunk.hunk.header.clone(),
                            text: hunk.comment?,
                            hunk_id: hunk.hunk.id,
                        })
                    })
                })
                .collect();
            (String::new(), comments)
        }
        Kind::Conflict => {
            let handoff = conflict(conn, review_id)?;
            let files: Vec<_> = handoff
                .conflict
                .files
                .iter()
                .map(|f| f.path.as_str())
                .collect();
            let body = format!(
                "The {} of {} stopped with conflicts in {}. Resolve them and publish a new revision.",
                handoff.action,
                handoff.target,
                files.join(", ")
            );
            (body, Vec::new())
        }
    };
    Ok(Draft {
        kind,
        body,
        comments,
        channels,
    })
}

fn conflict(conn: &Connection, review_id: i64) -> Result<Handoff> {
    actions::handoff(conn, review_id)?.context("there is no conflict to hand over")
}

/// The context and the text the user will see for `request`, without saving anything.
fn compose(
    conn: &Connection,
    review_id: i64,
    request: &Request,
    id: Option<i64>,
) -> Result<(Facts, Context, String)> {
    let facts = facts(conn, review_id, request.revision)?;
    check_open(&facts, request.revision)?;
    let comments: Vec<Comment> = request
        .comments
        .iter()
        .filter(|comment| !comment.text.trim().is_empty())
        .map(|comment| Comment {
            text: comment.text.trim().to_owned(),
            ..comment.clone()
        })
        .collect();
    let mut context = Context {
        base_sha: facts.base_sha.clone(),
        head_sha: facts.head_sha.clone(),
        ..Context::default()
    };
    match request.kind {
        Kind::Comments => {
            for comment in &comments {
                if !context.files.contains(&comment.path) {
                    context.files.push(comment.path.clone());
                }
            }
            context.comments = comments;
        }
        Kind::Conflict => {
            let handoff = conflict(conn, review_id)?;
            context.files = handoff
                .conflict
                .files
                .iter()
                .map(|f| f.path.clone())
                .collect();
            context.conflict_markers = Some(handoff);
        }
    }
    let text = prompt(review_id, request, &facts, &context, id);
    Ok((facts, context, text))
}

/// What the dialog previews: the text the copy channel would put on the clipboard.
pub fn preview(conn: &Connection, review_id: i64, request: &Request) -> Result<String> {
    let (facts, context, prompt) = compose(conn, review_id, request, None)?;
    // What goes on the pull request is shorter than what the agent is handed.
    Ok(if request.channels.pr_comment {
        comment_text(request, &facts, &context)
    } else {
        prompt
    })
}

/// Puts feedback on the pull request: the text, and whether it asks for changes.
pub type PostComment<'a> = &'a dyn Fn(&str, bool) -> Result<()>;

/// Saves the feedback and puts the review in `sent_back`.
pub fn send(
    conn: &mut Connection,
    review_id: i64,
    request: &Request,
    global: Channels,
) -> Result<Sent> {
    send_with(conn, review_id, request, global, None)
}

/// `send`, with a way to reach the pull request for the PR comment channel. The comment is
/// posted before anything is saved: if the host refuses, nothing is sent.
pub fn send_with(
    conn: &mut Connection,
    review_id: i64,
    request: &Request,
    global: Channels,
    post: Option<PostComment>,
) -> Result<Sent> {
    let (facts, context, _) = compose(conn, review_id, request, None)?;
    let mut allowed = enabled(conn, facts.repo_id, global)?;
    if matches!(facts.source, SourceSpec::Pr { .. }) {
        allowed.pr_comment = true;
        allowed.request_changes = true;
    }
    if !request.channels.any() {
        bail!("choose at least one channel");
    }
    if !request.channels.within(allowed) {
        bail!("that channel is not enabled");
    }
    if request.channels.pr_comment && !matches!(facts.source, SourceSpec::Pr { .. }) {
        bail!("only a GitHub pull request can get a comment");
    }
    let body = request.body.trim();
    if request.kind == Kind::Comments && body.is_empty() && context.comments.is_empty() {
        bail!("write a comment first");
    }

    if request.channels.pr_comment {
        let post = post.context("cannot reach GitHub from here")?;
        post(
            &comment_text(request, &facts, &context),
            request.channels.request_changes,
        )?;
    }

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Only the queue waits for the agent; a copied prompt is delivered by the copying.
    let state = if request.channels.queue {
        "pending"
    } else {
        "delivered"
    };
    tx.execute(
        "INSERT INTO feedback (review_id, kind, body, context_json, channels, state, revision,
                               created_at, delivered_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, unixepoch(),
                 CASE WHEN ?6 = 'delivered' THEN unixepoch() END)",
        params![
            review_id,
            request.kind.as_str(),
            body,
            serde_json::to_string(&context)?,
            serde_json::to_string(&request.channels)?,
            state,
            request.revision,
        ],
    )?;
    let id = tx.last_insert_rowid();
    // The comments now live in the feedback; the hunks start clean for the next round.
    for comment in &context.comments {
        view::set_comment(&tx, review_id, request.revision, &comment.hunk_id, None)?;
    }
    tx.execute(
        "UPDATE reviews SET state = 'sent_back' WHERE id = ?1",
        [review_id],
    )?;
    if request.remember {
        repos::set_feedback_channels(&tx, facts.repo_id, request.channels)?;
    }
    tx.commit()?;

    let prompt = request
        .channels
        .copy_prompt
        .then(|| prompt(review_id, request, &facts, &context, Some(id)));
    Ok(Sent { id, prompt })
}

/// What goes on the pull request: for people as much as for the agent.
fn comment_text(request: &Request, facts: &Facts, context: &Context) -> String {
    let mut lines = vec![format!(
        "**Review feedback** (revision {}, head {})",
        request.revision,
        short(&facts.head_sha)
    )];
    let body = request.body.trim();
    if !body.is_empty() {
        lines.extend([String::new(), body.to_owned()]);
    }
    for comment in &context.comments {
        lines.push(String::new());
        lines.push(format!("`{}` {}", comment.path, comment.header));
        lines.extend(comment.text.lines().map(|line| format!("> {line}")));
    }
    if let Some(handoff) = &context.conflict_markers {
        let files: Vec<_> = handoff
            .conflict
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        lines.push(String::new());
        lines.push(format!(
            "The {} into {} stopped with conflicts in: {}.",
            handoff.action,
            handoff.target,
            files.join(", ")
        ));
    }
    lines.join("\n")
}

fn prompt(
    review_id: i64,
    request: &Request,
    facts: &Facts,
    context: &Context,
    id: Option<i64>,
) -> String {
    let mut lines = vec![format!(
        "Feedback from the reviewer of your task “{}” (Signiff review #{review_id}, revision {}).",
        facts.title, request.revision
    )];
    lines.push(format!("Task: {}", facts.summary));
    if let Some(link) = &facts.link {
        lines.push(format!("Link: {link}"));
    }
    lines.push(format!("Source: {}", describe(&facts.source)));
    lines.push(format!(
        "Base {} · head {}",
        short(&facts.base_sha),
        short(&facts.head_sha)
    ));
    lines.push(String::new());
    let body = request.body.trim();
    if !body.is_empty() {
        lines.push(body.to_owned());
        lines.push(String::new());
    }
    if !context.comments.is_empty() {
        lines.push("Comments:".into());
        for comment in &context.comments {
            lines.push(format!("- {} {}", comment.path, comment.header));
            lines.extend(comment.text.lines().map(|line| format!("  {line}")));
        }
        lines.push(String::new());
    }
    if let Some(handoff) = &context.conflict_markers {
        let conflict = &handoff.conflict;
        lines.push(format!(
            "Conflict: {} of {} stopped. {} is {}, {} is {}.",
            handoff.action,
            handoff.target,
            conflict.ours_label,
            short(&conflict.base_sha),
            conflict.theirs_label,
            short(&conflict.head_sha),
        ));
        for file in &conflict.files {
            lines.push(format!(
                "File {}{}",
                file.path,
                if file.binary { " (binary)" } else { "" }
            ));
            for block in &file.blocks {
                for (label, side) in [
                    (&conflict.ours_label, &block.ours),
                    (&conflict.theirs_label, &block.theirs),
                ] {
                    lines.push(format!("<<<<<<< {label}"));
                    lines.push(
                        side.clone()
                            .unwrap_or_else(|| "(deleted)".into())
                            .trim_end()
                            .to_owned(),
                    );
                }
                lines.push(">>>>>>>".into());
            }
        }
        lines.push(String::new());
    }
    let reference = id.map_or("assigned when sent".to_owned(), |id| format!("#{id}"));
    lines.push(format!(
        "Feedback {reference}. When it is handled, call `ack_feedback`, or pass it as \
         `feedback_ids` to `publish_review` with the new revision."
    ));
    lines.join("\n")
}

fn describe(source: &SourceSpec) -> String {
    match source {
        SourceSpec::Pr { number } => format!("PR #{number}"),
        SourceSpec::Branch { branch, .. } => format!("branch {branch}"),
        SourceSpec::Range { base_sha, head_sha } => {
            format!("commits {}..{}", short(base_sha), short(head_sha))
        }
        SourceSpec::Worktree { path, .. } => format!("worktree {path}"),
        SourceSpec::Uncommitted { .. } => "uncommitted changes".into(),
    }
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Pending items of the queue for a repo, which they leave: they become `delivered`.
pub fn pull(conn: &mut Connection, repo: &RepoRef, review_id: Option<i64>) -> Result<Vec<Item>> {
    let key = match repo {
        RepoRef::LocalPath(value) | RepoRef::Remote(value) => value,
    };
    // A clone is known by its path and by the `owner/name` of its origin.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let items = tx
        .prepare(
            "SELECT f.id, f.review_id, f.kind, f.body, f.context_json, f.created_at
             FROM feedback f
             JOIN reviews r ON r.id = f.review_id
             JOIN repos p ON p.id = r.repo_id
             WHERE f.state = 'pending'
               AND json_extract(f.channels, '$.queue') = 1
               AND (p.local_path = ?1 OR p.remote = ?1
                    OR (p.remote IS NOT NULL
                        AND p.remote = (SELECT remote FROM repos WHERE local_path = ?1)))
               AND (?2 IS NULL OR f.review_id = ?2)
             ORDER BY f.id",
        )?
        .query_map(params![key, review_id], |row| {
            Ok(Item {
                id: row.get(0)?,
                review_id: row.get(1)?,
                kind: row.get(2)?,
                body: row.get(3)?,
                context: serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or_default(),
                created_at: row.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for item in &items {
        tx.execute(
            "UPDATE feedback SET state = 'delivered', delivered_at = unixepoch() WHERE id = ?1",
            [item.id],
        )?;
    }
    tx.commit()?;
    Ok(items)
}

/// Marks items handled. With `review_id`, only items of that review count.
pub fn handle(
    conn: &Connection,
    review_id: Option<i64>,
    ids: &[i64],
    note: Option<&str>,
) -> Result<Handled> {
    let note = note.map(str::trim).filter(|note| !note.is_empty());
    let mut result = Handled::default();
    for &id in ids {
        let exists: Option<String> = conn
            .query_row(
                "SELECT state FROM feedback WHERE id = ?1 AND (?2 IS NULL OR review_id = ?2)",
                params![id, review_id],
                |row| row.get(0),
            )
            .optional()?;
        match exists.as_deref() {
            None => result.unknown.push(id),
            Some("handled") => result.handled.push(id),
            Some(_) => {
                conn.execute(
                    "UPDATE feedback SET state = 'handled', handled_at = unixepoch(), note = ?2,
                            delivered_at = COALESCE(delivered_at, unixepoch())
                     WHERE id = ?1",
                    params![id, note],
                )?;
                result.handled.push(id);
            }
        }
    }
    Ok(result)
}

/// Newest first.
pub fn history(conn: &Connection, review_id: i64) -> Result<Vec<Entry>> {
    Ok(conn
        .prepare(
            "SELECT id, kind, body, context_json, channels, state, revision, note, created_at,
                    delivered_at, handled_at
             FROM feedback WHERE review_id = ?1 ORDER BY id DESC",
        )?
        .query_map([review_id], |row| {
            let context: Context =
                serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default();
            Ok(Entry {
                id: row.get(0)?,
                kind: row.get(1)?,
                body: row.get(2)?,
                comments: context.comments,
                channels: serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or_default(),
                state: row.get(5)?,
                revision: row.get(6)?,
                note: row.get(7)?,
                created_at: row.get(8)?,
                delivered_at: row.get(9)?,
                handled_at: row.get(10)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::{Action, Request as ActionRequest, run};
    use crate::publish::{NewReview, publish};
    use crate::rewrite::MergeMethod;
    use crate::testing::TestRepo;
    use crate::{db, reviews};

    struct Fixture {
        _data: tempfile::TempDir,
        conn: Connection,
        repo: TestRepo,
        id: i64,
    }

    /// `feature` changes `a.txt` and adds `f.txt`.
    fn fixture() -> Fixture {
        let repo = TestRepo::new();
        let mut config = repo.open().config().unwrap();
        config.set_str("user.name", "Test").unwrap();
        config.set_str("user.email", "test@example.com").unwrap();
        repo.commit_file("a.txt", "a\n");
        repo.checkout_new("feature");
        repo.commit_file("a.txt", "feature\n");
        repo.commit_file("f.txt", "f\n");
        let data = tempfile::tempdir().unwrap();
        let mut conn = db::open(data.path()).unwrap();
        let id = publish_to(&mut conn, &repo, Vec::new());
        Fixture {
            _data: data,
            conn,
            repo,
            id,
        }
    }

    fn publish_to(conn: &mut Connection, repo: &TestRepo, feedback_ids: Vec<i64>) -> i64 {
        let review = NewReview {
            repo: repo.path().to_str().unwrap().into(),
            source: SourceSpec::Branch {
                branch: "feature".into(),
                base: None,
            },
            title: "Add f".into(),
            summary: "Why".into(),
            feedback_ids,
            ..NewReview::default()
        };
        publish(conn, &review, &[]).unwrap().review_id
    }

    impl Fixture {
        fn comments(&mut self, texts: &[&str]) -> Vec<Comment> {
            let revision = view::revision(&self.conn, self.id, None, &[])
                .unwrap()
                .unwrap();
            let hunks: Vec<_> = revision.files.iter().flat_map(|f| &f.hunks).collect();
            for (hunk, text) in hunks.iter().zip(texts) {
                view::set_comment(&self.conn, self.id, 1, &hunk.hunk.id, Some(text)).unwrap();
            }
            draft(
                &self.conn,
                self.id,
                Kind::Comments,
                1,
                &[],
                Channels::default(),
            )
            .unwrap()
            .comments
        }

        fn request(&self, comments: Vec<Comment>, channels: Channels) -> Request {
            Request {
                kind: Kind::Comments,
                revision: 1,
                body: String::new(),
                comments,
                channels,
                remember: false,
            }
        }

        fn queue(&mut self) -> Sent {
            let comments = self.comments(&["Retry here"]);
            let request = self.request(
                comments,
                Channels {
                    queue: true,
                    copy_prompt: false,
                    ..Channels::default()
                },
            );
            send(&mut self.conn, self.id, &request, Channels::default()).unwrap()
        }

        fn pull(&mut self) -> Vec<Item> {
            let repo = RepoRef::LocalPath(self.repo.path().to_str().unwrap().into());
            pull(&mut self.conn, &repo, None).unwrap()
        }

        fn state(&self) -> String {
            self.conn
                .query_row("SELECT state FROM reviews WHERE id = ?1", [self.id], |r| {
                    r.get(0)
                })
                .unwrap()
        }
    }

    #[test]
    fn the_draft_holds_the_inline_comments_with_their_place() {
        let mut test = fixture();

        let comments = test.comments(&["Why a retry?"]);

        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].path, "a.txt");
        assert_eq!(comments[0].text, "Why a retry?");
        assert!(comments[0].header.starts_with("@@"));
    }

    #[test]
    fn sending_back_marks_the_review_and_clears_the_comments() {
        let mut test = fixture();

        let sent = test.queue();

        assert_eq!(sent.prompt, None);
        assert_eq!(test.state(), "sent_back");
        let draft = draft(
            &test.conn,
            test.id,
            Kind::Comments,
            1,
            &[],
            Channels::default(),
        );
        assert_eq!(draft.unwrap().comments, []);
        let history = history(&test.conn, test.id).unwrap();
        assert_eq!(history[0].state, "pending");
        assert_eq!(history[0].comments[0].text, "Retry here");
    }

    #[test]
    fn the_agent_pulls_an_item_once_and_it_becomes_delivered() {
        let mut test = fixture();
        let sent = test.queue();

        let first = test.pull();
        let second = test.pull();

        assert_eq!(first.len(), 1);
        assert_eq!(first[0].id, sent.id);
        assert_eq!(first[0].kind, "comments");
        assert_eq!(first[0].context["comments"][0]["text"], "Retry here");
        assert_eq!(first[0].context["files"][0], "a.txt");
        assert_eq!(second, []);
        assert_eq!(history(&test.conn, test.id).unwrap()[0].state, "delivered");
    }

    #[test]
    fn acknowledging_handles_items_and_reports_unknown_ids() {
        let mut test = fixture();
        let sent = test.queue();
        test.pull();

        let result = handle(&test.conn, None, &[sent.id, 999], Some("Done in abc")).unwrap();

        assert_eq!(result.handled, [sent.id]);
        assert_eq!(result.unknown, [999]);
        let entry = &history(&test.conn, test.id).unwrap()[0];
        assert_eq!(entry.state, "handled");
        assert_eq!(entry.note.as_deref(), Some("Done in abc"));
        assert!(entry.handled_at.is_some());
    }

    #[test]
    fn a_copied_prompt_is_delivered_at_once_and_stays_out_of_the_queue() {
        let mut test = fixture();
        let comments = test.comments(&["Retry here"]);
        let channels = Channels {
            queue: false,
            copy_prompt: true,
            ..Channels::default()
        };
        let mut request = test.request(comments, channels);
        request.body = "Please look again.".into();

        let sent = send(&mut test.conn, test.id, &request, Channels::default()).unwrap();

        let prompt = sent.prompt.unwrap();
        assert!(prompt.contains("“Add f”"));
        assert!(prompt.contains("Please look again."));
        assert!(prompt.contains("- a.txt @@"));
        assert!(prompt.contains(&format!("Feedback #{}", sent.id)));
        assert_eq!(test.pull(), []);
        assert_eq!(history(&test.conn, test.id).unwrap()[0].state, "delivered");
    }

    #[test]
    fn the_preview_is_the_prompt_and_saves_nothing() {
        let mut test = fixture();
        let comments = test.comments(&["Retry here"]);
        let request = test.request(comments, Channels::default());

        let text = preview(&test.conn, test.id, &request).unwrap();

        assert!(text.contains("Retry here"));
        assert!(text.contains("assigned when sent"));
        assert_eq!(history(&test.conn, test.id).unwrap(), []);
        assert_eq!(test.state(), "unread");
    }

    #[test]
    fn a_disabled_channel_or_no_channel_is_refused() {
        let mut test = fixture();
        let comments = test.comments(&["Retry here"]);
        let queue_only = Channels {
            queue: true,
            copy_prompt: false,
            ..Channels::default()
        };
        let none = Channels {
            queue: false,
            copy_prompt: false,
            ..Channels::default()
        };

        let disabled = test.request(comments.clone(), Channels::default());
        let refused = send(&mut test.conn, test.id, &disabled, queue_only);
        let empty = test.request(comments, none);
        let nothing = send(&mut test.conn, test.id, &empty, Channels::default());

        assert!(refused.is_err());
        assert!(nothing.is_err());
        assert_eq!(test.state(), "unread");
    }

    #[test]
    fn a_repo_choice_overrides_the_global_channels() {
        let mut test = fixture();
        let comments = test.comments(&["Retry here"]);
        let queue_only = Channels {
            queue: true,
            copy_prompt: false,
            ..Channels::default()
        };
        let mut request = test.request(comments, queue_only);
        request.remember = true;
        send(&mut test.conn, test.id, &request, Channels::default()).unwrap();

        let draft = draft(
            &test.conn,
            test.id,
            Kind::Comments,
            1,
            &[],
            Channels::default(),
        );

        assert_eq!(draft.unwrap().channels, queue_only);
    }

    #[test]
    fn a_comment_needs_some_text() {
        let mut test = fixture();
        let request = test.request(Vec::new(), Channels::default());

        let result = send(&mut test.conn, test.id, &request, Channels::default());

        assert!(result.is_err());
    }

    #[test]
    fn a_finished_review_cannot_be_sent_back() {
        let mut test = fixture();
        let comments = test.comments(&["Retry here"]);
        test.conn
            .execute("UPDATE reviews SET state = 'merged'", [])
            .unwrap();
        let request = test.request(comments, Channels::default());

        let result = send(&mut test.conn, test.id, &request, Channels::default());

        assert!(result.is_err());
    }

    #[test]
    fn a_new_revision_that_references_the_feedback_handles_it() {
        let mut test = fixture();
        let sent = test.queue();
        test.pull();
        test.repo.commit_file("g.txt", "g\n");

        publish_to(&mut test.conn, &test.repo, vec![sent.id, 999]);

        assert_eq!(history(&test.conn, test.id).unwrap()[0].state, "handled");
        // The agent answered: there is something new to look at.
        assert_eq!(test.state(), "unread");
    }

    #[test]
    fn a_revision_cannot_handle_feedback_of_another_review() {
        let mut test = fixture();
        let sent = test.queue();
        test.repo.checkout_new("other");
        test.repo.commit_file("o.txt", "o\n");
        let review = NewReview {
            repo: test.repo.path().to_str().unwrap().into(),
            source: SourceSpec::Branch {
                branch: "other".into(),
                base: None,
            },
            title: "Other".into(),
            summary: "Why".into(),
            feedback_ids: vec![sent.id],
            ..NewReview::default()
        };

        let published = publish(&mut test.conn, &review, &[]).unwrap();

        assert!(
            published
                .warnings
                .iter()
                .any(|w| w.contains(&sent.id.to_string()))
        );
        assert_eq!(history(&test.conn, test.id).unwrap()[0].state, "pending");
    }

    #[test]
    fn the_conflict_of_the_last_action_is_handed_over_with_its_context() {
        let mut test = fixture();
        test.repo.checkout("main");
        test.repo.commit_file("a.txt", "main\n");
        let request = ActionRequest {
            action: Action::Merge {
                method: MergeMethod::Merge,
                remove_worktree: false,
                remember: false,
            },
            revision: 1,
            target: Some("main".into()),
            stash: false,
        };
        run(&mut test.conn, test.id, &request, &[]).unwrap();

        let draft = draft(
            &test.conn,
            test.id,
            Kind::Conflict,
            1,
            &[],
            Channels::default(),
        )
        .unwrap();
        let handover = Request {
            kind: Kind::Conflict,
            revision: 1,
            body: draft.body.clone(),
            comments: Vec::new(),
            channels: Channels::default(),
            remember: false,
        };
        let sent = send(&mut test.conn, test.id, &handover, Channels::default()).unwrap();

        assert!(draft.body.contains("a.txt"));
        assert!(sent.prompt.unwrap().contains("<<<<<<<"));
        let item = &test.pull()[0];
        assert_eq!(item.kind, "conflict");
        assert_eq!(item.context["files"][0], "a.txt");
        assert_eq!(item.context["conflict_markers"]["action"], "merge");
        assert_eq!(
            item.context["conflict_markers"]["files"][0]["path"],
            "a.txt"
        );
        assert_eq!(item.context["head_sha"].as_str().unwrap().len(), 40);
        assert_eq!(test.state(), "sent_back");
    }

    #[test]
    fn a_conflict_needs_a_conflict() {
        let test = fixture();

        let draft = draft(
            &test.conn,
            test.id,
            Kind::Conflict,
            1,
            &[],
            Channels::default(),
        );

        assert!(draft.is_err());
    }

    #[test]
    fn the_inbox_counts_every_change_of_feedback() {
        let mut test = fixture();
        let before = reviews::list(&test.conn).unwrap()[0].feedback_events;
        let sent = test.queue();
        let sent_events = reviews::list(&test.conn).unwrap()[0].feedback_events;
        test.pull();
        let pulled_events = reviews::list(&test.conn).unwrap()[0].feedback_events;
        handle(&test.conn, None, &[sent.id], None).unwrap();
        let handled_events = reviews::list(&test.conn).unwrap()[0].feedback_events;

        assert_eq!(
            [before, sent_events, pulled_events, handled_events],
            [0, 1, 2, 3]
        );
    }
}
