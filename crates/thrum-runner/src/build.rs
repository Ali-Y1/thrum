//! The build station's side of the runner. Before the agent: each checkout is put
//! on the job's branch (the one it names: `thrum/<key>`, or `cairn/<key>` for an item filed by an
//! earlier version; continued when it is already on the remote) with the
//! approved spec written to `specs/<KEY>/spec.md`. After a passing agent: the spec is committed
//! where the agent did not, every repository that changed is pushed with an explicit refspec
//! (never with force, never to its default branch), and a draft pull request is opened on
//! GitHub. A part of a split item branches only its own repository; the others stay
//! as they were checked out, to read.
//!
//! A stacked part builds on its repository's `base`, the branch of the part below
//! it: a new branch starts from it, and the pull request targets it. When the base has commits
//! the part's branch lacks (the part is `behind`), the base is merged in first, with a merge
//! commit, never a rebase; a conflict ends the run for a person, and the agent never runs.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde_json::{Value, json};
use thrum_protocol::{Artifact, Job, Link, LinkKind, Repository, StationKind, Verdict};

use crate::agent::StationOutput;
use crate::run::RunnerConfig;

/// One repository the build works in.
#[derive(Debug, Clone)]
pub struct Workspace {
    pub name: String,
    pub dir: PathBuf,
    /// The commit the branch stood at before the runner and the agent changed it: a merge of
    /// the base counts as a change to push.
    pub start: String,
    pub default_branch: String,
    /// The branch the pull request targets: the repository's `base` for a stacked part, else
    /// its default branch.
    pub target: String,
    pub github: Option<String>,
    /// The runner merged this branch in before the agent ran (`origin/<branch>`).
    pub merged: Option<String>,
}

/// Merging a part's base into its branch stopped on conflicts: no agent guesses at them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub repository: String,
    pub branch: String,
    /// The branch merged in, without `origin/`.
    pub base: String,
    pub files: Vec<String>,
}

impl Conflict {
    /// The run's answer: a person resolves the merge, then runs the build again.
    pub fn handover(&self, key: &str) -> StationOutput {
        let files: Vec<String> = self.files.iter().map(|f| format!("- `{f}`")).collect();
        let (branch, base) = (&self.branch, &self.base);
        StationOutput {
            verdict: Verdict::NeedsHuman,
            summary: format!(
                "Merging {base} into {branch} in {} conflicts in {} file(s); a person resolves \
                 it, then the build runs again.",
                self.repository,
                self.files.len()
            ),
            body: format!(
                "## Handover\n\n{branch} is behind {base}: the part it stacks on got new \
                 commits. The runner merges them in before the build, and in {} the merge \
                 conflicts in:\n\n{}\n\nThe agent did not run, and nothing was pushed: an \
                 agent does not guess at a conflict. Resolve it with a merge commit, never a \
                 rebase or a force push (the pull requests are published):\n\n```\n\
                 git fetch origin {base} {branch}\n\
                 git switch {branch}   # or: git switch -c {branch} origin/{branch}\n\
                 git merge --no-ff origin/{base}\n\
                 # resolve the files above, then\n\
                 git add -- <files>\n\
                 git commit --no-edit\n\
                 git push origin HEAD:refs/heads/{branch}\n\
                 ```\n\nThen run the build again: `thrumctl run {key} build`.\n",
                self.repository,
                files.join("\n")
            ),
            links: Vec::new(),
            reply: None,
            pull_request: None,
            parts: Vec::new(),
            next: None,
            decisions: Vec::new(),
            findings: Vec::new(),
            duplicate_of: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Prepared {
    pub branch: String,
    /// `specs/<KEY>/spec.md`, relative to each repository.
    pub spec_path: String,
    pub workspaces: Vec<Workspace>,
    /// A part's repository: the only one it changes.
    pub only: Option<String>,
    /// Merging the base stopped on conflicts: the agent does not run.
    pub conflict: Option<Conflict>,
}

impl Prepared {
    /// What the agent is told about its branch and the spec file.
    pub fn notes(&self) -> Vec<String> {
        let mut notes = self.branch_notes();
        notes.extend(self.stack_notes());
        notes
    }

    fn branch_notes(&self) -> Vec<String> {
        if let Some(repo) = &self.only {
            return vec![
                format!(
                    "This part changes {repo} only. It is checked out on the branch `{}`; \
                     commit there. The other repositories are there to read: change nothing \
                     in them. The runner pushes the branch and opens the draft pull request \
                     once you finish; do not push.",
                    self.branch
                ),
                format!(
                    "The approved spec, with this part's tasks first, is written to `{}` in \
                     {repo}. Commit it together with your changes.",
                    self.spec_path
                ),
            ];
        }
        vec![
            format!(
                "Every repository is checked out on the branch `{}`; commit there. The runner \
                 pushes it and opens the draft pull request once you finish; do not push.",
                self.branch
            ),
            format!(
                "The approved spec is written to `{}` in each repository. Commit it together \
                 with your changes in every repository you change.",
                self.spec_path
            ),
        ]
    }

    /// What the runner did to the branch before the agent: built it on a lower part's
    /// branch, merged that branch in.
    fn stack_notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        for w in &self.workspaces {
            if w.target != w.default_branch {
                notes.push(format!(
                    "{}: `{}` is built on `{}`, the branch of the part below this one, and its \
                     pull request targets it. That part's changes are already in your tree.",
                    w.name, self.branch, w.target
                ));
            }
            if let Some(merged) = &w.merged {
                notes.push(format!(
                    "{}: the runner merged `origin/{merged}` into `{}` with a merge commit \
                     before you started, because it had commits this branch lacked. Build on \
                     the merged tree; do not rebase, reset or amend.",
                    w.name, self.branch
                ));
            }
        }
        notes
    }
}

pub fn branch_of(job: &Job) -> String {
    job.item
        .branch
        .clone()
        // A `job/v2` names no branch: the board that sends one built on `cairn/<key>`, and
        // v2 keeps that meaning.
        .unwrap_or_else(|| format!("cairn/{}", job.item.key.to_string().to_lowercase()))
}

pub(crate) async fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let out = tokio::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .await?;
    anyhow::ensure!(
        out.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The spec staff approved, as the file the build commits.
fn spec_file(job: &Job, earlier: &[Artifact]) -> anyhow::Result<String> {
    let id = job
        .approved
        .get(&StationKind::Spec)
        .ok_or_else(|| anyhow::anyhow!("the build has no approved spec"))?;
    let spec = earlier
        .iter()
        .find(|a| a.id == *id)
        .ok_or_else(|| anyhow::anyhow!("the approved spec {id} could not be read"))?;
    let part = job
        .item
        .part_of
        .as_ref()
        .map(|p| {
            format!(
                "This branch is part {} of {} ({}): it does these tasks only, in {}.\n\n{}\n\n",
                p.number,
                p.parent,
                p.parent_title,
                p.repository,
                p.tasks.trim()
            )
        })
        .unwrap_or_default();
    Ok(format!(
        "# {}: {}\n\nThe specification staff approved in thrum (artifact {}, {}). The build \
         implements it on this branch.\n\n{part}{}\n",
        job.item.key,
        job.item.title,
        spec.id,
        spec.finished_at.format("%Y-%m-%d"),
        spec.body.trim()
    ))
}

pub async fn prepare(
    job: &Job,
    earlier: &[Artifact],
    checkouts: &[(Repository, PathBuf)],
) -> anyhow::Result<Prepared> {
    anyhow::ensure!(
        !checkouts.is_empty(),
        "the build station needs the repositories: run the runner with --checkout, and give \
         the item's project its repositories"
    );
    let branch = branch_of(job);
    let spec_path = format!("specs/{}/spec.md", job.item.key);
    let spec = spec_file(job, earlier)?;
    let only = job.item.part_of.as_ref().map(|p| p.repository.clone());
    let behind = job.item.part_of.as_ref().is_some_and(|p| p.behind);
    if let Some(repo) = &only {
        anyhow::ensure!(
            checkouts.iter().any(|(r, _)| r.name == *repo),
            "this part changes {repo}, which is not checked out: run the runner with \
             --checkout {repo}=<path>"
        );
    }
    let mut workspaces = Vec::new();
    let mut conflict = None;
    for (repo, dir) in checkouts {
        if only.as_ref().is_some_and(|o| *o != repo.name) {
            continue;
        }
        let head = git(dir, &["rev-parse", "--abbrev-ref", "origin/HEAD"])
            .await
            .unwrap_or_default();
        let default_branch = match head.strip_prefix("origin/") {
            Some(b) => b.to_owned(),
            None => git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).await?,
        };
        anyhow::ensure!(
            default_branch != branch,
            "{}: the default branch is {branch}; the build never works on it",
            repo.name
        );
        let base = repo
            .base
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(str::to_owned);
        if let Some(base) = &base {
            anyhow::ensure!(
                *base != branch,
                "{}: the job names {branch} as its own base; a part builds on the branch of \
                 the part below it",
                repo.name
            );
            fetch_branch(dir, base).await.with_context(|| {
                format!(
                    "{}: the base branch {base} (the part below this one) could not be fetched",
                    repo.name
                )
            })?;
        }
        let target = base.clone().unwrap_or_else(|| default_branch.clone());
        let remote = git(dir, &["ls-remote", "--heads", "origin", &branch]).await?;
        let exists = !remote.is_empty();
        if exists {
            fetch_branch(dir, &branch).await?;
            let tracking = format!("origin/{branch}");
            git(dir, &["checkout", "--quiet", "-b", &branch, &tracking]).await?;
        } else if base.is_some() {
            let from = format!("origin/{target}");
            git(dir, &["checkout", "--quiet", "-b", &branch, &from]).await?;
        } else {
            git(dir, &["checkout", "--quiet", "-b", &branch]).await?;
        }
        let start = git(dir, &["rev-parse", "HEAD"]).await?;
        let mut merged = None;
        // An existing branch catches up with what it builds on: a stacked part with its base,
        // a part the board marked behind with its base or, once that part is merged, the
        // default branch. A plain item's branch is continued as it is.
        if exists && (base.is_some() || behind) {
            match merge_base_in(dir, &branch, &target).await? {
                Merge::UpToDate => {}
                Merge::Merged => merged = Some(target.clone()),
                Merge::Conflict(files) => {
                    conflict = Some(Conflict {
                        repository: repo.name.clone(),
                        branch: branch.clone(),
                        base: target.clone(),
                        files,
                    });
                }
            }
        }
        if conflict.is_none() {
            let file = dir.join(&spec_path);
            if let Some(parent) = file.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(&file, &spec).await?;
        }
        workspaces.push(Workspace {
            name: repo.name.clone(),
            dir: dir.clone(),
            start,
            default_branch,
            target,
            github: repo.github.clone(),
            merged,
        });
        if conflict.is_some() {
            break;
        }
    }
    Ok(Prepared {
        branch,
        spec_path,
        workspaces,
        only,
        conflict,
    })
}

/// Fetch `name` from the remote into `origin/<name>`, as deep as the clone (it is shallow, and
/// single-branch: only the default branch came with it). [`merge_base_in`] deepens it when a
/// merge needs more history.
pub(crate) async fn fetch_branch(dir: &Path, name: &str) -> anyhow::Result<()> {
    let refspec = format!("+refs/heads/{name}:refs/remotes/origin/{name}");
    let depth = format!("--depth={CLONE_DEPTH}");
    git(dir, &["fetch", "--quiet", &depth, "origin", &refspec]).await?;
    Ok(())
}

/// How deep the runner clones (`git clone --depth`), and fetches the branches it builds on.
pub const CLONE_DEPTH: u32 = 50;

/// How far a shallow clone is deepened, step by step, when two branches share no commit in
/// it: a merge needs their merge base. After the last step it is unshallowed, so a merge never
/// fails for want of history, and a stack forked only lately costs one shallow fetch.
const DEEPEN_STEPS: [&str; 3] = ["--deepen=200", "--deepen=1000", "--unshallow"];

#[derive(Debug, PartialEq, Eq)]
enum Merge {
    UpToDate,
    Merged,
    Conflict(Vec<String>),
}

/// Merge `origin/<target>` into the checked-out `branch` when it has commits the branch
/// lacks: `git merge --no-ff`, never a rebase. On conflicts the merge is aborted and the
/// conflicting files are named.
async fn merge_base_in(dir: &Path, branch: &str, target: &str) -> anyhow::Result<Merge> {
    let theirs = format!("origin/{target}");
    let refspecs = [branch, target].map(|b| format!("+refs/heads/{b}:refs/remotes/origin/{b}"));
    let mut deepened = DEEPEN_STEPS.iter();
    loop {
        if git(dir, &["merge-base", "HEAD", &theirs]).await.is_ok() {
            break;
        }
        let shallow = git(dir, &["rev-parse", "--is-shallow-repository"]).await? == "true";
        match deepened.next() {
            Some(step) if shallow => {
                let mut args = vec!["fetch", "--quiet", step, "origin"];
                args.extend(refspecs.iter().map(String::as_str));
                git(dir, &args).await?;
            }
            _ => anyhow::bail!(
                "{branch} and {theirs} share no history: it cannot be merged in; a person \
                 looks at the branches"
            ),
        }
    }
    if git(dir, &["merge-base", "--is-ancestor", &theirs, "HEAD"])
        .await
        .is_ok()
    {
        return Ok(Merge::UpToDate);
    }
    let mut args: Vec<&str> = Vec::new();
    if git(dir, &["config", "user.email"]).await.is_err() {
        args.extend([
            "-c",
            "user.name=thrum build station",
            "-c",
            "user.email=thrum@invalid",
        ]);
    }
    args.extend(["merge", "--quiet", "--no-ff", "--no-edit", &theirs]);
    if git(dir, &args).await.is_ok() {
        return Ok(Merge::Merged);
    }
    let files = git(dir, &["diff", "--name-only", "--diff-filter=U"])
        .await
        .unwrap_or_default();
    let _ = git(dir, &["merge", "--abort"]).await;
    let files: Vec<String> = files.lines().map(str::to_owned).collect();
    anyhow::ensure!(
        !files.is_empty(),
        "merging {theirs} into {branch} failed, with no conflicting file named"
    );
    Ok(Merge::Conflict(files))
}

/// Commit the spec where the agent left it out; returns whether the repository changed.
async fn settle(w: &Workspace, spec_path: &str, key: &str) -> anyhow::Result<bool> {
    let ahead: u64 = git(
        &w.dir,
        &["rev-list", "--count", &format!("{}..HEAD", w.start)],
    )
    .await?
    .parse()?;
    let spec_open = !git(&w.dir, &["status", "--porcelain", "--", spec_path])
        .await?
        .is_empty();
    if ahead == 0 {
        // Nothing of the item's work landed here: leave the repository as it was.
        if spec_open {
            let _ = tokio::fs::remove_file(w.dir.join(spec_path)).await;
        }
        return Ok(false);
    }
    if spec_open {
        let has_identity = git(&w.dir, &["config", "user.email"]).await.is_ok();
        let mut args: Vec<String> = Vec::new();
        if !has_identity {
            args.extend(
                [
                    "-c",
                    "user.name=thrum build station",
                    "-c",
                    "user.email=thrum@invalid",
                ]
                .map(str::to_owned),
            );
        }
        git(&w.dir, &["add", "--", spec_path]).await?;
        args.extend([
            "commit".to_owned(),
            "--quiet".to_owned(),
            "-m".to_owned(),
            format!("docs(specs): record the spec of {key}"),
            "-m".to_owned(),
            "The specification staff approved in thrum, which this branch implements.".to_owned(),
        ]);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        git(&w.dir, &refs).await?;
    }
    Ok(true)
}

async fn open_pull_request(
    cfg: &RunnerConfig,
    github: &str,
    token: &str,
    branch: &str,
    base: &str,
    title: &str,
    body: &str,
) -> anyhow::Result<String> {
    let http = reqwest::Client::builder()
        .user_agent("thrum-runner")
        .build()?;
    let api = cfg.github_api.trim_end_matches('/');
    let res = http
        .post(format!("{api}/repos/{github}/pulls"))
        .bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .json(&json!({ "title": title, "head": branch, "base": base, "body": body, "draft": true }))
        .send()
        .await?;
    let status = res.status();
    let answer: Value = res.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        if let Some(url) = answer["html_url"].as_str() {
            return Ok(url.to_owned());
        }
    }
    if status == reqwest::StatusCode::UNPROCESSABLE_ENTITY {
        // Opened by an earlier run: the same branch has one already.
        let owner = github.split_once('/').map_or(github, |(o, _)| o);
        let open: Value = http
            .get(format!("{api}/repos/{github}/pulls"))
            .query(&[
                ("head", format!("{owner}:{branch}")),
                ("state", "open".to_owned()),
            ])
            .bearer_auth(token)
            .header("accept", "application/vnd.github+json")
            .send()
            .await?
            .json()
            .await?;
        if let Some(url) = open[0]["html_url"].as_str() {
            return Ok(url.to_owned());
        }
    }
    anyhow::bail!("GitHub answered {status} to the pull request: {answer}")
}

/// The pull request's title: the agent's, else `KEY: title`. A part in a stack starts it with
/// its place there, `[api 2/2]`, unless the agent's title already does.
pub fn pull_request_title(job: &Job, out: &StationOutput) -> String {
    let asked = out
        .pull_request
        .as_ref()
        .map(|pr| pr.title.trim().to_owned())
        .filter(|t| !t.is_empty());
    let place = job
        .item
        .part_of
        .as_ref()
        .and_then(|p| p.stack.map(|s| (p.repository.as_str(), s)));
    match place {
        Some((repository, stack)) => {
            let title = asked.unwrap_or_else(|| job.item.title.trim().to_owned());
            if has_stack_prefix(&title) {
                title
            } else {
                format!("[{repository} {}/{}] {title}", stack.index, stack.size)
            }
        }
        None => asked.unwrap_or_else(|| format!("{}: {}", job.item.key, job.item.title)),
    }
}

/// Whether `title` starts with a stack place, `[api 2/2]` or `[2/2]`.
fn has_stack_prefix(title: &str) -> bool {
    let Some(inner) = title
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .map(|(inner, _)| inner)
    else {
        return false;
    };
    let Some((index, size)) = inner
        .split_whitespace()
        .last()
        .and_then(|place| place.split_once('/'))
    else {
        return false;
    };
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    number(index) && number(size)
}

/// After the agent: push what changed and open the draft pull requests. A failed or unsure
/// agent pushes nothing.
pub async fn publish(
    cfg: &RunnerConfig,
    job: &Job,
    prepared: &Prepared,
    mut out: StationOutput,
) -> StationOutput {
    if out.verdict != Verdict::Pass {
        return out;
    }
    let key = job.item.key.to_string();
    let title = pull_request_title(job, &out);
    let described = out
        .pull_request
        .as_ref()
        .map(|pr| pr.body.trim().to_owned())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| out.summary.trim().to_owned());
    let body = format!(
        "{described}\n\n---\nthrum item {key}: {}. The approved spec is `{}`.\n\nOpened as a draft \
         by the thrum build station; a person reviews and merges.",
        job.item.title, prepared.spec_path
    );
    let mut opened: Vec<Link> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for w in &prepared.workspaces {
        let changed = match settle(w, &prepared.spec_path, &key).await {
            Ok(changed) => changed,
            Err(e) => return failed(out, &format!("{}: {e:#}", w.name)),
        };
        if !changed {
            continue;
        }
        let left = git(&w.dir, &["status", "--porcelain"])
            .await
            .unwrap_or_default();
        if !left.is_empty() {
            notes.push(format!(
                "{}: changes left uncommitted were not pushed:\n\n```\n{left}\n```",
                w.name
            ));
        }
        let refspec = format!("HEAD:refs/heads/{}", prepared.branch);
        if let Err(e) = git(&w.dir, &["push", "--quiet", "origin", &refspec]).await {
            return failed(
                out,
                &format!("{}: pushing {} failed: {e:#}", w.name, prepared.branch),
            );
        }
        match (&w.github, &cfg.github_token) {
            (Some(github), Some(token)) => {
                match open_pull_request(
                    cfg,
                    github,
                    token,
                    &prepared.branch,
                    &w.target,
                    &title,
                    &body,
                )
                .await
                {
                    Ok(url) => match url.parse() {
                        Ok(url) => opened.push(Link {
                            kind: LinkKind::PullRequest,
                            url,
                            title: Some(title.clone()),
                        }),
                        Err(e) => notes.push(format!("{}: GitHub gave {url}: {e}", w.name)),
                    },
                    Err(e) => notes.push(format!(
                        "{}: branch {} pushed; the pull request could not be opened: {e:#}",
                        w.name, prepared.branch
                    )),
                }
            }
            _ => notes.push(format!(
                "{}: branch {} pushed; no pull request opened (the repository has no GitHub \
                 name, or this runner no THRUM_GITHUB_TOKEN)",
                w.name, prepared.branch
            )),
        }
    }
    if opened.is_empty() {
        let reason = if notes.is_empty() {
            "The agent said it was done, but no repository changed.".to_owned()
        } else {
            notes.join("\n\n")
        };
        out.verdict = Verdict::NeedsHuman;
        out.summary = "The build pushed no pull request; a person takes it from here.".to_owned();
        out.body = format!("{}\n\n## Handover\n\n{reason}\n", out.body.trim());
        return out;
    }
    let list: Vec<String> = opened.iter().map(|l| format!("- {}", l.url)).collect();
    out.body = format!(
        "{}\n\n## Pull requests\n\n{}\n",
        out.body.trim(),
        list.join("\n")
    );
    if !notes.is_empty() {
        out.body = format!("{}\n## Notes\n\n{}\n", out.body, notes.join("\n\n"));
    }
    // The pull requests a build answers with are the ones the runner opened: an agent that
    // names another (a stacked part's base, say) would link it to the item as its own.
    out.links.retain(|l| l.kind != LinkKind::PullRequest);
    out.links
        .extend(opened.into_iter().map(|l| crate::agent::OutputLink {
            kind: l.kind,
            url: l.url.to_string(),
            title: l.title,
        }));
    out
}

fn failed(mut out: StationOutput, reason: &str) -> StationOutput {
    out.verdict = Verdict::Error;
    out.summary = "The build could not publish its work; see the error.".to_owned();
    out.body = format!("## Error\n\n{reason}\n");
    out.links.clear();
    out.decisions.clear();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stack_place_is_seen_once() {
        for t in ["[api 2/2] feat(x): y", "[2/2] y", "[acme-api 10/12] fix"] {
            assert!(has_stack_prefix(t), "{t}");
        }
        for t in [
            "feat(x): y",
            "[api] y",
            "[api 2/] y",
            "[api a/2] y",
            "x [api 1/2]",
        ] {
            assert!(!has_stack_prefix(t), "{t}");
        }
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

    /// A branch forked from main further back than the clone's depth: the merge base is not
    /// in the shallow clone until it is deepened.
    #[tokio::test]
    async fn a_merge_deepens_a_shallow_clone_until_the_branches_meet() {
        let root = std::env::temp_dir().join(format!("thrum-deepen-{}", uuid::Uuid::new_v4()));
        let (bare, seed, clone) = (root.join("r.git"), root.join("seed"), root.join("clone"));
        std::fs::create_dir_all(&seed).unwrap();
        sh(&root, &["init", "-q", "--bare", "-b", "main", "r.git"]);
        sh(&seed, &["init", "-q", "-b", "main"]);
        sh(
            &seed,
            &["commit", "-q", "--allow-empty", "-m", "fork point"],
        );
        sh(&seed, &["checkout", "-q", "-b", "lower"]);
        std::fs::write(seed.join("lower.txt"), "lower\n").unwrap();
        sh(&seed, &["add", "lower.txt"]);
        sh(&seed, &["commit", "-q", "-m", "lower"]);
        sh(&seed, &["checkout", "-q", "main"]);
        for n in 0..(CLONE_DEPTH + 10) {
            sh(
                &seed,
                &["commit", "-q", "--allow-empty", "-m", &format!("main {n}")],
            );
        }
        let url = format!("file://{}", bare.display());
        sh(&seed, &["push", "-q", &url, "main", "lower"]);
        let depth = CLONE_DEPTH.to_string();
        sh(
            &root,
            &[
                "clone",
                "-q",
                "--depth",
                &depth,
                &url,
                clone.to_str().unwrap(),
            ],
        );
        fetch_branch(&clone, "lower").await.unwrap();
        sh(&clone, &["checkout", "-q", "-b", "lower", "origin/lower"]);
        assert!(
            git(&clone, &["merge-base", "HEAD", "origin/main"])
                .await
                .is_err(),
            "no merge base in the shallow clone"
        );

        let merged = merge_base_in(&clone, "lower", "main").await.unwrap();
        assert_eq!(merged, Merge::Merged);
        let parents = git(&clone, &["rev-list", "--parents", "-n", "1", "HEAD"])
            .await
            .unwrap();
        assert_eq!(parents.split_whitespace().count(), 3, "a merge commit");
        assert_eq!(
            merge_base_in(&clone, "lower", "main").await.unwrap(),
            Merge::UpToDate
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
