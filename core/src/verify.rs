//! Verification of `refactor` claims with tree-sitter: format-only, move, rename.
//!
//! The agent's label is a claim. Each claimed hunk is compared as a sequence of syntax-tree
//! leaves (kind, text and the kinds of all ancestors), so whitespace, comments and trailing
//! commas never matter while a different tree shape always does.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use git2::Repository;
use serde::{Deserialize, Serialize};
use tree_sitter::{Language, Node, Parser};

use crate::diff::{FileDiff, FileStatus, Hunk};
use crate::git::Snapshot;
use crate::publish::NewGroup;

/// Moved code shorter than this is not evidence of anything.
const MIN_MOVE_TOKENS: usize = 5;
const MAX_FILE_BYTES: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// The removed code went to the linked hunk.
    To,
    /// The added code came from the linked hunk.
    From,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Verification {
    Format,
    Moved {
        direction: Direction,
        path: String,
        hunk_id: String,
    },
    /// Old name, new name; only the names that changed.
    Rename {
        mapping: Vec<(String, String)>,
    },
    /// The claim could not be confirmed: behaviour may have changed.
    Unverified,
    /// No grammar for this file: nothing was checked.
    Unsupported,
}

impl Verification {
    /// The `annotations.verification` value and its detail.
    pub fn to_db(&self) -> (&'static str, Option<String>) {
        match self {
            Self::Format => ("verified_format", None),
            Self::Moved { .. } => ("verified_move", serde_json::to_string(self).ok()),
            Self::Rename { .. } => ("verified_rename", serde_json::to_string(self).ok()),
            Self::Unverified => ("unverified", None),
            Self::Unsupported => ("unsupported", None),
        }
    }

    pub fn from_db(value: Option<&str>, detail: Option<&str>) -> Option<Self> {
        match value? {
            "verified_format" => Some(Self::Format),
            "verified_move" | "verified_rename" => {
                detail.and_then(|d| serde_json::from_str(d).ok())
            }
            "unverified" => Some(Self::Unverified),
            "unsupported" => Some(Self::Unsupported),
            _ => None,
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self, Self::Unverified)
    }
}

/// A changed file with both sides, as the verifier needs it.
pub struct VerifyFile<'a> {
    pub path: &'a str,
    pub old: Vec<u8>,
    pub new: Vec<u8>,
    pub hunks: &'a [Hunk],
}

/// Checks refactor claims. Behind a trait so that other analyses can be added later.
pub trait Verifier {
    /// A verdict for every claimed hunk ID that is in `files`. `groups` are hunk IDs that share
    /// one rename mapping.
    fn verify(
        &self,
        files: &[VerifyFile],
        claims: &HashSet<&str>,
        groups: &[NewGroup],
    ) -> HashMap<String, Verification>;
}

/// The verdicts for the claimed hunks of a snapshot's diff.
pub fn verify_claims(
    repo: &Repository,
    snapshot: Snapshot,
    files: &[FileDiff],
    claims: &HashSet<&str>,
    groups: &[NewGroup],
) -> Result<HashMap<String, Verification>> {
    if claims.is_empty() {
        return Ok(HashMap::new());
    }
    let tree = |id| -> Result<git2::Tree> { Ok(repo.find_object(id, None)?.peel_to_tree()?) };
    let (base, head) = (tree(snapshot.base)?, tree(snapshot.head)?);
    let blob = |tree: &git2::Tree, path: &str| -> Vec<u8> {
        tree.get_path(Path::new(path))
            .ok()
            .and_then(|entry| repo.find_blob(entry.id()).ok())
            .map(|blob| blob.content().to_vec())
            .unwrap_or_default()
    };
    let list: Vec<VerifyFile> = files
        .iter()
        .filter(|file| file.noise.is_none() && !file.hunks.is_empty())
        .map(|file| {
            let old_path = file.old_path.as_deref().unwrap_or(&file.path);
            VerifyFile {
                path: &file.path,
                old: if file.status == FileStatus::Added {
                    Vec::new()
                } else {
                    blob(&base, old_path)
                },
                new: if file.status == FileStatus::Deleted {
                    Vec::new()
                } else {
                    blob(&head, &file.path)
                },
                hunks: &file.hunks,
            }
        })
        .collect();
    Ok(TreeSitter.verify(&list, claims, groups))
}

pub struct TreeSitter;

/// A leaf of a syntax tree.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    row: usize,
    /// Grammar-specific node kind IDs: tokens are only compared within one language.
    kind: u16,
    identifier: bool,
    text: String,
    /// Kinds of all ancestors, root first: what separates a re-indent from a re-nesting.
    chain: Vec<u16>,
}

impl Token {
    fn is_identifier(&self) -> bool {
        self.identifier
    }

    fn same_shape(&self, other: &Self) -> bool {
        self.kind == other.kind && self.chain == other.chain
    }
}

fn language(path: &str) -> Option<Language> {
    let extension = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match extension.as_str() {
        "rs" => tree_sitter_rust::LANGUAGE.into(),
        "ts" | "mts" | "cts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "js" | "jsx" | "mjs" | "cjs" => tree_sitter_javascript::LANGUAGE.into(),
        "py" | "pyi" | "pyw" => tree_sitter_python::LANGUAGE.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        "java" => tree_sitter_java::LANGUAGE.into(),
        _ => return None,
    })
}

/// The tokens of a source text, or `None` if it does not parse cleanly.
fn tokens(language: &Language, source: &[u8]) -> Option<Vec<Token>> {
    if source.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut parser = Parser::new();
    parser.set_language(language).ok()?;
    let tree = parser.parse(source, None)?;
    if tree.root_node().has_error() {
        return None;
    }
    let mut out = Vec::new();
    collect(tree.root_node(), source, &mut Vec::new(), &mut out);
    Some(out)
}

fn collect(node: Node, source: &[u8], chain: &mut Vec<u16>, out: &mut Vec<Token>) {
    let kind = node.kind();
    if kind.contains("comment") {
        return;
    }
    if node.child_count() == 0 {
        if node.byte_range().is_empty() || is_trailing_comma(node) {
            return;
        }
        out.push(Token {
            row: node.start_position().row,
            kind: node.kind_id(),
            identifier: kind.ends_with("identifier"),
            text: String::from_utf8_lossy(&source[node.byte_range()]).into_owned(),
            chain: chain.clone(),
        });
        return;
    }
    chain.push(node.kind_id());
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect(child, source, chain, out);
    }
    chain.pop();
}

fn is_trailing_comma(node: Node) -> bool {
    node.kind() == ","
        && node
            .next_sibling()
            .is_none_or(|next| matches!(next.kind(), ")" | "]" | "}" | ">"))
}

/// What a hunk changes, as token ranges of its two sides.
struct Parts {
    /// All tokens of the old side and of the new side, context included.
    old: Vec<Token>,
    new: Vec<Token>,
    /// Only the tokens of removed and of added lines.
    removed: Vec<(u16, String)>,
    added: Vec<(u16, String)>,
}

fn parts(hunk: &Hunk, old: &[Token], new: &[Token]) -> Parts {
    let (mut old_line, mut new_line) = (hunk.old_start as usize, hunk.new_start as usize);
    let (mut removed_rows, mut added_rows) = (HashSet::new(), HashSet::new());
    for line in hunk.text.lines() {
        match line.as_bytes().first() {
            Some(b'-') => {
                removed_rows.insert(old_line - 1);
                old_line += 1;
            }
            Some(b'+') => {
                added_rows.insert(new_line - 1);
                new_line += 1;
            }
            _ => {
                old_line += 1;
                new_line += 1;
            }
        }
    }
    let range = |start: u32, lines: u32| {
        let from = (start as usize).saturating_sub(1);
        from..from + lines as usize
    };
    let (old_range, new_range) = (
        range(hunk.old_start, hunk.old_lines),
        range(hunk.new_start, hunk.new_lines),
    );
    let within = |tokens: &[Token], range: &std::ops::Range<usize>| -> Vec<Token> {
        tokens
            .iter()
            .filter(|t| range.contains(&t.row))
            .cloned()
            .collect()
    };
    let only = |tokens: &[Token], rows: &HashSet<usize>| -> Vec<(u16, String)> {
        tokens
            .iter()
            .filter(|t| rows.contains(&t.row))
            .map(|t| (t.kind, t.text.clone()))
            .collect()
    };
    Parts {
        old: within(old, &old_range),
        new: within(new, &new_range),
        removed: only(old, &removed_rows),
        added: only(new, &added_rows),
    }
}

fn contains_run(haystack: &[(u16, String)], needle: &[(u16, String)]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn same_tokens(old: &[Token], new: &[Token]) -> bool {
    old.len() == new.len()
        && old
            .iter()
            .zip(new)
            .all(|(a, b)| a.same_shape(b) && a.text == b.text)
}

/// Old name to new name, if the two sides differ only by one-to-one renamed identifiers.
fn rename(old: &[Token], new: &[Token]) -> Option<BTreeMap<String, String>> {
    if old.len() != new.len() {
        return None;
    }
    let mut forward = BTreeMap::new();
    let mut backward: HashMap<&str, &str> = HashMap::new();
    for (a, b) in old.iter().zip(new) {
        if !a.same_shape(b) {
            return None;
        }
        if !a.is_identifier() {
            if a.text != b.text {
                return None;
            }
            continue;
        }
        if *forward
            .entry(a.text.clone())
            .or_insert_with(|| b.text.clone())
            != b.text
        {
            return None;
        }
        if *backward.entry(b.text.as_str()).or_insert(a.text.as_str()) != a.text {
            return None;
        }
    }
    forward.retain(|from, to| from != to);
    (!forward.is_empty()).then_some(forward)
}

/// Whether `mapping` is one-to-one.
fn one_to_one(mapping: &BTreeMap<String, String>) -> bool {
    let targets: HashSet<_> = mapping.values().collect();
    targets.len() == mapping.len()
}

struct Parsed<'a> {
    file: &'a VerifyFile<'a>,
    /// `None`: no grammar.
    tokens: Option<Option<(Vec<Token>, Vec<Token>)>>,
}

impl Verifier for TreeSitter {
    fn verify(
        &self,
        files: &[VerifyFile],
        claims: &HashSet<&str>,
        groups: &[NewGroup],
    ) -> HashMap<String, Verification> {
        let parsed: Vec<Parsed> = files
            .iter()
            .map(|file| Parsed {
                file,
                tokens: language(file.path)
                    .map(|language| tokens(&language, &file.old).zip(tokens(&language, &file.new))),
            })
            .collect();

        // The removed and added code of every hunk, for the move check.
        let mut all: Vec<(&str, &str, Parts)> = Vec::new();
        for parsed in &parsed {
            if let Some(Some((old, new))) = &parsed.tokens {
                for hunk in parsed.file.hunks {
                    all.push((parsed.file.path, &hunk.id, parts(hunk, old, new)));
                }
            }
        }

        let mut verdicts = HashMap::new();
        let mut renames: HashMap<String, BTreeMap<String, String>> = HashMap::new();
        for parsed in &parsed {
            for hunk in parsed.file.hunks {
                if !claims.contains(hunk.id.as_str()) {
                    continue;
                }
                let verdict = match &parsed.tokens {
                    None => Verification::Unsupported,
                    Some(None) => Verification::Unverified,
                    Some(Some((old, new))) => {
                        let parts = parts(hunk, old, new);
                        if same_tokens(&parts.old, &parts.new) {
                            Verification::Format
                        } else if let Some(mapping) =
                            rename(&parts.old, &parts.new).filter(|m| fresh_names(m, old, new))
                        {
                            renames.insert(hunk.id.clone(), mapping.clone());
                            Verification::Rename {
                                mapping: mapping.into_iter().collect(),
                            }
                        } else {
                            moved(&hunk.id, &parts, &all).unwrap_or(Verification::Unverified)
                        }
                    }
                };
                verdicts.insert(hunk.id.clone(), verdict);
            }
        }

        // A group is one refactor: its hunks must agree on one mapping.
        for group in groups {
            let members: Vec<&String> = group
                .hunk_ids
                .iter()
                .filter(|id| renames.contains_key(*id))
                .collect();
            let mut joined = BTreeMap::new();
            let mut consistent = true;
            for id in &members {
                for (from, to) in &renames[*id] {
                    if joined
                        .insert(from.clone(), to.clone())
                        .is_some_and(|t| t != *to)
                    {
                        consistent = false;
                    }
                }
            }
            consistent &= one_to_one(&joined);
            for id in members {
                let verdict = if consistent {
                    Verification::Rename {
                        mapping: joined.clone().into_iter().collect(),
                    }
                } else {
                    Verification::Unverified
                };
                verdicts.insert(id.clone(), verdict);
            }
        }
        verdicts
    }
}

/// A rename is not one if an old name is still used, or a new name already was.
fn fresh_names(mapping: &BTreeMap<String, String>, old: &[Token], new: &[Token]) -> bool {
    let names = |tokens: &[Token]| -> HashSet<String> {
        tokens
            .iter()
            .filter(|t| t.is_identifier())
            .map(|t| t.text.clone())
            .collect()
    };
    let (before, after) = (names(old), names(new));
    mapping.iter().all(|(from, to)| {
        (!after.contains(from) || mapping.contains_key(to))
            && (!before.contains(to) || mapping.contains_key(to))
    })
}

/// Code only removed that was added elsewhere unchanged, or the other way round.
fn moved(id: &str, parts: &Parts, all: &[(&str, &str, Parts)]) -> Option<Verification> {
    let (direction, code) = match (parts.removed.is_empty(), parts.added.is_empty()) {
        (false, true) => (Direction::To, &parts.removed),
        (true, false) => (Direction::From, &parts.added),
        _ => return None,
    };
    if code.len() < MIN_MOVE_TOKENS {
        return None;
    }
    all.iter()
        .filter(|(_, other, _)| *other != id)
        .find(|(_, _, other)| match direction {
            Direction::To => contains_run(&other.added, code),
            Direction::From => contains_run(&other.removed, code),
        })
        .map(|(path, hunk_id, _)| Verification::Moved {
            direction,
            path: (*path).to_owned(),
            hunk_id: (*hunk_id).to_owned(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff;
    use crate::git::Snapshot;
    use crate::testing::TestRepo;

    /// Commits `before`, then `after`, and verifies every hunk as if it were claimed.
    fn run(before: &[(&str, &str)], after: &[(&str, &str)]) -> Vec<(String, Verification)> {
        let repo = TestRepo::new();
        for (path, text) in before {
            repo.write(path, text);
        }
        let base = repo.commit();
        for (path, text) in after {
            repo.write(path, text);
        }
        let head = repo.commit();
        let git = repo.open();
        let snapshot = Snapshot { base, head };
        let files = diff::compute(&git, snapshot, &[]).unwrap();
        let claims: HashSet<&str> = files
            .iter()
            .flat_map(|f| f.hunks.iter().map(|h| h.id.as_str()))
            .collect();
        let verdicts = verify_claims(&git, snapshot, &files, &claims, &[]).unwrap();
        files
            .iter()
            .flat_map(|f| f.hunks.iter().map(move |h| (f.path.clone(), h)))
            .map(|(path, h)| (path, verdicts[&h.id].clone()))
            .collect()
    }

    fn one(before: &str, after: &str, path: &str) -> Verification {
        let verdicts = run(&[(path, before)], &[(path, after)]);
        assert_eq!(verdicts.len(), 1, "{verdicts:?}");
        verdicts[0].1.clone()
    }

    fn renamed(pairs: &[(&str, &str)]) -> Verification {
        Verification::Rename {
            mapping: pairs
                .iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn rust_format_comments_and_trailing_commas_verify() {
        let before =
            "fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn call() {\n    add(1, 2);\n}\n";
        let after = "fn add(\n    a: i32,\n    b: i32,\n) -> i32 {\n    // sum\n    a + b\n}\n\nfn call() {\n    add(1, 2);\n}\n";
        assert_eq!(one(before, after, "a.rs"), Verification::Format);
    }

    #[test]
    fn rust_behaviour_changes_do_not_verify() {
        let before = "fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n";
        for after in [
            "fn add(a: i32, b: i32) -> i32 {\n    a - b\n}\n",
            "fn add(a: i32, b: i32) -> i32 {\n    a + b + 1\n}\n",
            "fn add(a: i32, b: i32) -> i32 {\n    (a + b) * 2\n}\n",
        ] {
            assert_eq!(
                one(before, after, "a.rs"),
                Verification::Unverified,
                "{after}"
            );
        }
    }

    #[test]
    fn rust_rename_shows_its_mapping() {
        let before = "fn send_hook(x: i32) -> i32 {\n    x + 1\n}\n";
        let after = "fn deliver_webhook(x: i32) -> i32 {\n    x + 1\n}\n";
        assert_eq!(
            one(before, after, "a.rs"),
            renamed(&[("send_hook", "deliver_webhook")])
        );
    }

    #[test]
    fn a_rename_must_be_one_to_one() {
        // One name became two.
        let before = "fn f(a: i32) -> i32 {\n    a + a\n}\n";
        let after = "fn f(a: i32) -> i32 {\n    a + b\n}\n";
        assert_eq!(one(before, after, "a.rs"), Verification::Unverified);
        // Two names became one.
        let before = "fn f(a: i32, b: i32) -> i32 {\n    a + b\n}\n";
        let after = "fn f(c: i32, c: i32) -> i32 {\n    c + c\n}\n";
        assert_eq!(one(before, after, "a.rs"), Verification::Unverified);
    }

    #[test]
    fn calling_another_function_is_not_a_rename() {
        // `foo` is still used elsewhere in the file, so this is a different call.
        let before = "fn a() {\n    foo(1);\n}\n\n\n\n\n\n\n\nfn b() {\n    foo(2);\n}\n";
        let after = "fn a() {\n    bar(1);\n}\n\n\n\n\n\n\n\nfn b() {\n    foo(2);\n}\n";
        assert_eq!(one(before, after, "a.rs"), Verification::Unverified);
    }

    #[test]
    fn moved_code_links_both_ways() {
        let function = "fn helper(a: i32) -> i32 {\n    let b = a * 2;\n    b + 1\n}\n";
        let filler = (0..8)
            .map(|i| format!("fn f{i}() {{}}\n"))
            .collect::<String>();
        let before = format!("{function}\n{filler}");
        let after = format!("{filler}\n{function}");
        let verdicts = run(&[("a.rs", &before)], &[("a.rs", &after)]);
        assert_eq!(verdicts.len(), 2, "{verdicts:?}");
        for (_, verdict) in &verdicts {
            assert!(matches!(verdict, Verification::Moved { path, .. } if path == "a.rs"));
        }
        assert!(verdicts.iter().any(|(_, v)| matches!(
            v,
            Verification::Moved {
                direction: Direction::To,
                ..
            }
        )));
    }

    #[test]
    fn code_moved_to_another_file_names_it() {
        let function = "fn helper(a: i32) -> i32 {\n    let b = a * 2;\n    b + 1\n}\n";
        let verdicts = run(
            &[("a.rs", function), ("b.rs", "fn other() {}\n")],
            &[
                ("a.rs", "\n"),
                ("b.rs", &format!("fn other() {{}}\n{function}")),
            ],
        );
        let to = verdicts.iter().find(|(p, _)| p == "a.rs").unwrap();
        assert!(
            matches!(&to.1, Verification::Moved { path, direction: Direction::To, .. } if path == "b.rs")
        );
    }

    #[test]
    fn deleted_code_that_appears_nowhere_is_unverified() {
        let function = "fn helper(a: i32) -> i32 {\n    let b = a * 2;\n    b + 1\n}\n";
        assert_eq!(one(function, "\n", "a.rs"), Verification::Unverified);
    }

    #[test]
    fn moved_code_that_changed_is_unverified() {
        let before = "fn helper(a: i32) -> i32 {\n    let b = a * 2;\n    b + 1\n}\n";
        let after = "fn helper(a: i32) -> i32 {\n    let b = a * 3;\n    b + 1\n}\n";
        let verdicts = run(
            &[("a.rs", before), ("b.rs", "fn other() {}\n")],
            &[
                ("a.rs", "\n"),
                ("b.rs", &format!("fn other() {{}}\n{after}")),
            ],
        );
        assert!(
            verdicts.iter().all(|(_, v)| *v == Verification::Unverified),
            "{verdicts:?}"
        );
    }

    #[test]
    fn typescript_and_javascript() {
        let before = "export function total(items: number[]): number {\n  return items.reduce((a, b) => a + b, 0);\n}\n";
        let formatted = "export function total(items: number[]): number {\n  return items.reduce(\n    (a, b) => a + b,\n    0,\n  );\n}\n";
        assert_eq!(one(before, formatted, "a.ts"), Verification::Format);
        let changed = before.replace("a + b", "a * b");
        assert_eq!(one(before, &changed, "a.ts"), Verification::Unverified);
        assert_eq!(
            one(before, &before.replace("total", "sum"), "a.ts"),
            renamed(&[("total", "sum")])
        );
        let js = "function f(a) {\n  return a + 1;\n}\n";
        assert_eq!(
            one(js, "function f(a) {\n  return a + 2;\n}\n", "a.js"),
            Verification::Unverified
        );
        assert_eq!(
            one(js, "function f(a) {\n\n  return a + 1; // one\n}\n", "a.js"),
            Verification::Format
        );
    }

    #[test]
    fn python_indentation_is_structure() {
        let before = "def f(x):\n    if x:\n        y = 1\n    return x\n";
        // The assignment left the `if`: not a format change.
        let dedented = "def f(x):\n    if x:\n        pass\n    y = 1\n    return x\n";
        assert_eq!(one(before, dedented, "a.py"), Verification::Unverified);
        let spaced = "def f(x):\n    if x:\n        y  =  1  # one\n    return x\n";
        assert_eq!(one(before, spaced, "a.py"), Verification::Format);
        assert_eq!(
            one(before, &before.replace('y', "z"), "a.py"),
            renamed(&[("y", "z")])
        );
    }

    #[test]
    fn go_and_java() {
        let go = "package main\n\nfunc add(a int, b int) int {\n\treturn a + b\n}\n";
        assert_eq!(
            one(go, &go.replace("a + b", "a +  b"), "a.go"),
            Verification::Format
        );
        assert_eq!(
            one(go, &go.replace("a + b", "a - b"), "a.go"),
            Verification::Unverified
        );
        assert_eq!(
            one(go, &go.replace("add", "sum"), "a.go"),
            renamed(&[("add", "sum")])
        );
        let java = "class A {\n    int add(int a, int b) {\n        return a + b;\n    }\n}\n";
        assert_eq!(
            one(java, &java.replace("a + b", "a+b"), "A.java"),
            Verification::Format
        );
        assert_eq!(
            one(java, &java.replace("a + b", "a - b"), "A.java"),
            Verification::Unverified
        );
        assert_eq!(
            one(java, &java.replace("add", "sum"), "A.java"),
            renamed(&[("add", "sum")])
        );
    }

    #[test]
    fn unsupported_languages_are_not_judged() {
        assert_eq!(
            one("a: 1\n", "a: 2\n", "config.yaml"),
            Verification::Unsupported
        );
    }

    #[test]
    fn code_that_does_not_parse_is_unverified() {
        assert_eq!(
            one("fn f() {\n}\n", "fn f() {\n", "a.rs"),
            Verification::Unverified
        );
    }

    #[test]
    fn a_group_must_share_one_mapping() {
        let one_hunk = |name: &str| format!("fn use_it() {{\n    {name}(1);\n}}\n");
        let filler = "\n".repeat(12);
        let before = format!("fn old_name() {{}}\n{filler}{}", one_hunk("old_name"));
        let after = format!("fn new_name() {{}}\n{filler}{}", one_hunk("new_name"));
        let repo = TestRepo::new();
        repo.write("a.rs", &before);
        let base = repo.commit();
        repo.write("a.rs", &after);
        let head = repo.commit();
        let git = repo.open();
        let snapshot = Snapshot { base, head };
        let files = diff::compute(&git, snapshot, &[]).unwrap();
        let ids: Vec<String> = files[0].hunks.iter().map(|h| h.id.clone()).collect();
        assert_eq!(ids.len(), 2);
        let claims: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let group = NewGroup {
            title: "Rename".into(),
            hunk_ids: ids.clone(),
        };
        let verdicts = verify_claims(&git, snapshot, &files, &claims, &[group]).unwrap();
        for id in &ids {
            assert_eq!(verdicts[id], renamed(&[("old_name", "new_name")]));
        }
    }
}
