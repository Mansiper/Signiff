//! Speaks MCP over stdio to the real binary.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};
use signiff_core::{db, notify, paths, reviews, settings};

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
