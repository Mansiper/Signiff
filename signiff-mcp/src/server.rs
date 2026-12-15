//! The five `signiff` tools. Diffs, annotations and feedback are stubs until M2 and M4.

use std::path::{Path, PathBuf};

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use signiff_core::db;
use signiff_core::notify::{self, Delivery};
use signiff_core::reviews::{self, NewReview};
use signiff_core::settings::{Settings, WhenAppClosed};
use signiff_core::source::DiffSource;

use crate::launch;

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
        pub source: DiffSource,
        /// Pagination cursor from the previous page.
        pub cursor: Option<String>,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct PublishReview {
        /// Absolute path of a local clone, or `owner/name`.
        pub repo: String,
        pub source: DiffSource,
        pub task: Task,
        #[serde(default)]
        pub annotations: Vec<Annotation>,
        /// Collapse one refactor spread over many hunks into one line.
        #[serde(default)]
        pub groups: Vec<Group>,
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
    pub struct Annotation {
        pub hunk_id: String,
        pub kind: AnnotationKind,
        pub what: String,
        /// Required for `significant`; must not repeat `what`.
        pub why: Option<String>,
    }

    #[derive(Deserialize, JsonSchema)]
    #[serde(rename_all = "snake_case")]
    pub enum AnnotationKind {
        Significant,
        Refactor,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct Group {
        pub title: String,
        pub hunk_ids: Vec<String>,
    }

    #[derive(Deserialize, JsonSchema)]
    pub struct ReadingStep {
        pub title: String,
        pub note: Option<String>,
        #[serde(default)]
        pub files: Vec<String>,
        #[serde(default)]
        pub hunk_ids: Vec<String>,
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
    async fn get_diff(&self, Parameters(_): Parameters<params::GetDiff>) -> CallToolResult {
        not_implemented("get_diff", "Call `publish_review` without annotations.")
    }

    #[tool(description = "Publish a finished task for the user to review.")]
    async fn publish_review(
        &self,
        Parameters(input): Parameters<params::PublishReview>,
    ) -> CallToolResult {
        let has_annotations = !input.annotations.is_empty()
            || !input.groups.is_empty()
            || !input.reading_order.is_empty();
        let review = NewReview {
            repo: input.repo,
            source: input.source,
            title: input.task.title,
            summary: input.task.summary,
            link: input.task.link,
            agent_name: input.agent.map(|agent| agent.name),
        };
        let review_id = match save(&self.data_dir, &review) {
            Ok(id) => id,
            Err(error) => return failure("publish_failed", &format!("{error:#}")),
        };

        let mut warnings =
            vec!["This version does not compute diffs yet: only the task was saved.".to_owned()];
        if has_annotations {
            warnings.push("Annotations, groups and reading order were not stored.".to_owned());
        }
        // The review is saved; failing to reach the app is only a warning.
        if let Err(error) = announce(&self.data_dir, review_id) {
            warnings.push(format!(
                "The review is saved, but the app was not notified: {error:#}"
            ));
        }
        CallToolResult::structured(json!({
            "review_id": review_id,
            "revision": 0,
            "coverage": { "annotated": 0, "total": 0, "unexplained_hunk_ids": [] },
            "warnings": warnings,
        }))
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

fn save(data_dir: &Path, review: &NewReview) -> anyhow::Result<i64> {
    let mut conn = db::open(data_dir)?;
    reviews::publish(&mut conn, review)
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
