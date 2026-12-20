//! Speaks MCP over stdio to the real binary.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};
use signiff_core::{db, feedback, notify, paths, reviews, settings};

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Client {
    fn start(data_dir: &Path) -> Self {
        // Never launch a real app from a test.
        std::fs::write(
            data_dir.join(settings::FILE_NAME),
            r#"{"when_app_closed":"wait"}"#,
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_signiff-mcp"))
            .env(paths::DATA_DIR_ENV, data_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut client = Self {
            stdin: child.stdin.take().unwrap(),
            stdout: BufReader::new(child.stdout.take().unwrap()),
            child,
            next_id: 0,
        };
        let info = client.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "0" },
            }),
        );
        assert_eq!(info["serverInfo"]["name"], "signiff");
        assert!(
            info["instructions"]
                .as_str()
                .unwrap()
                .contains("publish_review")
        );
        client.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        client
    }

    fn send(&mut self, message: Value) {
        writeln!(self.stdin, "{message}").unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        self.send(
            json!({ "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params }),
        );
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let mut response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], self.next_id, "{response}");
        response["result"].take()
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.request(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        )
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A repository with `feature/x` changing one file.
fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "--initial-branch=main"]);
    std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-m", "first"]);
    git(dir.path(), &["switch", "-c", "feature/x"]);
    std::fs::write(dir.path().join("a.txt"), "b\n").unwrap();
    git(dir.path(), &["commit", "-am", "second"]);
    dir
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn review_arguments(repo: &Path) -> Value {
    json!({
        "repo": repo,
        "source": { "kind": "branch", "branch": "feature/x" },
        "task": { "title": "Add retry", "summary": "Webhooks were dropped." },
        "agent": { "name": "claude-code" },
    })
}

#[test]
fn a_started_server_is_what_test_connection_waits_for() {
    let dir = tempfile::tempdir().unwrap();
    let since = signiff_core::onboarding::clock().unwrap();
    assert!(!signiff_core::onboarding::mcp_seen_since(dir.path(), since));

    let _client = Client::start(dir.path());

    assert!(signiff_core::onboarding::mcp_seen_since(dir.path(), since));
}

#[test]
fn lists_the_five_tools() {
    let dir = tempfile::tempdir().unwrap();
    let mut client = Client::start(dir.path());

    let result = client.request("tools/list", json!({}));
    let mut names: Vec<&str> = result["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();

    assert_eq!(
        names,
        [
            "ack_feedback",
            "get_diff",
            "get_feedback",
            "get_review_status",
            "publish_review"
        ]
    );
}

#[test]
fn keeps_a_review_published_while_the_app_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository();
    let mut client = Client::start(dir.path());

    let result = client.call("publish_review", review_arguments(repo.path()));
    assert_ne!(result["isError"], true, "{result}");
    drop(client);

    let saved = reviews::list(&db::open(dir.path()).unwrap()).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].title, "Add retry");
    assert_eq!(saved[0].state, "unread");
    assert_eq!(result["structuredContent"]["review_id"], saved[0].id);
}

#[test]
fn notifies_a_running_app() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository();
    let server = notify::Server::bind(dir.path()).unwrap();
    let (sender, received) = mpsc::channel();
    std::thread::spawn(move || server.serve(move |id| sender.send(id).unwrap()));
    let mut client = Client::start(dir.path());

    let result = client.call("publish_review", review_arguments(repo.path()));

    let id = received.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(result["structuredContent"]["review_id"], id);
}

#[test]
fn reports_errors_the_agent_can_act_on() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository();
    let mut client = Client::start(dir.path());

    let mut arguments = review_arguments(repo.path());
    arguments["task"]["summary"] = json!(" ");
    let result = client.call("publish_review", arguments);

    assert_eq!(result["isError"], true);
    assert_eq!(result["structuredContent"]["error"], "publish_failed");
    assert!(
        result["structuredContent"]["message"]
            .as_str()
            .unwrap()
            .contains("task.summary")
    );
}

#[test]
fn publishes_annotations_for_the_hunks_of_get_diff() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository();
    let mut client = Client::start(dir.path());

    let diff = client.call(
        "get_diff",
        json!({ "repo": repo.path(), "source": { "kind": "branch", "branch": "feature/x" } }),
    );
    let file = &diff["structuredContent"]["files"][0];
    assert_eq!(file["path"], "a.txt", "{diff}");
    assert_eq!(file["status"], "modified");
    assert_eq!(file["hunks"][0]["text"], "-a\n+b\n");
    let mut arguments = review_arguments(repo.path());
    arguments["annotations"] = json!([{
        "hunk_id": file["hunks"][0]["id"],
        "kind": "significant",
        "what": "Writes b",
        "why": "The task asked for it",
    }]);
    let result = client.call("publish_review", arguments);

    assert_eq!(result["structuredContent"]["revision"], 1, "{result}");
    assert_eq!(result["structuredContent"]["coverage"]["annotated"], 1);
    assert_eq!(result["structuredContent"]["coverage"]["total"], 1);
}

#[test]
fn the_outline_has_hunk_ids_but_no_text() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository();
    let mut client = Client::start(dir.path());

    let diff = client.call(
        "get_diff",
        json!({
            "repo": repo.path(),
            "source": { "kind": "branch", "branch": "feature/x" },
            "outline": true,
        }),
    );
    let hunk = &diff["structuredContent"]["files"][0]["hunks"][0];

    assert!(hunk["id"].as_str().unwrap().starts_with("h_"), "{diff}");
    assert_eq!(
        (hunk["added"].as_u64(), hunk["removed"].as_u64()),
        (Some(1), Some(1))
    );
    assert!(hunk.get("text").is_none());
}

#[test]
fn lists_the_valid_ids_for_an_unknown_hunk() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository();
    let mut client = Client::start(dir.path());

    let mut arguments = review_arguments(repo.path());
    arguments["annotations"] =
        json!([{ "hunk_id": "h_nope", "kind": "refactor", "what": "Renamed" }]);
    let result = client.call("publish_review", arguments);

    assert_eq!(result["isError"], true, "{result}");
    assert_eq!(result["structuredContent"]["error"], "unknown_hunk_ids");
    assert_eq!(
        result["structuredContent"]["valid_hunk_ids"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// What the app does when the user sends a review back.
fn send_back(data_dir: &Path, review_id: i64, body: &str) -> i64 {
    let request = feedback::Request {
        kind: feedback::Kind::Comments,
        revision: 1,
        body: body.into(),
        comments: Vec::new(),
        channels: settings::Channels::default(),
        remember: false,
    };
    let mut conn = db::open(data_dir).unwrap();
    feedback::send(
        &mut conn,
        review_id,
        &request,
        settings::Channels::default(),
    )
    .unwrap()
    .id
}

fn feedback_states(data_dir: &Path, review_id: i64) -> Vec<String> {
    feedback::history(&db::open(data_dir).unwrap(), review_id)
        .unwrap()
        .into_iter()
        .map(|entry| entry.state)
        .collect()
}

#[test]
fn the_agent_picks_up_what_the_user_sent_back_and_acknowledges_it() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository();
    let mut client = Client::start(dir.path());
    let published = client.call("publish_review", review_arguments(repo.path()));
    let review_id = published["structuredContent"]["review_id"]
        .as_i64()
        .unwrap();
    let id = send_back(dir.path(), review_id, "Please add a test");

    let status = client.call("get_review_status", json!({ "review_id": review_id }));
    let first = client.call("get_feedback", json!({ "repo": repo.path() }));
    let second = client.call("get_feedback", json!({ "repo": repo.path() }));
    let delivered = feedback_states(dir.path(), review_id);
    let ack = client.call(
        "ack_feedback",
        json!({ "feedback_ids": [id, 999], "note": "Added a test" }),
    );

    assert_eq!(status["structuredContent"]["state"], "sent_back");
    assert_eq!(status["structuredContent"]["open_feedback"], 1);
    let item = &first["structuredContent"]["feedback"][0];
    assert_eq!(item["id"], id, "{first}");
    assert_eq!(item["review_id"], review_id);
    assert_eq!(item["kind"], "comments");
    assert_eq!(item["body"], "Please add a test");
    assert_eq!(item["context"]["head_sha"].as_str().unwrap().len(), 40);
    assert_eq!(second["structuredContent"]["feedback"], json!([]));
    assert_eq!(delivered, ["delivered"]);
    assert_eq!(ack["structuredContent"]["handled"], json!([id]));
    assert_eq!(ack["structuredContent"]["unknown"], json!([999]));
    assert_eq!(feedback_states(dir.path(), review_id), ["handled"]);
}

#[test]
fn a_new_revision_naming_the_feedback_handles_it() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository();
    let mut client = Client::start(dir.path());
    let published = client.call("publish_review", review_arguments(repo.path()));
    let review_id = published["structuredContent"]["review_id"]
        .as_i64()
        .unwrap();
    let id = send_back(dir.path(), review_id, "Please add a test");
    std::fs::write(repo.path().join("a.txt"), "c\n").unwrap();
    git(repo.path(), &["commit", "-am", "third"]);

    let mut arguments = review_arguments(repo.path());
    arguments["feedback_ids"] = json!([id]);
    let result = client.call("publish_review", arguments);
    let status = client.call("get_review_status", json!({ "review_id": review_id }));

    assert_eq!(result["structuredContent"]["revision"], 2, "{result}");
    assert_eq!(feedback_states(dir.path(), review_id), ["handled"]);
    assert_eq!(status["structuredContent"]["state"], "unread");
    assert_eq!(status["structuredContent"]["open_feedback"], 0);
}

#[test]
fn reports_an_unknown_review() {
    let dir = tempfile::tempdir().unwrap();
    let mut client = Client::start(dir.path());

    let result = client.call("get_review_status", json!({ "review_id": 42 }));

    assert_eq!(result["isError"], true, "{result}");
    assert_eq!(result["structuredContent"]["error"], "unknown_review");
}
