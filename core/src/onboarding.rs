//! First-run wizard: per-agent MCP setup, the instruction snippet and where it is written.
//!
//! Nothing here writes a file unless asked to: `plan` only computes the result, `apply` writes
//! it, and only if the file is still what the user saw.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::paths;

pub const START: &str = "<!-- signiff:start -->";
pub const END: &str = "<!-- signiff:end -->";

/// Touched by `signiff-mcp` whenever an agent starts it: what "Test connection" waits for.
const SEEN_FILE: &str = "mcp-seen";

const MESSAGES: &str = include_str!("../../app/messages/en.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Agent {
    ClaudeCode,
    Codex,
    Cursor,
    Other,
}

pub const AGENTS: [Agent; 4] = [Agent::ClaudeCode, Agent::Codex, Agent::Cursor, Agent::Other];

/// Where an instruction block goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum Target {
    /// The agent's own file in the home directory.
    Global,
    /// The agent's file in a repo.
    Project { path: PathBuf },
}

/// How to connect one agent to `signiff-mcp`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpSetup {
    /// A command to run in a terminal, where the agent has one.
    pub command: Option<String>,
    /// A config file entry, where the agent is configured by file.
    pub config: Option<String>,
    /// Which file `config` belongs in.
    pub config_file: Option<String>,
}

impl Agent {
    /// The file the snippet goes in, relative to the repo or the home directory.
    /// `None` when the agent has no global instruction file.
    fn instruction_file(self, target: &Target) -> Option<&'static str> {
        match (self, target) {
            (Self::ClaudeCode, Target::Global) => Some(".claude/CLAUDE.md"),
            (Self::ClaudeCode, _) => Some("CLAUDE.md"),
            (Self::Codex, Target::Global) => Some(".codex/AGENTS.md"),
            (Self::Cursor, Target::Global) => None,
            (Self::Cursor, _) => Some(".cursor/rules/signiff.mdc"),
            (Self::Codex | Self::Other, _) => Some("AGENTS.md"),
        }
    }

    pub fn mcp_setup(self, binary: &Path) -> McpSetup {
        let binary = binary.to_string_lossy();
        let json = |file: &str| McpSetup {
            command: None,
            config: Some(mcp_json(&binary)),
            config_file: Some(file.to_owned()),
        };
        match self {
            Self::ClaudeCode => McpSetup {
                command: Some(format!("claude mcp add signiff -- {}", quote(&binary))),
                config: None,
                config_file: None,
            },
            Self::Codex => McpSetup {
                command: Some(format!("codex mcp add signiff -- {}", quote(&binary))),
                config: Some(format!(
                    "[mcp_servers.signiff]\ncommand = {}\n",
                    serde_json::Value::from(binary.as_ref())
                )),
                config_file: Some("~/.codex/config.toml".to_owned()),
            },
            Self::Cursor => json("~/.cursor/mcp.json"),
            Self::Other => json("mcp.json"),
        }
    }
}

fn mcp_json(binary: &str) -> String {
    let config = serde_json::json!({ "mcpServers": { "signiff": { "command": binary } } });
    serde_json::to_string_pretty(&config).expect("a JSON value always serializes")
}

fn quote(path: &str) -> String {
    if path.contains(' ') {
        format!("\"{path}\"")
    } else {
        path.to_owned()
    }
}

/// Set by the AppImage runtime in the app it starts. The package is a read-only mount that
/// exists only while the app runs, so nothing inside it can be handed to an agent.
const APPIMAGE_ENV: &str = "APPIMAGE";

/// Where an AppImage keeps its copy of `signiff-mcp`, and the path of the AppImage itself.
const APPIMAGE_DIR: &str = "appimage";
const APPIMAGE_PATH_FILE: &str = "appimage-path";

fn mcp_file_name() -> String {
    format!("signiff-mcp{}", std::env::consts::EXE_SUFFIX)
}

/// `signiff-mcp` is installed next to the app (Tauri sidecar). Inside an AppImage it is the copy
/// that [`remember_appimage`] made in the data directory.
pub fn mcp_binary() -> Result<PathBuf> {
    if std::env::var_os(APPIMAGE_ENV).is_some_and(|v| !v.is_empty()) {
        return Ok(paths::data_dir()?.join(APPIMAGE_DIR).join(mcp_file_name()));
    }
    let exe = std::env::current_exe()?;
    Ok(exe.with_file_name(mcp_file_name()))
}

/// Inside an AppImage: copies the bundled `signiff-mcp` out of the mount and notes where the
/// AppImage lives, so an agent can run the copy and the copy can start the app. Elsewhere it
/// does nothing.
pub fn remember_appimage(data_dir: &Path) -> Result<()> {
    let Some(image) = std::env::var_os(APPIMAGE_ENV).filter(|v| !v.is_empty()) else {
        return Ok(());
    };
    let bundled = std::env::current_exe()?.with_file_name(mcp_file_name());
    install_appimage_files(data_dir, Path::new(&image), &bundled)
}

fn install_appimage_files(data_dir: &Path, image: &Path, bundled: &Path) -> Result<()> {
    let dir = data_dir.join(APPIMAGE_DIR);
    std::fs::create_dir_all(&dir)?;
    // Copy to a new name first: a running `signiff-mcp` cannot be overwritten in place.
    let target = dir.join(mcp_file_name());
    let temporary = dir.join(format!("{}.new", mcp_file_name()));
    std::fs::copy(bundled, &temporary)
        .with_context(|| format!("cannot copy {}", bundled.display()))?;
    std::fs::rename(&temporary, &target)?;
    std::fs::write(
        data_dir.join(APPIMAGE_PATH_FILE),
        image.to_string_lossy().as_bytes(),
    )?;
    Ok(())
}

/// The app to start for `signiff-mcp`: the one next to it, else the AppImage that installed it.
pub fn app_to_launch(data_dir: &Path, mcp_exe: &Path) -> Option<PathBuf> {
    let sibling = mcp_exe.with_file_name(format!("signiff{}", std::env::consts::EXE_SUFFIX));
    if sibling.is_file() {
        return Some(sibling);
    }
    let image = std::fs::read_to_string(data_dir.join(APPIMAGE_PATH_FILE)).ok()?;
    let image = PathBuf::from(image.trim());
    image.is_file().then_some(image)
}

/// The instruction snippet, from the same catalog as the UI.
pub fn default_snippet() -> String {
    let messages: serde_json::Value =
        serde_json::from_str(MESSAGES).expect("the catalog is valid JSON");
    messages["snippet"]
        .as_str()
        .expect("the catalog has a snippet")
        .to_owned()
}

/// The file `agent` reads its instructions from, for `target`.
pub fn instruction_path(agent: Agent, target: &Target, home: &Path) -> Result<PathBuf> {
    let file = agent
        .instruction_file(target)
        .with_context(|| "this agent has no global instruction file; choose a project")?;
    Ok(match target {
        Target::Global => home.join(file),
        Target::Project { path } => path.join(file),
    })
}

fn wrap(snippet: &str) -> String {
    format!("{START}\n{}\n{END}\n", snippet.trim_end())
}

/// `text` with the block set to `snippet`: replaced if there already is one, else appended.
pub fn with_block(text: &str, snippet: &str) -> Result<String> {
    let block = wrap(snippet);
    Ok(match find_block(text)? {
        Some((start, end)) => format!("{}{block}{}", &text[..start], &text[end..]),
        None if text.trim().is_empty() => block,
        None => {
            let gap = if text.ends_with("\n\n") {
                ""
            } else if text.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            format!("{text}{gap}{block}")
        }
    })
}

/// `text` without the block, and without the blank line that separated it.
pub fn without_block(text: &str) -> Result<String> {
    let Some((start, end)) = find_block(text)? else {
        return Ok(text.to_owned());
    };
    let before = text[..start].trim_end_matches('\n');
    let after = text[end..].trim_start_matches('\n');
    Ok(match (before.is_empty(), after.is_empty()) {
        (true, true) => String::new(),
        (true, false) => after.to_owned(),
        (false, true) => format!("{before}\n"),
        (false, false) => format!("{before}\n\n{after}"),
    })
}

/// Byte range of the block, from its start marker to the line after its end marker.
fn find_block(text: &str) -> Result<Option<(usize, usize)>> {
    let Some(start) = text.find(START) else {
        return Ok(None);
    };
    let Some(end) = text[start..].find(END) else {
        bail!("the file has a {START} without its {END}; fix it by hand first");
    };
    let mut end = start + end + END.len();
    if text[end..].starts_with("\r\n") {
        end += 2;
    } else if text[end..].starts_with('\n') {
        end += 1;
    }
    Ok(Some((start, end)))
}

/// A line of the file diff the user confirms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffLine {
    /// `context`, `removed` or `added`.
    pub kind: &'static str,
    pub text: String,
}

/// What writing the snippet would do to one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub path: PathBuf,
    pub exists: bool,
    pub before: String,
    pub after: String,
    pub diff: Vec<DiffLine>,
}

/// `Some(snippet)` adds or updates the block; `None` removes it.
pub fn plan(agent: Agent, path: &Path, snippet: Option<&str>) -> Result<Plan> {
    let exists = path.is_file();
    let before = if exists {
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?
    } else {
        String::new()
    };
    let mut after = match snippet {
        Some(snippet) => with_block(&before, snippet)?,
        None => without_block(&before)?,
    };
    // Cursor reads a rule only with this header; a file we create needs it.
    if agent == Agent::Cursor && !exists && snippet.is_some() {
        after = format!("---\nalwaysApply: true\n---\n\n{after}");
    }
    let diff = line_diff(&before, &after);
    Ok(Plan {
        path: path.to_owned(),
        exists,
        before,
        after,
        diff,
    })
}

/// Writes what `plan` showed; refuses if the file changed since.
pub fn apply(path: &Path, expected_before: &str, after: &str) -> Result<()> {
    let current = if path.is_file() {
        std::fs::read_to_string(path)?
    } else {
        String::new()
    };
    if current != expected_before {
        bail!("{} changed since the diff was shown", path.display());
    }
    if after.is_empty() && path.is_file() {
        // Removing the block of a file that held nothing else.
        std::fs::remove_file(path)?;
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, after).with_context(|| format!("cannot write {}", path.display()))
}

/// Our edits only add, replace or remove one block, so the common head and tail are context.
fn line_diff(before: &str, after: &str) -> Vec<DiffLine> {
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let line = |kind, text: &&str| DiffLine {
        kind,
        text: (*text).to_owned(),
    };
    let mut lines: Vec<DiffLine> = old[..head].iter().map(|t| line("context", t)).collect();
    lines.extend(
        old[head..old.len() - tail]
            .iter()
            .map(|t| line("removed", t)),
    );
    lines.extend(new[head..new.len() - tail].iter().map(|t| line("added", t)));
    lines.extend(old[old.len() - tail..].iter().map(|t| line("context", t)));
    lines
}

fn now_millis() -> Result<u128> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())
}

/// `signiff-mcp` calls this when it starts.
pub fn mark_mcp_seen(data_dir: &Path) -> Result<()> {
    Ok(std::fs::write(
        data_dir.join(SEEN_FILE),
        now_millis()?.to_string(),
    )?)
}

/// The current time, to pass to `mcp_seen_since` later.
pub fn clock() -> Result<u64> {
    Ok(u64::try_from(now_millis()?)?)
}

/// Whether `file` already holds the Signiff block (the wizard shows what is done).
pub fn has_block(file: &Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|text| matches!(find_block(&text), Ok(Some(_))))
}

/// Whether `signiff-mcp` has ever started with this data directory.
pub fn mcp_ever_seen(data_dir: &Path) -> bool {
    data_dir.join(SEEN_FILE).is_file()
}

/// Whether `signiff-mcp` has started since `since` (from `clock`).
pub fn mcp_seen_since(data_dir: &Path, since: u64) -> bool {
    std::fs::read_to_string(data_dir.join(SEEN_FILE))
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
        .is_some_and(|seen| seen >= since)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNIPPET: &str = "## Review\ncall publish_review";

    #[test]
    fn knows_a_file_that_has_the_block() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("CLAUDE.md");
        assert!(!has_block(&file));
        std::fs::write(&file, "# Mine\n").unwrap();
        assert!(!has_block(&file));
        std::fs::write(&file, with_block("# Mine\n", SNIPPET).unwrap()).unwrap();
        assert!(has_block(&file));
        assert!(!mcp_ever_seen(dir.path()));
        mark_mcp_seen(dir.path()).unwrap();
        assert!(mcp_ever_seen(dir.path()));
    }

    #[test]
    fn an_appimage_leaves_a_copy_and_its_own_path() {
        let data = tempfile::tempdir().unwrap();
        let mount = tempfile::tempdir().unwrap();
        let bundled = mount.path().join(mcp_file_name());
        std::fs::write(&bundled, "binary").unwrap();
        let image = mount.path().join("Signiff.AppImage");
        std::fs::write(&image, "image").unwrap();

        install_appimage_files(data.path(), &image, &bundled).unwrap();
        // Again, as on the next start: the old copy is replaced.
        install_appimage_files(data.path(), &image, &bundled).unwrap();

        let copy = data.path().join(APPIMAGE_DIR).join(mcp_file_name());
        assert_eq!(std::fs::read_to_string(copy).unwrap(), "binary");
        // `signiff-mcp` from the data dir has no app next to it: it starts the AppImage.
        let mcp = data.path().join(APPIMAGE_DIR).join(mcp_file_name());
        assert_eq!(app_to_launch(data.path(), &mcp), Some(image));
    }

    #[test]
    fn the_app_next_to_signiff_mcp_wins() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let app = bin
            .path()
            .join(format!("signiff{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&app, "").unwrap();

        let found = app_to_launch(data.path(), &bin.path().join(mcp_file_name()));

        assert_eq!(found, Some(app));
        assert_eq!(
            app_to_launch(data.path(), &data.path().join(mcp_file_name())),
            None
        );
    }

    #[test]
    fn appends_a_block_and_keeps_the_rest() {
        let text = with_block("# Mine\nrules\n", SNIPPET).unwrap();
        assert_eq!(
            text,
            format!("# Mine\nrules\n\n{START}\n{SNIPPET}\n{END}\n")
        );
        assert_eq!(with_block("", SNIPPET).unwrap(), wrap(SNIPPET));
    }

    #[test]
    fn updates_the_block_in_place_without_growing_the_file() {
        let once = with_block("top\n", SNIPPET).unwrap();
        let text = format!("{once}\nbottom\n");
        let updated = with_block(&text, "new").unwrap();
        assert_eq!(updated, format!("top\n\n{START}\nnew\n{END}\n\nbottom\n"));
        assert_eq!(with_block(&updated, "new").unwrap(), updated);
    }

    #[test]
    fn removing_the_block_restores_the_original() {
        let original = "top\n\nbottom\n";
        let with = with_block(original, SNIPPET).unwrap();
        assert_eq!(without_block(&with).unwrap(), "top\n\nbottom\n");
        let appended = with_block("top\n", SNIPPET).unwrap();
        assert_eq!(without_block(&appended).unwrap(), "top\n");
        assert_eq!(without_block(&wrap(SNIPPET)).unwrap(), "");
        assert_eq!(without_block("no block").unwrap(), "no block");
    }

    #[test]
    fn a_broken_block_is_never_overwritten() {
        assert!(with_block(&format!("a\n{START}\nhalf"), SNIPPET).is_err());
    }

    #[test]
    fn the_diff_shows_only_what_changes() {
        let plan_text = |before: &str| line_diff(before, &with_block(before, SNIPPET).unwrap());
        let diff = plan_text("keep\n");
        assert_eq!(
            diff[0],
            DiffLine {
                kind: "context",
                text: "keep".into()
            }
        );
        assert!(
            diff[1..]
                .iter()
                .all(|l| l.kind == "added" || l.text.is_empty())
        );
        assert!(diff.iter().any(|l| l.text == START && l.kind == "added"));
        assert!(!diff.iter().any(|l| l.kind == "removed"));
    }

    #[test]
    fn apply_writes_only_what_was_shown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/AGENTS.md");
        let planned = plan(Agent::Codex, &path, Some(SNIPPET)).unwrap();
        assert!(!planned.exists);
        assert!(!path.exists(), "planning writes nothing");

        apply(&path, &planned.before, &planned.after).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), wrap(SNIPPET));

        // The file changed after the diff was shown.
        std::fs::write(&path, "edited by hand").unwrap();
        assert!(apply(&path, &planned.before, &planned.after).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "edited by hand");
    }

    #[test]
    fn removing_deletes_a_file_that_held_only_the_block() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("AGENTS.md");
        std::fs::write(&path, wrap(SNIPPET)).unwrap();
        let planned = plan(Agent::Codex, &path, None).unwrap();
        apply(&path, &planned.before, &planned.after).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_new_cursor_rule_gets_its_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor/rules/signiff.mdc");
        let planned = plan(Agent::Cursor, &path, Some(SNIPPET)).unwrap();
        assert!(planned.after.starts_with("---\nalwaysApply: true\n---"));
        assert!(planned.after.contains(START));
    }

    #[test]
    fn files_per_agent_and_scope() {
        let home = Path::new("/home");
        let project = Target::Project {
            path: "/repo".into(),
        };
        let path = |agent, target| instruction_path(agent, target, home).unwrap();
        assert_eq!(
            path(Agent::ClaudeCode, &Target::Global),
            home.join(".claude/CLAUDE.md")
        );
        assert_eq!(
            path(Agent::ClaudeCode, &project),
            Path::new("/repo/CLAUDE.md")
        );
        assert_eq!(path(Agent::Codex, &project), Path::new("/repo/AGENTS.md"));
        assert_eq!(
            path(Agent::Cursor, &project),
            Path::new("/repo/.cursor/rules/signiff.mdc")
        );
        assert!(instruction_path(Agent::Cursor, &Target::Global, home).is_err());
    }

    #[test]
    fn mcp_setup_names_the_binary() {
        let binary = Path::new("/opt/my apps/signiff-mcp");
        let claude = Agent::ClaudeCode.mcp_setup(binary);
        assert_eq!(
            claude.command.unwrap(),
            "claude mcp add signiff -- \"/opt/my apps/signiff-mcp\""
        );
        let config: serde_json::Value =
            serde_json::from_str(&Agent::Cursor.mcp_setup(binary).config.unwrap()).unwrap();
        assert_eq!(
            config["mcpServers"]["signiff"]["command"],
            "/opt/my apps/signiff-mcp"
        );
    }

    #[test]
    fn the_catalog_holds_the_snippet() {
        assert!(default_snippet().contains("publish_review"));
    }

    #[test]
    fn test_connection_sees_only_a_start_after_it_began() {
        let dir = tempfile::tempdir().unwrap();
        mark_mcp_seen(dir.path()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let since = clock().unwrap();
        assert!(!mcp_seen_since(dir.path(), since));
        mark_mcp_seen(dir.path()).unwrap();
        assert!(mcp_seen_since(dir.path(), since));
    }
}
