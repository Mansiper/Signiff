//! The five `signiff` tools.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use signiff_core::db;
use signiff_core::diff::{self, FileDiff};
use signiff_core::feedback::{self, Handled, Item};
use signiff_core::notify::{self, Delivery};
use signiff_core::pr;
use signiff_core::publish::{
    self, FileAnnotation, NewAnnotation, NewGroup, NewReview, Published, ReadingStep, UnknownHunks,
};
use signiff_core::repos::RepoRef;
use signiff_core::reviews::{self, Status};
use signiff_core::settings::{Settings, WhenAppClosed};
use signiff_core::source::SourceSpec;

use crate::launch;

/// About 15k tokens of diff per page.
const PAGE_BYTES: usize = 60_000;

const INSTRUCTIONS: &str = "\
Signiff collects finished work for the user to review later.
At the start of a task call `get_feedback` and address pending feedback first, then call \
`ack_feedback` for what you handled (or pass its ids as `feedback_ids` to `publish_review`).
When a task is finished (including after a merge) call `publish_review` with:
- `source`: prefer the local branch (`kind: branch`, against its base) when it exists locally. A \
`pr` source fetches from GitHub first and can be slow or hang.
- `task`: the title and 1-3 sentences on what the task was and why.
- `file_annotations`: one note for every changed file (`git diff --stat` lists them); no \
`get_diff` needed. `significant` = changes behaviour: a short `what` and a `why`. `refactor` = no \
behaviour change: what exactly was done. A change that needs its own note: add `line`, or use \
`annotations` by hunk ID from `get_diff` (`outline: true` is enough to pick IDs). The result lists \
`unexplained_where` (`path:first-last`) for hunks still without a note. Do not skip hunks; if unsure use `significant`. For test \
files a short, general `what` is enough, unless the task itself was about tests.
- `reading_order`: steps from the simplest, foundational changes (new types, schemas) to the most \
complex logic, so the reviewer understands the lower layers first.";

mod params {
    use super::*;

    #[derive(Deserialize, JsonSchema)]
    pub struct GetDiff {
        /// Absolute path of a local clone, or `owner/name`.
        pub repo: String,
        pub source: SourceSpec,
        /// Pagination cursor from the previous page.
        pub cursor: Option<String>,
        /// Only the outline: per file its status and per hunk its ID, new line range and
        /// added/removed counts, without the text. Much smaller; enough to pick hunk IDs.
        #[serde(default)]
        pub outline: bool,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct PublishReview {
        /// Absolute path of a local clone, or `owner/name`.
        pub repo: String,
        pub source: SourceSpec,
        pub task: Task,
        /// One note for every changed file (the usual way): no hunk IDs, no `get_diff` needed.
        /// `significant` changes behaviour (`what` and `why`), `refactor` does not (`what` was
        /// done). Do not skip files; if unsure use `significant`. Test files: a short, general
        /// `what`. Add a
        /// `line` to note only the hunk that holds it. These fill every hunk that `annotations`
        /// does not name; `annotations` (by `hunk_id`) beat `line`, which beats the whole file.
        #[serde(default)]
        pub file_annotations: Vec<FileAnnotation>,
        /// By hunk ID (from `get_diff`), only for a hunk that needs its own note.
        #[serde(default)]
        pub annotations: Vec<NewAnnotation>,
        /// Collapse one refactor spread over many hunks into one line.
        #[serde(default)]
        pub groups: Vec<NewGroup>,
        /// Steps from the simplest, foundational changes (new types, schemas) to the most complex
        /// logic, so the reviewer understands the lower layers first. Each step names its files.
        #[serde(default)]
        pub reading_order: Vec<ReadingStep>,
        pub agent: Option<Agent>,
        #[serde(default)]
        pub merged_by_agent: bool,
        /// Ids from `get_feedback` that this revision addresses: they become handled.
        #[serde(default)]
        pub feedback_ids: Vec<i64>,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct Task {
        pub title: String,
        /// 1–3 sentences: what the task was and why it was needed.
        pub summary: String,
        /// Issue or ticket URL.
        pub link: Option<String>,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct Agent {
        pub name: String,
        // Part of the schema the agent sees; nothing reads it yet.
        #[allow(dead_code)]
        pub session_id: Option<String>,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct GetFeedback {
        /// Absolute path of a local clone, or `owner/name`.
        pub repo: String,
        /// Only the feedback of this review.
        pub review_id: Option<i64>,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct AckFeedback {
        pub feedback_ids: Vec<i64>,
        /// What was done about it.
        pub note: Option<String>,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct GetReviewStatus {
        pub review_id: i64,
    }
}

pub struct SigniffServer {
    data_dir: PathBuf,
    /// Served over the network: only repos the reviewer already cloned (by `owner/name`) and
    /// pull requests, never a path or a worktree of the reviewer's machine.
    remote: bool,
}

impl SigniffServer {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            remote: false,
        }
    }

    pub fn new_remote(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            remote: true,
        }
    }

    /// Tools that name no repo (only ids) cannot be scoped to the repos a remote client may use.
    fn local_only(&self, hint: &str) -> Result<(), CallToolResult> {
        if self.remote {
            return Err(failure("not_allowed_remotely", hint));
        }
        Ok(())
    }

    fn check(&self, repo: &str, source: Option<&SourceSpec>) -> Result<(), CallToolResult> {
        if !self.remote {
            return Ok(());
        }
        let refuse = |message: &str| Err(failure("not_allowed_remotely", message));
        match RepoRef::parse(repo) {
            Ok(RepoRef::Remote(_)) => {}
            _ => {
                return refuse(
                    "Over the network `repo` must be `owner/name` of a repo the reviewer has cloned.",
                );
            }
        }
        match source {
            None | Some(SourceSpec::Pr { .. }) => Ok(()),
            Some(_) => refuse(
                "Over the network only `pr` sources work: push your branch and open a pull request.",
            ),
        }
    }
}

#[tool_router]
impl SigniffServer {
    #[tool(
        description = "Diff of a source with stable hunk IDs. Usually not needed: annotate by \
file (and line) in `publish_review`. Use `outline` for a small overview without the text."
    )]
    async fn get_diff(&self, Parameters(input): Parameters<params::GetDiff>) -> CallToolResult {
        if let Err(refused) = self.check(&input.repo, Some(&input.source)) {
            return refused;
        }
        match get_diff(&self.data_dir, &input) {
            Ok(page) => CallToolResult::structured(page),
            Err(error) => failure("get_diff_failed", &format!("{error:#}")),
        }
    }

    #[tool(description = "Publish a finished task for the user to review.")]
    async fn publish_review(
        &self,
        Parameters(input): Parameters<params::PublishReview>,
    ) -> CallToolResult {
        if let Err(refused) = self.check(&input.repo, Some(&input.source)) {
            return refused;
        }
        let review = NewReview {
            repo: input.repo,
            source: input.source,
            title: input.task.title,
            summary: input.task.summary,
            link: input.task.link,
            agent_name: input.agent.map(|agent| agent.name),
            annotations: input.annotations,
            file_annotations: input.file_annotations,
            groups: input.groups,
            reading_order: input.reading_order,
            merged_by_agent: input.merged_by_agent,
            feedback_ids: input.feedback_ids,
        };
        let mut published = match save(&self.data_dir, &review) {
            Ok(published) => published,
            Err(error) => {
                return match error.downcast_ref::<UnknownHunks>() {
                    Some(unknown) => CallToolResult::structured_error(json!({
                        "error": "unknown_hunk_ids",
                        "message": unknown.to_string(),
                        "valid_hunk_ids": unknown.valid,
                    })),
                    None => failure("publish_failed", &format!("{error:#}")),
                };
            }
        };

        // The review is saved; failing to reach the app is only a warning.
        if let Err(error) = announce(&self.data_dir, published.review_id) {
            published.warnings.push(format!(
                "The review is saved, but the app was not notified: {error:#}"
            ));
        }
        CallToolResult::structured(json!(published))
    }

    #[tool(
        description = "Pending feedback from the user for a repo; it is marked delivered. \
                       Call at task start."
    )]
    async fn get_feedback(
        &self,
        Parameters(input): Parameters<params::GetFeedback>,
    ) -> CallToolResult {
        if let Err(refused) = self.check(&input.repo, None) {
            return refused;
        }
        match pull(&self.data_dir, &input) {
            Ok(items) => {
                tell_app(&self.data_dir, items.iter().map(|item| item.review_id));
                CallToolResult::structured(json!({ "feedback": items }))
            }
            Err(error) => failure("get_feedback_failed", &format!("{error:#}")),
        }
    }

    #[tool(description = "Mark feedback items as handled, with an optional note.")]
    async fn ack_feedback(
        &self,
        Parameters(input): Parameters<params::AckFeedback>,
    ) -> CallToolResult {
        if let Err(refused) = self.local_only(
            "Over the network pass `feedback_ids` to `publish_review` instead of `ack_feedback`.",
        ) {
            return refused;
        }
        match ack(&self.data_dir, &input) {
            Ok((handled, reviews)) => {
                tell_app(&self.data_dir, reviews);
                CallToolResult::structured(json!(handled))
            }
            Err(error) => failure("ack_feedback_failed", &format!("{error:#}")),
        }
    }

    #[tool(
        description = "State of a review: unread, in_review, reviewed, merged, reverted, \
                          closed or sent_back, with the number of open feedback items."
    )]
    async fn get_review_status(
        &self,
        Parameters(input): Parameters<params::GetReviewStatus>,
    ) -> CallToolResult {
        if let Err(refused) = self.local_only(
            "`get_review_status` is not available over the network; use `get_feedback` for the repo.",
        ) {
            return refused;
        }
        match status(&self.data_dir, input.review_id) {
            Ok(Some(status)) => CallToolResult::structured(json!(status)),
            Ok(None) => failure(
                "unknown_review",
                &format!("There is no review {}.", input.review_id),
            ),
            Err(error) => failure("get_review_status_failed", &format!("{error:#}")),
        }
    }
}

#[tool_handler]
impl ServerHandler for SigniffServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("signiff", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

#[derive(Serialize)]
struct DiffPage<'a> {
    base_sha: String,
    head_sha: String,
    files: &'a [FileDiff],
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

fn outline(file: &FileDiff) -> Value {
    let hunks: Vec<Value> = file
        .hunks
        .iter()
        .map(|h| {
            let count = |prefix| h.text.lines().filter(|l| l.starts_with(prefix)).count();
            json!({
                "id": h.id,
                "new_start": h.new_start,
                "new_lines": h.new_lines,
                "added": count('+'),
                "removed": count('-'),
                "header": h.header,
            })
        })
        .collect();
    json!({ "path": file.path, "status": file.status, "hunks": hunks })
}

fn get_diff(data_dir: &Path, input: &params::GetDiff) -> anyhow::Result<Value> {
    let conn = db::open(data_dir)?;
    pr::prepare_github(&conn, data_dir, &input.repo, &input.source)?;
    let globs = Settings::load(data_dir).indentation_sensitive;
    let (snapshot, files) = publish::current_diff(&conn, &input.repo, &input.source, &globs)?;
    let head_sha = snapshot.head.to_string();
    // A cursor is only good for the diff it came from.
    let start = match &input.cursor {
        None => 0,
        Some(cursor) => {
            let (head, start) = cursor.split_once(':').context("invalid `cursor`")?;
            if head != head_sha {
                bail!("the diff changed since the first page: call again without `cursor`");
            }
            start.parse().context("invalid `cursor`")?
        }
    };
    if input.outline {
        return Ok(json!({
            "base_sha": snapshot.base.to_string(),
            "head_sha": head_sha,
            "files": files.iter().map(outline).collect::<Vec<_>>(),
        }));
    }
    let (page, next) = diff::page(&files, start, PAGE_BYTES);
    Ok(serde_json::to_value(DiffPage {
        base_sha: snapshot.base.to_string(),
        next_cursor: next.map(|next| format!("{head_sha}:{next}")),
        head_sha,
        files: page,
    })?)
}

fn save(data_dir: &Path, review: &NewReview) -> anyhow::Result<Published> {
    let mut conn = db::open(data_dir)?;
    pr::prepare_github(&conn, data_dir, &review.repo, &review.source)?;
    publish::publish(
        &mut conn,
        review,
        &Settings::load(data_dir).indentation_sensitive,
    )
}

fn announce(data_dir: &Path, review_id: i64) -> anyhow::Result<()> {
    if notify::send(data_dir, review_id)? == Delivery::NotRunning
        && Settings::load(data_dir).when_app_closed == WhenAppClosed::Launch
    {
        // The app reads the database when it starts; no second notification is needed.
        launch::launch_app()?;
    }
    Ok(())
}

fn pull(data_dir: &Path, input: &params::GetFeedback) -> anyhow::Result<Vec<Item>> {
    let mut conn = db::open(data_dir)?;
    feedback::pull(&mut conn, &RepoRef::parse(&input.repo)?, input.review_id)
}

/// The outcome, and the reviews of the items that changed.
fn ack(data_dir: &Path, input: &params::AckFeedback) -> anyhow::Result<(Handled, Vec<i64>)> {
    let conn = db::open(data_dir)?;
    let handled = feedback::handle(&conn, None, &input.feedback_ids, input.note.as_deref())?;
    let mut reviews = Vec::new();
    for id in &handled.handled {
        reviews.push(conn.query_row(
            "SELECT review_id FROM feedback WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?);
    }
    Ok((handled, reviews))
}

fn status(data_dir: &Path, review_id: i64) -> anyhow::Result<Option<Status>> {
    reviews::status(&db::open(data_dir)?, review_id)
}

/// Lets a running app refresh its tabs. Never starts the app: nothing here is news to read.
fn tell_app(data_dir: &Path, reviews: impl IntoIterator<Item = i64>) {
    for review_id in reviews
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
    {
        // The state is saved either way; the app also reloads when it gets focus.
        let _ = notify::send(data_dir, review_id);
    }
}

fn failure(code: &str, message: &str) -> CallToolResult {
    CallToolResult::structured_error(json!({ "error": code, "message": message }))
}

#[cfg(test)]
mod remote_tests {
    use super::*;

    fn source(json: Value) -> SourceSpec {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn locally_everything_is_allowed() {
        let server = SigniffServer::new(PathBuf::new());
        let worktree = source(json!({"kind": "worktree", "path": "/x"}));
        assert!(server.check("/some/path", Some(&worktree)).is_ok());
    }

    #[test]
    fn tools_that_take_only_ids_are_local_only() {
        assert!(SigniffServer::new(PathBuf::new()).local_only("x").is_ok());
        assert!(
            SigniffServer::new_remote(PathBuf::new())
                .local_only("x")
                .is_err()
        );
    }

    #[test]
    fn over_the_network_only_named_repos_and_prs() {
        let server = SigniffServer::new_remote(PathBuf::new());
        let pr = source(json!({"kind": "pr", "number": 7}));
        assert!(server.check("owner/name", Some(&pr)).is_ok());
        assert!(server.check("owner/name", None).is_ok());
        assert!(server.check("/home/me/repo", Some(&pr)).is_err());
        for local in [
            json!({"kind": "worktree", "path": "/x"}),
            json!({"kind": "uncommitted"}),
            json!({"kind": "branch", "branch": "main"}),
            json!({"kind": "range", "base_sha": "a", "head_sha": "b"}),
        ] {
            assert!(server.check("owner/name", Some(&source(local))).is_err());
        }
    }
}
