//! The diff of a snapshot, split into hunks with stable IDs.
//!
//! `git2` finds the changed files; lines are compared with the histogram algorithm
//! (`imara-diff`, as in `gix`), which libgit2 does not offer.

use std::ops::Range;
use std::path::Path;

use anyhow::{Context, Result};
use git2::{
    AttrCheckFlags, AttrValue, Delta, DiffFile, DiffFindOptions, DiffOptions, FileMode, Pathspec,
    PathspecFlags, Repository,
};
use imara_diff::{Algorithm, InternedInput, sources::byte_lines};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::git::Snapshot;

/// Bump when anything that changes hunks or their IDs changes; stored with every revision.
pub const DIFF_VERSION: u32 = 1;

const CONTEXT_LINES: u32 = 3;
const RENAME_THRESHOLD: u16 = 50;
const RENAME_LIMIT: usize = 1000;
/// As git does: a NUL byte near the start means binary.
const BINARY_PROBE_BYTES: usize = 8000;
const MINIFIED_LINE_BYTES: usize = 5000;

const LOCK_FILES: &[&str] = &[
    "Cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "poetry.lock",
    "go.sum",
];

/// Files where leading whitespace carries meaning.
const INDENTATION_SENSITIVE: &[&str] = &[
    "*.py",
    "*.pyi",
    "*.pyw",
    "*.yaml",
    "*.yml",
    "Makefile",
    "*/Makefile",
    "makefile",
    "*/makefile",
    "GNUmakefile",
    "*/GNUmakefile",
    "*.mk",
    "*.coffee",
    "*.litcoffee",
    "*.hs",
    "*.lhs",
    "*.fs",
    "*.fsi",
    "*.fsx",
    "*.nim",
    "*.nims",
    "*.pug",
    "*.jade",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
}

/// Why a file is collapsed to one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Noise {
    Lock,
    Generated,
    Binary,
    /// Matches a glob of the repo's `noise_globs` setting.
    Ignored,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileDiff {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: FileStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noise: Option<Noise>,
    pub hunks: Vec<Hunk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hunk {
    pub id: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub header: String,
    /// Lines prefixed with ` `, `-` or `+`, without line-ending differences.
    pub text: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub whitespace_only: bool,
}

/// The changed files of a snapshot, in path order. `sensitive_globs` extends the built-in list
/// of files whose indentation is never treated as whitespace.
pub fn compute(
    repo: &Repository,
    snapshot: Snapshot,
    sensitive_globs: &[String],
) -> Result<Vec<FileDiff>> {
    let tree = |id| -> Result<git2::Tree> {
        Ok(repo
            .find_object(id, None)
            .with_context(|| format!("object {id} is gone"))?
            .peel_to_tree()?)
    };
    let mut options = DiffOptions::new();
    options.include_typechange(true);
    let mut diff = repo.diff_tree_to_tree(
        Some(&tree(snapshot.base)?),
        Some(&tree(snapshot.head)?),
        Some(&mut options),
    )?;
    let mut find = DiffFindOptions::new();
    find.renames(true)
        .rename_threshold(RENAME_THRESHOLD)
        .rename_limit(RENAME_LIMIT);
    diff.find_similar(Some(&mut find))?;

    let sensitive = Pathspec::new(
        INDENTATION_SENSITIVE
            .iter()
            .copied()
            .chain(sensitive_globs.iter().map(String::as_str)),
    )?;

    let mut files = Vec::new();
    for delta in diff.deltas() {
        let status = match delta.status() {
            Delta::Added => FileStatus::Added,
            Delta::Deleted => FileStatus::Deleted,
            Delta::Renamed => FileStatus::Renamed,
            _ => FileStatus::Modified,
        };
        let name = |file: &DiffFile| {
            file.path()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let (old, new) = (delta.old_file(), delta.new_file());
        let path = if status == FileStatus::Deleted {
            name(&old)
        } else {
            name(&new)
        };
        let old_bytes = content(repo, &old)?;
        let new_bytes = content(repo, &new)?;

        let binary = is_binary(&old_bytes) || is_binary(&new_bytes);
        let noise = if binary {
            Some(Noise::Binary)
        } else {
            let latest = if status == FileStatus::Deleted {
                &old_bytes
            } else {
                &new_bytes
            };
            noise(repo, &path, latest)
        };
        let hunks = if binary {
            Vec::new()
        } else {
            let sensitive = sensitive.matches_path(Path::new(&path), PathspecFlags::DEFAULT);
            let id_prefix = format!("{path}\0{}\0{}\0", old.id(), new.id());
            hunks(&id_prefix, &old_bytes, &new_bytes, sensitive)
        };
        files.push(FileDiff {
            old_path: (status == FileStatus::Renamed).then(|| name(&old)),
            path,
            status,
            noise,
            hunks,
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// Collapses the files that match the repo's own list of noisy files.
pub fn mark_ignored(files: &mut [FileDiff], globs: &[String]) {
    let Ok(spec) = Pathspec::new(globs) else {
        return;
    };
    if globs.is_empty() {
        return;
    }
    for file in files.iter_mut().filter(|f| f.noise.is_none()) {
        if spec.matches_path(Path::new(&file.path), PathspecFlags::DEFAULT) {
            file.noise = Some(Noise::Ignored);
        }
    }
}

fn content(repo: &Repository, file: &DiffFile) -> Result<Vec<u8>> {
    if file.id().is_zero() {
        return Ok(Vec::new());
    }
    // A submodule points at a commit of another repository.
    if file.mode() == FileMode::Commit {
        return Ok(format!("Subproject commit {}\n", file.id()).into_bytes());
    }
    Ok(repo.find_blob(file.id())?.content().to_vec())
}

fn is_binary(content: &[u8]) -> bool {
    content[..content.len().min(BINARY_PROBE_BYTES)].contains(&0)
}

fn noise(repo: &Repository, path: &str, content: &[u8]) -> Option<Noise> {
    let name = path.rsplit('/').next().unwrap_or(path);
    if LOCK_FILES.contains(&name) {
        return Some(Noise::Lock);
    }
    let attribute = repo
        .get_attr_bytes(
            Path::new(path),
            "linguist-generated",
            AttrCheckFlags::default(),
        )
        .ok()
        .flatten();
    let marked = matches!(
        AttrValue::from_bytes(attribute),
        AttrValue::True | AttrValue::String("true")
    );
    let header = content.split(|b| *b == b'\n').take(5).any(|line| {
        let line = String::from_utf8_lossy(line);
        line.contains("@generated") || line.contains("DO NOT EDIT")
    });
    let minified = name.contains(".min.")
        || ((name.ends_with(".js") || name.ends_with(".css"))
            && content
                .split(|b| *b == b'\n')
                .any(|line| line.len() > MINIFIED_LINE_BYTES));
    (marked || header || minified).then_some(Noise::Generated)
}

fn hunks(id_prefix: &str, old: &[u8], new: &[u8], sensitive: bool) -> Vec<Hunk> {
    let old_lines: Vec<&[u8]> = old.split_inclusive(|b| *b == b'\n').collect();
    let new_lines: Vec<&[u8]> = new.split_inclusive(|b| *b == b'\n').collect();
    let input = InternedInput::new(byte_lines(old), byte_lines(new));
    let mut diff = imara_diff::Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);

    // Changes whose context would touch or overlap belong to one hunk.
    let mut groups: Vec<Vec<imara_diff::Hunk>> = Vec::new();
    for change in diff.hunks() {
        match groups.last_mut() {
            Some(group)
                if group
                    .last()
                    .is_some_and(|c| change.before.start - c.before.end <= 2 * CONTEXT_LINES) =>
            {
                group.push(change);
            }
            _ => groups.push(vec![change]),
        }
    }

    let span = |range: &Range<u32>| range.start as usize..range.end as usize;
    groups
        .iter()
        .filter_map(|group| {
            let (first, last) = (group.first()?, group.last()?);
            let old_from = first.before.start.saturating_sub(CONTEXT_LINES);
            let new_from = first.after.start - (first.before.start - old_from);
            let old_to = (last.before.end + CONTEXT_LINES).min(old_lines.len() as u32);
            let new_to = last.after.end + (old_to - last.before.end);

            let mut text = String::new();
            let mut push = |prefix: char, lines: &[&[u8]]| {
                for line in lines {
                    text.push(prefix);
                    text.push_str(&String::from_utf8_lossy(trim_ending(line)));
                    text.push('\n');
                }
            };
            let mut at = old_from;
            let mut whitespace_only = true;
            for change in group {
                let removed = &old_lines[span(&change.before)];
                let added = &new_lines[span(&change.after)];
                push(' ', &old_lines[span(&(at..change.before.start))]);
                push('-', removed);
                push('+', added);
                at = change.before.end;
                whitespace_only &= same_but_whitespace(removed, added, sensitive);
            }
            push(' ', &old_lines[span(&(at..old_to))]);

            let (old_count, new_count) = (old_to - old_from, new_to - new_from);
            // As git: an empty side is numbered by the line before it.
            let old_start = old_from + u32::from(old_count > 0);
            let new_start = new_from + u32::from(new_count > 0);
            let header = format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@");
            Some(Hunk {
                id: hunk_id(id_prefix, &header, &text),
                old_start,
                old_lines: old_count,
                new_start,
                new_lines: new_count,
                header,
                text,
                whitespace_only,
            })
        })
        .collect()
}

fn trim_ending(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

/// Like `git diff -b --ignore-blank-lines`; in sensitive files indentation must match too.
fn same_but_whitespace(old: &[&[u8]], new: &[&[u8]], sensitive: bool) -> bool {
    let meaning = |lines: &[&[u8]]| -> Vec<(String, String)> {
        lines
            .iter()
            .filter_map(|line| {
                let line = String::from_utf8_lossy(line);
                let words = line.split_whitespace().collect::<Vec<_>>().join(" ");
                if words.is_empty() {
                    return None;
                }
                let indent = if sensitive {
                    line[..line.len() - line.trim_start().len()].to_owned()
                } else {
                    String::new()
                };
                Some((indent, words))
            })
            .collect()
    };
    meaning(old) == meaning(new)
}

/// `h_` + 16 hex chars of sha256 over path, base and head blob SHAs, header and text.
fn hunk_id(prefix: &str, header: &str, text: &str) -> String {
    let digest = Sha256::new()
        .chain_update(prefix)
        .chain_update(header)
        .chain_update("\0")
        .chain_update(text)
        .finalize();
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("h_{hex}")
}

/// A page of whole files of about `max_bytes` of hunk text, and where the next one starts.
pub fn page(files: &[FileDiff], start: usize, max_bytes: usize) -> (&[FileDiff], Option<usize>) {
    let start = start.min(files.len());
    let mut bytes = 0;
    let mut end = start;
    while end < files.len() {
        bytes += files[end].hunks.iter().map(|h| h.text.len()).sum::<usize>();
        if bytes > max_bytes && end > start {
            break;
        }
        end += 1;
    }
    (&files[start..end], (end < files.len()).then_some(end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    /// The diff between two commits made from the two file sets.
    fn diff(before: &[(&str, &str)], after: &[(&str, &str)]) -> Vec<FileDiff> {
        let repo = TestRepo::new();
        repo.write("unchanged", "u\n");
        for (file, content) in before {
            repo.write(file, content);
        }
        let base = repo.commit();
        for (file, _) in before {
            std::fs::remove_file(repo.path().join(file)).unwrap();
        }
        for (file, content) in after {
            repo.write(file, content);
        }
        let head = repo.commit();
        compute(&repo.open(), Snapshot { base, head }, &[]).unwrap()
    }

    fn numbered(count: u32) -> String {
        (1..=count).map(|n| format!("line {n}\n")).collect()
    }

    #[test]
    fn hunks_have_git_headers_and_context() {
        let before = numbered(30);
        let after = before
            .replace("line 2\n", "line two\n")
            .replace("line 25\n", "");

        let files = diff(&[("a.txt", &before)], &[("a.txt", &after)]);

        let hunks = &files[0].hunks;
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[0].header, "@@ -1,5 +1,5 @@");
        assert_eq!(
            hunks[0].text,
            " line 1\n-line 2\n+line two\n line 3\n line 4\n line 5\n"
        );
        assert_eq!(hunks[1].header, "@@ -22,7 +22,6 @@");
    }

    #[test]
    fn near_changes_share_a_hunk() {
        let before = numbered(20);
        let after = before
            .replace("line 5\n", "five\n")
            .replace("line 12\n", "twelve\n");

        let files = diff(&[("a.txt", &before)], &[("a.txt", &after)]);

        assert_eq!(files[0].hunks.len(), 1);
    }

    #[test]
    fn hunk_ids_are_stable_and_depend_on_path_and_content() {
        let first = diff(&[("a.txt", "a\n")], &[("a.txt", "b\n")]);
        let again = diff(&[("a.txt", "a\n")], &[("a.txt", "b\n")]);
        let other_text = diff(&[("a.txt", "a\n")], &[("a.txt", "c\n")]);
        let other_path = diff(&[("b.txt", "a\n")], &[("b.txt", "b\n")]);

        let id = &first[0].hunks[0].id;
        assert_eq!(id.len(), 18);
        assert!(id.starts_with("h_"));
        assert_eq!(*id, again[0].hunks[0].id);
        assert_ne!(*id, other_text[0].hunks[0].id);
        assert_ne!(*id, other_path[0].hunks[0].id);
    }

    #[test]
    fn a_hunk_id_hashes_the_fields_of_the_plan() {
        // If this changes, bump `DIFF_VERSION`.
        let files = diff(&[("a.txt", "a\n")], &[("a.txt", "b\n")]);

        let blob = |content: &str| {
            git2::Oid::hash_object(git2::ObjectType::Blob, content.as_bytes()).unwrap()
        };
        let input = format!(
            "a.txt\0{}\0{}\0@@ -1,1 +1,1 @@\0-a\n+b\n",
            blob("a\n"),
            blob("b\n")
        );
        let digest = Sha256::digest(input.as_bytes());
        let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();

        assert_eq!(files[0].hunks[0].id, format!("h_{hex}"));
    }

    #[test]
    fn reports_added_deleted_and_renamed_files() {
        let body = numbered(10);
        let files = diff(
            &[("gone.txt", "x\n"), ("old.txt", &body)],
            &[("added.txt", "y\n"), ("new.txt", &body)],
        );

        let summary: Vec<_> = files
            .iter()
            .map(|f| (f.path.as_str(), f.status, f.old_path.as_deref()))
            .collect();

        assert_eq!(
            summary,
            [
                ("added.txt", FileStatus::Added, None),
                ("gone.txt", FileStatus::Deleted, None),
                ("new.txt", FileStatus::Renamed, Some("old.txt")),
            ]
        );
        assert_eq!(files[0].hunks[0].header, "@@ -0,0 +1,1 @@");
    }

    #[test]
    fn whitespace_changes_are_marked() {
        let files = diff(
            &[("a.rs", "fn a() {\nx  =  1;\n}\n"), ("b.rs", "ab\n")],
            &[
                ("a.rs", "fn a() {\r\n    x = 1; \r\n\r\n}\r\n"),
                ("b.rs", "a b\n"),
            ],
        );

        assert!(files[0].hunks[0].whitespace_only);
        assert!(!files[1].hunks[0].whitespace_only);
    }

    #[test]
    fn indentation_counts_in_sensitive_files() {
        let files = diff(
            &[
                ("a.py", "if x:\n    y()\n"),
                ("b.py", "y()\n"),
                ("sub/Makefile", "\ta\n"),
            ],
            &[
                ("a.py", "if x:\ny()\n"),
                ("b.py", "y()   \r\n"),
                ("sub/Makefile", "a\n"),
            ],
        );

        assert!(!files[0].hunks[0].whitespace_only);
        assert!(files[1].hunks[0].whitespace_only);
        assert!(!files[2].hunks[0].whitespace_only);
    }

    #[test]
    fn user_globs_extend_the_sensitive_files() {
        let repo = TestRepo::new();
        let base = repo.commit_file("a.tpl", "  x\n");
        let head = repo.commit_file("a.tpl", "x\n");

        let files = compute(&repo.open(), Snapshot { base, head }, &["*.tpl".into()]).unwrap();

        assert!(!files[0].hunks[0].whitespace_only);
    }

    #[test]
    fn marks_lock_generated_and_binary_files() {
        let files = diff(
            &[],
            &[
                (".gitattributes", "schema.rs linguist-generated\n"),
                ("Cargo.lock", "x\n"),
                ("api.rs", "// @generated\n"),
                ("image.bin", "\0\x01"),
                ("schema.rs", "x\n"),
                ("src.rs", "x\n"),
            ],
        );

        let noise: Vec<_> = files.iter().map(|f| (f.path.as_str(), f.noise)).collect();

        assert_eq!(
            noise,
            [
                (".gitattributes", None),
                ("Cargo.lock", Some(Noise::Lock)),
                ("api.rs", Some(Noise::Generated)),
                ("image.bin", Some(Noise::Binary)),
                ("schema.rs", Some(Noise::Generated)),
                ("src.rs", None),
            ]
        );
        assert!(files[3].hunks.is_empty());
    }

    #[test]
    fn pages_hold_whole_files() {
        let files = diff(&[], &[("a", "12345\n"), ("b", "12345\n"), ("c", "12345\n")]);

        let (first, next) = page(&files, 0, 14);
        let (rest, end) = page(&files, next.unwrap(), 14);
        let (huge, _) = page(&files, 0, 1);

        assert_eq!(first.len(), 2);
        assert_eq!(rest.len(), 1);
        assert_eq!(end, None);
        assert_eq!(huge.len(), 1);
    }
}
