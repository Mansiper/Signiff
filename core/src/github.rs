//! GitHub: what the app asks of a host (`HostProvider`), the rule for when merging is allowed,
//! and the implementation over `octocrab`. The token is never stored in the database or logged.

use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use octocrab::Octocrab;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::rewrite::MergeMethod;

const KEYRING_SERVICE: &str = "signiff";
const KEYRING_USER: &str = "github-token";

/// The GitHub token: the OS keychain first, else `gh auth token`.
pub fn token() -> Result<String> {
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        && let Ok(token) = entry.get_password()
        && !token.trim().is_empty()
    {
        return Ok(token.trim().to_owned());
    }
    let output = Command::new("gh")
        .args(["auth", "token"])
        .output()
        .context(
            "no GitHub token: sign in with `gh auth login`, or store a token in the keychain",
        )?;
    let token = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || token.is_empty() {
        bail!("no GitHub token: sign in with `gh auth login`, or store a token in the keychain");
    }
    Ok(token)
}

/// Keeps a token in the OS keychain.
pub fn store_token(token: &str) -> Result<()> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)?
        .set_password(token.trim())
        .context("the keychain refused the token")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    Open,
    Closed,
    Merged,
}

/// A pull request as the host reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    pub state: PrState,
    pub draft: bool,
    pub url: String,
    pub base_ref: String,
    pub base_sha: String,
    pub head_sha: String,
    pub merge_commit_sha: Option<String>,
    /// GitHub's `mergeable_state`: `clean`, `dirty`, `behind`, `blocked`, `unstable`,
    /// `draft`, `has_hooks` or `unknown`.
    pub mergeable_state: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Passing,
    Failing,
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
}

/// What branch protection asks of the base branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protection {
    pub protected: bool,
    /// Checks that must pass before merging.
    pub required_checks: Vec<String>,
}

/// Everything the host reports about merging a PR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub pr: Pr,
    pub ci: Ci,
    pub checks: Vec<Check>,
    pub protection: Protection,
    pub merge: Gate,
}

/// CI at a glance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ci {
    None,
    Pending,
    Failing,
    Passing,
}

/// Whether Merge is enabled, and if not, why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gate {
    pub allowed: bool,
    pub reason: Option<String>,
}

impl Gate {
    fn blocked(reason: impl Into<String>) -> Self {
        Self {
            allowed: false,
            reason: Some(reason.into()),
        }
    }
}

/// What is asked of a git host. GitHub is the only implementation; the app never talks to a
/// host any other way, so that another one can be added without touching the UI.
pub trait HostProvider {
    fn pr(&self, repo: &str, number: u64) -> Result<Pr>;
    /// The checks of a commit (check runs and commit statuses).
    fn checks(&self, repo: &str, sha: &str) -> Result<Vec<Check>>;
    fn protection(&self, repo: &str, branch: &str) -> Result<Protection>;
    /// `head_sha` is the head that was reviewed: the host refuses if the PR has moved.
    fn merge(&self, repo: &str, number: u64, method: MergeMethod, head_sha: &str) -> Result<()>;
    fn update_branch(&self, repo: &str, number: u64, head_sha: &str) -> Result<()>;
    fn close(&self, repo: &str, number: u64) -> Result<()>;
    /// Opens a PR that reverts a merged one; returns its URL.
    fn create_revert_pr(&self, repo: &str, number: u64) -> Result<String>;
    fn comment(&self, repo: &str, number: u64, body: &str) -> Result<()>;
    /// A review that asks for changes, on `head_sha`.
    fn request_changes(&self, repo: &str, number: u64, body: &str, head_sha: &str) -> Result<()>;
}

/// The state of CI from the checks that exist.
pub fn ci(checks: &[Check]) -> Ci {
    if checks.is_empty() {
        Ci::None
    } else if checks.iter().any(|c| c.state == CheckState::Failing) {
        Ci::Failing
    } else if checks.iter().any(|c| c.state == CheckState::Pending) {
        Ci::Pending
    } else {
        Ci::Passing
    }
}

/// Whether the PR can be merged now. Failing optional checks do not block, like on GitHub.
pub fn merge_gate(pr: &Pr, checks: &[Check], protection: &Protection) -> Gate {
    match pr.state {
        PrState::Merged => return Gate::blocked("The pull request is already merged."),
        PrState::Closed => return Gate::blocked("The pull request is closed."),
        PrState::Open => {}
    }
    if pr.draft {
        return Gate::blocked("The pull request is a draft.");
    }
    if pr.mergeable_state == "dirty" {
        return Gate::blocked(format!("The branch has conflicts with {}.", pr.base_ref));
    }
    let mut problems = Vec::new();
    for name in &protection.required_checks {
        match checks.iter().find(|c| &c.name == name).map(|c| c.state) {
            Some(CheckState::Passing) => {}
            Some(CheckState::Failing) => problems.push(format!("{name} is failing")),
            Some(CheckState::Pending) => problems.push(format!("{name} is still running")),
            None => problems.push(format!("{name} has not run")),
        }
    }
    if !problems.is_empty() {
        return Gate::blocked(format!(
            "Required checks must pass first: {}.",
            problems.join(", ")
        ));
    }
    match pr.mergeable_state.as_str() {
        "behind" => Gate::blocked(format!(
            "The branch is behind {}: update it first.",
            pr.base_ref
        )),
        "blocked" => Gate::blocked(format!(
            "Branch protection on {} blocks the merge (for example a required review).",
            pr.base_ref
        )),
        "unknown" => Gate::blocked("GitHub is still working out whether this can be merged."),
        _ => Gate {
            allowed: true,
            reason: None,
        },
    }
}

/// All a tab's header needs, in one go.
pub fn status(host: &dyn HostProvider, repo: &str, number: u64) -> Result<Status> {
    let pr = host.pr(repo, number)?;
    let checks = host.checks(repo, &pr.head_sha)?;
    // Without the right to read protection, the checks and `mergeable_state` still tell most.
    let protection = host.protection(repo, &pr.base_ref).unwrap_or_default();
    Ok(Status {
        ci: ci(&checks),
        merge: merge_gate(&pr, &checks, &protection),
        pr,
        checks,
        protection,
    })
}

/// GitHub over `octocrab`. The runtime is private: callers are plain synchronous code.
pub struct GitHub {
    octo: Octocrab,
    runtime: tokio::runtime::Runtime,
}

impl GitHub {
    pub fn connect() -> Result<Self> {
        Self::with_token(token()?)
    }

    pub fn with_token(token: String) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let octo = {
            let _guard = runtime.enter();
            Octocrab::builder().personal_token(token).build()?
        };
        Ok(Self { octo, runtime })
    }

    fn block<T>(&self, future: impl Future<Output = octocrab::Result<T>>) -> Result<T> {
        let call = async { tokio::time::timeout(Duration::from_secs(30), future).await };
        match self.runtime.block_on(call) {
            Ok(result) => result.map_err(explain),
            Err(_) => bail!("GitHub did not answer in time"),
        }
    }

    fn get(&self, route: String) -> Result<Value> {
        self.block(self.octo.get(route, None::<&()>))
    }

    fn send(&self, method: &str, route: String, body: Value) -> Result<Value> {
        self.block(async {
            match method {
                "PUT" => self.octo.put(route, Some(&body)).await,
                "PATCH" => self.octo.patch(route, Some(&body)).await,
                _ => self.octo.post(route, Some(&body)).await,
            }
        })
    }
}

/// GitHub's own message, e.g. "Pull Request is not mergeable", instead of the error type.
fn explain(error: octocrab::Error) -> anyhow::Error {
    match error {
        octocrab::Error::GitHub { source, .. } => {
            anyhow::anyhow!("GitHub: {}", source.message)
        }
        other => anyhow::Error::new(other),
    }
}

fn text(value: &Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn check_state(status: &str, conclusion: Option<&str>) -> CheckState {
    if status != "completed" {
        return CheckState::Pending;
    }
    match conclusion {
        Some("success" | "neutral" | "skipped") => CheckState::Passing,
        _ => CheckState::Failing,
    }
}

impl HostProvider for GitHub {
    fn pr(&self, repo: &str, number: u64) -> Result<Pr> {
        let pr = self.get(format!("/repos/{repo}/pulls/{number}"))?;
        let state = if pr["merged"].as_bool() == Some(true) {
            PrState::Merged
        } else if text(&pr, "/state") == "closed" {
            PrState::Closed
        } else {
            PrState::Open
        };
        Ok(Pr {
            number,
            title: text(&pr, "/title"),
            state,
            draft: pr["draft"].as_bool() == Some(true),
            url: text(&pr, "/html_url"),
            base_ref: text(&pr, "/base/ref"),
            base_sha: text(&pr, "/base/sha"),
            head_sha: text(&pr, "/head/sha"),
            merge_commit_sha: pr["merge_commit_sha"].as_str().map(str::to_owned),
            mergeable_state: pr["mergeable_state"]
                .as_str()
                .unwrap_or("unknown")
                .to_owned(),
        })
    }

    fn checks(&self, repo: &str, sha: &str) -> Result<Vec<Check>> {
        let mut checks: Vec<Check> = Vec::new();
        let runs = self.get(format!(
            "/repos/{repo}/commits/{sha}/check-runs?per_page=100"
        ))?;
        for run in runs["check_runs"].as_array().into_iter().flatten() {
            checks.push(Check {
                name: text(run, "/name"),
                state: check_state(&text(run, "/status"), run["conclusion"].as_str()),
            });
        }
        let statuses = self.get(format!("/repos/{repo}/commits/{sha}/status?per_page=100"))?;
        for status in statuses["statuses"].as_array().into_iter().flatten() {
            let state = match text(status, "/state").as_str() {
                "success" => CheckState::Passing,
                "pending" => CheckState::Pending,
                _ => CheckState::Failing,
            };
            checks.push(Check {
                name: text(status, "/context"),
                state,
            });
        }
        Ok(checks)
    }

    fn protection(&self, repo: &str, branch: &str) -> Result<Protection> {
        let branch = self.get(format!("/repos/{repo}/branches/{branch}"))?;
        let checks = &branch["protection"]["required_status_checks"];
        let mut required: Vec<String> = checks["contexts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_str().map(str::to_owned))
            .collect();
        for check in checks["checks"].as_array().into_iter().flatten() {
            let name = text(check, "/context");
            if !name.is_empty() && !required.contains(&name) {
                required.push(name);
            }
        }
        Ok(Protection {
            protected: branch["protected"].as_bool() == Some(true),
            required_checks: required,
        })
    }

    fn merge(&self, repo: &str, number: u64, method: MergeMethod, head_sha: &str) -> Result<()> {
        let method = match method {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
        };
        self.send(
            "PUT",
            format!("/repos/{repo}/pulls/{number}/merge"),
            json!({ "merge_method": method, "sha": head_sha }),
        )
        .map(drop)
    }

    fn update_branch(&self, repo: &str, number: u64, head_sha: &str) -> Result<()> {
        self.send(
            "PUT",
            format!("/repos/{repo}/pulls/{number}/update-branch"),
            json!({ "expected_head_sha": head_sha, "update_method": "rebase" }),
        )
        .map(drop)
    }

    fn close(&self, repo: &str, number: u64) -> Result<()> {
        self.send(
            "PATCH",
            format!("/repos/{repo}/pulls/{number}"),
            json!({ "state": "closed" }),
        )
        .map(drop)
    }

    fn create_revert_pr(&self, repo: &str, number: u64) -> Result<String> {
        let pr = self.get(format!("/repos/{repo}/pulls/{number}"))?;
        let query = "mutation($id: ID!) { revertPullRequest(input: { pullRequestId: $id }) \
                     { revertPullRequest { url } } }";
        let answer: Value = self.block(self.octo.graphql(&json!({
            "query": query,
            "variables": { "id": text(&pr, "/node_id") },
        })))?;
        if let Some(errors) = answer["errors"].as_array() {
            let message = errors
                .iter()
                .filter_map(|e| e["message"].as_str())
                .collect::<Vec<_>>()
                .join("; ");
            bail!("GitHub: {message}");
        }
        answer
            .pointer("/data/revertPullRequest/revertPullRequest/url")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .context("GitHub did not return the revert pull request")
    }

    fn comment(&self, repo: &str, number: u64, body: &str) -> Result<()> {
        self.send(
            "POST",
            format!("/repos/{repo}/issues/{number}/comments"),
            json!({ "body": body }),
        )
        .map(drop)
    }

    fn request_changes(&self, repo: &str, number: u64, body: &str, head_sha: &str) -> Result<()> {
        self.send(
            "POST",
            format!("/repos/{repo}/pulls/{number}/reviews"),
            json!({ "body": body, "event": "REQUEST_CHANGES", "commit_id": head_sha }),
        )
        .map(drop)
    }
}

#[cfg(test)]
pub mod fake {
    //! A host that answers from memory and remembers what it was asked to do.

    use std::cell::RefCell;

    use super::*;

    pub struct Fake {
        pub pr: RefCell<Pr>,
        pub checks: Vec<Check>,
        pub protection: Protection,
        pub calls: RefCell<Vec<String>>,
        pub fail: RefCell<Option<String>>,
    }

    impl Fake {
        pub fn new(pr: Pr) -> Self {
            Self {
                pr: RefCell::new(pr),
                checks: Vec::new(),
                protection: Protection::default(),
                calls: RefCell::default(),
                fail: RefCell::default(),
            }
        }

        fn call(&self, what: String) -> Result<()> {
            if let Some(error) = self.fail.borrow().clone() {
                bail!(error);
            }
            self.calls.borrow_mut().push(what);
            Ok(())
        }

        pub fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    pub fn open_pr(base_sha: &str, head_sha: &str) -> Pr {
        Pr {
            number: 7,
            title: "Add things".into(),
            state: PrState::Open,
            draft: false,
            url: "https://github.com/owner/name/pull/7".into(),
            base_ref: "main".into(),
            base_sha: base_sha.into(),
            head_sha: head_sha.into(),
            merge_commit_sha: None,
            mergeable_state: "clean".into(),
        }
    }

    impl HostProvider for Fake {
        fn pr(&self, _: &str, _: u64) -> Result<Pr> {
            Ok(self.pr.borrow().clone())
        }

        fn checks(&self, _: &str, _: &str) -> Result<Vec<Check>> {
            Ok(self.checks.clone())
        }

        fn protection(&self, _: &str, _: &str) -> Result<Protection> {
            Ok(self.protection.clone())
        }

        fn merge(&self, _: &str, n: u64, method: MergeMethod, sha: &str) -> Result<()> {
            self.call(format!("merge {n} {method:?} {sha}"))
        }

        fn update_branch(&self, _: &str, n: u64, sha: &str) -> Result<()> {
            self.call(format!("update_branch {n} {sha}"))
        }

        fn close(&self, _: &str, n: u64) -> Result<()> {
            self.call(format!("close {n}"))
        }

        fn create_revert_pr(&self, _: &str, n: u64) -> Result<String> {
            self.call(format!("revert_pr {n}"))?;
            Ok("https://github.com/owner/name/pull/8".into())
        }

        fn comment(&self, _: &str, n: u64, body: &str) -> Result<()> {
            self.call(format!("comment {n} {body}"))
        }

        fn request_changes(&self, _: &str, n: u64, body: &str, sha: &str) -> Result<()> {
            self.call(format!("request_changes {n} {sha} {body}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::open_pr;
    use super::*;

    fn check(name: &str, state: CheckState) -> Check {
        Check {
            name: name.into(),
            state,
        }
    }

    fn protected(required: &[&str]) -> Protection {
        Protection {
            protected: true,
            required_checks: required.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn a_clean_open_pr_can_be_merged() {
        let gate = merge_gate(&open_pr("a", "b"), &[], &Protection::default());
        assert_eq!(
            gate,
            Gate {
                allowed: true,
                reason: None
            }
        );
    }

    #[test]
    fn a_failing_optional_check_does_not_block() {
        let checks = [check("lint", CheckState::Failing)];
        assert!(merge_gate(&open_pr("a", "b"), &checks, &Protection::default()).allowed);
    }

    #[test]
    fn required_checks_block_while_failing_running_or_missing() {
        let checks = [
            check("build", CheckState::Failing),
            check("test", CheckState::Pending),
            check("lint", CheckState::Passing),
        ];
        let gate = merge_gate(
            &open_pr("a", "b"),
            &checks,
            &protected(&["build", "test", "lint", "deploy"]),
        );
        assert!(!gate.allowed);
        let reason = gate.reason.unwrap();
        assert!(reason.contains("build is failing"), "{reason}");
        assert!(reason.contains("test is still running"), "{reason}");
        assert!(reason.contains("deploy has not run"), "{reason}");
        assert!(!reason.contains("lint"), "{reason}");
    }

    #[test]
    fn branch_protection_that_github_reports_as_blocked_says_so() {
        let mut pr = open_pr("a", "b");
        pr.mergeable_state = "blocked".into();
        let gate = merge_gate(&pr, &[], &protected(&[]));
        assert!(!gate.allowed);
        assert!(gate.reason.unwrap().contains("Branch protection on main"));
    }

    #[test]
    fn drafts_conflicts_and_stale_branches_are_explained() {
        let mut pr = open_pr("a", "b");
        pr.draft = true;
        assert!(
            merge_gate(&pr, &[], &Protection::default())
                .reason
                .unwrap()
                .contains("draft")
        );
        pr.draft = false;
        pr.mergeable_state = "dirty".into();
        assert!(
            merge_gate(&pr, &[], &Protection::default())
                .reason
                .unwrap()
                .contains("conflicts")
        );
        pr.mergeable_state = "behind".into();
        assert!(
            merge_gate(&pr, &[], &Protection::default())
                .reason
                .unwrap()
                .contains("update it")
        );
        pr.mergeable_state = "unknown".into();
        assert!(!merge_gate(&pr, &[], &Protection::default()).allowed);
    }

    #[test]
    fn a_pr_that_is_not_open_cannot_be_merged() {
        let mut pr = open_pr("a", "b");
        pr.state = PrState::Merged;
        assert!(
            merge_gate(&pr, &[], &Protection::default())
                .reason
                .unwrap()
                .contains("merged")
        );
        pr.state = PrState::Closed;
        assert!(
            merge_gate(&pr, &[], &Protection::default())
                .reason
                .unwrap()
                .contains("closed")
        );
    }

    #[test]
    fn ci_is_the_worst_check() {
        assert_eq!(ci(&[]), Ci::None);
        let passing = check("a", CheckState::Passing);
        assert_eq!(ci(std::slice::from_ref(&passing)), Ci::Passing);
        let pending = check("b", CheckState::Pending);
        assert_eq!(ci(&[passing.clone(), pending.clone()]), Ci::Pending);
        let failing = check("c", CheckState::Failing);
        assert_eq!(ci(&[passing, pending, failing]), Ci::Failing);
    }

    #[test]
    fn check_runs_map_to_states() {
        assert_eq!(check_state("queued", None), CheckState::Pending);
        assert_eq!(
            check_state("completed", Some("success")),
            CheckState::Passing
        );
        assert_eq!(
            check_state("completed", Some("skipped")),
            CheckState::Passing
        );
        assert_eq!(
            check_state("completed", Some("failure")),
            CheckState::Failing
        );
        assert_eq!(check_state("completed", None), CheckState::Failing);
    }
}
