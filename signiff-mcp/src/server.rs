//! The five `signiff` tools. Feedback is a stub until M4.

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
use signiff_core::notify::{self, Delivery};
use signiff_core::publish::{
    self, NewAnnotation, NewGroup, NewReview, Published, ReadingStep, UnknownHunks,
};
use signiff_core::settings::{Settings, WhenAppClosed};
use signiff_core::source::SourceSpec;

use crate::launch;

/// About 15k tokens of diff per page.
const PAGE_BYTES: usize = 60_000;

const INSTRUCTIONS: &str = "\
Signiff collects finished work for the user to review later.
At the start of a task call `get_feedback` and address pending feedback first.
When a task is finished (including after a merge) call `get_diff`, annotate every hunk, \
suggest a reading order from simple to complex, and call `publish_review`.";

// Fields that the stubs do not read yet still define the schema the agent sees.
#[allow(dead_code)]
mod params {
    use super::*;

    #[derive(Deserialize, JsonSchema)]
    pub struct GetDiff {
        /// Absolute path of a local clone, or `owner/name`.
        pub repo: String,
        pub source: SourceSpec,
        /// Pagination cursor from the previous page.
        pub cursor: Option<String>,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct PublishReview {
        /// Absolute path of a local clone, or `owner/name`.
        pub repo: String,
        pub source: SourceSpec,
        pub task: Task,
        #[serde(default)]
        pub annotations: Vec<NewAnnotation>,
        /// Collapse one refactor spread over many hunks into one line.
        #[serde(default)]
        pub groups: Vec<NewGroup>,
        /// Steps from foundational changes to the most complex logic.
        #[serde(default)]
        pub reading_order: Vec<ReadingStep>,
        pub agent: Option<Agent>,
        #[serde(default)]
        pub merged_by_agent: bool,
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
        pub session_id: Option<String>,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct GetFeedback {
        pub repo: String,
        pub review_id: Option<i64>,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct AckFeedback {
        pub feedback_ids: Vec<i64>,
        pub note: Option<String>,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct GetReviewStatus {
        pub review_id: i64,
    }
}

pub struct SigniffServer {
    data_dir: PathBuf,
}

impl SigniffServer {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
    }
}

#[tool_router]
impl SigniffServer {
    #[tool(description = "Diff of a source with stable hunk IDs. Call before annotating.")]
    async fn get_diff(&self, Parameters(input): Parameters<params::GetDiff>) -> CallToolResult {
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
        let review = NewReview {
            repo: input.repo,
            source: input.source,
            title: input.task.title,
            summary: input.task.summary,
            link: input.task.link,
            agent_name: input.agent.map(|agent| agent.name),
            annotations: input.annotations,
            groups: input.groups,
            reading_order: input.reading_order,
            merged_by_agent: input.merged_by_agent,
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

    #[tool(description = "Pending feedback from the user for a repo. Call at task start.")]
    async fn get_feedback(&self, Parameters(_): Parameters<params::GetFeedback>) -> CallToolResult {
        // Nothing can create feedback yet, so an empty list is the true answer.
        CallToolResult::structured(json!({ "feedback": [] }))
    }

    #[tool(description = "Mark feedback items as handled.")]
    async fn ack_feedback(&self, Parameters(_): Parameters<params::AckFeedback>) -> CallToolResult {
        not_implemented("ack_feedback", "There is no feedback to acknowledge.")
    }

    #[tool(description = "State of a review: unread, reviewed, merged, sent back.")]
    async fn get_review_status(
        &self,
        Parameters(_): Parameters<params::GetReviewStatus>,
    ) -> CallToolResult {
        not_implemented("get_review_status", "Continue without polling.")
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

fn get_diff(data_dir: &Path, input: &params::GetDiff) -> anyhow::Result<Value> {
    let conn = db::open(data_dir)?;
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

fn failure(code: &str, message: &str) -> CallToolResult {
    CallToolResult::structured_error(json!({ "error": code, "message": message }))
}

fn not_implemented(tool: &str, instead: &str) -> CallToolResult {
    failure(
        "not_implemented",
        &format!("`{tool}` is not available in this version of Signiff. {instead}"),
    )
}
