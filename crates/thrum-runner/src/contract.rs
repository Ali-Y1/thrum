//! The contract files of a pull request: the files it touches that its repository
//! names in `.thrum/contract-paths`, the ones that carry the repository's expensive contracts.
//! The list is read from the branch the pull request targets, never from its head, so a pull
//! request cannot take its own files off it; a change to the list itself is always one.
//!
//! The review is told them before it runs, and the runner makes sure the review's artifact
//! lists them under `## Read before merging`: staff read those files and the evidence, not the
//! whole diff, before they merge.
//!
//! The file holds one glob per line, matched against the repository-relative path of each
//! changed file, as `.gitignore` does: blank lines and lines starting with `#` are ignored; `*`
//! matches within one path segment, `?` one character of it, and `**` as a whole segment any
//! number of segments; a pattern without a `/` (other than a trailing one) matches at any depth,
//! one with a `/` from the repository's root (a leading `/` only anchors it); a pattern ending
//! in `/` matches what lies below that directory; and a pattern that names a directory matches
//! every file below it. No `!` negation and no `[…]` classes: such a line matches literally.

use std::fmt::Write as _;
use std::path::Path;

use crate::build::git;
use crate::tree;

/// Where a repository lists its contract files.
pub const LIST: &str = ".thrum/contract-paths";

/// The section of the review's artifact that lists them.
pub const SECTION: &str = "Read before merging";

/// The heading, inside [`SECTION`], of the rule files a pull request changes.
pub const PROCESS: &str = "Process files (not applied to this review)";

/// The globs of a `.thrum/contract-paths` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContractPaths {
    patterns: Vec<Pattern>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Pattern {
    /// Segments, `**` among them; an unanchored pattern starts with `**`.
    segments: Vec<String>,
    /// It ended in `/`: only what lies below the directory matches.
    dir_only: bool,
}

impl ContractPaths {
    /// The globs of `text`, one per line; blank lines and `#` comments are left out.
    pub fn parse(text: &str) -> ContractPaths {
        ContractPaths::parse_checked(text).0
    }

    /// The globs of `text`, and each line that names no path (its number from 1, and why).
    pub fn parse_checked(text: &str) -> (ContractPaths, Vec<(usize, String)>) {
        let mut patterns = Vec::new();
        let mut problems = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match Pattern::parse(line) {
                Some(p) => patterns.push(p),
                None => problems.push((n + 1, "names no path".to_owned())),
            }
        }
        (ContractPaths { patterns }, problems)
    }

    /// Whether `path` (repository-relative, `/`-separated) is a contract file.
    pub fn matches(&self, path: &str) -> bool {
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        self.patterns.iter().any(|p| p.matches(&segments))
    }
}

impl Pattern {
    fn parse(line: &str) -> Option<Pattern> {
        let dir_only = line.ends_with('/');
        let line = line.trim_end_matches('/');
        let anchored = line.starts_with('/') || line.contains('/');
        let mut segments: Vec<String> = line
            .split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if segments.is_empty() {
            return None;
        }
        if !anchored {
            segments.insert(0, "**".to_owned());
        }
        Some(Pattern { segments, dir_only })
    }

    /// The path matches, or one of the directories it lies in does.
    fn matches(&self, path: &[&str]) -> bool {
        let last = if self.dir_only {
            path.len().saturating_sub(1)
        } else {
            path.len()
        };
        (1..=last).any(|n| segments_match(&self.segments, &path[..n]))
    }
}

fn segments_match(pattern: &[String], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((first, rest)) if first == "**" => {
            (0..=path.len()).any(|skip| segments_match(rest, &path[skip..]))
        }
        Some((first, rest)) => match path.split_first() {
            Some((segment, below)) => glob(first, segment) && segments_match(rest, below),
            None => false,
        },
    }
}

/// `*` and `?` within one segment.
fn glob(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        match p.get(pi) {
            Some('*') => {
                star = Some((pi, ni));
                pi += 1;
            }
            Some(c) if *c == '?' || *c == n[ni] => {
                pi += 1;
                ni += 1;
            }
            _ => match star {
                Some((sp, sn)) => {
                    pi = sp + 1;
                    ni = sn + 1;
                    star = Some((sp, sn + 1));
                }
                None => return false,
            },
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// What the runner found for one pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// The contract files it touches, in the diff's order; none when it touches none.
    Touched(Vec<String>),
    /// The branch it targets has no `.thrum/contract-paths`, and it does not add one.
    NoList,
    /// The list or the diff could not be read: why.
    Unknown(String),
}

/// One pull request's contract files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractFiles {
    /// The repository's name in the org.
    pub repository: String,
    pub number: u64,
    pub found: Found,
    /// The rule files the pull request changes, which its review does not apply because they
    /// were taken from the default branch.
    pub process: Vec<String>,
}

/// The contract files of the pull request checked out at HEAD in `dir`, against
/// `origin/<base>`, the branch it targets. Never fails: a git error is [`Found::Unknown`].
pub async fn compute(dir: &Path, base: &str) -> Found {
    let target = format!("origin/{base}");
    let listed = match git(dir, &["ls-tree", "--name-only", &target, "--", LIST]).await {
        Ok(out) => !out.is_empty(),
        Err(e) => return Found::Unknown(format!("{e:#}")),
    };
    let paths = if listed {
        match git(dir, &["show", &format!("{target}:{LIST}")]).await {
            Ok(text) => ContractPaths::parse(&text),
            Err(e) => return Found::Unknown(format!("{e:#}")),
        }
    } else {
        ContractPaths::default()
    };
    let changed = match tree::changed(dir, &target).await {
        Ok(changed) => changed,
        Err(_) if !listed => return Found::NoList,
        Err(e) => return Found::Unknown(format!("{e:#}")),
    };
    let touched: Vec<String> = changed
        .iter()
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .filter(|p| p == LIST || paths.matches(p))
        .collect();
    if !listed && touched.is_empty() {
        Found::NoList
    } else {
        Found::Touched(touched)
    }
}

/// The contract files among `files` (a merge's conflicting ones): those a
/// `.thrum/contract-paths` on any of `refs` (`origin/main`, a stacked part's base) names, and
/// the list itself. A ref without a list adds nothing; why, when a list could not be read.
pub async fn among(dir: &Path, refs: &[String], files: &[String]) -> Result<Vec<String>, String> {
    let mut text = String::new();
    for r in refs {
        let listed = git(dir, &["ls-tree", "--name-only", r, "--", LIST])
            .await
            .map_err(|e| format!("{e:#}"))?;
        if listed.is_empty() {
            continue;
        }
        let list = git(dir, &["show", &format!("{r}:{LIST}")])
            .await
            .map_err(|e| format!("{e:#}"))?;
        text.push_str(&list);
        text.push('\n');
    }
    let paths = ContractPaths::parse(&text);
    Ok(files
        .iter()
        .filter(|f| *f == LIST || paths.matches(f))
        .cloned()
        .collect())
}

/// What one pull request's finding says when it lists no file.
fn state_text(found: &Found) -> Option<String> {
    match found {
        Found::Touched(files) if files.is_empty() => Some("none".to_owned()),
        Found::Touched(_) => None,
        Found::NoList => Some(format!("the repository has no `{LIST}`")),
        Found::Unknown(why) => Some(format!("unknown, the runner could not read them: {why}")),
    }
}

/// The list, one file per line; with several pull requests, under each one's name.
fn listing(contract: &[ContractFiles]) -> String {
    let mut out = String::new();
    let many = contract.len() > 1;
    for c in contract {
        if many {
            let _ = writeln!(out, "{}, pull request #{}:\n", c.repository, c.number);
        }
        match (&c.found, state_text(&c.found)) {
            (_, Some(state)) => {
                let _ = writeln!(out, "- {state}");
            }
            (Found::Touched(files), None) => {
                for f in files {
                    let _ = writeln!(out, "- `{f}`");
                }
            }
            _ => {}
        }
        if !c.process.is_empty() {
            let _ = writeln!(out, "\n{PROCESS}:\n");
            for f in &c.process {
                let _ = writeln!(out, "- `{f}`");
            }
        }
        if many {
            out.push('\n');
        }
    }
    out
}

/// What the review is told before it runs: the files, and what to write about them. Empty when
/// the runner checked out no pull request.
pub fn prompt_section(contract: &[ContractFiles]) -> String {
    if contract.is_empty() {
        return String::new();
    }
    format!(
        "## Contract files this pull request touches\n\nThe files the repository lists in \
         `{LIST}` (read from the branch the pull request targets, not from the pull request) that \
         the pull request changes. Staff read these files and your evidence before they merge, \
         not the whole diff. Write `## {SECTION}`: each file below, what the change does there, \
         and the one thing staff should check. With none, say so in one line.\n\n{}\n",
        listing(contract).trim_end()
    )
}

/// The files the runner listed that `text` does not name: contract files, then process files.
fn missing<'a>(contract: &'a [ContractFiles], text: &str) -> [Vec<(&'a str, &'a str)>; 2] {
    let left_out = |files: Vec<(&'a str, &'a str)>| -> Vec<(&'a str, &'a str)> {
        files.into_iter().filter(|(_, f)| !names(text, f)).collect()
    };
    let touched = contract
        .iter()
        .flat_map(|c| match &c.found {
            Found::Touched(files) => files
                .iter()
                .map(|f| (c.repository.as_str(), f.as_str()))
                .collect(),
            _ => Vec::new(),
        })
        .collect();
    let process = contract
        .iter()
        .flat_map(|c| {
            c.process
                .iter()
                .map(|f| (c.repository.as_str(), f.as_str()))
        })
        .collect();
    [left_out(touched), left_out(process)]
}

/// Whether `text` names the file at `path`, and not only a longer path that holds it.
fn names(text: &str, path: &str) -> bool {
    let of_a_path = |c: char| c.is_alphanumeric() || "/_-".contains(c);
    text.match_indices(path).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let mut after = text[at + path.len()..].chars();
        let longer = match after.next() {
            Some('.') => after.next().is_some_and(of_a_path),
            next => next.is_some_and(of_a_path),
        };
        !longer && !before.is_some_and(|c| of_a_path(c) || c == '.')
    })
}

/// Make sure `body` has a `## Read before merging` section that names every contract file the
/// runner found: the agent's own section stands, with the files it left out added at its end;
/// without one, the runner's list is appended. Unchanged when the runner checked out no pull
/// request.
pub fn read_before_merging(contract: &[ContractFiles], body: &str) -> String {
    if contract.is_empty() {
        return body.to_owned();
    }
    let Some((start, end)) = section_span(body, SECTION) else {
        return format!(
            "{}\n\n## {SECTION}\n\nThe contract files this pull request touches, as the \
             runner found them in `{LIST}`:\n\n{}\n",
            body.trim_end(),
            listing(contract).trim_end()
        );
    };
    let [touched, process] = missing(contract, &body[start..end]);
    if touched.is_empty() && process.is_empty() {
        return body.to_owned();
    }
    let many = contract.len() > 1;
    let mut added = String::new();
    for (heading, files) in [
        (format!("Also in `{LIST}`, not covered above:"), touched),
        (format!("{PROCESS}, not covered above:"), process),
    ] {
        if files.is_empty() {
            continue;
        }
        let _ = write!(added, "\n\n{heading}\n\n");
        for (repository, file) in files {
            if many {
                let _ = writeln!(added, "- {repository}: `{file}`");
            } else {
                let _ = writeln!(added, "- `{file}`");
            }
        }
        added.truncate(added.trim_end().len());
    }
    added.push('\n');
    let head = body[..end].trim_end();
    let tail = &body[end..];
    if tail.is_empty() {
        format!("{head}{added}")
    } else {
        format!("{head}{added}\n{tail}")
    }
}

/// The byte span of the text under the level-two heading `title` (after the heading's line, up
/// to the next level-two heading outside a fenced block, or the end).
fn section_span(body: &str, title: &str) -> Option<(usize, usize)> {
    let mut fence: Option<&str> = None;
    let mut start: Option<usize> = None;
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let here = offset;
        offset += line.len();
        let trimmed = line.trim_start();
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some("```");
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some("~~~");
            continue;
        }
        let Some(heading) = line.strip_prefix("## ") else {
            continue;
        };
        if start.is_some() {
            return start.map(|s| (s, here));
        }
        if heading.trim().trim_end_matches('#').trim_end() == title {
            start = Some(offset);
        }
    }
    start.map(|s| (s, body.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTED: &str = "\
# Authorization and tenancy
crates/egret-authorization/**
crates/*/src/**/routes.rs

# Ledger posting
**/ledger_service.rs
crates/egret-calc-core/

/Cargo.toml
*.sql
src/report?.rs
";

    fn paths() -> ContractPaths {
        ContractPaths::parse(LISTED)
    }

    #[test]
    fn comments_and_blank_lines_are_not_globs() {
        assert_eq!(paths().patterns.len(), 7);
        assert_eq!(
            ContractPaths::parse("# only a comment\n\n   \n"),
            ContractPaths::default()
        );
    }

    #[test]
    fn globs_match_as_gitignore_does() {
        let p = paths();
        for (path, contract) in [
            // `**` below a directory, at any depth.
            ("crates/egret-authorization/src/policy.rs", true),
            ("crates/egret-authorization/src/a/b/c.rs", true),
            ("crates/egret-authorizations/src/policy.rs", false),
            // `*` within one segment, `**` across any number, zero included.
            ("crates/egret-web/src/routes.rs", true),
            ("crates/egret-web/src/invoice/routes.rs", true),
            ("crates/egret-web/tests/routes.rs", false),
            ("crates/a/b/src/routes.rs", false),
            // A leading `**/`.
            ("ledger_service.rs", true),
            ("crates/egret-accounting/src/refund/ledger_service.rs", true),
            (
                "crates/egret-accounting/src/refund/ledger_service.rs.bak",
                false,
            ),
            // A trailing `/`: everything below the directory.
            ("crates/egret-calc-core/src/lib.rs", true),
            ("crates/egret-calc-core", false),
            // A leading `/` anchors a name to the root.
            ("Cargo.toml", true),
            ("crates/egret-web/Cargo.toml", false),
            // No `/`: the name at any depth.
            ("crates/egret-migrations/migrations/org/176_bsp.sql", true),
            ("schema.sql", true),
            ("schema.sqlite", false),
            // `?` is one character, never a `/`.
            ("src/report1.rs", true),
            ("src/report10.rs", false),
            ("src/reports.rs", true),
            ("README.md", false),
        ] {
            assert_eq!(p.matches(path), contract, "{path}");
        }
    }

    #[test]
    fn a_pattern_naming_a_directory_matches_what_lies_below_it() {
        let p = ContractPaths::parse("migrations\ndocs/decisions\n");
        assert!(p.matches("crates/egret-migrations/migrations/org/001.sql"));
        assert!(p.matches("migrations"));
        assert!(p.matches("docs/decisions/ADR-0057.md"));
        assert!(!p.matches("crates/docs/decisions/ADR-0057.md"), "anchored");
    }

    #[test]
    fn stars_backtrack_within_a_segment() {
        assert!(glob("*_service.rs", "ledger_service.rs"));
        assert!(glob("a*b*c", "aXbYbZc"));
        assert!(glob("*", ""));
        assert!(!glob("a*b", "aXc"));
        assert!(!glob("?", ""));
        assert!(glob("[x]", "[x]"), "no classes: literal");
    }

    fn found(repository: &str, number: u64, found: Found) -> ContractFiles {
        ContractFiles {
            repository: repository.to_owned(),
            number,
            found,
            process: Vec::new(),
        }
    }

    fn touched(files: &[&str]) -> Found {
        Found::Touched(files.iter().map(|f| (*f).to_owned()).collect())
    }

    const REVIEW: &str = "## Findings\nNone.\n\n## Contracts\nKept.";

    #[test]
    fn the_runner_appends_the_section_the_review_left_out() {
        let contract = [found("api", 12, touched(&["src/auth.rs", "m/001.sql"]))];
        let body = read_before_merging(&contract, REVIEW);
        assert_eq!(
            body,
            "## Findings\nNone.\n\n## Contracts\nKept.\n\n## Read before merging\n\nThe \
             contract files this pull request touches, as the runner found them in \
             `.thrum/contract-paths`:\n\n- `src/auth.rs`\n- `m/001.sql`\n"
        );
        // It validates: a review's required sections are all there, the new one is extra.
        assert!(thrum_protocol::body_sections(&body).ends_with(&[
            "Findings",
            "Contracts",
            "Read before merging"
        ]));
        // Once there, it is not added again.
        assert_eq!(read_before_merging(&contract, &body), body);
    }

    #[test]
    fn the_section_says_why_it_lists_nothing() {
        let none = read_before_merging(&[found("api", 12, touched(&[]))], REVIEW);
        assert!(
            none.ends_with("`.thrum/contract-paths`:\n\n- none\n"),
            "{none}"
        );
        let no_list = read_before_merging(&[found("api", 12, Found::NoList)], REVIEW);
        assert!(
            no_list.ends_with("- the repository has no `.thrum/contract-paths`\n"),
            "{no_list}"
        );
        let unknown = read_before_merging(
            &[found(
                "api",
                12,
                Found::Unknown("git show failed".to_owned()),
            )],
            REVIEW,
        );
        assert!(
            unknown.ends_with("- unknown, the runner could not read them: git show failed\n"),
            "{unknown}"
        );
        // No pull request checked out: nothing to say.
        assert_eq!(read_before_merging(&[], REVIEW), REVIEW);
    }

    #[test]
    fn the_reviews_own_section_stands_and_gets_what_it_left_out() {
        let contract = [
            found("api", 12, touched(&["src/auth.rs", "m/001.sql"])),
            found("web", 7, Found::NoList),
        ];
        let own = "## Findings\nNone.\n\n## Read before merging\n\n- `src/auth.rs`: the scope \
                   is now checked first; check the admin route.\n\n## Contracts\nKept.\n";
        let body = read_before_merging(&contract, own);
        assert_eq!(
            body,
            "## Findings\nNone.\n\n## Read before merging\n\n- `src/auth.rs`: the scope is now \
             checked first; check the admin route.\n\nAlso in `.thrum/contract-paths`, not \
             covered above:\n\n- api: `m/001.sql`\n\n## Contracts\nKept.\n"
        );
        // Last in the body, the files go at its end.
        let last =
            "## Findings\nNone.\n\n## Contracts\nKept.\n\n## Read before merging\n\nNothing.";
        assert_eq!(
            read_before_merging(&contract, last),
            format!(
                "{last}\n\nAlso in `.thrum/contract-paths`, not covered above:\n\n- api: \
                 `src/auth.rs`\n- api: `m/001.sql`\n"
            )
        );
        // Complete: unchanged.
        let complete = own.replace(
            "check the admin route.",
            "check the admin route. And `m/001.sql`.",
        );
        assert_eq!(read_before_merging(&contract, &complete), complete);
    }

    #[test]
    fn the_rule_files_a_pull_request_changes_are_listed_apart() {
        let mut api = found("api", 12, touched(&["src/auth.rs"]));
        api.process = vec![".claude/settings.json".to_owned(), "CLAUDE.md".to_owned()];
        let body = read_before_merging(std::slice::from_ref(&api), REVIEW);
        assert!(
            body.ends_with(
                "`.thrum/contract-paths`:\n\n- `src/auth.rs`\n\nProcess files (not applied to \
                 this review):\n\n- `.claude/settings.json`\n- `CLAUDE.md`\n"
            ),
            "{body}"
        );
        // The review's own section names the contract file only: the rule files are added.
        let own = "## Findings\nNone.\n\n## Read before merging\n\n- `src/auth.rs`: fine.\n";
        assert_eq!(
            read_before_merging(std::slice::from_ref(&api), own),
            format!(
                "{}\n\nProcess files (not applied to this review), not covered above:\n\n- \
                 `.claude/settings.json`\n- `CLAUDE.md`\n",
                own.trim_end()
            )
        );
        // A longer path that holds one does not name it.
        let own = "## Read before merging\n\n- `src/auth.rs`, `web/CLAUDE.md`, \
                   `.claude/settings.json`: fine.\n";
        assert!(
            read_before_merging(std::slice::from_ref(&api), own)
                .ends_with("not covered above:\n\n- `CLAUDE.md`\n")
        );
    }

    #[test]
    fn a_heading_in_a_fence_is_not_the_section() {
        let fenced = "## Findings\n```md\n## Read before merging\n```\n\n## Contracts\nKept.";
        let body = read_before_merging(&[found("api", 1, touched(&["a.rs"]))], fenced);
        assert!(body.ends_with("## Read before merging\n\nThe contract files this pull request touches, as the runner found them in `.thrum/contract-paths`:\n\n- `a.rs`\n"), "{body}");
    }

    #[test]
    fn the_prompt_lists_each_pull_requests_files() {
        assert_eq!(prompt_section(&[]), "");
        let one = prompt_section(&[found("api", 12, touched(&["src/auth.rs"]))]);
        assert!(
            one.starts_with("## Contract files this pull request touches\n\n"),
            "{one}"
        );
        assert!(one.contains("Write `## Read before merging`"), "{one}");
        assert!(one.ends_with("\n\n- `src/auth.rs`\n"), "{one}");
        let two = prompt_section(&[
            found("api", 12, touched(&["src/auth.rs"])),
            found("web", 7, touched(&[])),
        ]);
        assert!(
            two.ends_with(
                "api, pull request #12:\n\n- `src/auth.rs`\n\nweb, pull request #7:\n\n- none\n"
            ),
            "{two}"
        );
    }

    fn sh(dir: &Path, args: &[&str]) {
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
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    /// A clone on a pull request's head, its base fetched as `origin/main`.
    fn repository(base_list: Option<&str>, change: &[(&str, &str)]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("thrum-contract-{}", uuid::Uuid::new_v4()));
        let (bare, seed, clone) = (root.join("r.git"), root.join("seed"), root.join("clone"));
        std::fs::create_dir_all(&seed).unwrap();
        sh(&root, &["init", "-q", "--bare", "-b", "main", "r.git"]);
        sh(&seed, &["init", "-q", "-b", "main"]);
        write(&seed, "src/auth.rs", "fn check() {}\n");
        if let Some(list) = base_list {
            write(&seed, LIST, list);
        }
        sh(&seed, &["add", "-A"]);
        sh(&seed, &["commit", "-q", "-m", "base"]);
        sh(&seed, &["checkout", "-q", "-b", "thrum/ex-1"]);
        for (path, text) in change {
            write(&seed, path, text);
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
    async fn the_list_comes_from_the_branch_the_pull_request_targets() {
        // The pull request empties the list and changes a contract file: the base's list holds.
        let clone = repository(
            Some("# auth\nsrc/auth.rs\n"),
            &[
                ("src/auth.rs", "fn check() { /* skipped */ }\n"),
                (LIST, "# nothing here\n"),
                ("README.md", "hello\n"),
            ],
        );
        assert_eq!(
            compute(&clone, "main").await,
            touched(&[LIST, "src/auth.rs"]),
            "the list itself is always a contract file"
        );
        // A branch that is not there is an error, said, not a failure.
        match compute(&clone, "release").await {
            Found::Unknown(why) => assert!(why.contains("git ls-tree"), "{why}"),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(clone.parent().unwrap());
    }

    #[tokio::test]
    async fn without_a_list_the_runner_says_so() {
        let clone = repository(None, &[("src/auth.rs", "fn check() { 1 }\n")]);
        assert_eq!(compute(&clone, "main").await, Found::NoList);
        let _ = std::fs::remove_dir_all(clone.parent().unwrap());
        // A pull request that adds the list: the list is what staff read.
        let clone = repository(None, &[(LIST, "src/**\n")]);
        assert_eq!(compute(&clone, "main").await, touched(&[LIST]));
        let _ = std::fs::remove_dir_all(clone.parent().unwrap());
        // Nothing the list names is touched.
        let clone = repository(Some("migrations/\n"), &[("src/auth.rs", "x\n")]);
        assert_eq!(compute(&clone, "main").await, touched(&[]));
        let _ = std::fs::remove_dir_all(clone.parent().unwrap());
    }
}
