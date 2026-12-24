//! The project interface: what a repository may hold under `.thrum/`, and one check
//! over all of it. Each entry keeps its own format and reader; this module only knows the list
//! and asks each reader for its problems, so `thrumctl config check` and the review judge a
//! repository the same way.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use thrum_protocol::{FEATURES_DIR, StationKind, read_features};

use crate::contract::ContractPaths;
use crate::{commands, contract, eval_review, tree};

/// The folder a repository's process data lives in.
pub const DIR: &str = ".thrum";

/// `.thrum/config.toml`, the project's own settings (format v1).
pub const CONFIG: &str = ".thrum/config.toml";

/// `.thrum/review-eval`, the review eval's cases.
pub const REVIEW_EVAL: &str = ".thrum/review-eval";

/// The entries `.thrum/` may hold; docs/project-interface.md describes each.
pub const KNOWN: [&str; 5] = [
    "commands",
    "config.toml",
    "contract-paths",
    "features",
    "review-eval",
];

/// The only `config.toml` version this runner reads.
pub const CONFIG_VERSION: u32 = 1;

/// The most of a problem's text that is kept: it quotes the file it is about.
const MESSAGE_MAX_CHARS: usize = 300;

/// One thing wrong with a repository's `.thrum/`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Problem {
    /// Repository-relative, `/`-separated.
    pub path: String,
    /// From 1; none for the whole file.
    pub line: Option<u32>,
    /// The key or column it is about; empty for the whole line or file.
    pub field: String,
    pub message: String,
}

impl Problem {
    fn new(path: &str, line: Option<usize>, field: &str, message: impl Into<String>) -> Problem {
        Problem {
            path: path.to_owned(),
            line: line.and_then(|l| u32::try_from(l).ok()).filter(|l| *l > 0),
            field: field.to_owned(),
            message: message.into().chars().take(MESSAGE_MAX_CHARS).collect(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.path)?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
        }
        if !self.field.is_empty() {
            write!(f, ": {}", self.field)?;
        }
        write!(f, ": {}", self.message)
    }
}

/// `.thrum/config.toml`, format v1: its version and nothing else yet. Each later setting comes
/// as a table of its own.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
}

/// The settings of `text`, or every problem with them.
pub fn parse_config(text: &str) -> Result<Config, Vec<Problem>> {
    let config: Config = toml::from_str(text).map_err(|e| {
        let line = e
            .span()
            .filter(|s| s.start < s.end)
            .map(|s| text[..s.start].matches('\n').count() + 1);
        vec![Problem::new(CONFIG, line, "", one_line(e.message()))]
    })?;
    if config.version != CONFIG_VERSION {
        return Err(vec![Problem::new(
            CONFIG,
            None,
            "version",
            format!(
                "{} is not a version this runner reads; write {CONFIG_VERSION}",
                config.version
            ),
        )]);
    }
    Ok(config)
}

/// Every problem with the `.thrum/` of the checkout at `dir`, sorted by path then line; a
/// checkout without one has none. A symbolic link there is a problem and is never followed: its
/// target may be any file of the host, and a problem quotes what it reads.
pub fn check(dir: &Path) -> Result<(), Vec<Problem>> {
    if !dir.is_dir() {
        let path = dir.display().to_string();
        return Err(vec![Problem::new(&path, None, "", "is not a directory")]);
    }
    let root = dir.join(DIR);
    match std::fs::symlink_metadata(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            let why = format!("cannot be read: {e}");
            return Err(vec![Problem::new(DIR, None, "", why)]);
        }
        Ok(m) if !m.is_dir() => {
            return Err(vec![Problem::new(DIR, None, "", "is not a directory")]);
        }
        Ok(_) => {}
    }
    let mut problems = unknown_entries(&root);
    let mut odd = Vec::new();
    not_regular(&root, DIR, &mut odd);
    problems.extend(
        odd.iter()
            .map(|p| Problem::new(p, None, "", "is not a regular file: it is not read")),
    );
    if let Some(text) = read(dir, CONFIG, &mut problems)
        && let Err(found) = parse_config(&text)
    {
        problems.extend(found);
    }
    if let Some(text) = read(dir, commands::LIST, &mut problems) {
        problems.extend(command_problems(&text));
    }
    if let Some(text) = read(dir, contract::LIST, &mut problems) {
        let (_, found) = ContractPaths::parse_checked(&text);
        problems.extend(
            found
                .into_iter()
                .map(|(line, why)| Problem::new(contract::LIST, Some(line), "", why)),
        );
    }
    if is_folder(dir, FEATURES_DIR, &mut problems) {
        problems.extend(feature_problems(dir));
    }
    // `load_cases` follows links, so it runs only on a folder that holds none.
    let below = format!("{REVIEW_EVAL}/");
    if is_folder(dir, REVIEW_EVAL, &mut problems)
        && !odd.iter().any(|p| p.starts_with(&below))
        && let Err(found) = eval_review::load_cases(&dir.join(REVIEW_EVAL))
    {
        problems.extend(found.iter().map(|p| eval_problem(dir, p)));
    }
    problems.sort();
    problems.dedup();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

/// What lies below `at` (`path` in the repository) and is neither a file nor a directory: a
/// symbolic link above all.
fn not_regular(at: &Path, path: &str, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(at) else {
        return;
    };
    for e in entries.filter_map(Result::ok) {
        let path = format!("{path}/{}", e.file_name().to_string_lossy());
        match e.file_type() {
            Ok(t) if t.is_dir() => not_regular(&e.path(), &path, out),
            Ok(t) if t.is_file() => {}
            _ => out.push(path),
        }
    }
}

/// Whether the entry at `path` is a directory; a file there is a problem.
fn is_folder(dir: &Path, path: &str, problems: &mut Vec<Problem>) -> bool {
    match std::fs::symlink_metadata(dir.join(path)) {
        Ok(m) if m.is_dir() => true,
        Ok(m) if m.is_file() => {
            problems.push(Problem::new(path, None, "", "is a file, not a folder"));
            false
        }
        _ => false,
    }
}

/// The text of the regular file at `path`; a link is `InvalidInput` and never opened.
pub(crate) fn read_regular(path: &Path) -> std::io::Result<String> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    std::fs::read_to_string(path)
}

/// The `.thrum/` of one commit in a directory of its own, removed when dropped. Read from the
/// commit's objects, so a link in the work tree cannot lead out of it.
#[derive(Debug)]
pub struct Snapshot(PathBuf);

impl Snapshot {
    /// `.thrum/` as HEAD of the checkout at `dir` holds it.
    pub async fn of_head(dir: &Path) -> anyhow::Result<Snapshot> {
        let snapshot =
            Snapshot(std::env::temp_dir().join(format!("thrum-head-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&snapshot.0)?;
        for entry in tree::list(dir, "HEAD", &[DIR]).await? {
            let to = snapshot.0.join(entry.path());
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if entry.is_file() {
                std::fs::write(&to, tree::blob(dir, &entry.oid).await?)?;
            } else {
                // `check` names it; where the pull request points it is nobody's business.
                std::os::unix::fs::symlink("/nonexistent", &to)?;
            }
        }
        Ok(snapshot)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What `.thrum/` holds that no reader knows: a typo there would be ignored in silence.
fn unknown_entries(root: &Path) -> Vec<Problem> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return vec![Problem::new(DIR, None, "", "cannot be read")];
    };
    let known: Vec<&str> = KNOWN.to_vec();
    entries
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !known.contains(&name.as_str()))
        .map(|name| {
            Problem::new(
                &format!("{DIR}/{name}"),
                None,
                "",
                format!(
                    "not part of the project interface; it holds {}",
                    known.join(", ")
                ),
            )
        })
        .collect()
}

/// The file at `path` under `dir`, when it is there; one that cannot be read is a problem.
fn read(dir: &Path, path: &str, problems: &mut Vec<Problem>) -> Option<String> {
    let full = dir.join(path);
    match std::fs::symlink_metadata(&full) {
        Ok(m) if m.is_dir() => {
            problems.push(Problem::new(path, None, "", "is a folder, not a file"));
            return None;
        }
        Ok(m) if m.is_file() => {}
        _ => return None,
    }
    match read_regular(&full) {
        Ok(text) => Some(text),
        Err(e) => {
            problems.push(Problem::new(path, None, "", format!("cannot be read: {e}")));
            None
        }
    }
}

/// The lines of `.thrum/commands` that grant nothing: refused for the build and the check
/// alike. A line one of them may run is not a problem.
fn command_problems(text: &str) -> Vec<Problem> {
    let build = commands::parse(text, StationKind::Build);
    let check = commands::parse(text, StationKind::Check);
    build
        .refused
        .into_iter()
        .filter(|r| check.refused.iter().any(|c| c.line == r.line))
        .map(|r| {
            Problem::new(
                commands::LIST,
                Some(r.line),
                "",
                format!("`{}` is not granted: {}", r.text, r.why),
            )
        })
        .collect()
}

/// The problems of `.thrum/features/`, read as the board reads it.
fn feature_problems(dir: &Path) -> Vec<Problem> {
    let Ok(entries) = std::fs::read_dir(dir.join(FEATURES_DIR)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut files: Vec<(String, String)> = Vec::new();
    for e in entries.filter_map(Result::ok) {
        if !e.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        match read_regular(&e.path()) {
            Ok(text) => files.push((name, text)),
            Err(e) => out.push(Problem::new(
                &format!("{FEATURES_DIR}/{name}"),
                None,
                "",
                format!("cannot be read: {e}"),
            )),
        }
    }
    let set = read_features(&files);
    let at = |file: &str, p: &thrum_protocol::FeatureProblem| {
        Problem::new(
            &format!("{FEATURES_DIR}/{file}"),
            Some(p.line),
            "",
            p.message.clone(),
        )
    };
    out.extend(
        set.index_problems
            .iter()
            .map(|p| at(thrum_protocol::FEATURES_INDEX, p)),
    );
    for f in &set.features {
        out.extend(f.problems.iter().map(|p| at(&f.file, p)));
    }
    out
}

/// One of `eval_review::load_cases`'s problems (`<file>: <field>: <problem>`, or a path of
/// its own when the folder itself is wrong) as a [`Problem`].
fn eval_problem(dir: &Path, text: &str) -> Problem {
    let folder = dir.join(REVIEW_EVAL).display().to_string();
    if let Some(rest) = text.strip_prefix(&folder) {
        return Problem::new(REVIEW_EVAL, None, "", rest.trim_start_matches(':').trim());
    }
    let (file, rest) = text.split_once(": ").unwrap_or(("", text));
    let path = format!("{REVIEW_EVAL}/{file}");
    match rest.split_once(": ") {
        Some((field, message)) if !field.contains(' ') => Problem::new(&path, None, field, message),
        _ => Problem::new(&path, None, "", rest),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkout(files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("thrum-project-{}", uuid::Uuid::new_v4()));
        for (path, text) in files {
            let full = dir.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        }
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn lines(problems: &[Problem]) -> Vec<String> {
        problems.iter().map(ToString::to_string).collect()
    }

    const FEATURE: &str = "---
id: issue-ticket-invoice
title: Issue a ticket invoice
area: Sales
screens: [invoices, invoices-new]   # optional: map entries
---

# Issue a ticket invoice

A user issues an invoice for a ticket sold to a customer.

## Sub-features

- `ticket-add` adds a ticket line to a new invoice.
- `ticket-save-draft` saves the invoice as a draft.

## How to get to it (user POV)

- Daily Operations › + Travel Invoice.
- Invoices list › `New` button.

## Driving it

Preconditions:

- Signed in to the test company with a branch and a customer.

- **Open the form.** Choose Daily Operations › + Travel Invoice. Handle: route `/e/invoices/edit/new`. Expect: a form named `New Invoice`.
- **Choose a branch.** Pick the first branch. Handle: combobox `Branch`.
  Expect: `Customer` becomes enabled.

## Proof

- End state: the invoice is a draft.
- Second view (read-only): reopen it from the Invoices list; the line and totals match.
- Side effects: a draft invoice is stored.

## Gotchas

- None known.
";

    #[test]
    fn a_checkout_without_thrum_has_no_problem() {
        assert_eq!(check(&checkout(&[("README.md", "x")])), Ok(()));
    }

    #[test]
    fn a_valid_interface_holds() {
        let dir = checkout(&[
            (CONFIG, "version = 1\n"),
            (commands::LIST, "# gates\ncargo test *\n"),
            (contract::LIST, "# money\nsrc/ledger/\n"),
        ]);
        assert_eq!(check(&dir), Ok(()));
    }

    #[test]
    fn every_problem_is_reported_at_once_in_order() {
        let dir = checkout(&[
            (CONFIG, "version = 1\ncolour = \"red\"\n"),
            (commands::LIST, "cargo test *\nsudo rm -rf x\n"),
            (contract::LIST, "src/\n/\n"),
            (".thrum/features/refund.md", FEATURE),
            (".thrum/notes.txt", "x"),
        ]);
        let found = check(&dir).unwrap_err();
        assert_eq!(
            lines(&found),
            vec![
                ".thrum/commands:2: `sudo rm -rf x` is not granted: `sudo` runs a command as \
                 another user: never granted",
                ".thrum/config.toml:2: unknown field `colour`, expected `version`",
                ".thrum/contract-paths:2: names no path",
                ".thrum/features/refund.md:2: id is \"issue-ticket-invoice\", but the file is \
                 refund.md: they are the same slug",
                ".thrum/notes.txt: not part of the project interface; it holds commands, \
                 config.toml, contract-paths, features, review-eval",
            ]
        );
    }

    #[test]
    fn a_link_is_a_problem_and_what_it_points_at_is_never_read() {
        let host = checkout(&[
            ("secret", "SECRET_TOKEN=abc123\n"),
            ("d/x.toml", "SECRET_TOKEN=abc123\n"),
        ]);
        let dir = checkout(&[(CONFIG, "version = 1\n")]);
        for (to, at) in [
            ("secret", commands::LIST),
            ("secret", ".thrum/features/a.md"),
            ("secret", ".thrum/review-eval/a.toml"),
            ("secret", contract::LIST),
        ] {
            let at = dir.join(at);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(host.join(to), at).unwrap();
        }
        let link = |p: &str| format!("{p}: is not a regular file: it is not read");
        assert_eq!(
            lines(&check(&dir).unwrap_err()),
            vec![
                link(".thrum/commands"),
                link(".thrum/contract-paths"),
                link(".thrum/features/a.md"),
                link(".thrum/review-eval/a.toml"),
            ]
        );
        // The folder itself, and one of its folders.
        let dir = checkout(&[("a", "")]);
        std::os::unix::fs::symlink(host.join("d"), dir.join(DIR)).unwrap();
        assert_eq!(
            lines(&check(&dir).unwrap_err()),
            vec![".thrum: is not a directory"]
        );
        let dir = checkout(&[(CONFIG, "version = 1\n")]);
        std::os::unix::fs::symlink(host.join("d"), dir.join(REVIEW_EVAL)).unwrap();
        assert_eq!(
            lines(&check(&dir).unwrap_err()),
            vec![link(".thrum/review-eval")]
        );
    }

    #[test]
    fn what_cannot_be_read_does_not_hold() {
        let dir = checkout(&[
            (".thrum/commands/x", ""),
            (FEATURES_DIR, "a file"),
            (".thrum/config.toml", "version = 1\n"),
        ]);
        assert_eq!(
            lines(&check(&dir).unwrap_err()),
            vec![
                ".thrum/commands: is a folder, not a file",
                ".thrum/features: is a file, not a folder"
            ]
        );
        let dir = checkout(&[(".thrum/features/index.md", "")]);
        std::fs::write(dir.join(".thrum/features/a.md"), [0xff, 0xfe]).unwrap();
        assert!(
            lines(&check(&dir).unwrap_err())
                .iter()
                .any(|l| l.starts_with(".thrum/features/a.md: cannot be read")),
        );
        let gone = dir.join("typo");
        assert_eq!(
            lines(&check(&gone).unwrap_err()),
            vec![format!("{}: is not a directory", gone.display())]
        );
    }

    #[test]
    fn a_problem_quotes_little_of_the_file() {
        let dir = checkout(&[(commands::LIST, &format!("sudo {}\n", "x".repeat(9000)))]);
        let found = check(&dir).unwrap_err();
        assert_eq!(found[0].message.chars().count(), MESSAGE_MAX_CHARS);
    }

    #[test]
    fn a_feature_file_that_holds_is_no_problem() {
        let dir = checkout(&[(".thrum/features/issue-ticket-invoice.md", FEATURE)]);
        let found = check(&dir).err().unwrap_or_default();
        assert!(
            found
                .iter()
                .all(|p| !p.path.ends_with("issue-ticket-invoice.md")),
            "{:#?}",
            lines(&found)
        );
    }

    #[test]
    fn config_v1_is_its_version_only() {
        assert_eq!(parse_config("version = 1\n"), Ok(Config { version: 1 }));
        assert_eq!(
            lines(&parse_config("").unwrap_err()),
            vec![".thrum/config.toml: missing field `version`"]
        );
        assert_eq!(
            lines(&parse_config("version = 2\n").unwrap_err()),
            vec![".thrum/config.toml: version: 2 is not a version this runner reads; write 1"]
        );
        assert_eq!(
            lines(&parse_config("version = 1\n[gates]\n").unwrap_err()),
            vec![".thrum/config.toml:2: unknown field `gates`, expected `version`"]
        );
        assert_eq!(
            lines(&parse_config("version = \"1\"\n").unwrap_err()),
            vec![".thrum/config.toml:1: invalid type: string \"1\", expected u32"]
        );
    }

    #[test]
    fn an_empty_eval_folder_is_a_problem_of_the_folder() {
        let dir = checkout(&[(".thrum/review-eval/notes.md", "x")]);
        assert_eq!(
            lines(&check(&dir).unwrap_err()),
            vec![".thrum/review-eval: no case (*.toml)"]
        );
    }

    #[test]
    fn an_eval_case_problem_names_its_file_and_field() {
        let dir = checkout(&[(".thrum/review-eval/a.toml", "id = \"a\"\n")]);
        let found = check(&dir).unwrap_err();
        assert!(
            found.iter().all(|p| p.path == ".thrum/review-eval/a.toml"),
            "{:#?}",
            lines(&found)
        );
    }

    fn sh(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    /// A clone on a pull request's head (`thrum/ex-1`), whose default branch `main` holds `base`
    /// and whose head writes `change` (an empty text deletes the file).
    fn pull_request(base: &[(&str, &str)], change: &[(&str, &str)]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("thrum-trust-{}", uuid::Uuid::new_v4()));
        let (bare, seed, clone) = (root.join("r.git"), root.join("seed"), root.join("clone"));
        std::fs::create_dir_all(&seed).unwrap();
        sh(&root, &["init", "-q", "--bare", "-b", "main", "r.git"]);
        sh(&seed, &["init", "-q", "-b", "main"]);
        for (path, text) in base {
            write(&seed, path, text);
        }
        sh(&seed, &["add", "-A"]);
        sh(&seed, &["commit", "-q", "-m", "base"]);
        sh(&seed, &["checkout", "-q", "-b", "thrum/ex-1"]);
        for (path, text) in change {
            if text.is_empty() {
                std::fs::remove_file(seed.join(path)).unwrap();
            } else {
                write(&seed, path, text);
            }
        }
        sh(&seed, &["add", "-A"]);
        sh(&seed, &["commit", "-q", "-m", "change"]);
        let url = format!("file://{}", bare.display());
        sh(&seed, &["push", "-q", &url, "main", "thrum/ex-1"]);
        sh(
            &root,
            &[
                "clone",
                "-q",
                "-b",
                "thrum/ex-1",
                &url,
                clone.to_str().unwrap(),
            ],
        );
        clone
    }

    #[tokio::test]
    async fn a_pull_requests_link_never_shows_the_file_it_points_at() {
        let clone = pull_request(&[("a", "1\n")], &[("a", "2\n")]);
        let secret = clone.parent().unwrap().join("secret");
        std::fs::write(&secret, "SECRET_TOKEN=abc123\n").unwrap();
        std::fs::create_dir_all(clone.join(FEATURES_DIR)).unwrap();
        for at in [commands::LIST, ".thrum/features/a.md"] {
            std::os::unix::fs::symlink(&secret, clone.join(at)).unwrap();
        }
        sh(&clone, &["add", "-A"]);
        sh(&clone, &["commit", "-q", "-m", "links"]);
        let found = crate::review::thrum_findings("repo", &clone, "main").await;
        assert!(
            found
                .iter()
                .any(|f| f.file == commands::LIST && f.severity == thrum_protocol::Severity::Major),
            "{found:#?}"
        );
        assert!(!format!("{found:?}").contains("abc123"), "{found:#?}");
        // What the work tree holds is not what is judged.
        std::fs::remove_dir_all(clone.join(DIR)).unwrap();
        assert_eq!(
            crate::review::thrum_findings("repo", &clone, "main").await,
            found
        );
        let _ = std::fs::remove_dir_all(clone.parent().unwrap());
    }

    #[tokio::test]
    async fn a_broken_thrum_folder_in_a_pull_request_is_a_major_finding() {
        let clone = pull_request(
            &[(".thrum/config.toml", "version = 1\n")],
            &[(".thrum/config.toml", "version = 2\n")],
        );
        let found = crate::review::thrum_findings("repo", &clone, "main").await;
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].severity, thrum_protocol::Severity::Major);
        assert_eq!(found[0].file, CONFIG);
        assert_eq!(
            found[0].problem,
            "The project interface does not hold: .thrum/config.toml: version: 2 is not a \
             version this runner reads; write 1."
        );
        let _ = std::fs::remove_dir_all(clone.parent().unwrap());
        // Untouched, an existing problem is not the pull request's to fix.
        let clone = pull_request(
            &[(".thrum/config.toml", "version = 2\n"), ("a", "1\n")],
            &[("a", "2\n")],
        );
        assert_eq!(
            crate::review::thrum_findings("repo", &clone, "main").await,
            Vec::new()
        );
        let _ = std::fs::remove_dir_all(clone.parent().unwrap());
    }
}
