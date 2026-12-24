//! The build station's side of the runner. Before the agent: each checkout is put
//! on the job's branch (the one it names: `thrum/<key>`, or `cairn/<key>` for an item filed by an
//! earlier version; continued when it is already on the remote) with the
//! approved spec written to `specs/<KEY>/spec.md`. After a passing agent: the spec is committed
//! where the agent did not, every repository whose branch carries work is pushed with an
//! explicit refspec (never with force, never to its default branch), and a draft pull request is
//! opened on GitHub, or found again. A part of a split item branches only its own
//! repository; the others stay as they were checked out, to read.
//!
//! A build the board marks `fix_without_spec` fixes work built outside the board: there is no spec
//! to write or commit, and the item's branch, the pull request's,
//! must be on the remote. Any other build without an approved spec is refused.
//!
//! A branch catches up with what it builds on: its target, the default branch for an
//! item and the base for a stacked part, the branch of the part below it. A new branch
//! starts from the target; an existing one that lacks commits of the target merges it in first,
//! with a merge commit, never a rebase. A push the remote refuses because the branch moved there
//! during the run merges the moved branch in the same way and pushes once more.
//!
//! A merge that conflicts is the agent's to finish when the job says the project allows it and no
//! conflicting file is a contract file (`.thrum/contract-paths`): the merge stays in
//! progress, the agent's brief starts with it, and the runner checks the merge commit before it
//! pushes. Any other conflict ends the run for a person, the agent not running, nothing pushed.

use std::fmt::Write as _;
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
    pub default_branch: String,
    /// The branch the pull request targets: the repository's `base` for a stacked part, else
    /// its default branch.
    pub target: String,
    pub github: Option<String>,
    /// The runner merged this branch in before the agent ran (`origin/<branch>`).
    pub merged: Option<String>,
    /// The branch's head when the agent started: what it committed since is its run's work.
    pub head: String,
    /// The stopped run's work this run restored: its ref is deleted once the branch
    /// is pushed.
    pub restored: Option<String>,
}

/// A merge the runner started that stopped on conflicts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub repository: String,
    pub dir: PathBuf,
    pub branch: String,
    /// The branch merged in, without `origin/`: the target, or the branch itself when it moved
    /// on the remote during the run.
    pub base: String,
    /// The branch's head when the merge started and the commit merged in: the merge commit's
    /// two parents once it is done.
    pub ours: String,
    pub theirs: String,
    pub files: Vec<String>,
    /// The conflicting files the repository lists in `.thrum/contract-paths`, or why the
    /// runner could not tell.
    pub contract: Result<Vec<String>, String>,
    /// Found on pushing: the branch got commits on the remote while the agent worked.
    pub on_push: bool,
}

impl Conflict {
    /// No conflicting file is a contract file, as far as the runner can tell.
    pub fn outside_contracts(&self) -> bool {
        matches!(&self.contract, Ok(files) if files.is_empty())
    }

    /// Why a person resolves it, given whether the project lets the agent.
    fn why_a_person(&self, resolving: bool) -> String {
        match &self.contract {
            Ok(files) if !files.is_empty() => {
                let listed: Vec<String> = files.iter().map(|f| format!("`{f}`")).collect();
                format!(
                    "It touches contract files (`{}`), which a person resolves: {}.",
                    crate::contract::LIST,
                    listed.join(", ")
                )
            }
            Err(why) => format!(
                "The runner could not tell whether it touches a contract file, so a person \
                 resolves it: {why}."
            ),
            Ok(_) if !resolving => {
                "The project leaves merge conflicts to a person (`agent_resolves_conflicts` is \
                 off)."
                    .to_owned()
            }
            Ok(_) => "It touches no contract file, but another merge of this run needs a person, \
                      so the agent did not run."
                .to_owned(),
        }
    }

    /// The handover's paragraph on it: what conflicts, why a person resolves it, and how.
    fn handover_text(&self, why: &str) -> String {
        let files: Vec<String> = self.files.iter().map(|f| format!("- `{f}`")).collect();
        let (branch, base, repository) = (&self.branch, &self.base, &self.repository);
        if self.on_push {
            return format!(
                "In {repository}, pushing `{branch}` was refused: the branch got commits on the \
                 remote while this run worked (another run of this item may have pushed them), \
                 and merging them in conflicts in:\n\n{}\n\n{why}\n\nNothing of this run was \
                 pushed there, and its commits are not kept. The branch on the remote holds the \
                 other commits: look at them, then run the build again, which continues it.",
                files.join("\n")
            );
        }
        format!(
            "In {repository}, `{branch}` is behind `{base}`, and merging `origin/{base}` into it \
             conflicts in:\n\n{}\n\n{why}\n\nResolve it with a merge commit, never a rebase or a \
             force push (the pull requests are published):\n\n```\n\
             git fetch origin {base} {branch}\n\
             git switch {branch}   # or: git switch -c {branch} origin/{branch}\n\
             git merge --no-ff origin/{base}\n\
             # resolve the files above, then\n\
             git add -- <files>\n\
             git commit --no-edit\n\
             git push origin HEAD:refs/heads/{branch}\n\
             ```",
            files.join("\n")
        )
    }
}

/// The `## Handover` section for `conflicts`, each with why a person resolves it.
fn handover_section(conflicts: &[(&Conflict, String)], key: &str, agent_ran: bool) -> String {
    let parts: Vec<String> = conflicts
        .iter()
        .map(|(c, why)| c.handover_text(why))
        .collect();
    format!(
        "## Handover\n\n{}\n\n{}\n\nThen run the build again: `thrumctl run {key} build`.\n",
        if agent_ran {
            "The build's work in these repositories was not pushed: a merge needs a person."
        } else {
            "The agent did not run, and nothing was pushed: a merge needs a person."
        },
        parts.join("\n\n")
    )
}

fn handover_summary(conflicts: &[(&Conflict, String)]) -> String {
    match conflicts {
        [(c, _)] => format!(
            "Merging {} into {} in {} conflicts in {} file(s); a person resolves it, then the \
             build runs again.",
            c.base,
            c.branch,
            c.repository,
            c.files.len()
        ),
        _ => format!(
            "Merges in {} repositories conflict; a person resolves them, then the build runs \
             again.",
            conflicts.len()
        ),
    }
}

/// `out` held for a person: needs_human, with the handover after what the agent wrote.
fn held(mut out: StationOutput, conflicts: &[(&Conflict, String)], key: &str) -> StationOutput {
    out.verdict = Verdict::NeedsHuman;
    out.summary = handover_summary(conflicts);
    out.body = format!(
        "{}\n\n{}",
        out.body.trim(),
        handover_section(conflicts, key, true)
    );
    out.links.retain(|l| l.kind != LinkKind::PullRequest);
    out.pull_request = None;
    out.decisions.clear();
    out
}

#[derive(Debug, Clone)]
pub struct Prepared {
    pub branch: String,
    /// `specs/<KEY>/spec.md`, relative to each repository.
    pub spec_path: String,
    pub workspaces: Vec<Workspace>,
    /// A part's repository: the only one it changes.
    pub only: Option<String>,
    /// Merges that stopped on conflicts: the target's before the agent, the branch's own on
    /// pushing.
    pub conflicts: Vec<Conflict>,
    /// The job's project lets the agent resolve a conflict outside the contract files.
    pub resolving: bool,
    /// What the runner did with a stopped run's kept work, for the agent.
    pub kept: Vec<String>,
    /// The item has no approved spec: work built outside the board, sent back to be fixed. No spec
    /// file is written or committed.
    pub without_spec: bool,
}

impl Prepared {
    /// The agent finishes the merges: there are some, the project lets it, and none touches a
    /// contract file.
    pub fn agent_resolves(&self) -> bool {
        !self.conflicts.is_empty()
            && self.resolving
            && self.conflicts.iter().all(Conflict::outside_contracts)
    }

    /// The run's answer when a person resolves the merges before the agent: it does not run.
    pub fn handover(&self, key: &str) -> Option<StationOutput> {
        if self.conflicts.is_empty() || self.agent_resolves() {
            return None;
        }
        let why: Vec<(&Conflict, String)> = self
            .conflicts
            .iter()
            .map(|c| (c, c.why_a_person(self.resolving)))
            .collect();
        Some(StationOutput {
            verdict: Verdict::NeedsHuman,
            summary: handover_summary(&why),
            body: handover_section(&why, key, false),
            links: Vec::new(),
            reply: None,
            pull_request: None,
            parts: Vec::new(),
            next: None,
            decisions: Vec::new(),
            findings: Vec::new(),
            previous_findings: Vec::new(),
            duplicate_of: None,
            waits_for: Vec::new(),
            features: Vec::new(),
            feature_map: None,
            feature_results: None,
        })
    }

    /// What the agent is told first when it finishes merges: those before it ran, or
    /// (`on_push`) those pushing found; `beside`, it runs git as `git -C <checkout>`. Empty when
    /// it finishes none.
    pub fn merge_brief(&self, on_push: bool, beside: bool) -> String {
        let mine: Vec<&Conflict> = self
            .conflicts
            .iter()
            .filter(|c| c.on_push == on_push)
            .collect();
        if mine.is_empty() || !self.agent_resolves() {
            return String::new();
        }
        let mut s = if on_push {
            "# Pushing found new commits\n\nThe runner pushed your work and the remote refused \
             it: the branch got commits there while you worked (another run of this item may \
             have pushed them). The runner fetched them and merged them into your branch, and \
             the merge stopped on conflicts. It is in progress in the checkout.\n\n"
                .to_owned()
        } else {
            "# First: finish the merge\n\nBefore you started, the runner merged what your branch \
             builds on into it, because the branch was behind, and the merge stopped on \
             conflicts. It is still in progress in the checkout: finish it before the build's own \
             work.\n\n"
                .to_owned()
        };
        for c in &mine {
            let git = |command: &str| {
                if beside {
                    format!("git -C {} {command}", c.dir.display())
                } else {
                    format!("git {command}")
                }
            };
            let _ = writeln!(
                s,
                "- {}: `origin/{}` into `{}`. Finish it with `{}` for each file, then `{}`. The \
                 conflicting files:",
                c.repository,
                c.base,
                c.branch,
                git("add -- <file>"),
                git("commit --no-edit")
            );
            for f in &c.files {
                let _ = writeln!(s, "  - `{f}`");
            }
        }
        let _ = write!(
            s,
            "\nNone of them is a contract file (`{}`), so they are yours to resolve:\n\n\
             1. In each file, keep what both sides meant: the change the merged branch brought \
             and this branch's own, not one side over the other. When both cannot stand, do not \
             pick one: answer needs_human, naming the file and why.\n\
             2. Leave no conflict marker (`<<<<<<<`, `=======`, `>>>>>>>`).\n\
             3. Run the repository's gates on the merged tree.\n\
             4. Stage each file and finish the merge as shown above: one merge commit, with both \
             parents.\n\n\
             Never `git merge --abort`, `git rebase`, `git reset`, `git checkout` or `git \
             restore` of a side, `git commit --amend` or `git stash`. After you, the runner \
             checks that the merge commit is there with the merged branch as a parent and that \
             no marker is left in these files; otherwise a person takes the item, and nothing is \
             pushed.\n",
            crate::contract::LIST
        );
        if on_push {
            s.push_str(
                "\nThen answer again with your JSON object, as before and brought up to date: the \
                 runner checks the merge and pushes.\n",
            );
        }
        s
    }

    /// What the agent is told about its branch and the spec file.
    pub fn notes(&self) -> Vec<String> {
        let mut notes = self.branch_notes();
        notes.extend(self.stack_notes());
        notes.extend(self.kept.iter().cloned());
        notes
    }

    fn branch_notes(&self) -> Vec<String> {
        // Work built outside the board, sent back to be fixed.
        let no_spec = "This item was built outside the board and has no approved spec \
                      : there is no spec file and there are no Tasks. This run fixes \
                       what \"Feedback from review\" names, on the branch as it stands, with new \
                       commits on top; the contract and the pull requests under Links say what \
                       the work is. Do not redo or widen it."
            .to_owned();
        if let Some(repo) = &self.only {
            return vec![
                format!(
                    "This part changes {repo} only. It is checked out on the branch `{}`; \
                     commit there. The other repositories are there to read: change nothing \
                     in them. The runner pushes the branch and opens the draft pull request \
                     once you finish; do not push.",
                    self.branch
                ),
                if self.without_spec {
                    no_spec
                } else {
                    format!(
                        "The approved spec, with this part's tasks first, is written to `{}` \
                         in {repo}. Commit it together with your changes.",
                        self.spec_path
                    )
                },
            ];
        }
        vec![
            format!(
                "Every repository is checked out on the branch `{}`; commit there. The runner \
                 pushes it and opens the draft pull request once you finish; do not push.",
                self.branch
            ),
            if self.without_spec {
                no_spec
            } else {
                format!(
                    "The approved spec is written to `{}` in each repository. Commit it \
                     together with your changes in every repository you change.",
                    self.spec_path
                )
            },
        ]
    }

    /// What the runner did to the branch before the agent: built it on a lower part's
    /// branch, merged its target in.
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

/// Where a stopped build keeps its work for the next run of its branch: a ref outside
/// `refs/heads`, which no pull request, branch list or changelog reads.
pub fn unfinished_ref(branch: &str) -> String {
    format!("refs/thrum/unfinished/{branch}")
}

/// The subject of the one commit that holds what the agent left uncommitted; it never reaches
/// a branch.
const UNFINISHED_SUBJECT: &str = "thrum: unfinished work of";

/// Where the fetched kept work stands in a clone.
const KEPT_LOCAL: &str = "refs/thrum/kept";

/// The kept work of a stopped run, as restored into a clone.
#[derive(Debug, Clone)]
struct Kept {
    /// The ref on the remote.
    remote: String,
    /// Its commit of the agent's uncommitted changes, when it has one.
    changes: Option<String>,
}

/// Put a stopped run's commits on `branch` in `dir` when its kept work fits: there is some, and
/// the remote branch, when there is one, is in its history. What happened is said in `notes`.
async fn restore_commits(
    dir: &Path,
    name: &str,
    branch: &str,
    exists: bool,
    notes: &mut Vec<String>,
) -> Option<Kept> {
    let remote = unfinished_ref(branch);
    let listed = git(dir, &["ls-remote", "origin", &remote]).await.ok()?;
    if listed.is_empty() {
        return None;
    }
    let refspec = format!("+{remote}:{KEPT_LOCAL}");
    if let Err(e) = git(dir, &["fetch", "--quiet", "origin", &refspec]).await {
        notes.push(format!(
            "{name}: an earlier run of this branch stopped at its budget and kept its work at \
             `{remote}`, but it could not be fetched ({e:#}); you start from the branch as it is."
        ));
        return None;
    }
    let subject = git(dir, &["log", "-1", "--format=%s", KEPT_LOCAL])
        .await
        .unwrap_or_default();
    let changes = if subject.starts_with(UNFINISHED_SUBJECT) {
        git(dir, &["rev-parse", KEPT_LOCAL]).await.ok()
    } else {
        None
    };
    let committed = if changes.is_some() {
        format!("{KEPT_LOCAL}^")
    } else {
        KEPT_LOCAL.to_owned()
    };
    let tracking = format!("origin/{branch}");
    let fits = !exists
        || git(dir, &["merge-base", "--is-ancestor", &tracking, &committed])
            .await
            .is_ok();
    if !fits {
        notes.push(format!(
            "{name}: an earlier run of this branch stopped at its budget and kept its work at \
             `{remote}`, but `{branch}` moved on the remote since, so it was not restored; you \
             start from the branch as it is."
        ));
        return None;
    }
    if let Err(e) = git(dir, &["reset", "--quiet", "--hard", &committed]).await {
        notes.push(format!(
            "{name}: the kept work at `{remote}` could not be restored ({e:#}); you start from the \
             branch as it is."
        ));
        return None;
    }
    Some(Kept { remote, changes })
}

/// Bring back the kept run's uncommitted changes, uncommitted, unless a merge of the target
/// waits for the agent. The ref to delete once the branch is pushed, when everything came back.
async fn restore_changes(
    dir: &Path,
    name: &str,
    kept: &Kept,
    conflicted: bool,
    notes: &mut Vec<String>,
) -> Option<String> {
    let Some(changes) = &kept.changes else {
        notes.push(format!(
            "{name}: the run before this one stopped at its budget; its commits are on the branch \
             already (restored from `{}`). Carry on from there.",
            kept.remote
        ));
        return Some(kept.remote.clone());
    };
    if conflicted {
        notes.push(format!(
            "{name}: the run before this one stopped at its budget; its commits are on the branch, \
             and the changes it left uncommitted stay at `{}` (commit {}), not applied while the \
             merge waits for you.",
            kept.remote,
            short(changes)
        ));
        return None;
    }
    let applied = git(dir, &["cherry-pick", "--no-commit", changes]).await;
    if applied.is_err() {
        let _ = git(dir, &["reset", "--quiet", "--hard", "HEAD"]).await;
        notes.push(format!(
            "{name}: the run before this one stopped at its budget; its commits are on the branch, \
             but the changes it left uncommitted did not apply on the updated branch; they stay at \
             `{}` (commit {}).",
            kept.remote,
            short(changes)
        ));
        return None;
    }
    // Uncommitted, as the agent left them: not staged.
    let _ = git(dir, &["reset", "--quiet"]).await;
    notes.push(format!(
        "{name}: the run before this one stopped at its budget. Its commits are on the branch and \
         the changes it left uncommitted are back in your working tree, uncommitted: carry on from \
         there, and commit them as the repository's rules say."
    ));
    Some(kept.remote.clone())
}

fn short(commit: &str) -> &str {
    commit.get(..10).unwrap_or(commit)
}

/// Keep what a build stopped at its budget had done, for the next run of its branch: in each
/// repository the agent changed, what it left uncommitted becomes one
/// commit of the runner's (never pushed to a branch), and the head is pushed to
/// [`unfinished_ref`]. The `## Progress` lines: per repository, the agent's commits, the files
/// it left uncommitted, and whether they were kept.
pub async fn keep_unfinished(job: &Job, prepared: &Prepared) -> Vec<String> {
    let key = job.item.key.to_string();
    let mut lines = Vec::new();
    for w in &prepared.workspaces {
        // An agent stopped while git held the index leaves its lock behind.
        let _ = tokio::fs::remove_file(w.dir.join(".git/index.lock")).await;
        let range = format!("{}..HEAD", w.head);
        let commits = git(&w.dir, &["log", "--format=%h %s", &range])
            .await
            .unwrap_or_default();
        let commits: Vec<&str> = commits.lines().filter(|l| !l.trim().is_empty()).collect();
        let status = git(&w.dir, &["status", "--porcelain", "--untracked-files=all"])
            .await
            .unwrap_or_default();
        let open: Vec<&str> = status
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.ends_with(prepared.spec_path.as_str()))
            .collect();
        if commits.is_empty() && open.is_empty() {
            lines.push(format!("- {}: nothing changed yet.", w.name));
            continue;
        }
        let mut what = Vec::new();
        if !commits.is_empty() {
            let listed: Vec<String> = commits.iter().map(|c| format!("`{c}`")).collect();
            what.push(format!(
                "{} commit{} on the branch ({})",
                commits.len(),
                if commits.len() == 1 { "" } else { "s" },
                listed.join(", ")
            ));
        }
        if !open.is_empty() {
            what.push(format!(
                "{} file{} changed and not committed",
                open.len(),
                if open.len() == 1 { "" } else { "s" }
            ));
        }
        let kept = keep_one(w, &key, &prepared.branch, !open.is_empty()).await;
        let how = match kept {
            Ok(remote) => format!("kept for the next run at `{remote}`"),
            Err(e) => format!("not kept ({e:#}): the next run starts from the branch as it is"),
        };
        lines.push(format!("- {}: {}; {how}.", w.name, what.join(", ")));
    }
    lines
}

async fn keep_one(w: &Workspace, key: &str, branch: &str, open: bool) -> anyhow::Result<String> {
    if open {
        git(&w.dir, &["add", "-A"]).await?;
        let subject = format!("{UNFINISHED_SUBJECT} {key}");
        git(
            &w.dir,
            &[
                "-c",
                "user.name=thrum build station",
                "-c",
                "user.email=thrum@invalid",
                "commit",
                "--quiet",
                "--no-verify",
                "-m",
                &subject,
                "-m",
                "What the build's agent left uncommitted when its run stopped at its budget. \
                Kept outside the branch; the next run restores it uncommitted.",
            ],
        )
        .await?;
    }
    let remote = unfinished_ref(branch);
    // The runner's own scratch, outside refs/heads: the one ref it ever writes with force.
    let refspec = format!("+HEAD:{remote}");
    git(&w.dir, &["push", "--quiet", "origin", &refspec]).await?;
    Ok(remote)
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
        // No terminal answers a credential prompt: fail at once with git's reason.
        .env("GIT_TERMINAL_PROMPT", "0")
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

/// The spec staff approved, as the file the build commits; `None` for a build the board sent
/// to fix work built outside it, which has none. Any other build without one is
/// refused.
fn spec_file(job: &Job, earlier: &[Artifact]) -> anyhow::Result<Option<String>> {
    let id = match job.approved.get(&StationKind::Spec) {
        Some(id) => id,
        None if job.fix_without_spec => return Ok(None),
        None => anyhow::bail!("the build has no approved spec"),
    };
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
    Ok(Some(format!(
        "# {}: {}\n\nThe specification staff approved in thrum (artifact {}, {}). The build \
         implements it on this branch.\n\n{part}{}\n",
        job.item.key,
        job.item.title,
        spec.id,
        spec.finished_at.format("%Y-%m-%d"),
        spec.body.trim()
    )))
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
    if let Some(repo) = &only {
        anyhow::ensure!(
            checkouts.iter().any(|(r, _)| r.name == *repo),
            "this part changes {repo}, which is not checked out: run the runner with \
             --checkout {repo}=<path>"
        );
    }
    let mut workspaces = Vec::new();
    let mut conflicts = Vec::new();
    let mut kept_notes = Vec::new();
    // Whether the branch is on a remote the build works in: a fix without a spec has nothing
    // else to work on.
    let mut on_a_remote = false;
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
        let mut exists = !remote.is_empty();
        on_a_remote |= exists;
        let from = format!("origin/{target}");
        if exists {
            fetch_branch(dir, &branch).await?;
            let tracking = format!("origin/{branch}");
            git(dir, &["checkout", "--quiet", "-b", &branch, &tracking]).await?;
        } else if resolves(dir, &from).await {
            // A new branch starts from its target as the remote has it now.
            git(dir, &["checkout", "--quiet", "-b", &branch, &from]).await?;
        } else {
            git(dir, &["checkout", "--quiet", "-b", &branch]).await?;
        }
        // A stopped run's work waits for this branch: its commits first.
        let kept = restore_commits(dir, &repo.name, &branch, exists, &mut kept_notes).await;
        if kept.is_some() {
            exists = true;
        }
        let start = git(dir, &["rev-parse", "HEAD"]).await?;
        let mut merged = None;
        let mut conflicted = false;
        // An existing branch catches up with what it builds on, on every run: a
        // stacked part with its base, any other branch with the default branch.
        if exists {
            match merge_base_in(dir, &branch, &target).await? {
                Merge::UpToDate => {}
                Merge::Merged => merged = Some(target.clone()),
                Merge::Conflict { files, theirs } => {
                    conflicted = true;
                    let lists = contract_lists(&default_branch, &target);
                    let contract = crate::contract::among(dir, &lists, &files).await;
                    conflicts.push(Conflict {
                        repository: repo.name.clone(),
                        dir: dir.clone(),
                        branch: branch.clone(),
                        base: target.clone(),
                        ours: start.clone(),
                        theirs,
                        files,
                        contract,
                        on_push: false,
                    });
                }
            }
        }
        // Then its uncommitted changes, once the branch caught up.
        let restored = match &kept {
            Some(k) => restore_changes(dir, &repo.name, k, conflicted, &mut kept_notes).await,
            None => None,
        };
        let head = git(dir, &["rev-parse", "HEAD"]).await?;
        workspaces.push(Workspace {
            name: repo.name.clone(),
            dir: dir.clone(),
            default_branch,
            target,
            github: repo.github.clone(),
            merged,
            head,
            restored,
        });
    }
    anyhow::ensure!(
        spec.is_some() || on_a_remote,
        "the build has no approved spec, and its branch `{branch}` is on no remote: there is no \
         work to fix. The item was built outside the board: its pull request's \
         branch is gone, or the board could not read it on GitHub when the item was sent to \
         Review"
    );
    let prepared = Prepared {
        branch,
        spec_path,
        workspaces,
        only,
        conflicts,
        resolving: job.agent_resolves_conflicts,
        kept: kept_notes,
        without_spec: spec.is_none(),
    };
    if prepared.agent_resolves() {
        for c in &prepared.conflicts {
            ready_to_commit(&c.dir).await?;
        }
    } else {
        // A person resolves them from the remote's branches; the clone is left clean.
        for c in &prepared.conflicts {
            let _ = git(&c.dir, &["merge", "--abort"]).await;
        }
    }
    if let (Some(spec), true) = (
        &spec,
        prepared.conflicts.is_empty() || prepared.agent_resolves(),
    ) {
        for w in &prepared.workspaces {
            let file = w.dir.join(&prepared.spec_path);
            if let Some(parent) = file.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(&file, spec).await?;
        }
    }
    Ok(prepared)
}

/// Whether `name` names a commit in the clone at `dir`.
async fn resolves(dir: &Path, name: &str) -> bool {
    let commit = format!("{name}^{{commit}}");
    git(dir, &["rev-parse", "--verify", "--quiet", &commit])
        .await
        .is_ok()
}

/// Where the contract files are listed for a merge into a branch that targets `target`: the
/// default branch, which only staff's merges change, and the target, a stacked part's base
/// whose list a part below may have added to.
fn contract_lists(default_branch: &str, target: &str) -> Vec<String> {
    let mut refs = vec![format!("origin/{default_branch}")];
    if target != default_branch {
        refs.push(format!("origin/{target}"));
    }
    refs
}

/// Let the agent finish a merge the runner left in progress in `dir`: a clone with no git
/// identity gets the runner's, and `git commit` takes the merge's message without an editor.
async fn ready_to_commit(dir: &Path) -> anyhow::Result<()> {
    if git(dir, &["config", "user.email"]).await.is_err() {
        git(dir, &["config", "user.name", "thrum build station"]).await?;
        git(dir, &["config", "user.email", "thrum@invalid"]).await?;
    }
    git(dir, &["config", "core.editor", "true"]).await?;
    Ok(())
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
    /// The merge stopped on conflicts in `files` and is left in progress; `theirs` is the commit
    /// merged in.
    Conflict {
        files: Vec<String>,
        theirs: String,
    },
}

/// Merge `origin/<target>` into the checked-out `branch` when it has commits the branch
/// lacks: `git merge --no-ff`, never a rebase. On conflicts the merge is left in progress and
/// the conflicting files are named; the caller aborts it or leaves it to the agent.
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
    let commit = git(dir, &["rev-parse", &theirs]).await?;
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
    let files: Vec<String> = files.lines().map(str::to_owned).collect();
    if files.is_empty() {
        let _ = git(dir, &["merge", "--abort"]).await;
        anyhow::bail!("merging {theirs} into {branch} failed, with no conflicting file named");
    }
    Ok(Merge::Conflict {
        files,
        theirs: commit,
    })
}

/// Whether the agent finished the merge `c` it was left: none is in progress, no
/// path is unmerged, the branch's head before the merge is still in the history, a merge commit
/// after it has the commit merged in as one of its two parents, and no line of the conflicting
/// files starts with a conflict marker. Why not, when it did not.
async fn unfinished(c: &Conflict) -> Option<String> {
    let dir = &c.dir;
    let short = |sha: &str| sha.chars().take(10).collect::<String>();
    if git(dir, &["rev-parse", "-q", "--verify", "MERGE_HEAD"])
        .await
        .is_ok()
    {
        return Some("the merge is still in progress: it was never committed".to_owned());
    }
    let unmerged = git(dir, &["diff", "--name-only", "--diff-filter=U"])
        .await
        .unwrap_or_default();
    if !unmerged.is_empty() {
        return Some(format!(
            "files are still unmerged: {}",
            unmerged.lines().collect::<Vec<_>>().join(", ")
        ));
    }
    if git(dir, &["merge-base", "--is-ancestor", &c.ours, "HEAD"])
        .await
        .is_err()
    {
        return Some(format!(
            "the branch's history was rewritten: its head before the merge, {}, is no longer \
             in it",
            short(&c.ours)
        ));
    }
    let range = format!("{}..HEAD", c.ours);
    let merges = git(dir, &["rev-list", "--merges", "--parents", &range])
        .await
        .unwrap_or_default();
    let committed = merges.lines().any(|l| {
        let shas: Vec<&str> = l.split_whitespace().collect();
        shas.len() == 3 && shas[1..].contains(&c.theirs.as_str())
    });
    if !committed {
        return Some(format!(
            "no merge commit with `origin/{}` ({}) as one of its two parents follows the \
             branch's head",
            c.base,
            short(&c.theirs)
        ));
    }
    let mut marked = Vec::new();
    for f in &c.files {
        // A file the resolution deleted holds no marker.
        if let Ok(text) = git(dir, &["show", &format!("HEAD:{f}")]).await {
            if has_markers(&text) {
                marked.push(format!("`{f}`"));
            }
        }
    }
    if !marked.is_empty() {
        return Some(format!(
            "conflict markers are left in {}",
            marked.join(", ")
        ));
    }
    None
}

/// Whether a line of `text` starts with a conflict marker. `=======` alone is a Markdown or
/// reStructuredText heading's underline, and never outlives the two markers around it.
fn has_markers(text: &str) -> bool {
    text.lines()
        .any(|l| l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>"))
}

/// The branch on the remote moved past this run's: fetch it and merge it in.
/// `None` when it did not move past it (the push failed for another reason).
async fn catch_up_on_push(w: &Workspace, branch: &str) -> anyhow::Result<Option<Merge>> {
    fetch_branch(&w.dir, branch).await?;
    let theirs = format!("origin/{branch}");
    if git(&w.dir, &["merge-base", "--is-ancestor", &theirs, "HEAD"])
        .await
        .is_ok()
    {
        return Ok(None);
    }
    Ok(Some(merge_base_in(&w.dir, branch, branch).await?))
}

/// Push `branch` from `w` with an explicit refspec: never with force, never to the default
/// branch.
async fn push(w: &Workspace, branch: &str) -> anyhow::Result<()> {
    let refspec = format!("HEAD:refs/heads/{branch}");
    git(&w.dir, &["push", "--quiet", "origin", &refspec]).await?;
    Ok(())
}

/// Commit the spec where the agent left it out; returns whether the repository's branch carries
/// work its target lacks, this run's or an earlier one's pushed without a pull request. By its
/// tree, not its commits: the runner's merge of the target alone is no work.
/// `spec_path` is `None` for a fix without a spec: the runner wrote none, and a file
/// at that path is the branch's own.
async fn settle(w: &Workspace, spec_path: Option<&str>, key: &str) -> anyhow::Result<bool> {
    let spec_open = match spec_path {
        Some(path) => !git(&w.dir, &["status", "--porcelain", "--", path])
            .await?
            .is_empty(),
        None => false,
    };
    let spec_path = spec_path.unwrap_or_default();
    let target = format!("origin/{}", w.target);
    let carries = git(&w.dir, &["diff", "--quiet", &target, "HEAD", "--"])
        .await
        .is_err();
    if !carries {
        // Nothing of the item's work is here: leave the repository as it was.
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

/// Open a draft pull request of `github` from `branch` onto `base`: its address (an open one of
/// the branch's, when GitHub says it has one already).
pub(crate) async fn open_draft_pull_request(
    cfg: &RunnerConfig,
    github: &str,
    token: &str,
    branch: &str,
    base: &str,
    title: &str,
    body: &str,
) -> anyhow::Result<String> {
    open_pull_request(cfg, github, token, branch, base, title, body).await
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

/// What publishing a build's work came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Published {
    /// The run's answer.
    Done(StationOutput),
    /// Pushing found the branch moved on the remote, and merging it in stopped on conflicts
    /// the agent may resolve. The merge is in progress, recorded in
    /// [`Prepared::conflicts`]: the runner asks the agent with [`Prepared::merge_brief`], then
    /// publishes again. The output is the agent's answer so far.
    Resolve(StationOutput),
}

/// After the agent: push what changed and open the draft pull requests. A failed or unsure
/// agent pushes nothing. `may_resolve`: a conflict found on pushing may go back to the agent
/// once; the second time it is a person's.
pub async fn publish(
    cfg: &RunnerConfig,
    job: &Job,
    prepared: &mut Prepared,
    mut out: StationOutput,
    may_resolve: bool,
) -> Published {
    if out.verdict != Verdict::Pass {
        return Published::Done(out);
    }
    let key = job.item.key.to_string();
    // The merges the agent was to finish, each checked before anything is pushed.
    if prepared.agent_resolves() {
        let mut left = Vec::new();
        for c in &prepared.conflicts {
            if let Some(why) = unfinished(c).await {
                left.push((c, format!("The agent was to finish it, but {why}.")));
            }
        }
        if !left.is_empty() {
            return Published::Done(held(out, &left, &key));
        }
    }
    let title = pull_request_title(job, &out);
    let described = out
        .pull_request
        .as_ref()
        .map(|pr| pr.body.trim().to_owned())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| out.summary.trim().to_owned());
    let spec = if prepared.without_spec {
        String::new()
    } else {
        format!(" The approved spec is `{}`.", prepared.spec_path)
    };
    let body = format!(
        "{described}\n\n---\nthrum item {key}: {}.{spec}\n\nOpened as a draft by the thrum \
         build station; a person reviews and merges.",
        job.item.title
    );
    let mut opened: Vec<Link> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let workspaces = prepared.workspaces.clone();
    for w in &workspaces {
        let spec_path = (!prepared.without_spec).then_some(prepared.spec_path.as_str());
        let changed = match settle(w, spec_path, &key).await {
            Ok(changed) => changed,
            Err(e) => return Published::Done(failed(out, &format!("{}: {e:#}", w.name))),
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
        if let Err(refused) = push(w, &prepared.branch).await {
            let pushing = |e: &anyhow::Error| {
                format!("{}: pushing {} failed: {e:#}", w.name, prepared.branch)
            };
            // The remote may hold commits this run lacks: merge them in, push once more.
            match catch_up_on_push(w, &prepared.branch).await {
                Ok(None) | Err(_) => return Published::Done(failed(out, &pushing(&refused))),
                Ok(Some(Merge::UpToDate | Merge::Merged)) => {
                    if let Err(e) = push(w, &prepared.branch).await {
                        return Published::Done(failed(out, &pushing(&e)));
                    }
                    notes.push(format!(
                        "{}: `{}` got commits on the remote during the run; the runner merged \
                         them in with a merge commit and pushed.",
                        w.name, prepared.branch
                    ));
                }
                Ok(Some(Merge::Conflict { files, theirs })) => {
                    let lists = contract_lists(&w.default_branch, &w.target);
                    let contract = crate::contract::among(&w.dir, &lists, &files).await;
                    let ours = git(&w.dir, &["rev-parse", "HEAD"])
                        .await
                        .unwrap_or_default();
                    let conflict = Conflict {
                        repository: w.name.clone(),
                        dir: w.dir.clone(),
                        branch: prepared.branch.clone(),
                        base: prepared.branch.clone(),
                        ours,
                        theirs,
                        files,
                        contract,
                        on_push: true,
                    };
                    let agents = may_resolve
                        && prepared.resolving
                        && prepared.conflicts.iter().all(Conflict::outside_contracts)
                        && conflict.outside_contracts();
                    if agents && ready_to_commit(&w.dir).await.is_ok() {
                        prepared.conflicts.push(conflict);
                        return Published::Resolve(out);
                    }
                    let _ = git(&w.dir, &["merge", "--abort"]).await;
                    let why = if conflict.outside_contracts() && prepared.resolving {
                        "The agent was asked once to resolve a conflict on pushing; this is \
                         another."
                            .to_owned()
                    } else {
                        conflict.why_a_person(prepared.resolving)
                    };
                    return Published::Done(held(out, &[(&conflict, why)], &key));
                }
            }
        }
        // The stopped run's work is on the branch now.
        if let Some(kept) = &w.restored {
            let gone = format!(":{kept}");
            if let Err(e) = git(&w.dir, &["push", "--quiet", "origin", &gone]).await {
                tracing::warn!(repository = %w.name, error = %e, "could not delete the kept work's ref");
            }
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
        return Published::Done(out);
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
    Published::Done(out)
}

/// The run's answer when the agent could not be asked to resolve the conflicts pushing found
/// (no time left, or its answer did not stand): each merge aborted, a person's handover.
pub async fn unresolved_on_push(
    prepared: &Prepared,
    out: StationOutput,
    key: &str,
    why: &str,
) -> StationOutput {
    let pending: Vec<(&Conflict, String)> = prepared
        .conflicts
        .iter()
        .filter(|c| c.on_push)
        .map(|c| (c, why.to_owned()))
        .collect();
    for (c, _) in &pending {
        let _ = git(&c.dir, &["merge", "--abort"]).await;
    }
    held(out, &pending, key)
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

    // A bare remote, a seed clone that pushes to it as a person
    // or another run would, and the runner's own shallow clone.

    struct Remote {
        root: PathBuf,
        url: String,
        seed: PathBuf,
    }

    impl Drop for Remote {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    const BRANCH: &str = "thrum/ex-12";

    /// A remote whose main has a README and a `.thrum/contract-paths` naming `migrations/`.
    fn remote() -> Remote {
        let root = std::env::temp_dir().join(format!("thrum-catch-up-{}", uuid::Uuid::new_v4()));
        let seed = root.join("seed");
        std::fs::create_dir_all(&seed).unwrap();
        sh(&root, &["init", "-q", "--bare", "-b", "main", "r.git"]);
        sh(&seed, &["init", "-q", "-b", "main"]);
        std::fs::write(seed.join("README.md"), "the app\n").unwrap();
        std::fs::create_dir_all(seed.join(".thrum")).unwrap();
        std::fs::write(seed.join(crate::contract::LIST), "migrations/\n").unwrap();
        sh(&seed, &["add", "-A"]);
        sh(&seed, &["commit", "-q", "-m", "first"]);
        let url = format!("file://{}", root.join("r.git").display());
        sh(&seed, &["remote", "add", "origin", &url]);
        sh(&seed, &["push", "-q", "origin", "main"]);
        Remote { root, url, seed }
    }

    impl Remote {
        /// A commit on `branch` (made from main when the remote has none), pushed.
        fn push(&self, branch: &str, file: &str, text: &str) {
            let seed = &self.seed;
            sh(seed, &["fetch", "-q", "origin"]);
            let has = std::process::Command::new("git")
                .current_dir(seed)
                .args([
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("origin/{branch}"),
                ])
                .output()
                .unwrap()
                .status
                .success();
            let from = if has {
                format!("origin/{branch}")
            } else {
                "origin/main".to_owned()
            };
            sh(seed, &["checkout", "-q", "-B", branch, &from]);
            let path = seed.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
            sh(seed, &["add", "-A"]);
            sh(seed, &["commit", "-q", "-m", &format!("{branch}: {file}")]);
            sh(
                seed,
                &["push", "-q", "origin", &format!("HEAD:refs/heads/{branch}")],
            );
        }

        /// The runner's clone, as a job makes it.
        fn clone(&self) -> PathBuf {
            let dir = self.root.join(format!("clone-{}", uuid::Uuid::new_v4()));
            sh(
                &self.root,
                &[
                    "clone",
                    "-q",
                    "--depth",
                    "50",
                    &self.url,
                    dir.to_str().unwrap(),
                ],
            );
            dir
        }

        fn log(&self, branch: &str, extra: &[&str]) -> Vec<String> {
            let out = std::process::Command::new("git")
                .current_dir(self.root.join("r.git"))
                .args(["log", "--format=%s"])
                .args(extra)
                .arg(branch)
                .arg("--")
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    /// The example build job as a plain item's (no part, no base), on `BRANCH`.
    fn job(resolves: bool) -> Job {
        let mut job: Job =
            serde_json::from_str(include_str!("../../../schemas/examples/job.v3.build.json"))
                .unwrap();
        job.item.part_of = None;
        job.item.blocked_by.clear();
        job.item.repositories[0].base = None;
        job.item.branch = Some(BRANCH.to_owned());
        job.agent_resolves_conflicts = resolves;
        job
    }

    fn earlier() -> Vec<Artifact> {
        vec![
            serde_json::from_str(include_str!(
                "../../../schemas/examples/artifact.v3.spec.json"
            ))
            .unwrap(),
        ]
    }

    fn checkouts(job: &Job, dir: &Path) -> Vec<(Repository, PathBuf)> {
        vec![(job.item.repositories[0].clone(), dir.to_path_buf())]
    }

    fn cfg(github: &str) -> RunnerConfig {
        RunnerConfig {
            server: "http://board.invalid".to_owned(),
            token: "t".to_owned(),
            name: "test".to_owned(),
            kind: thrum_protocol::RunnerKind::Device,
            agent: crate::agent::AgentSpec::claude(None),
            checkout: true,
            work_dir: std::env::temp_dir(),
            run_url: None,
            parallel: 1,
            wait_seconds: 0,
            allowed: Vec::new(),
            github_api: github.to_owned(),
            github_token: Some("gh-test-token".to_owned()),
            chat: false,
            chat_seconds: 1,
            tasks: false,
            task_seconds: 1,
            routines: false,
            mcp_commands: false,
            health: Default::default(),
            min_free_mb: 1024,
        }
    }

    async fn github() -> wiremock::MockServer {
        use wiremock::matchers::{method, path};
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(method("POST"))
            .and(path("/repos/example/example-app/pulls"))
            .respond_with(wiremock::ResponseTemplate::new(201).set_body_json(
                json!({ "html_url": "https://github.com/example/example-app/pull/7" }),
            ))
            .mount(&server)
            .await;
        server
    }

    fn passing() -> StationOutput {
        crate::agent::parse_output(
            r###"{"verdict":"pass","summary":"Built.","body":"## Changes\nx\n\n## Tests\n1 passed","pull_request":{"title":"fix(app): the totals"}}"###,
        )
        .unwrap()
    }

    fn done(p: Published) -> StationOutput {
        match p {
            Published::Done(out) => out,
            Published::Resolve(_) => panic!("asked the agent to resolve"),
        }
    }

    /// What the agent does in the clone: write `file`, then add and commit everything.
    fn agent_commits(dir: &Path, file: &str, text: &str, extra: &[&str]) {
        std::fs::write(dir.join(file), text).unwrap();
        sh(dir, &["add", "-A"]);
        let mut args = vec!["commit", "-q"];
        args.extend_from_slice(extra);
        sh(dir, &args);
    }

    async fn merging(dir: &Path) -> bool {
        git(dir, &["rev-parse", "-q", "--verify", "MERGE_HEAD"])
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn a_plain_branch_behind_its_default_branch_merges_it_in() {
        let r = remote();
        r.push(BRANCH, "b.txt", "the branch's work\n");
        r.push("main", "m.txt", "main moved on\n");
        let dir = r.clone();
        let job = job(false);
        let p = prepare(&job, &earlier(), &checkouts(&job, &dir))
            .await
            .unwrap();
        assert_eq!(p.conflicts, []);
        assert_eq!(p.workspaces[0].merged.as_deref(), Some("main"));
        let parents = git(&dir, &["rev-list", "--parents", "-n", "1", "HEAD"])
            .await
            .unwrap();
        assert_eq!(parents.split_whitespace().count(), 3, "a merge commit");
        assert!(dir.join("m.txt").exists() && dir.join("b.txt").exists());
        assert!(dir.join(&p.spec_path).exists());
        assert!(
            p.notes()
                .iter()
                .any(|n| n.contains("the runner merged `origin/main` into `thrum/ex-12`")),
            "{:?}",
            p.notes()
        );
        // A new branch starts from main as the remote has it.
        let r = remote();
        r.push("main", "m.txt", "main moved on\n");
        let dir = r.clone();
        let p = prepare(&job, &earlier(), &checkouts(&job, &dir))
            .await
            .unwrap();
        assert_eq!(p.workspaces[0].merged, None);
        assert_eq!(
            git(&dir, &["rev-parse", "HEAD"]).await.unwrap(),
            git(&dir, &["rev-parse", "origin/main"]).await.unwrap()
        );
    }

    #[tokio::test]
    async fn a_conflict_outside_the_contract_files_is_the_agents_to_finish() {
        let gh = github().await;
        let r = remote();
        r.push(BRANCH, "README.md", "the app, by the branch\n");
        r.push("main", "README.md", "the app, by main\n");
        let dir = r.clone();
        let job = job(true);
        let mut p = prepare(&job, &earlier(), &checkouts(&job, &dir))
            .await
            .unwrap();
        assert!(p.agent_resolves());
        assert_eq!(p.handover("EX-12"), None);
        assert_eq!(p.conflicts[0].files, ["README.md"]);
        assert_eq!(p.conflicts[0].contract, Ok(Vec::new()));
        assert!(merging(&dir).await, "left in progress for the agent");
        assert!(
            dir.join(&p.spec_path).exists(),
            "the agent commits the spec too"
        );
        let brief = p.merge_brief(false, false);
        assert!(
            brief.starts_with("# First: finish the merge\n\n"),
            "{brief}"
        );
        assert!(
            brief.contains(
                "- example-app: `origin/main` into `thrum/ex-12`. Finish it with `git add -- \
                 <file>` for each file, then `git commit --no-edit`. The conflicting files:\n  - \
                 `README.md`\n"
            ),
            "{brief}"
        );
        let beside = p.merge_brief(false, true);
        assert!(
            beside.contains(&format!("`git -C {} commit --no-edit`", dir.display())),
            "{beside}"
        );
        assert_eq!(p.merge_brief(true, false), "", "nothing found on pushing");

        // The agent keeps both sides and finishes the merge with a merge commit.
        agent_commits(
            &dir,
            "README.md",
            "the app, by main and the branch\n",
            &["--no-edit"],
        );
        let out = done(publish(&cfg(&gh.uri()), &job, &mut p, passing(), true).await);
        assert_eq!(out.verdict, Verdict::Pass, "{}", out.body);
        assert_eq!(
            r.log(BRANCH, &["--merges"]).len(),
            1,
            "the merge commit is pushed"
        );
        assert!(r.log(BRANCH, &[]).contains(&"main: README.md".to_owned()));
    }

    /// The job of an item built outside the board, sent back to be fixed: no
    /// approved spec, the review's findings as feedback, its pull request linked.
    fn fix_job() -> Job {
        let mut job = job(false);
        job.approved.clear();
        job.feedback = Some("- [major] README.md:1: says too little. Fix: say more.".to_owned());
        job.item.links = vec![Link {
            kind: LinkKind::PullRequest,
            url: "https://github.com/example/example-app/pull/7"
                .parse()
                .unwrap(),
            title: None,
        }];
        job.fix_without_spec = true;
        job
    }

    #[tokio::test]
    async fn work_built_elsewhere_is_fixed_on_its_branch_without_a_spec() {
        let gh = github().await;
        let r = remote();
        r.push(BRANCH, "b.txt", "the session's work\n");
        let dir = r.clone();
        let job = fix_job();
        let mut p = prepare(&job, &earlier(), &checkouts(&job, &dir))
            .await
            .unwrap();
        assert!(p.without_spec);
        assert!(
            dir.join("b.txt").exists(),
            "the branch as the remote has it"
        );
        assert!(!dir.join(&p.spec_path).exists(), "no spec file");
        let notes = p.notes();
        assert!(
            notes
                .iter()
                .any(|n| n
                    .starts_with("This item was built outside the board and has no approved spec")),
            "{notes:?}"
        );
        assert!(
            !notes.iter().any(|n| n.contains("is written to")),
            "{notes:?}"
        );

        // The agent fixes it; the runner pushes the fix alone and finds the pull request.
        agent_commits(
            &dir,
            "b.txt",
            "the session's work, fixed\n",
            &["-m", "fix: say more"],
        );
        let out = done(publish(&cfg(&gh.uri()), &job, &mut p, passing(), true).await);
        assert_eq!(out.verdict, Verdict::Pass, "{}", out.body);
        assert_eq!(
            r.log(BRANCH, &[]),
            ["fix: say more", "thrum/ex-12: b.txt", "first"],
            "no spec commit"
        );
        let asked = gh.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&asked[0].body).unwrap();
        assert!(
            !body["body"].as_str().unwrap().contains("approved spec"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn a_build_without_a_spec_that_is_no_fix_is_refused() {
        // A first build: nothing approved, nothing to fix.
        let r = remote();
        let dir = r.clone();
        let mut first = job(false);
        first.approved.clear();
        let refused = prepare(&first, &earlier(), &checkouts(&first, &dir))
            .await
            .unwrap_err();
        assert_eq!(refused.to_string(), "the build has no approved spec");

        // A fix whose branch is on no remote has no work to fix.
        let r = remote();
        let dir = r.clone();
        let job = fix_job();
        let refused = prepare(&job, &earlier(), &checkouts(&job, &dir))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            refused.starts_with(
                "the build has no approved spec, and its branch `thrum/ex-12` is on no remote: \
                 there is no work to fix."
            ),
            "{refused}"
        );
    }

    #[tokio::test]
    async fn a_merge_the_agent_left_unfinished_is_a_persons() {
        for (what, says) in [
            ("markers", "conflict markers are left in `README.md`"),
            ("nothing", "the merge is still in progress"),
            ("abort", "no merge commit with `origin/main`"),
        ] {
            let gh = github().await;
            let r = remote();
            r.push(BRANCH, "README.md", "the app, by the branch\n");
            r.push("main", "README.md", "the app, by main\n");
            let before = r.log(BRANCH, &[]);
            let dir = r.clone();
            let job = job(true);
            let mut p = prepare(&job, &earlier(), &checkouts(&job, &dir))
                .await
                .unwrap();
            match what {
                "markers" => sh(&dir, &["commit", "-q", "-a", "--no-edit"]),
                "abort" => {
                    sh(&dir, &["merge", "--abort"]);
                    agent_commits(&dir, "README.md", "mine alone\n", &["-m", "fix: mine"]);
                }
                _ => {}
            }
            let out = done(publish(&cfg(&gh.uri()), &job, &mut p, passing(), true).await);
            assert_eq!(out.verdict, Verdict::NeedsHuman, "{what}");
            assert!(out.body.contains("## Handover\n\n"), "{what}: {}", out.body);
            assert!(out.body.contains(says), "{what}: {}", out.body);
            assert!(
                out.body.contains("thrumctl run EX-12.2 build"),
                "{}",
                out.body
            );
            assert!(
                !out.links.iter().any(|l| l.kind == LinkKind::PullRequest),
                "{what}"
            );
            assert_eq!(r.log(BRANCH, &[]), before, "{what}: nothing was pushed");
        }
    }

    #[tokio::test]
    async fn a_conflict_in_a_contract_file_is_a_persons() {
        let r = remote();
        r.push(BRANCH, "migrations/001.sql", "create table a;\n");
        r.push("main", "migrations/001.sql", "create table b;\n");
        let dir = r.clone();
        let job = job(true);
        let p = prepare(&job, &earlier(), &checkouts(&job, &dir))
            .await
            .unwrap();
        assert!(!p.agent_resolves());
        assert_eq!(
            p.conflicts[0].contract,
            Ok(vec!["migrations/001.sql".to_owned()])
        );
        let out = p.handover("EX-12.2").expect("a person's");
        assert_eq!(out.verdict, Verdict::NeedsHuman);
        assert!(
            out.body.starts_with("## Handover\n\nThe agent did not run"),
            "{}",
            out.body
        );
        assert!(
            out.body.contains(
                "It touches contract files (`.thrum/contract-paths`), which a person resolves: \
                 `migrations/001.sql`."
            ),
            "{}",
            out.body
        );
        assert!(
            out.body.contains("git merge --no-ff origin/main"),
            "{}",
            out.body
        );
        assert!(!merging(&dir).await, "the merge is aborted");
        assert!(!dir.join(&p.spec_path).exists(), "no agent, no spec");
        assert_eq!(p.merge_brief(false, false), "");
    }

    #[tokio::test]
    async fn with_the_setting_off_every_conflict_is_a_persons() {
        let r = remote();
        r.push(BRANCH, "README.md", "the app, by the branch\n");
        r.push("main", "README.md", "the app, by main\n");
        let dir = r.clone();
        let job = job(false);
        let p = prepare(&job, &earlier(), &checkouts(&job, &dir))
            .await
            .unwrap();
        let out = p.handover("EX-12.2").expect("a person's");
        assert!(
            out.body.contains(
                "The project leaves merge conflicts to a person (`agent_resolves_conflicts` is \
                 off)."
            ),
            "{}",
            out.body
        );
        assert!(out.body.contains("- `README.md`"), "{}", out.body);
        assert_eq!(
            out.summary,
            "Merging main into thrum/ex-12 in example-app conflicts in 1 file(s); a person \
             resolves it, then the build runs again."
        );
        assert!(!merging(&dir).await);
    }

    /// AC-26.1 and AC-28.2: built, pushed, never a pull request. The next build whose agent adds
    /// nothing still opens it, since the branch carries work main lacks.
    #[tokio::test]
    async fn a_branch_pushed_without_a_pull_request_gets_one() {
        let gh = github().await;
        let r = remote();
        r.push(BRANCH, "b.txt", "an earlier run's work\n");
        let dir = r.clone();
        let job = job(false);
        let mut p = prepare(&job, &earlier(), &checkouts(&job, &dir))
            .await
            .unwrap();
        let out = done(publish(&cfg(&gh.uri()), &job, &mut p, passing(), true).await);
        assert_eq!(out.verdict, Verdict::Pass, "{}", out.body);
        assert_eq!(
            out.links[0].url,
            "https://github.com/example/example-app/pull/7"
        );
        // The spec went with it, on top of the earlier work.
        assert_eq!(
            r.log(BRANCH, &["-n", "1"]),
            ["docs(specs): record the spec of EX-12.2"]
        );
        // A branch with nothing main lacks pushes nothing.
        let r = remote();
        let dir = r.clone();
        let mut p = prepare(&job, &earlier(), &checkouts(&job, &dir))
            .await
            .unwrap();
        let out = done(publish(&cfg(&gh.uri()), &job, &mut p, passing(), true).await);
        assert_eq!(out.verdict, Verdict::NeedsHuman);
        assert!(out.body.contains("no repository changed"), "{}", out.body);
        assert_eq!(r.log(BRANCH, &[]), Vec::<String>::new());
    }

    /// AC-97.5: the push is refused because another run pushed to the branch meanwhile.
    #[tokio::test]
    async fn a_push_refused_for_a_moved_branch_merges_it_and_pushes_again() {
        let gh = github().await;
        let r = remote();
        r.push(BRANCH, "b.txt", "the branch\n");
        let dir = r.clone();
        let job = job(false);
        let mut p = prepare(&job, &earlier(), &checkouts(&job, &dir))
            .await
            .unwrap();
        agent_commits(
            &dir,
            "a.txt",
            "this run's work\n",
            &["-m", "feat: this run"],
        );
        r.push(BRANCH, "other.txt", "another run's work\n");
        let out = done(publish(&cfg(&gh.uri()), &job, &mut p, passing(), true).await);
        assert_eq!(out.verdict, Verdict::Pass, "{}", out.body);
        assert!(
            out.body
                .contains("got commits on the remote during the run"),
            "{}",
            out.body
        );
        let log = r.log(BRANCH, &[]);
        assert!(log.contains(&"feat: this run".to_owned()), "{log:?}");
        assert!(
            log.contains(&"thrum/ex-12: other.txt".to_owned()),
            "{log:?}"
        );
        assert_eq!(
            r.log(BRANCH, &["--merges"]).len(),
            1,
            "a merge commit, no force"
        );
    }

    async fn moved_under_a_run(resolves: bool) -> (Remote, PathBuf, Job, Prepared) {
        let r = remote();
        r.push(BRANCH, "b.txt", "the branch\n");
        let dir = r.clone();
        let job = job(resolves);
        let p = prepare(&job, &earlier(), &checkouts(&job, &dir))
            .await
            .unwrap();
        agent_commits(&dir, "c.txt", "this run's c\n", &["-m", "feat: this run"]);
        r.push(BRANCH, "c.txt", "another run's c\n");
        (r, dir, job, p)
    }

    #[tokio::test]
    async fn a_push_conflict_goes_back_to_the_agent_once_or_to_a_person() {
        let gh = github().await;
        // Allowed: the agent is asked, finishes the merge, and the second publish pushes it.
        let (r, dir, job, mut p) = moved_under_a_run(true).await;
        let Published::Resolve(so_far) =
            publish(&cfg(&gh.uri()), &job, &mut p, passing(), true).await
        else {
            panic!("the agent resolves it");
        };
        assert_eq!(so_far.verdict, Verdict::Pass);
        assert!(p.conflicts[0].on_push);
        assert_eq!(p.conflicts[0].files, ["c.txt"]);
        let brief = p.merge_brief(true, false);
        assert!(
            brief.starts_with("# Pushing found new commits\n\n"),
            "{brief}"
        );
        assert!(
            brief.contains("`origin/thrum/ex-12` into `thrum/ex-12`"),
            "{brief}"
        );
        assert!(
            brief.ends_with("the runner checks the merge and pushes.\n"),
            "{brief}"
        );
        agent_commits(&dir, "c.txt", "both runs' c\n", &["--no-edit"]);
        let out = done(publish(&cfg(&gh.uri()), &job, &mut p, passing(), false).await);
        assert_eq!(out.verdict, Verdict::Pass, "{}", out.body);
        assert!(r.log(BRANCH, &[]).contains(&"feat: this run".to_owned()));

        // Off: a person, and nothing of this run is pushed.
        let (r, dir, job, mut p) = moved_under_a_run(false).await;
        let before = r.log(BRANCH, &[]);
        let out = done(publish(&cfg(&gh.uri()), &job, &mut p, passing(), true).await);
        assert_eq!(out.verdict, Verdict::NeedsHuman);
        assert!(
            out.body.contains("pushing `thrum/ex-12` was refused"),
            "{}",
            out.body
        );
        assert!(
            out.body.contains("its commits are not kept"),
            "{}",
            out.body
        );
        assert!(
            out.body.starts_with("## Changes\nx"),
            "the agent's answer stays first"
        );
        assert_eq!(r.log(BRANCH, &[]), before);
        assert!(!merging(&dir).await);
    }
}
