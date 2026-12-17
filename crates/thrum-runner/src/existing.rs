//! Work that may already exist for an item, for the triage and the plan.
//!
//! Before the agent runs, the runner looks in each of the item's repositories for what someone
//! may already have started: the open pull requests whose title, body or branch carries one of
//! the item's keys (its own, its part's parent's, the Jira key it was imported with) or that
//! the item links already, the
//! remote branches whose name carries one, and the other open pull requests by title, for the
//! agent to judge a match by subject. The agent reads it as a section of its prompt; it has no
//! git or GitHub of its own, and a checkout is a shallow clone of the default branch only, so
//! the head of each pull request and branch found is checked out beside it (a detached
//! worktree, `<repository>@pr-<n>` or `<repository>@<branch>`) for the agent to read, with the
//! files each pull request changes as GitHub lists them.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use thrum_protocol::{Job, LinkKind, Repository};

use crate::build::{CLONE_DEPTH, git};
use crate::run::RunnerConfig;

/// Open pull requests read per repository: one page.
const PAGE: usize = 100;
/// Open pull requests listed by title only, per repository, newest first.
const MAX_OTHERS: usize = 30;
/// Pull requests and branches found whose head is checked out, per repository.
const MAX_HEADS: usize = 3;

/// The item's keys a pull request or a branch may carry: its own, its parent's for a part,
/// and the Jira key it was imported with (`jira_key` in its context).
pub fn keys(job: &Job) -> Vec<String> {
    let item = &job.item;
    let mut keys = vec![item.key.to_string()];
    if let Some(part) = &item.part_of {
        keys.push(part.parent.to_string());
    }
    if let Some(jira) = item.context.get("jira_key") {
        keys.push(jira.trim().to_owned());
    }
    keys.retain(|k| !k.is_empty());
    keys.dedup();
    keys
}

/// Whether `text` carries `key` as a whole key, in any case: `OPS-685` in `fix/OPS-685-form` or
/// `ops-685`, never in `OPS-6850` or `XOPS-685`.
pub fn mentions(text: &str, key: &str) -> bool {
    let text = text.to_lowercase();
    let key = key.to_lowercase();
    let word = |c: char| c.is_ascii_alphanumeric();
    let mut from = 0;
    while let Some(at) = text[from..].find(&key) {
        let start = from + at;
        let end = start + key.len();
        let before = text[..start].chars().next_back();
        let after = text[end..].chars().next();
        // A dot continues a key (`AC-1` is not `AC-1.2`'s), unless it ends a sentence.
        let continues =
            |c: char| word(c) || (c == '.' && text[end + 1..].chars().next().is_some_and(word));
        if !before.is_some_and(word) && !after.is_some_and(continues) {
            return true;
        }
        from = start + 1;
        while !text.is_char_boundary(from) {
            from += 1;
        }
    }
    false
}

/// An open pull request as GitHub lists it, the fields read here.
#[derive(Debug, Clone, Deserialize)]
pub struct Pull {
    pub number: u64,
    pub html_url: String,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    pub head: PullHead,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PullHead {
    #[serde(rename = "ref")]
    pub branch: String,
}

#[derive(Debug, Deserialize)]
struct PullFile {
    filename: String,
}

/// Where a found pull request's or branch's head is, for the agent to read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Head {
    /// Beyond [`MAX_HEADS`]: not checked out.
    #[default]
    NotTried,
    At(PathBuf),
    Failed(String),
}

/// An open pull request carrying one of the item's keys.
#[derive(Debug, Clone)]
pub struct FoundPull {
    pub pull: Pull,
    /// The key it carries; `None` for a pull request the item links already.
    pub key: Option<String>,
    /// The files it changes, when GitHub listed them; `true` when there are more.
    pub files: Option<(Vec<String>, bool)>,
    pub head: Head,
}

/// A remote branch carrying one of the item's keys, with no listed pull request on it.
#[derive(Debug, Clone)]
pub struct FoundBranch {
    pub name: String,
    pub head: Head,
}

/// What one repository holds that may be the item's work.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub repository: String,
    /// Open pull requests carrying a key.
    pub pulls: Vec<FoundPull>,
    /// Remote branches carrying a key that no listed pull request is on.
    pub branches: Vec<FoundBranch>,
    /// The other open pull requests, newest first.
    pub others: Vec<Pull>,
    /// What could not be searched, and why.
    pub missed: Vec<String>,
}

/// The pull requests carrying a key (in its title, body or branch) or linked to the item
/// already (by URL), the rest by title.
pub fn sort_pulls(found: &mut Found, pulls: Vec<Pull>, keys: &[String], linked: &[String]) {
    for p in pulls {
        let text = [
            p.title.as_str(),
            p.body.as_deref().unwrap_or(""),
            &p.head.branch,
        ];
        let key = keys.iter().find(|k| text.iter().any(|t| mentions(t, k)));
        if key.is_some() || linked.contains(&p.html_url) {
            found.pulls.push(FoundPull {
                key: key.cloned(),
                pull: p,
                files: None,
                head: Head::NotTried,
            });
        } else if found.others.len() < MAX_OTHERS {
            found.others.push(p);
        }
    }
}

/// The branches of `git ls-remote --heads` carrying a key, but not one a listed pull request
/// is on.
pub fn sort_branches(found: &mut Found, heads: &str, keys: &[String]) {
    for line in heads.lines() {
        let Some(name) = line
            .split_whitespace()
            .nth(1)
            .and_then(|r| r.strip_prefix("refs/heads/"))
        else {
            continue;
        };
        let carries = keys.iter().any(|k| mentions(name, k));
        let listed = found.pulls.iter().any(|f| f.pull.head.branch == name);
        if carries && !listed {
            found.branches.push(FoundBranch {
                name: name.to_owned(),
                head: Head::NotTried,
            });
        }
    }
}

/// The prompt's section on what already exists, or nothing when no repository was searched.
pub fn section(keys: &[String], found: &[Found]) -> String {
    if found.is_empty() {
        return String::new();
    }
    let mut p = String::new();
    let _ = writeln!(
        p,
        "## Work that may already exist\n\nThe runner searched each repository for open pull \
         requests and branches carrying {}, before you started. Someone may have started this \
         item before it reached the board.\n",
        keys.iter()
            .map(|k| format!("`{k}`"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    for f in found {
        let _ = writeln!(p, "### {}\n", f.repository);
        if f.pulls.is_empty() && f.branches.is_empty() {
            let _ = writeln!(p, "No open pull request or branch carries a key.");
        }
        for FoundPull {
            pull,
            key,
            files,
            head,
        } in &f.pulls
        {
            let _ = writeln!(
                p,
                "- Pull request #{} {}{}: {} (branch `{}`{}; {}){}",
                pull.number,
                pull.html_url,
                if pull.draft { ", draft" } else { "" },
                pull.title.trim(),
                pull.head.branch,
                pull.created_at
                    .as_deref()
                    .and_then(|c| c.get(..10))
                    .map(|d| format!(", opened {d}"))
                    .unwrap_or_default(),
                key.as_ref().map_or_else(
                    || "linked to the item".to_owned(),
                    |k| format!("carries `{k}`")
                ),
                head_text(head),
            );
            if let Some((files, more)) = files {
                let _ = writeln!(
                    p,
                    "  - Changes {}{}",
                    files
                        .iter()
                        .map(|f| format!("`{f}`"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    if *more { ", and more" } else { "" }
                );
            }
        }
        for b in &f.branches {
            let _ = writeln!(
                p,
                "- Branch `{}`, with no open pull request{}",
                b.name,
                head_text(&b.head)
            );
        }
        if !f.others.is_empty() {
            let _ = writeln!(
                p,
                "\nThe other open pull requests, by title, in case one is this item's work \
                 under another name:\n"
            );
            for o in &f.others {
                let _ = writeln!(
                    p,
                    "- #{} {} (`{}`)",
                    o.number,
                    o.title.trim(),
                    o.head.branch
                );
            }
        }
        for m in &f.missed {
            let _ = writeln!(p, "\nNot searched: {m}. Say so in your answer.");
        }
        p.push('\n');
    }
    p
}

fn head_text(head: &Head) -> String {
    match head {
        Head::NotTried => String::new(),
        Head::At(dir) => format!("; its head is checked out at {}, to read", dir.display()),
        Head::Failed(e) => format!("; its head could not be checked out ({e})"),
    }
}

/// Search each checked-out repository: its remote's branches, and its open pull requests on
/// GitHub when it has a GitHub name and the runner a token.
pub async fn search(
    cfg: &RunnerConfig,
    job: &Job,
    checkouts: &[(Repository, PathBuf)],
) -> Vec<Found> {
    let keys = keys(job);
    let linked: Vec<String> = job
        .item
        .links
        .iter()
        .filter(|l| l.kind == LinkKind::PullRequest)
        .map(|l| l.url.to_string())
        .collect();
    let token = crate::review::token(cfg).await;
    let http = reqwest::Client::builder()
        .user_agent("thrum-runner")
        .build()
        .ok();
    let mut all = Vec::new();
    for (repo, dir) in checkouts {
        let mut found = Found {
            repository: repo.name.clone(),
            ..Found::default()
        };
        match (repo.github.as_deref(), token.as_deref(), http.as_ref()) {
            (Some(github), Some(token), Some(http)) => {
                match open_pulls(cfg, http, token, github).await {
                    Ok(pulls) => {
                        if pulls.len() == PAGE {
                            found
                                .missed
                                .push(format!("pull requests beyond the newest {PAGE} open ones"));
                        }
                        sort_pulls(&mut found, pulls, &keys, &linked);
                    }
                    Err(e) => found.missed.push(format!("its pull requests ({e:#})")),
                }
            }
            (None, ..) => found
                .missed
                .push("its pull requests (it has no GitHub name)".to_owned()),
            _ => found
                .missed
                .push("its pull requests (the runner has no GitHub token)".to_owned()),
        }
        match remote_heads(dir).await {
            Ok(heads) => sort_branches(&mut found, &heads, &keys),
            Err(e) => found.missed.push(format!("its branches ({e:#})")),
        }
        let beside = dir.parent().unwrap_or(dir);
        for f in found.pulls.iter_mut().take(MAX_HEADS) {
            let n = f.pull.number;
            if let (Some(github), Some(token), Some(http)) =
                (repo.github.as_deref(), token.as_deref(), http.as_ref())
            {
                f.files = pull_files(cfg, http, token, github, n).await.ok();
            }
            let target = beside.join(format!("{}@pr-{n}", repo.name));
            f.head = head(dir, &format!("refs/pull/{n}/head"), &target).await;
        }
        for b in found.branches.iter_mut().take(MAX_HEADS) {
            let target = beside.join(format!("{}@{}", repo.name, b.name.replace('/', "-")));
            b.head = head(dir, &format!("refs/heads/{}", b.name), &target).await;
        }
        all.push(found);
    }
    all
}

async fn remote_heads(dir: &Path) -> anyhow::Result<String> {
    git(dir, &["ls-remote", "--heads", "origin"]).await
}

/// Check `refspec` of the remote out at `target`, detached, beside the checkout `dir`.
async fn head(dir: &Path, refspec: &str, target: &Path) -> Head {
    let depth = format!("--depth={CLONE_DEPTH}");
    let target_text = target.display().to_string();
    let done = async {
        git(dir, &["fetch", "--quiet", &depth, "origin", refspec]).await?;
        git(
            dir,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                &target_text,
                "FETCH_HEAD",
            ],
        )
        .await
    };
    match done.await {
        Ok(_) => Head::At(target.to_path_buf()),
        Err(e) => Head::Failed(format!("{e:#}")),
    }
}

async fn pull_files(
    cfg: &RunnerConfig,
    http: &reqwest::Client,
    token: &str,
    github: &str,
    number: u64,
) -> anyhow::Result<(Vec<String>, bool)> {
    let files: Vec<PullFile> = get(
        http,
        token,
        &format!(
            "{}/repos/{github}/pulls/{number}/files?per_page={PAGE}",
            cfg.github_api.trim_end_matches('/')
        ),
    )
    .await?;
    let more = files.len() == PAGE;
    Ok((files.into_iter().map(|f| f.filename).collect(), more))
}

async fn open_pulls(
    cfg: &RunnerConfig,
    http: &reqwest::Client,
    token: &str,
    github: &str,
) -> anyhow::Result<Vec<Pull>> {
    let url = format!(
        "{}/repos/{github}/pulls?state=open&sort=created&direction=desc&per_page={PAGE}",
        cfg.github_api.trim_end_matches('/')
    );
    get(http, token, &url).await
}

async fn get<T: for<'de> Deserialize<'de>>(
    http: &reqwest::Client,
    token: &str,
    url: &str,
) -> anyhow::Result<T> {
    let res = http
        .get(url)
        .bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .send()
        .await?;
    anyhow::ensure!(
        res.status().is_success(),
        "GitHub answered {}",
        res.status()
    );
    Ok(res.json().await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull(number: u64, title: &str, body: &str, branch: &str) -> Pull {
        Pull {
            number,
            html_url: format!("https://github.com/example/web/pull/{number}"),
            title: title.to_owned(),
            body: Some(body.to_owned()),
            head: PullHead {
                branch: branch.to_owned(),
            },
            draft: false,
            created_at: Some("2026-10-14T09:00:00Z".to_owned()),
        }
    }

    #[test]
    fn a_key_is_mentioned_whole() {
        for (text, key, want) in [
            ("fix/OPS-685-account-form-from-party", "OPS-685", true),
            ("Fixes ops-685.", "OPS-685", true),
            ("(OPS-685)", "OPS-685", true),
            ("OPS-6850", "OPS-685", false),
            ("XOPS-685", "OPS-685", false),
            ("thrum/ac-30", "AC-30", true),
            ("thrum/ac-3", "AC-30", false),
            ("thrum/ac-30.1", "AC-30", false),
            ("AC-30.1 and AC-30", "AC-30", true),
            ("see AC-30. Then", "AC-30", true),
            ("ünïcode OPS-685 ü", "OPS-685", true),
            ("", "OPS-685", false),
        ] {
            assert_eq!(mentions(text, key), want, "{text:?} {key}");
        }
    }

    #[test]
    fn pull_requests_with_a_key_come_first_and_branches_not_twice() {
        let keys = vec!["AC-30".to_owned(), "OPS-685".to_owned()];
        let mut found = Found {
            repository: "web".to_owned(),
            ..Found::default()
        };
        sort_pulls(
            &mut found,
            vec![
                pull(241, "feat: invoices", "", "feat/invoices"),
                pull(
                    239,
                    "Account form from party",
                    "Jira: OPS-685",
                    "fix/account-form",
                ),
                pull(238, "fix: totals", "", "fix/OPS-6850"),
                pull(237, "chore", "", "thrum/ac-30"),
                pull(236, "the form, first try", "", "try/form"),
            ],
            &keys,
            &["https://github.com/example/web/pull/236".to_owned()],
        );
        let numbers: Vec<(u64, &str)> = found
            .pulls
            .iter()
            .map(|f| (f.pull.number, f.key.as_deref().unwrap_or("linked")))
            .collect();
        assert_eq!(numbers, [(239, "OPS-685"), (237, "AC-30"), (236, "linked")]);
        let others: Vec<u64> = found.others.iter().map(|o| o.number).collect();
        assert_eq!(others, [241, 238]);

        sort_branches(
            &mut found,
            "aaa\trefs/heads/main\nbbb\trefs/heads/thrum/ac-30\nccc\trefs/heads/wip/OPS-685-try\nddd\trefs/heads/fix/OPS-6850\n",
            &keys,
        );
        let branches: Vec<&str> = found.branches.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(branches, ["wip/OPS-685-try"]);
        found.pulls[0].files = Some((vec!["src/form.tsx".to_owned()], true));
        found.pulls[0].head = Head::At(PathBuf::from("/w/web@pr-239"));
        found.pulls[1].head = Head::Failed("no such ref".to_owned());

        let text = section(&keys, &[found]);
        assert!(
            text.starts_with("## Work that may already exist\n"),
            "{text}"
        );
        assert!(text.contains("`AC-30`, `OPS-685`"), "{text}");
        assert!(text.contains(
            "- Pull request #239 https://github.com/example/web/pull/239: Account form from party \
             (branch `fix/account-form`, opened 2026-10-14; carries `OPS-685`); its head is checked \
             out at /w/web@pr-239, to read\n  - Changes `src/form.tsx`, and more\n"
        ), "{text}");
        assert!(
            text.contains("carries `AC-30`); its head could not be checked out (no such ref)\n"),
            "{text}"
        );
        assert!(
            text.contains("(branch `try/form`, opened 2026-10-14; linked to the item)\n"),
            "{text}"
        );
        assert!(
            text.contains("- Branch `wip/OPS-685-try`, with no open pull request"),
            "{text}"
        );
        assert!(
            text.contains("- #241 feat: invoices (`feat/invoices`)"),
            "{text}"
        );
        assert!(!text.contains("Not searched"), "{text}");
    }

    #[test]
    fn nothing_found_and_nothing_searched_are_said() {
        let keys = vec!["AC-1".to_owned()];
        assert_eq!(section(&keys, &[]), "");
        let found = Found {
            repository: "api".to_owned(),
            missed: vec!["its pull requests (the runner has no GitHub token)".to_owned()],
            ..Found::default()
        };
        let text = section(&keys, &[found]);
        assert!(
            text.contains("### api\n\nNo open pull request or branch carries a key."),
            "{text}"
        );
        assert!(text.contains(
            "Not searched: its pull requests (the runner has no GitHub token). Say so in your answer."
        ), "{text}");
    }
}
