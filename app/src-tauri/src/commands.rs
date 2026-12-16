//! What the UI can ask for. All logic is in `core`.

use std::path::PathBuf;

use anyhow::Result;
use rusqlite::Connection;
use signiff_core::actions::{self, Bar, Outcome, Request};
use signiff_core::diff::FileDiff;
use signiff_core::feedback::{self, Draft, Entry, Kind, Sent};
use signiff_core::github::{self, GitHub, Status};
use signiff_core::onboarding::{self, Agent, McpSetup, Plan, Target};
use signiff_core::pr::{self, PrOutcome, PrRequest};
use signiff_core::repos;
use signiff_core::reviews::{self, Review};
use signiff_core::settings::Settings;
use signiff_core::view::{self, RevisionView};
use signiff_core::{db, paths, publish};

/// Runs `run` on the database and turns errors into text for the UI.
fn with_db<T>(run: impl FnOnce(&mut Connection, PathBuf) -> Result<T>) -> Result<T, String> {
    let load = || {
        let dir = paths::data_dir()?;
        run(&mut db::open(&dir)?, dir)
    };
    load().map_err(|error| format!("{error:#}"))
}

// `async`: git and database work must not block the window.

#[tauri::command(async)]
pub fn list_reviews() -> Result<Vec<Review>, String> {
    with_db(|conn, _| reviews::list(conn))
}

#[tauri::command(async)]
pub fn mark_opened(review_id: i64) -> Result<(), String> {
    with_db(|conn, _| reviews::mark_opened(conn, review_id))
}

#[tauri::command(async)]
pub fn get_revision(review_id: i64, number: Option<i64>) -> Result<Option<RevisionView>, String> {
    with_db(|conn, dir| {
        let globs = Settings::load(&dir).indentation_sensitive;
        view::revision(conn, review_id, number, &globs)
    })
}

#[tauri::command(async)]
pub fn set_viewed(
    review_id: i64,
    number: i64,
    hunk_id: String,
    viewed: bool,
) -> Result<(), String> {
    with_db(|conn, _| view::set_viewed(conn, review_id, number, &hunk_id, viewed))
}

#[tauri::command(async)]
pub fn new_version(review_id: i64) -> Result<Option<String>, String> {
    with_db(|conn, dir| {
        // Offline or signed out, the last fetch still says what it says.
        let _ = pr::refresh_github(conn, &dir, review_id);
        view::new_version(conn, review_id)
    })
}

#[tauri::command(async)]
pub fn get_changes(review_id: i64, from: i64, to: Option<i64>) -> Result<Vec<FileDiff>, String> {
    with_db(|conn, dir| {
        let globs = Settings::load(&dir).indentation_sensitive;
        view::changes(conn, review_id, from, to, &globs)
    })
}

#[tauri::command(async)]
pub fn action_bar(review_id: i64) -> Result<Bar, String> {
    with_db(|conn, _| actions::bar(conn, review_id))
}

#[tauri::command(async)]
pub fn run_action(review_id: i64, request: Request) -> Result<Outcome, String> {
    with_db(|conn, dir| {
        let globs = Settings::load(&dir).indentation_sensitive;
        actions::run(conn, review_id, &request, &globs)
    })
}

/// CI, mergeability and protection of a pull request, from GitHub.
#[tauri::command(async)]
pub fn pr_status(review_id: i64) -> Result<Status, String> {
    with_db(|conn, _| pr::status(conn, &GitHub::connect()?, review_id))
}

#[tauri::command(async)]
pub fn run_pr_action(review_id: i64, request: PrRequest) -> Result<PrOutcome, String> {
    with_db(|conn, dir| {
        let globs = Settings::load(&dir).indentation_sensitive;
        pr::run_action(conn, &dir, &GitHub::connect()?, review_id, &request, &globs)
    })
}

#[tauri::command(async)]
pub fn undo_action(review_id: i64, action_id: i64, stash: bool) -> Result<Outcome, String> {
    with_db(|conn, dir| {
        let globs = Settings::load(&dir).indentation_sensitive;
        actions::undo(conn, review_id, action_id, stash, &globs)
    })
}

#[tauri::command(async)]
pub fn load_revision(review_id: i64) -> Result<(), String> {
    with_db(|conn, dir| {
        pr::refresh_github(conn, &dir, review_id)?;
        let globs = Settings::load(&dir).indentation_sensitive;
        publish::reload(conn, review_id, &globs).map(drop)
    })
}

#[tauri::command(async)]
pub fn set_comment(
    review_id: i64,
    number: i64,
    hunk_id: String,
    text: Option<String>,
) -> Result<(), String> {
    with_db(|conn, _| view::set_comment(conn, review_id, number, &hunk_id, text.as_deref()))
}

#[tauri::command(async)]
pub fn feedback_draft(review_id: i64, number: i64, kind: Kind) -> Result<Draft, String> {
    with_db(|conn, dir| {
        let settings = Settings::load(&dir);
        feedback::draft(
            conn,
            review_id,
            kind,
            number,
            &settings.indentation_sensitive,
            settings.feedback_channels,
        )
    })
}

#[tauri::command(async)]
pub fn feedback_preview(review_id: i64, request: feedback::Request) -> Result<String, String> {
    with_db(|conn, _| feedback::preview(conn, review_id, &request))
}

#[tauri::command(async)]
pub fn send_feedback(review_id: i64, request: feedback::Request) -> Result<Sent, String> {
    with_db(|conn, dir| {
        let global = Settings::load(&dir).feedback_channels;
        if !request.channels.pr_comment {
            return feedback::send(conn, review_id, &request, global);
        }
        let host = GitHub::connect()?;
        let post = |text: &str, request_changes: bool| {
            let conn = db::open(&dir)?;
            pr::post_feedback(&conn, &host, review_id, text, request_changes)
        };
        feedback::send_with(conn, review_id, &request, global, Some(&post))
    })
}

#[tauri::command(async)]
pub fn feedback_history(review_id: i64) -> Result<Vec<Entry>, String> {
    with_db(|conn, _| feedback::history(conn, review_id))
}

// Settings and the first-run wizard.

#[tauri::command(async)]
pub fn get_settings() -> Result<Settings, String> {
    with_db(|_, dir| Ok(Settings::load(&dir)))
}

#[tauri::command(async)]
pub fn save_settings(settings: Settings) -> Result<(), String> {
    with_db(|_, dir| settings.save(&dir))
}

#[derive(serde::Serialize)]
pub struct AgentInfo {
    agent: Agent,
    mcp: McpSetup,
    /// The global instruction file, if the agent has one.
    global_file: Option<PathBuf>,
}

#[derive(serde::Serialize)]
pub struct Onboarding {
    agents: Vec<AgentInfo>,
    snippet: String,
    github: bool,
}

#[tauri::command(async)]
pub fn onboarding() -> Result<Onboarding, String> {
    with_db(|_, _| {
        let binary = onboarding::mcp_binary()?;
        let home = dirs_home()?;
        Ok(Onboarding {
            agents: onboarding::AGENTS
                .into_iter()
                .map(|agent| AgentInfo {
                    agent,
                    mcp: agent.mcp_setup(&binary),
                    global_file: onboarding::instruction_path(agent, &Target::Global, &home).ok(),
                })
                .collect(),
            snippet: onboarding::default_snippet(),
            github: github::token().is_ok(),
        })
    })
}

fn dirs_home() -> Result<PathBuf> {
    std::env::home_dir().ok_or_else(|| anyhow::anyhow!("no home directory"))
}

/// The file diff of writing (or, without `snippet`, removing) the block. Writes nothing.
#[tauri::command(async)]
pub fn plan_snippet(agent: Agent, target: Target, snippet: Option<String>) -> Result<Plan, String> {
    with_db(|_, _| {
        let path = onboarding::instruction_path(agent, &target, &dirs_home()?)?;
        onboarding::plan(agent, &path, snippet.as_deref())
    })
}

/// Writes a plan the user has confirmed.
#[tauri::command(async)]
pub fn apply_snippet(path: PathBuf, before: String, after: String) -> Result<(), String> {
    with_db(|_, _| onboarding::apply(&path, &before, &after))
}

/// A clock for `mcp_seen`: "Test connection" asks whether `signiff-mcp` started since then.
#[tauri::command(async)]
pub fn mcp_clock() -> Result<u64, String> {
    with_db(|_, _| onboarding::clock())
}

#[tauri::command(async)]
pub fn mcp_seen(since: u64) -> Result<bool, String> {
    with_db(|_, dir| Ok(onboarding::mcp_seen_since(&dir, since)))
}

#[tauri::command(async)]
pub fn store_github_token(token: String) -> Result<(), String> {
    with_db(|_, _| github::store_token(&token))
}

#[tauri::command(async)]
pub fn register_clone(name: String, path: String) -> Result<(), String> {
    with_db(|conn, _| repos::register_clone(conn, &name, std::path::Path::new(&path)))
}

#[tauri::command(async)]
pub fn search_reviews(query: String) -> Result<Vec<i64>, String> {
    with_db(|conn, _| reviews::search(conn, &query))
}
