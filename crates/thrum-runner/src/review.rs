//! The review station's side of the runner, and the check's checkout.
//!
//! Before the agent: each repository with one of the item's pull requests is put on that pull
//! request's head (the item's branch, else GitHub's `refs/pull/<n>/head`), with the branch it
//! targets fetched beside it, so the check runs its gates and the review reads its diff.
//!
//! After a review that stands: its findings are posted on each pull request as ONE GitHub
//! review with inline comments, event `COMMENT` (never `APPROVE` or `REQUEST_CHANGES`: a person
//! decides), with the installation token the board handed out with the lease, so it is posted
//! as the board's GitHub App, else with the runner's own GitHub credentials. A rerun posts a new review; the earlier
//! ones are never edited or deleted. Each review's URL becomes a link of the artifact, which
//! the board keeps on the item. When the job says the fix loop is spent, a review that still
//! fails answers `needs_human` instead, listing the open findings for staff. GitHub shows what
//! the verifier left: rejected findings not at all, plausible ones as minor.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use thrum_protocol::{
    ContractRead, Finding, Job, LastReview, LinkKind, PullRead, Repository, StationKind, Verdict,
    VerifyResult,
};

use crate::agent::{OutputLink, StationOutput};
use crate::build::{fetch_branch, git};
use crate::client::GitHubTokens;
use crate::contract::{self, ContractFiles, Found};
use crate::project;
use crate::rules::{self, Taken};
use crate::run::RunnerConfig;

/// GitHub's API, where `gh`'s own login may stand in for the runner's token.
const GITHUB_API: &str = "https://api.github.com";

/// One of the item's pull requests, with the repository it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    /// The repository's name in the org.
    pub repository: String,
    /// `owner/name` on GitHub.
    pub github: String,
    pub number: u64,
    pub url: String,
}

/// `https://github.com/<owner>/<name>/pull/<n>`: the repository and the number.
fn parse_pull_request(url: &url::Url) -> Option<(String, u64)> {
    let mut segments = url.path_segments()?;
    let (owner, name, pull, number) = (
        segments.next()?,
        segments.next()?,
        segments.next()?,
        segments.next()?,
    );
    if pull != "pull" || owner.is_empty() || name.is_empty() {
        return None;
    }
    Some((format!("{owner}/{name}"), number.parse().ok()?))
}

/// The item's pull requests in its repositories, in the order the item links them.
pub fn pull_requests(job: &Job) -> Vec<PullRequest> {
    job.item
        .links
        .iter()
        .filter(|l| l.kind == LinkKind::PullRequest)
        .filter_map(|l| {
            let (github, number) = parse_pull_request(&l.url)?;
            let repo = job
                .item
                .repositories
                .iter()
                .find(|r| r.github.as_deref() == Some(github.as_str()))?;
            Some(PullRequest {
                repository: repo.name.clone(),
                github,
                number,
                url: l.url.to_string(),
            })
        })
        .collect()
}

/// A pull request whose head is checked out, and the commit it is at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedHead {
    pub pr: PullRequest,
    pub sha: String,
    /// The branch it targets.
    pub base: String,
    /// The lines of its diff GitHub takes a comment on; `None` when the diff could not be read.
    pub hunks: Option<Hunks>,
}

/// The right-side line ranges of each file's hunks in a pull request's diff, context included:
/// the lines GitHub places an inline comment on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hunks(BTreeMap<String, Vec<(u32, u32)>>);

impl Hunks {
    /// Read from `git diff -U3 --dst-prefix=b/` output: in each file's header (from `diff
    /// --git` to its first hunk) the `+++ b/<path>`, then each `@@ … +c,d @@`.
    pub fn parse(diff: &str) -> Hunks {
        let mut files: BTreeMap<String, Vec<(u32, u32)>> = BTreeMap::new();
        let mut file: Option<String> = None;
        let mut in_header = false;
        for line in diff.lines() {
            if line.starts_with("diff --git ") {
                (in_header, file) = (true, None);
            } else if let (true, Some(path)) = (in_header, line.strip_prefix("+++ ")) {
                file = header_path(path);
            } else if let Some(rest) = line.strip_prefix("@@ ") {
                in_header = false;
                if let (Some(f), Some(range)) = (&file, right_range(rest)) {
                    files.entry(f.clone()).or_default().push(range);
                }
            }
        }
        Hunks(files)
    }

    /// Whether `line` of `file` is inside one of its hunks.
    pub fn contains(&self, file: &str, line: u32) -> bool {
        let file = file.trim().trim_start_matches("./");
        self.0
            .get(file)
            .is_some_and(|ranges| ranges.iter().any(|(from, to)| *from <= line && line <= *to))
    }
}

/// The path of a `+++` header: `b/<path>`, ended by a tab when it holds a space, or quoted
/// C-style when it holds a byte git escapes (`"b/\303\251.rs"`); none for `/dev/null`.
fn header_path(path: &str) -> Option<String> {
    let path = path.split('\t').next().unwrap_or(path);
    let path = match path.strip_prefix('"').and_then(|p| p.strip_suffix('"')) {
        Some(quoted) => unquote(quoted),
        None => path.to_owned(),
    };
    path.strip_prefix("b/").map(str::to_owned)
}

/// A C-style quoted path's text: `\ooo` octal bytes and `\\`, `\"`, `\t`, `\n` escapes.
fn unquote(quoted: &str) -> String {
    let mut bytes = Vec::new();
    let mut chars = quoted.bytes().peekable();
    while let Some(b) = chars.next() {
        if b != b'\\' {
            bytes.push(b);
            continue;
        }
        match chars.next() {
            Some(d @ b'0'..=b'7') => {
                let mut value = u32::from(d - b'0');
                for _ in 0..2 {
                    if let Some(&n @ b'0'..=b'7') = chars.peek() {
                        value = value * 8 + u32::from(n - b'0');
                        chars.next();
                    }
                }
                bytes.push(u8::try_from(value).unwrap_or(b'?'));
            }
            Some(b't') => bytes.push(b'\t'),
            Some(b'n') => bytes.push(b'\n'),
            Some(other) => bytes.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `-a,b +c,d @@ …`: the lines `c` to `c + d - 1`; none for a hunk that leaves no line.
fn right_range(header: &str) -> Option<(u32, u32)> {
    let plus = header
        .split_whitespace()
        .find_map(|w| w.strip_prefix('+'))?;
    let (start, count) = match plus.split_once(',') {
        Some((s, c)) => (s.parse::<u32>().ok()?, c.parse::<u32>().ok()?),
        None => (plus.parse::<u32>().ok()?, 1),
    };
    (count > 0).then(|| (start, start + count - 1))
}

/// The most file names a scoped diff's note lists.
const MAX_SCOPED_FILES: usize = 200;

/// How far the review deepens a shallow clone, step by step, to reach the last reviewed head:
/// past the last step it reviews the whole pull request.
const SINCE_DEEPEN_STEPS: [&str; 2] = ["--deepen=200", "--deepen=1000"];

/// What a review of a fix round reads of one pull request for new findings.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Since {
    /// What changed since the last reviewed head `sha`: these files of the pull request's own,
    /// diffed from `from`.
    Scoped {
        sha: String,
        /// `sha`, or, when the base was merged in since, a commit the runner made of `sha` with
        /// that base merged in, so the diff leaves the base's changes out.
        from: String,
        /// The base was merged in since and could not be folded into `from`: its changes show
        /// in the diff too.
        base_in_diff: bool,
        files: Vec<String>,
    },
    /// The whole pull request, as in round 1, and why.
    Whole(String),
}

/// A pull request's head as checked out.
struct Head {
    /// The local branch it is on.
    branch: String,
    /// The branch it targets.
    base: String,
    /// The repository's default branch.
    default: String,
    /// What fetches it into its remote-tracking ref, to deepen it.
    refspec: String,
}

/// The pull requests checked out for the check or the review.
#[derive(Debug, Default)]
pub struct Checkout {
    /// What the agent is told.
    pub notes: Vec<String>,
    /// The one checkout to start in, when only one has a pull request.
    pub start: Option<PathBuf>,
    /// For a review, the contract files of each pull request the runner tried to check out.
    pub contract: Vec<ContractFiles>,
    /// Each pull request checked out, with its head commit: what the check reads CI for.
    pub heads: Vec<CheckedHead>,
    /// For a review, the problems of the feature files each pull request adds or changes, as
    /// findings.
    pub features: Vec<Finding>,
    /// Why no agent may start: a pull request's checkout could not be given the default
    /// branch's rule files, so it would be judged under its own.
    pub refused: Option<String>,
}

/// Put each checkout with a pull request on its head, for the check and the review; for the
/// review, find the contract files each one touches.
pub async fn checkout(job: &Job, checkouts: &[(Repository, PathBuf)]) -> Checkout {
    let mut notes = Vec::new();
    let mut ready = Vec::new();
    let mut contract = Vec::new();
    let mut heads = Vec::new();
    let mut features = Vec::new();
    let mut refused = None;
    let reviews = job.station.kind == StationKind::Review;
    for pr in pull_requests(job) {
        let Some((repo, dir)) = checkouts.iter().find(|(r, _)| r.name == pr.repository) else {
            continue;
        };
        let checked = head(job, repo, dir, &pr).await;
        // A checkout may stop half-way, the pull request's files already written.
        if checked.is_err() {
            let back = match back_to_default(dir).await {
                Ok(()) if ready.contains(dir) => Err(anyhow::anyhow!(
                    "another pull request of the repository was checked out there"
                )),
                back => back,
            };
            if let Err(e) = back {
                refused.get_or_insert(format!(
                    "{}: pull request #{} could not be checked out, and the checkout cannot be \
                     used without it: {e:#}",
                    pr.repository, pr.number
                ));
            }
        }
        if let Ok(h) = &checked {
            let [base, default] =
                [&h.base, &h.default].map(|b| format!("+refs/heads/{b}:refs/remotes/origin/{b}"));
            let mut refspecs = vec![base.as_str(), &default, &h.refspec];
            refspecs.sort_unstable();
            refspecs.dedup();
            rules::reach(dir, &refspecs).await;
        }
        let since = match (&checked, &job.last_review) {
            (Ok(h), Some(last)) if reviews => {
                Some(since(dir, &h.base, &h.refspec, last_head(last, &pr)).await)
            }
            _ => None,
        };
        let found = match &checked {
            Ok(h) if reviews => contract::compute(dir, &h.base).await,
            Ok(_) => Found::NoList,
            Err(e) => Found::Unknown(format!("the pull request could not be checked out ({e:#})")),
        };
        if let (true, Ok(h)) = (reviews, &checked) {
            features.extend(thrum_findings(&pr.repository, dir, &h.base).await);
        }
        // Taken last: the contract files and the findings above read the pull request's own
        // `.thrum/`, which this replaces with the default branch's.
        let mut process = Vec::new();
        if let Ok(h) = &checked {
            match rules::take(dir, &h.base, job.station.kind).await {
                Ok(taken) => {
                    notes.push(rules_note(&pr, &taken, job.station.kind));
                    process = taken.changed;
                }
                Err(e) => {
                    refused.get_or_insert(format!(
                        "{}: the default branch's rule files could not be taken for pull request \
                         #{}, so nothing was run under the pull request's own: {e:#}",
                        pr.repository, pr.number
                    ));
                }
            }
        }
        if reviews {
            contract.push(ContractFiles {
                repository: pr.repository.clone(),
                number: pr.number,
                found,
                process,
            });
        }
        match checked {
            Ok(Head { branch, base, .. }) => {
                notes.push(format!(
                    "{}: pull request #{} ({}) is checked out at HEAD, on `{branch}`; it targets \
                     `{base}`. Its diff is `git diff origin/{base}...HEAD`, its commits `git log \
                     origin/{base}..HEAD`.",
                    pr.repository, pr.number, pr.url
                ));
                if let Some(since) = &since {
                    notes.push(since_note(&pr, since));
                }
                ready.push(dir.clone());
                if let Ok(sha) = git(dir, &["rev-parse", "HEAD"]).await {
                    let range = format!("origin/{base}...HEAD");
                    let args = [
                        "diff",
                        "--no-color",
                        "--no-ext-diff",
                        "--src-prefix=a/",
                        "--dst-prefix=b/",
                        "-U3",
                        &range,
                    ];
                    let diff = git(dir, &args).await.ok();
                    heads.push(CheckedHead {
                        pr: pr.clone(),
                        sha: sha.trim().to_owned(),
                        base: base.clone(),
                        hunks: diff.map(|d| Hunks::parse(&d)),
                    });
                }
            }
            Err(e) => notes.push(format!(
                "{}: pull request #{} could not be checked out ({e:#}); the checkout is on the \
                 default branch. Say so in your answer.",
                pr.repository, pr.number
            )),
        }
    }
    ready.dedup();
    let start = match ready.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    };
    Checkout {
        notes,
        start,
        contract,
        heads,
        features,
        refused,
    }
}

/// The head the last review read of `pr`, by its parsed URL.
fn last_head<'a>(last: &'a LastReview, pr: &PullRequest) -> Option<&'a str> {
    let url: url::Url = pr.url.parse().ok()?;
    last.heads
        .iter()
        .find(|h| h.url == url)
        .map(|h| h.head_sha.as_str())
}

/// What a fix round's review reads of the pull request checked out at `dir` for new findings:
/// the files of its own diff against `base` that changed since the last reviewed head `sha`.
/// A shallow clone missing history the diff needs ([`Gap`]) is deepened along the pull
/// request's `refspec` ([`SINCE_DEEPEN_STEPS`]). The whole pull request when there is no head,
/// or the head or the base's merge base stays out of reach, with the reason.
async fn since(dir: &Path, base: &str, refspec: &str, sha: Option<&str>) -> Since {
    let Some(sha) = sha else {
        return Since::Whole("the last review recorded no head for this pull request".to_owned());
    };
    let mut missing = gap(dir, base, sha).await;
    let mut stop = Stop::Deepened;
    if missing.is_some() {
        for step in SINCE_DEEPEN_STEPS {
            let shallow = git(dir, &["rev-parse", "--is-shallow-repository"]).await;
            if shallow.ok().as_deref() != Some("true") {
                stop = Stop::Complete;
                break;
            }
            if let Err(error) = git(dir, &["fetch", "--quiet", step, "origin", refspec]).await {
                stop = Stop::FetchFailed(git_reason(&error));
                break;
            }
            missing = gap(dir, base, sha).await;
            if missing.is_none() {
                break;
            }
        }
    }
    match missing {
        // The fold keeps `sha` and says the base shows in the diff.
        None | Some(Gap::Fold) => {}
        Some(gap) => return Since::Whole(whole_reason(sha, base, gap, stop)),
    }
    let (from, base_in_diff) = without_base(dir, base, sha).await;
    let since = format!("{from}..HEAD");
    let own = format!("origin/{base}...HEAD");
    let (Ok(changed), Ok(own)) = (
        git(dir, &["diff", "--name-only", &since]).await,
        git(dir, &["diff", "--name-only", &own]).await,
    ) else {
        return Since::Whole("the runner could not list what changed since it".to_owned());
    };
    let own: Vec<&str> = own.lines().map(str::trim).collect();
    let files = changed
        .lines()
        .map(str::trim)
        .filter(|f| !f.is_empty() && own.contains(f))
        .map(str::to_owned)
        .collect();
    Since::Scoped {
        sha: sha.to_owned(),
        from,
        base_in_diff,
        files,
    }
}

/// History a fix round's scoped diff needs and the clone lacks, the first found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gap {
    /// The clone has no commit `sha`.
    Head,
    /// HEAD does not descend from `sha`.
    NotAncestor,
    /// HEAD's merge base with the base branch is out of reach.
    Base,
    /// The base was merged in since `sha`, and their merge base is out of reach, so the merge
    /// cannot be folded out of the diff.
    Fold,
}

/// Why deepening the clone stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Stop {
    /// Every step ran.
    Deepened,
    /// The clone is not shallow: it holds the whole history.
    Complete,
    /// A deepening fetch failed, with the first line of git's reason.
    FetchFailed(String),
}

/// The first line of what git said when a command of [`git`] failed, for a reason a person
/// reads; the command itself is left out.
fn git_reason(error: &anyhow::Error) -> String {
    let text = error.to_string();
    let said = text
        .split_once(" failed: ")
        .map_or(text.as_str(), |(_, said)| said);
    said.lines()
        .next()
        .unwrap_or("no reason given")
        .trim()
        .to_owned()
}

/// What the scoped diff since `sha` lacks in the clone at `dir`, if anything: the head, its
/// ancestry, HEAD's merge base with `base`, or, when the base was merged in since, the merge
/// base the fold needs.
async fn gap(dir: &Path, base: &str, sha: &str) -> Option<Gap> {
    let commit = format!("{sha}^{{commit}}");
    if git(dir, &["cat-file", "-e", &commit]).await.is_err() {
        return Some(Gap::Head);
    }
    if git(dir, &["merge-base", "--is-ancestor", sha, "HEAD"])
        .await
        .is_err()
    {
        return Some(Gap::NotAncestor);
    }
    let tip = format!("origin/{base}");
    let Ok(merged) = git(dir, &["merge-base", &tip, "HEAD"]).await else {
        return Some(Gap::Base);
    };
    let merged_since = git(dir, &["merge-base", "--is-ancestor", &merged, sha])
        .await
        .is_err();
    if merged_since && git(dir, &["merge-base", sha, &merged]).await.is_err() {
        return Some(Gap::Fold);
    }
    None
}

/// Why a fix round reviews the whole pull request: what was missing, and how deepening ended.
fn whole_reason(sha: &str, base: &str, gap: Gap, stop: Stop) -> String {
    let what = match gap {
        Gap::Head => format!("the clone has no commit `{sha}`, the head the last review read"),
        Gap::NotAncestor | Gap::Fold => {
            format!("the head the last review read, `{sha}`, is not in the history of HEAD")
        }
        Gap::Base => format!("the clone does not reach where HEAD leaves `origin/{base}`"),
    };
    let how = match (stop, gap) {
        (Stop::Complete, Gap::Head | Gap::NotAncestor | Gap::Fold) => {
            ", and the clone holds the whole history (a force-push)".to_owned()
        }
        (Stop::Complete, Gap::Base) => ", and the clone holds the whole history".to_owned(),
        (Stop::FetchFailed(why), _) => format!(", and deepening the clone failed ({why})"),
        (Stop::Deepened, Gap::Base) => ", even with the clone deepened".to_owned(),
        (Stop::Deepened, _) => {
            ", even with the clone deepened (a force-push, or a head too far back)".to_owned()
        }
    };
    format!("{what}{how}")
}

/// Where the diff of what the pull request itself changed since `sha` starts, and whether the
/// base's changes still show in it. When the base was merged in since `sha`, `sha..HEAD` also
/// holds what the merge brought; the start is then a commit of `sha` with the base the pull
/// request now holds merged in (`git merge-tree`), so only the pull request's own changes are
/// left. A merge that conflicts, or history the clone lacks, keeps `sha` and says so.
async fn without_base(dir: &Path, base: &str, sha: &str) -> (String, bool) {
    let tip = format!("origin/{base}");
    let Ok(merged) = git(dir, &["merge-base", &tip, "HEAD"]).await else {
        return (sha.to_owned(), false);
    };
    if git(dir, &["merge-base", "--is-ancestor", &merged, sha])
        .await
        .is_ok()
    {
        return (sha.to_owned(), false);
    }
    let folded = async {
        let tree = git(dir, &["merge-tree", "--write-tree", sha, &merged]).await?;
        let tree = tree.lines().next().unwrap_or_default().to_owned();
        let message = "The last reviewed head with the base merged in (thrum review)";
        git(
            dir,
            &[
                "-c",
                "user.name=thrum review station",
                "-c",
                "user.email=thrum@invalid",
                "commit-tree",
                &tree,
                "-p",
                sha,
                "-p",
                &merged,
                "-m",
                message,
            ],
        )
        .await
    };
    match folded.await {
        Ok(commit) if thrum_protocol::is_commit(&commit) => (commit, false),
        _ => (sha.to_owned(), true),
    }
}

/// What the agent is told of `since` for `pr`.
fn since_note(pr: &PullRequest, since: &Since) -> String {
    let which = format!("{}: pull request #{}", pr.repository, pr.number);
    match since {
        Since::Scoped { sha, files, .. } if files.is_empty() => format!(
            "{which}: the last review read it at `{sha}`, and none of its own files changed \
             since. There is nothing new to review in it; still give each previous finding its \
             status."
        ),
        Since::Scoped {
            sha,
            from,
            base_in_diff,
            files,
        } => {
            let shown: Vec<&str> = files
                .iter()
                .take(MAX_SCOPED_FILES)
                .map(String::as_str)
                .collect();
            let more = match files.len().saturating_sub(MAX_SCOPED_FILES) {
                0 => String::new(),
                n => format!(
                    " and {n} more file(s) of its own that `git diff --name-only {from}..HEAD` \
                     lists"
                ),
            };
            let start = if from == sha {
                String::new()
            } else {
                format!(
                    " (`{from}` is that head with the base merged in since folded in by the \
                     runner, so the diff leaves out what the merge brought)"
                )
            };
            let noise = if *base_in_diff {
                " The base was merged in since that head, and its changes show in this diff too: \
                 they are not the pull request's."
            } else {
                ""
            };
            format!(
                "{which}: the last review read it at `{sha}`. Review for new findings only what \
                 changed since, in its own files: `git diff {from}..HEAD -- {}`{more}{start}. \
                 Code untouched since that head was reviewed already: report no new finding \
                 there, though a same-pattern search may still list it as a place of a new \
                 finding.{noise}",
                shown.join(" ")
            )
        }
        Since::Whole(why) => format!(
            "{which}: review the whole pull request, as in round 1, and say so in your answer: \
             {why}."
        ),
    }
}

impl Checkout {
    /// What the artifact records of the pull requests it read: each one checked out,
    /// at its head commit and on the branch it targets, with, for a review, the contract files
    /// the runner found. One whose head could not be named is left out, and so is one whose URL
    /// does not parse: the board merges none of them.
    pub fn reads(&self) -> Vec<PullRead> {
        let mut reads: Vec<PullRead> = Vec::new();
        for h in &self.heads {
            let Ok(url) = h.pr.url.parse() else {
                continue;
            };
            if !thrum_protocol::is_commit(&h.sha) || reads.iter().any(|r| r.url == url) {
                continue;
            }
            let contract_files = self
                .contract
                .iter()
                .find(|c| c.repository == h.pr.repository && c.number == h.pr.number)
                .map(contract_read);
            reads.push(PullRead {
                url,
                repository: h.pr.repository.clone(),
                head_sha: h.sha.clone(),
                base: h.base.clone(),
                contract_files,
            });
        }
        reads.truncate(thrum_protocol::MAX_PULL_READS);
        reads
    }
}

/// The problems of the pull request's `.thrum/`, read from its head commit into a directory of
/// its own; unreadable, that is the one finding.
pub(crate) async fn thrum_findings(repository: &str, dir: &Path, base: &str) -> Vec<Finding> {
    match project::Snapshot::of_head(dir).await {
        Ok(head) => {
            let mut found = feature_findings(repository, dir, head.path(), base).await;
            found.extend(project_findings(repository, dir, head.path(), base).await);
            found
        }
        Err(e) => {
            tracing::warn!(repository, error = %format!("{e:#}"), "the head's .thrum/ was not read");
            vec![Finding {
                severity: thrum_protocol::Severity::Major,
                repository: Some(repository.to_owned()),
                file: project::DIR.to_owned(),
                line: None,
                locations: Vec::new(),
                problem: "The runner could not read `.thrum/` at the pull request's head, so it \
                          is not checked."
                    .to_owned(),
                fix: "Run `thrumctl config check` on the branch, then the review again".to_owned(),
                verification: None,
            }]
        }
    }
}

/// The problems of the feature files (`.thrum/features/*.md`, `feature/v1`) the pull
/// request checked out at `dir` adds or changes against `base`, as `tree` holds them, each a `major` finding at its
/// line: the whole directory is read, so an index that lists a missing file counts too.
async fn feature_findings(repository: &str, dir: &Path, tree: &Path, base: &str) -> Vec<Finding> {
    use thrum_protocol::{FEATURES_DIR, FEATURES_INDEX, read_features};
    let range = format!("origin/{base}...HEAD");
    let Ok(changed) = git(dir, &["diff", "--name-only", &range, "--", FEATURES_DIR]).await else {
        return Vec::new();
    };
    let prefix = format!("{FEATURES_DIR}/");
    let changed: Vec<String> = changed
        .lines()
        .filter_map(|l| l.trim().strip_prefix(&prefix))
        .filter(|name| name.ends_with(".md") && !name.contains('/'))
        .map(str::to_owned)
        .collect();
    if changed.is_empty() {
        return Vec::new();
    }
    let mut files = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(tree.join(FEATURES_DIR)).await {
        while let Ok(Some(e)) = entries.next_entry().await {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Ok(text) = project::read_regular(&e.path()) {
                files.push((name, text));
            }
        }
    }
    let set = read_features(&files);
    let fix = "Write it in the feature/v1 format: frontmatter id, title, area, screens; the H1; \
               one paragraph; the sections Sub-features, How to get to it (user POV), Driving it, \
               Proof, Gotchas";
    let finding = |file: &str, p: &thrum_protocol::FeatureProblem| Finding {
        severity: thrum_protocol::Severity::Major,
        repository: Some(repository.to_owned()),
        file: format!("{prefix}{file}"),
        line: u32::try_from(p.line).ok().filter(|l| *l > 0),
        locations: Vec::new(),
        problem: format!(
            "The feature file does not hold: {}.",
            p.message.trim_end_matches('.')
        ),
        fix: fix.to_owned(),
        verification: None,
    };
    let mut out = Vec::new();
    for name in &changed {
        if name == FEATURES_INDEX {
            out.extend(set.index_problems.iter().map(|p| finding(name, p)));
        } else if let Some(f) = set.features.iter().find(|f| &f.file == name) {
            out.extend(f.problems.iter().map(|p| finding(name, p)));
        }
    }
    out.truncate(thrum_protocol::MAX_FINDINGS / 2);
    out
}

/// What the board is told of one pull request's contract files: the rule files it
/// changes count as contract files, so the board never merges a change to the rules
/// no person read; rule files that could not be taken leave it unknown.
fn contract_read(c: &ContractFiles) -> ContractRead {
    let process = &c.process;
    match &c.found {
        Found::Touched(files) => {
            let mut files = files.clone();
            files.extend(
                process
                    .iter()
                    .filter(|f| !files.contains(f))
                    .cloned()
                    .collect::<Vec<_>>(),
            );
            ContractRead::Touched { files }
        }
        Found::NoList if process.is_empty() => ContractRead::NoList {},
        Found::NoList => ContractRead::Touched {
            files: process.clone(),
        },
        Found::Unknown(why) => ContractRead::Unknown {
            reason: why.clone(),
        },
    }
}

/// The problems of the pull request's `.thrum/` when it changes anything there, each
/// a `major` finding at its file and line; the feature files' own problems are left to
/// [`feature_findings`], so none is reported twice.
async fn project_findings(repository: &str, dir: &Path, tree: &Path, base: &str) -> Vec<Finding> {
    let range = format!("origin/{base}...HEAD");
    let Ok(changed) = git(dir, &["diff", "--name-only", &range, "--", project::DIR]).await else {
        return Vec::new();
    };
    if changed.trim().is_empty() {
        return Vec::new();
    }
    let Err(problems) = project::check(tree) else {
        return Vec::new();
    };
    let features = format!("{}/", thrum_protocol::FEATURES_DIR);
    let mut out: Vec<Finding> = problems
        .into_iter()
        .filter(|p| !p.path.starts_with(&features))
        .map(|p| Finding {
            severity: thrum_protocol::Severity::Major,
            repository: Some(repository.to_owned()),
            file: p.path.clone(),
            line: p.line,
            locations: Vec::new(),
            problem: format!("The project interface does not hold: {p}."),
            fix: "Correct it to its format (docs/project-interface.md); \
                  `thrumctl config check` lists every problem"
                .to_owned(),
            verification: None,
        })
        .collect();
    out.truncate(thrum_protocol::MAX_FINDINGS / 2);
    out
}

/// What the agent is told about the rule files of `pr`'s checkout.
fn rules_note(pr: &PullRequest, taken: &Taken, kind: StationKind) -> String {
    let mut note = format!(
        "{}: the rule files in the working tree (`CLAUDE.md`, `AGENTS.md`, `.claude/`, `.thrum/`, \
         and what they link to or import) are `{}`'s, not the pull request's: \
         follow them. HEAD is still the pull request's commit; read its versions with `git show \
         HEAD:<path>`, and ignore them in `git status`.",
        pr.repository, taken.from
    );
    if kind == StationKind::Check {
        note.push_str(
            " Scripts and data (a skill's, or a project file they name) are the pull request's, so \
             its gates run as it has them.",
        );
    }
    if !taken.changed.is_empty() {
        let files: Vec<String> = taken.changed.iter().map(|f| format!("`{f}`")).collect();
        note.push_str(&format!(
            " Its branch changes {}: they do not apply to this run",
            files.join(", ")
        ));
        if kind == StationKind::Review {
            note.push_str(&format!(
                "; name them under `## {}` › {}",
                contract::SECTION,
                contract::PROCESS
            ));
        }
        note.push('.');
    }
    note
}

/// A review's answer with the feature files' findings added: they are major, so a
/// passing review fails; a `v2` job's artifact carries no findings, so it is left as it was.
pub fn with_feature_findings(
    job: &Job,
    mut out: StationOutput,
    found: &[Finding],
) -> StationOutput {
    if found.is_empty() || job.schema != thrum_protocol::JobSchema::V3 {
        return out;
    }
    if out.verdict == Verdict::Error {
        return out;
    }
    let lines: Vec<String> = found
        .iter()
        .map(|f| format!("- {}", f.line_text()))
        .collect();
    out.body = format!(
        "{}\n\n## Project files\n\nThe pull request's `.thrum/` files do not hold:\n\n{}\n",
        out.body.trim_end(),
        lines.join("\n")
    );
    out.findings.extend(found.iter().cloned());
    out.findings.truncate(thrum_protocol::MAX_FINDINGS);
    if out.verdict == Verdict::Pass {
        out.verdict = Verdict::Fail;
    }
    out
}

/// Put the checkout at `dir` on the default branch as the remote has it, and nothing beside it.
async fn back_to_default(dir: &Path) -> anyhow::Result<()> {
    let from = crate::commands::default_ref(dir)
        .await
        .map_err(|why| anyhow::anyhow!(why))?;
    git(dir, &["checkout", "--quiet", "--force", "--detach", &from]).await?;
    git(dir, &["clean", "--quiet", "-ffdx"]).await?;
    // Not whether git shows a file as changed: its own attributes may always do that.
    let left = git(dir, &["ls-files", "--others"]).await?;
    anyhow::ensure!(
        left.is_empty(),
        "files are left beside the default branch's"
    );
    Ok(())
}

/// Check out `pr`'s head in `dir`: the item's branch when the remote has it (the build's), else
/// GitHub's pull request ref. Forced: another pull request of the repository may have left its
/// rule files changed.
async fn head(job: &Job, repo: &Repository, dir: &Path, pr: &PullRequest) -> anyhow::Result<Head> {
    let default = git(dir, &["rev-parse", "--abbrev-ref", "origin/HEAD"])
        .await
        .ok()
        .and_then(|h| h.strip_prefix("origin/").map(str::to_owned));
    let default = match default {
        Some(d) => d,
        None => git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).await?,
    };
    let base = repo
        .base
        .clone()
        .filter(|b| !b.trim().is_empty())
        .unwrap_or(default.clone());
    if base != default {
        fetch_branch(dir, &base).await?;
    }
    let branch = job.item.branch.clone().filter(|b| !b.trim().is_empty());
    if let Some(branch) = &branch {
        if fetch_branch(dir, branch).await.is_ok() {
            let tracking = format!("origin/{branch}");
            git(
                dir,
                &["checkout", "--quiet", "--force", "-B", branch, &tracking],
            )
            .await?;
            return Ok(Head {
                branch: branch.clone(),
                base,
                default,
                refspec: format!("+refs/heads/{branch}:refs/remotes/origin/{branch}"),
            });
        }
    }
    let local = format!("pr-{}", pr.number);
    let refspec = format!("+refs/pull/{}/head:refs/remotes/origin/{local}", pr.number);
    let depth = format!("--depth={}", crate::build::CLONE_DEPTH);
    git(dir, &["fetch", "--quiet", &depth, "origin", &refspec]).await?;
    let tracking = format!("origin/{local}");
    git(
        dir,
        &["checkout", "--quiet", "--force", "-B", &local, &tracking],
    )
    .await?;
    Ok(Head {
        branch: local,
        base,
        default,
        refspec,
    })
}

/// The last review of a spent loop: a fail becomes `needs_human`, with the findings still
/// open listed for staff (those that count), and the item stays in Review.
pub fn last_round(job: &Job, mut out: StationOutput) -> StationOutput {
    let Some(fix) = job.auto_fix.filter(|f| f.exhausted()) else {
        return out;
    };
    if job.station.kind != StationKind::Review || out.verdict != Verdict::Fail {
        return out;
    }
    let open: Vec<String> = out
        .findings
        .iter()
        .filter(|f| f.counts())
        .map(|f| format!("- {}", f.line_text()))
        .collect();
    let open = if open.is_empty() {
        "See the Findings above.".to_owned()
    } else {
        open.join("\n")
    };
    out.verdict = Verdict::NeedsHuman;
    out.body = format!(
        "{}\n\n## Handover\n\nThe fix loop is spent: the build already had {} round(s) to fix \
         the review's findings, and these blocking or major ones are still open. A person \
         decides: fix them on the branch, send the build back with what to do, or skip the \
         review.\n\n{open}\n",
        thrum_protocol::without_section(&out.body, "Handover").trim(),
        fix.rounds
    );
    out
}

/// What the runner makes of a review's answer before it is published: the feature files'
/// findings added, the last round of a spent fix loop handed to staff, and the contract files
/// a person reads before merging. A leased review publishes the result; an eval
/// scores it.
pub fn post_process(
    job: &Job,
    contract: &[ContractFiles],
    out: StationOutput,
    features: &[Finding],
) -> StationOutput {
    let mut held = last_round(job, with_feature_findings(job, out, features));
    if held.verdict != Verdict::Error {
        held.body = contract::read_before_merging(contract, &held.body);
    }
    held
}

/// The token the review is posted with: the runner's, else `gh`'s own login when the runner
/// talks to GitHub itself.
pub(crate) async fn token(cfg: &RunnerConfig) -> Option<String> {
    if let Some(t) = cfg.github_token.clone() {
        return Some(t);
    }
    if cfg.github_api.trim_end_matches('/') != GITHUB_API {
        return None;
    }
    let out = tokio::process::Command::new("gh")
        .args(["auth", "token"])
        .output()
        .await
        .ok()?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !token.is_empty()).then_some(token)
}

/// What GitHub shows of the findings: every one but those the verifier rejected.
fn posted(findings: &[Finding]) -> Vec<&Finding> {
    findings
        .iter()
        .filter(|f| {
            f.verification
                .as_ref()
                .is_none_or(|v| v.result != VerifyResult::Rejected)
        })
        .collect()
}

/// How a finding's severity reads on GitHub: a plausible one as minor, not confirmed.
fn severity_text(f: &Finding) -> String {
    match &f.verification {
        Some(v) if v.result == VerifyResult::Plausible => {
            format!("**minor** · not confirmed (reported as {})", f.severity)
        }
        _ => format!("**{}**", f.severity),
    }
}

/// One inline comment: a place of a finding inside the pull request's diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inline<'a> {
    pub finding: &'a Finding,
    pub file: &'a str,
    pub line: u32,
}

/// A finding in the review's body, with those of its places that are not inline comments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed<'a> {
    pub finding: &'a Finding,
    pub places: Vec<(&'a str, Option<u32>)>,
}

/// The findings for `pr`: those in its repository, or every one when the item has one pull
/// request. Each place with a line inside the diff's `hunks` is an inline comment, every place
/// when the hunks are unknown; the finding's other places go in the body. A finding
/// that names no repository on an item with several goes in each review's body, never inline.
fn findings_for<'a>(
    pr: &PullRequest,
    many: bool,
    hunks: Option<&Hunks>,
    findings: &[&'a Finding],
) -> (Vec<Inline<'a>>, Vec<Listed<'a>>) {
    let mut inline = Vec::new();
    let mut body = Vec::new();
    for &f in findings {
        match (&f.repository, many) {
            (Some(r), true) if *r != pr.repository => continue,
            (None, true) => {
                body.push(Listed {
                    finding: f,
                    places: f.places().collect(),
                });
                continue;
            }
            _ => {}
        }
        let mut rest = Vec::new();
        for (file, line) in f.places() {
            match line {
                Some(line) if hunks.is_none_or(|h| h.contains(file, line)) => {
                    inline.push(Inline {
                        finding: f,
                        file,
                        line,
                    });
                }
                _ => rest.push((file, line)),
            }
        }
        if !rest.is_empty() {
            body.push(Listed {
                finding: f,
                places: rest,
            });
        }
    }
    (inline, body)
}

/// An inline comment's text; at a finding's other place it says it is the same problem as at
/// the first.
fn comment_text(c: &Inline) -> String {
    let f = c.finding;
    let same = if f.places().next() == Some((c.file, Some(c.line))) {
        String::new()
    } else {
        format!(" · the same problem as at `{}`", f.place())
    };
    format!(
        "{}{same}: {}\n\n**Fix:** {}",
        severity_text(f),
        f.problem.trim(),
        f.fix.trim()
    )
}

/// `` `a.rs:12` (also `b.rs:4`, `c.rs`) ``.
fn places_text(places: &[(&str, Option<u32>)]) -> String {
    let text = |(file, line): &(&str, Option<u32>)| match line {
        Some(l) => format!("`{file}:{l}`"),
        None => format!("`{file}`"),
    };
    let Some((first, others)) = places.split_first() else {
        return String::new();
    };
    if others.is_empty() {
        return text(first);
    }
    let others: Vec<String> = others.iter().map(text).collect();
    format!("{} (also {})", text(first), others.join(", "))
}

/// The request body of one GitHub review: `COMMENT`, with `inline` as comments on the lines of
/// the pull request's version of each file and `listed` in the body.
pub fn review_request(
    job: &Job,
    out: &StationOutput,
    inline: &[Inline],
    listed: &[Listed],
) -> Value {
    let round = job
        .auto_fix
        .map(|f| {
            format!(
                " · after {} of {} fix rounds",
                f.rounds.min(f.max_rounds),
                f.max_rounds
            )
        })
        .unwrap_or_default();
    // A pass the verifier made of a fail: the finder's summary describes what it rejected.
    let unconfirmed = out
        .findings
        .iter()
        .filter(|f| f.severity.blocks() && !f.counts())
        .count();
    let summary = if out.verdict == Verdict::Pass && unconfirmed > 0 {
        format!(
            "The review's {unconfirmed} blocking or major finding(s) were not confirmed by the \
             independent verifier: rejected ones are left out, the others are listed as minor."
        )
    } else {
        out.summary.trim().to_owned()
    };
    let mut body = format!(
        "**thrum review** of {} · {}{round}\n\n{summary}\n",
        job.item.key, out.verdict,
    );
    if !listed.is_empty() {
        body.push_str("\n**Findings**\n\n");
        for l in listed {
            body.push_str(&format!(
                "- {} {}: {} **Fix:** {}\n",
                severity_text(l.finding),
                places_text(&l.places),
                l.finding.problem.trim(),
                l.finding.fix.trim()
            ));
        }
    }
    if inline.is_empty() && listed.is_empty() {
        body.push_str("\nNo findings.\n");
    }
    body.push_str(
        "\n<sub>Posted by the thrum review station. Blocking and major findings are checked by \
         an independent verifier before they send the item back to its build on the board; \
         minor and nit ones, and those not confirmed, are advice. A person merges.</sub>\n",
    );
    let comments: Vec<Value> = inline
        .iter()
        .map(|c| {
            json!({
                "path": c.file, "line": c.line, "side": "RIGHT", "body": comment_text(c),
            })
        })
        .collect();
    json!({ "event": "COMMENT", "body": body, "comments": comments })
}

/// Post `body` as a review of `pr`; returns the review's URL.
async fn post_review(
    cfg: &RunnerConfig,
    token: &str,
    pr: &PullRequest,
    body: &Value,
) -> Result<String, (reqwest::StatusCode, String)> {
    let http = reqwest::Client::builder()
        .user_agent("thrum-runner")
        .build()
        .map_err(|e| (reqwest::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let api = cfg.github_api.trim_end_matches('/');
    let res = http
        .post(format!(
            "{api}/repos/{}/pulls/{}/reviews",
            pr.github, pr.number
        ))
        .bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .json(body)
        .send()
        .await
        .map_err(|e| (reqwest::StatusCode::BAD_GATEWAY, e.to_string()))?;
    let status = res.status();
    let answer: Value = res.json().await.unwrap_or(Value::Null);
    match answer["html_url"].as_str() {
        Some(url) if status.is_success() => Ok(url.to_owned()),
        _ => Err((status, answer.to_string())),
    }
}

/// Post the review on each of the item's pull requests and record where: a `## GitHub review`
/// section and one link per review. Only places inside the diff of the pull request's checked
/// out head go inline; a comment GitHub still cannot place refuses the whole review, so it is
/// posted again with every finding in its body.
pub async fn publish(
    cfg: &RunnerConfig,
    job: &Job,
    leased: &GitHubTokens,
    heads: &[CheckedHead],
    mut out: StationOutput,
) -> StationOutput {
    if job.station.kind != StationKind::Review || out.verdict == Verdict::Error {
        return out;
    }
    let prs = pull_requests(job);
    if prs.is_empty() {
        out.body = format!(
            "{}\n\n## GitHub review\n\nNot posted: the item links no pull request on GitHub.\n",
            out.body.trim()
        );
        return out;
    }
    let own = if prs.iter().all(|pr| leased.get(&pr.github).is_some()) {
        None
    } else {
        token(cfg).await
    };
    let many = prs.len() > 1;
    let shown = posted(&out.findings);
    let mut lines = Vec::new();
    for pr in &prs {
        // The board's app token for this repository, else the runner's own.
        let Some(token) = leased.get(&pr.github).or(own.as_deref()) else {
            lines.push(format!(
                "- {}#{}: not posted: the board's GitHub App is not installed on this repository's \
                 owner and this runner has no THRUM_GITHUB_TOKEN",
                pr.github, pr.number
            ));
            continue;
        };
        let hunks = heads
            .iter()
            .find(|h| h.pr.url == pr.url)
            .and_then(|h| h.hunks.as_ref());
        let (inline, listed) = findings_for(pr, many, hunks, &shown);
        let request = review_request(job, &out, &inline, &listed);
        let mut posted = post_review(cfg, token, pr, &request).await;
        if let Err((reqwest::StatusCode::UNPROCESSABLE_ENTITY, _)) = &posted {
            if !inline.is_empty() {
                let (_, all) = findings_for(pr, many, Some(&Hunks::default()), &shown);
                let request = review_request(job, &out, &[], &all);
                posted = post_review(cfg, token, pr, &request).await;
            }
        }
        match posted {
            Ok(url) => {
                lines.push(format!("- {url}"));
                out.links.push(OutputLink {
                    kind: LinkKind::Other,
                    url,
                    title: Some(format!("GitHub review of {}#{}", pr.github, pr.number)),
                });
            }
            Err((status, said)) => {
                let said: String = said.chars().take(300).collect();
                lines.push(format!(
                    "- {}#{}: not posted: GitHub answered {status}: {said}",
                    pr.github, pr.number
                ));
            }
        }
    }
    out.body = format!(
        "{}\n\n## GitHub review\n\n{}\n",
        out.body.trim(),
        lines.join("\n")
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use thrum_protocol::Severity;

    fn finding(repository: Option<&str>, line: Option<u32>) -> Finding {
        Finding {
            severity: Severity::Major,
            repository: repository.map(str::to_owned),
            file: "src/a.rs".to_owned(),
            line,
            locations: Vec::new(),
            problem: "p".to_owned(),
            fix: "f".to_owned(),
            verification: None,
        }
    }

    #[test]
    fn a_pull_request_url_names_its_repository_and_number() {
        let url: url::Url = "https://github.com/example/app/pull/41".parse().unwrap();
        assert_eq!(
            parse_pull_request(&url),
            Some(("example/app".to_owned(), 41))
        );
        let issue: url::Url = "https://github.com/example/app/issues/41".parse().unwrap();
        assert_eq!(parse_pull_request(&issue), None);
    }

    #[test]
    fn findings_go_to_their_pull_request() {
        let pr = |repository: &str| PullRequest {
            repository: repository.to_owned(),
            github: format!("example/{repository}"),
            number: 1,
            url: String::new(),
        };
        let all = [
            finding(Some("api"), Some(3)),
            finding(Some("web"), Some(4)),
            finding(None, Some(5)),
            finding(Some("api"), None),
        ];
        let refs: Vec<&Finding> = all.iter().collect();
        fn found<'a>(f: &[Inline<'a>]) -> Vec<&'a Finding> {
            f.iter().map(|c| c.finding).collect()
        }
        fn listed<'a>(l: &[Listed<'a>]) -> Vec<&'a Finding> {
            l.iter().map(|l| l.finding).collect()
        }
        let (inline, body) = findings_for(&pr("api"), true, None, &refs);
        assert_eq!(found(&inline), [&all[0]]);
        assert_eq!(listed(&body), [&all[2], &all[3]]);
        // One pull request takes every finding; one without a line goes in the body.
        let (inline, body) = findings_for(&pr("api"), false, None, &refs);
        assert_eq!(found(&inline), [&all[0], &all[1], &all[2]]);
        assert_eq!(listed(&body), [&all[3]]);
    }

    #[test]
    fn each_place_inside_the_diff_is_a_comment_and_the_rest_are_in_the_body() {
        let pr = PullRequest {
            repository: "api".to_owned(),
            github: "example/api".to_owned(),
            number: 1,
            url: String::new(),
        };
        let mut swept = finding(None, Some(3));
        swept.locations = vec![
            thrum_protocol::Location {
                file: "src/b.rs".to_owned(),
                line: Some(4),
            },
            thrum_protocol::Location {
                file: "src/c.rs".to_owned(),
                line: Some(90),
            },
            thrum_protocol::Location {
                file: "src/d.rs".to_owned(),
                line: None,
            },
        ];
        let outside = finding(None, Some(40));
        let hunks = Hunks::parse(
            "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,5 +1,6 @@\n\
             diff --git a/src/b.rs b/src/b.rs\n--- a/src/b.rs\n+++ b/src/b.rs\n\
             @@ -2,3 +2,4 @@\n",
        );
        let refs = [&swept, &outside];
        let (inline, listed) = findings_for(&pr, false, Some(&hunks), &refs);
        assert_eq!(
            inline.iter().map(|c| (c.file, c.line)).collect::<Vec<_>>(),
            [("src/a.rs", 3), ("src/b.rs", 4)]
        );
        assert_eq!(
            listed
                .iter()
                .map(|l| (l.finding.line, l.places.clone()))
                .collect::<Vec<_>>(),
            [
                (Some(3), vec![("src/c.rs", Some(90)), ("src/d.rs", None)]),
                (Some(40), vec![("src/a.rs", Some(40))]),
            ]
        );
        let out = failing();
        let request = review_request(&review_job(1), &out, &inline, &listed);
        assert_eq!(request["comments"][0]["body"], "**major**: p\n\n**Fix:** f");
        assert_eq!(
            request["comments"][1],
            json!({ "path": "src/b.rs", "line": 4, "side": "RIGHT",
                    "body": "**major** · the same problem as at `src/a.rs:3`: p\n\n**Fix:** f" })
        );
        let body = request["body"].as_str().unwrap();
        assert!(
            body.contains("- **major** `src/c.rs:90` (also `src/d.rs`): p **Fix:** f\n"),
            "{body}"
        );
        assert!(
            body.contains("- **major** `src/a.rs:40`: p **Fix:** f\n"),
            "{body}"
        );
        // Unknown hunks: every place with a line goes inline, as before.
        let (inline, listed) = findings_for(&pr, false, None, &refs);
        assert_eq!(inline.len(), 4);
        assert_eq!(listed[0].places, [("src/d.rs", None)]);
    }

    fn as_listed<'a>(findings: &[&'a Finding]) -> Vec<Listed<'a>> {
        findings
            .iter()
            .map(|f| Listed {
                finding: f,
                places: f.places().collect(),
            })
            .collect()
    }

    fn review_job(rounds: u32) -> Job {
        let mut job: Job =
            serde_json::from_str(include_str!("../../../schemas/examples/job.v3.review.json"))
                .unwrap();
        job.auto_fix = Some(thrum_protocol::AutoFix {
            rounds,
            max_rounds: 3,
        });
        job
    }

    fn failing() -> StationOutput {
        StationOutput {
            verdict: Verdict::Fail,
            summary: "A major one.".to_owned(),
            body: "## Findings\nx\n\n## Contracts\ny".to_owned(),
            links: Vec::new(),
            reply: None,
            pull_request: None,
            parts: Vec::new(),
            next: None,
            decisions: Vec::new(),
            findings: vec![finding(None, Some(3)), {
                let mut nit = finding(None, Some(4));
                nit.severity = Severity::Nit;
                nit
            }],
            previous_findings: Vec::new(),
            duplicate_of: None,
            waits_for: Vec::new(),
            features: Vec::new(),
            feature_map: None,
            feature_results: None,
        }
    }

    #[test]
    fn a_spent_loop_hands_the_open_findings_to_staff() {
        let held = last_round(&review_job(3), failing());
        assert_eq!(held.verdict, Verdict::NeedsHuman);
        assert!(
            held.body.ends_with(
                "## Handover\n\nThe fix loop is spent: the build already had 3 round(s) to fix \
                 the review's findings, and these blocking or major ones are still open. A \
                 person decides: fix them on the branch, send the build back with what to do, \
                 or skip the review.\n\n- [major] src/a.rs:3: p Fix: f\n"
            ),
            "{}",
            held.body
        );
        // Rounds left: the fail stands, and the board sends it back.
        assert_eq!(last_round(&review_job(2), failing()).verdict, Verdict::Fail);
    }

    fn verified(mut f: Finding, result: VerifyResult) -> Finding {
        f.verification = Some(thrum_protocol::Verification {
            result,
            reason: "src/a.rs:3 shows it.".to_owned(),
        });
        f
    }

    /// A failing review whose major findings the verifier confirmed (line 3), found plausible
    /// (line 5) and rejected (line 6); a nit rides along (line 4).
    fn verified_failing() -> StationOutput {
        let mut out = failing();
        out.findings[0] = verified(out.findings[0].clone(), VerifyResult::Confirmed);
        out.findings
            .push(verified(finding(None, Some(5)), VerifyResult::Plausible));
        out.findings
            .push(verified(finding(None, Some(6)), VerifyResult::Rejected));
        out
    }

    #[test]
    fn a_fenced_handover_in_the_findings_is_text_on_the_last_round() {
        let mut out = failing();
        out.body = "## Findings\n```\n## Handover\nquoted\n```\n\n## Contracts\ny".to_owned();
        let held = last_round(&review_job(3), out);
        assert_eq!(
            thrum_protocol::body_sections(&held.body),
            ["Findings", "Contracts", "Handover"]
        );
        assert!(
            held.body.contains("```\n## Handover\nquoted\n```"),
            "{}",
            held.body
        );
    }

    #[test]
    fn a_spent_loop_hands_over_only_the_findings_that_count() {
        let held = last_round(&review_job(3), verified_failing());
        assert_eq!(held.verdict, Verdict::NeedsHuman);
        let handover = thrum_protocol::section_text(&held.body, "Handover").unwrap();
        assert!(
            handover.ends_with("or skip the review.\n\n- [major] src/a.rs:3: p Fix: f"),
            "{handover}"
        );
    }

    #[test]
    fn github_shows_no_rejected_finding_and_a_plausible_one_as_minor() {
        let out = verified_failing();
        let shown = posted(&out.findings);
        assert_eq!(
            shown.iter().map(|f| f.line).collect::<Vec<_>>(),
            [Some(3), Some(4), Some(5)]
        );
        let pr = &pull_requests(&review_job(1))[0];
        let (all, _) = findings_for(pr, false, None, &shown);
        let (inline, listed) = (all[..1].to_vec(), as_listed(&shown[1..]));
        let request = review_request(&review_job(1), &out, &inline, &listed);
        assert_eq!(request["comments"][0]["body"], "**major**: p\n\n**Fix:** f");
        let body = request["body"].as_str().unwrap();
        assert!(
            body.contains(
                "- **minor** · not confirmed (reported as major) `src/a.rs:5`: p **Fix:** f\n"
            ),
            "{body}"
        );
        assert!(!body.contains("src/a.rs:6"), "{body}");
        assert!(
            body.contains("checked by an independent verifier"),
            "{body}"
        );
        assert_eq!(
            comment_text(&all[2]),
            "**minor** · not confirmed (reported as major): p\n\n**Fix:** f"
        );
        // The artifact keeps every finding with its own severity.
        assert_eq!(out.findings.len(), 4);
        assert_eq!(out.findings[2].severity, Severity::Major);
    }

    #[test]
    fn a_pass_the_verifier_made_does_not_post_the_finders_summary() {
        let mut out = verified_failing();
        out.findings.remove(0);
        out.verdict = Verdict::Pass;
        out.summary = "The box ignores the sign. The verifier confirmed none.".to_owned();
        let shown = posted(&out.findings);
        let request = review_request(&review_job(1), &out, &[], &as_listed(&shown));
        let body = request["body"].as_str().unwrap();
        assert!(
            body.starts_with(
                "**thrum review** of EX-12.1 · pass · after 1 of 3 fix rounds\n\nThe review's 2 \
                 blocking or major finding(s) were not confirmed by the independent verifier: \
                 rejected ones are left out, the others are listed as minor.\n"
            ),
            "{body}"
        );
        assert!(!body.contains("ignores the sign"), "{body}");
    }

    #[test]
    fn the_verifiers_result_covers_every_place_of_a_finding() {
        let mut swept = finding(None, Some(3));
        swept.locations = vec![thrum_protocol::Location {
            file: "src/b.rs".to_owned(),
            line: Some(4),
        }];
        let pr = &pull_requests(&review_job(1))[0];
        let plausible = verified(swept.clone(), VerifyResult::Plausible);
        let shown = posted(std::slice::from_ref(&plausible));
        let (inline, _) = findings_for(pr, false, None, &shown);
        assert_eq!(inline.len(), 2);
        assert!(
            inline
                .iter()
                .all(|c| comment_text(c).starts_with("**minor** · not confirmed")),
            "{inline:?}"
        );
        let rejected = [verified(swept, VerifyResult::Rejected)];
        assert!(posted(&rejected).is_empty());
    }

    #[tokio::test]
    async fn a_refused_comment_posts_the_shown_findings_in_the_body() {
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let github = MockServer::start().await;
        let pull = "https://github.com/example/example-app/pull/41";
        let reviews = "/repos/example/example-app/pulls/41/reviews";
        Mock::given(method("POST"))
            .and(path(reviews))
            .and(body_partial_json(json!({ "comments": [{ "line": 3 }] })))
            .respond_with(ResponseTemplate::new(422).set_body_json(json!({ "message": "line" })))
            .expect(1)
            .mount(&github)
            .await;
        Mock::given(method("POST"))
            .and(path(reviews))
            .and(body_partial_json(json!({ "comments": [] })))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "html_url": format!("{pull}#pullrequestreview-2") })),
            )
            .expect(1)
            .mount(&github)
            .await;
        let cfg = RunnerConfig {
            github_api: github.uri(),
            ..test_config()
        };
        let job = review_job(1);
        let leased =
            GitHubTokens([("example/example-app".to_owned(), "ghs_app".to_owned())].into());
        let posted = publish(&cfg, &job, &leased, &[], verified_failing()).await;
        assert!(
            posted.body.contains("pullrequestreview-2"),
            "{}",
            posted.body
        );
        let requests = github.received_requests().await.unwrap();
        let last: Value = serde_json::from_slice(&requests[1].body).unwrap();
        let body = last["body"].as_str().unwrap();
        assert!(body.contains("- **major** `src/a.rs:3`"), "{body}");
        assert!(
            body.contains("not confirmed (reported as major) `src/a.rs:5`"),
            "{body}"
        );
        assert!(!body.contains("src/a.rs:6"), "{body}");
    }

    fn test_config() -> RunnerConfig {
        RunnerConfig {
            server: "http://board.invalid".to_owned(),
            token: "runner".to_owned(),
            name: "laptop".to_owned(),
            kind: thrum_protocol::RunnerKind::Device,
            agent: crate::agent::AgentSpec::claude(None),
            checkout: false,
            work_dir: std::env::temp_dir(),
            run_url: None,
            parallel: 1,
            wait_seconds: 0,
            allowed: Vec::new(),
            github_api: "http://github.invalid".to_owned(),
            github_token: None,
            chat: false,
            chat_seconds: 300,
            tasks: false,
            task_seconds: 600,
            routines: false,
            mcp_commands: false,
            health: Default::default(),
            min_free_mb: 1024,
        }
    }

    #[test]
    fn the_review_request_is_one_comment_review() {
        let out = failing();
        let inline = [Inline {
            finding: &out.findings[0],
            file: "src/a.rs",
            line: 3,
        }];
        let listed = as_listed(&[&out.findings[1]]);
        let request = review_request(&review_job(1), &out, &inline, &listed);
        assert_eq!(request["event"], "COMMENT");
        assert_eq!(
            request["comments"],
            json!([{ "path": "src/a.rs", "line": 3, "side": "RIGHT",
                     "body": "**major**: p\n\n**Fix:** f" }])
        );
        let body = request["body"].as_str().unwrap();
        assert!(
            body.starts_with("**thrum review** of EX-12.1 · fail · after 1 of 3 fix rounds\n"),
            "{body}"
        );
        assert!(
            body.contains("- **nit** `src/a.rs:4`: p **Fix:** f\n"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn a_review_is_posted_with_the_token_the_board_leased_for_its_repository() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let github = MockServer::start().await;
        let pull = "https://github.com/example/example-app/pull/41";
        Mock::given(method("POST"))
            .and(path("/repos/example/example-app/pulls/41/reviews"))
            .and(header("authorization", "Bearer ghs_app"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "html_url": format!("{pull}#pullrequestreview-1") })),
            )
            .expect(1)
            .mount(&github)
            .await;
        let cfg = RunnerConfig {
            server: "http://board.invalid".to_owned(),
            token: "runner".to_owned(),
            name: "laptop".to_owned(),
            kind: thrum_protocol::RunnerKind::Device,
            agent: crate::agent::AgentSpec::claude(None),
            checkout: false,
            work_dir: std::env::temp_dir(),
            run_url: None,
            parallel: 1,
            wait_seconds: 0,
            allowed: Vec::new(),
            github_api: github.uri(),
            github_token: Some("the-runner-own".to_owned()),
            chat: false,
            chat_seconds: 300,
            tasks: false,
            task_seconds: 600,
            routines: false,
            mcp_commands: false,
            health: Default::default(),
            min_free_mb: 1024,
        };
        let job: Job =
            serde_json::from_str(include_str!("../../../schemas/examples/job.v3.review.json"))
                .unwrap();
        let out: StationOutput = serde_json::from_value(json!({
            "verdict": "pass", "summary": "Fine.", "body": "## Findings\nNone.",
        }))
        .unwrap();
        // The board names the repository in GitHub's case; the link may differ.
        let leased =
            GitHubTokens([("Example/Example-App".to_owned(), "ghs_app".to_owned())].into());
        assert_eq!(format!("{leased:?}"), "{\"Example/Example-App\"}");
        let posted = publish(&cfg, &job, &leased, &[], out).await;
        assert!(
            posted
                .body
                .contains(&format!("## GitHub review\n\n- {pull}#pullrequestreview-1")),
            "{}",
            posted.body
        );
    }
}

#[cfg(test)]
mod feature_file_tests {
    use super::*;

    #[test]
    fn changed_rule_files_count_as_contract_files_for_the_board() {
        let with = |found: Found, process: Vec<String>| {
            contract_read(&ContractFiles {
                repository: "repo".to_owned(),
                number: 3,
                found,
                process,
            })
        };
        let rules = || vec!["CLAUDE.md".to_owned()];
        assert_eq!(
            with(Found::NoList, rules()),
            ContractRead::Touched {
                files: vec!["CLAUDE.md".to_owned()]
            }
        );
        assert_eq!(
            with(Found::Touched(vec!["src/a.rs".to_owned()]), rules()),
            ContractRead::Touched {
                files: vec!["src/a.rs".to_owned(), "CLAUDE.md".to_owned()]
            }
        );
        assert_eq!(with(Found::NoList, Vec::new()), ContractRead::NoList {});
    }

    fn run(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    #[tokio::test]
    async fn a_pull_requests_malformed_feature_file_is_a_major_finding() {
        let root = std::env::temp_dir().join(format!("thrum-ff-{}", uuid::Uuid::new_v4()));
        let (bare, dir) = (root.join("r.git"), root.join("r"));
        std::fs::create_dir_all(&dir).unwrap();
        run(
            &root,
            &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
        );
        run(&dir, &["init", "-q", "-b", "main"]);
        let commit = |m: &str| {
            run(&dir, &["add", "-A"]);
            run(
                &dir,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@e",
                    "commit",
                    "-q",
                    "-m",
                    m,
                ],
            );
        };
        std::fs::write(dir.join("README.md"), "r\n").unwrap();
        commit("first");
        run(&dir, &["remote", "add", "origin", bare.to_str().unwrap()]);
        run(&dir, &["push", "-q", "origin", "main"]);
        run(&dir, &["fetch", "-q", "origin"]);
        run(&dir, &["checkout", "-q", "-b", "pr"]);
        std::fs::create_dir_all(dir.join(".thrum/features")).unwrap();
        std::fs::write(
            dir.join(".thrum/features/refund.md"),
            "---\nid: refund\ntitle: Refund\narea: Sales\n---\n\n# Refund\n\nA user refunds.\n",
        )
        .unwrap();
        commit("feat: refunds");
        let found = feature_findings("api", &dir, &dir, "main").await;
        assert_eq!(found.len(), 5, "{found:?}");
        assert_eq!(found[0].file, ".thrum/features/refund.md");
        assert_eq!(found[0].severity, thrum_protocol::Severity::Major);
        assert_eq!(found[0].line, None);
        assert!(
            found[0].problem.contains("`## Sub-features` is missing"),
            "{:?}",
            found[0]
        );
        // A pull request that changes no feature file has none.
        run(&dir, &["checkout", "-q", "main"]);
        assert!(feature_findings("api", &dir, &dir, "main").await.is_empty());
        std::fs::remove_dir_all(root).ok();
    }
}

#[cfg(test)]
mod scoped_diff_tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@e"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn commit(dir: &Path, file: &str, text: &str) -> String {
        std::fs::write(dir.join(file), text).unwrap();
        run(dir, &["add", "-A"]);
        run(dir, &["commit", "-q", "-m", file]);
        run(dir, &["rev-parse", "HEAD"])
    }

    const PR: &str = "+refs/heads/pr:refs/remotes/origin/pr";

    /// A bare `origin` and a working copy `dir` on `main` with `x.rs` (lines 1 to 10), pushed;
    /// the pull request's branch `pr` is made from it.
    struct Repo {
        root: PathBuf,
        bare: PathBuf,
        dir: PathBuf,
    }

    impl Repo {
        fn new() -> Repo {
            let root = std::env::temp_dir().join(format!("thrum-since-{}", uuid::Uuid::new_v4()));
            let (bare, dir) = (root.join("r.git"), root.join("r"));
            std::fs::create_dir_all(&dir).unwrap();
            run(
                &root,
                &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
            );
            run(&dir, &["init", "-q", "-b", "main"]);
            commit(&dir, "x.rs", &lines(&[]));
            run(&dir, &["remote", "add", "origin", bare.to_str().unwrap()]);
            run(&dir, &["push", "-q", "origin", "main"]);
            run(&dir, &["checkout", "-q", "-b", "pr"]);
            Repo { root, bare, dir }
        }

        fn push(&self, branch: &str) {
            run(&self.dir, &["push", "-q", "origin", branch]);
            run(&self.dir, &["fetch", "-q", "origin"]);
        }

        /// `main` gains `changes` to x.rs (and is pushed), and `pr` merges it in.
        fn merge_base_change(&self, changes: &[(usize, &str)]) {
            run(&self.dir, &["checkout", "-q", "main"]);
            commit(&self.dir, "x.rs", &lines(changes));
            self.push("main");
            run(&self.dir, &["checkout", "-q", "pr"]);
        }

        /// A clone as the runner makes one: `--depth 50` of the default branch, then the pull
        /// request's branch fetched as deep and checked out.
        async fn runner_clone(&self, name: &str) -> PathBuf {
            let clone = self.root.join(name);
            let url = format!("file://{}", self.bare.display());
            crate::run::clone_default(&url, &clone).await.unwrap();
            run(&clone, &["fetch", "-q", "--depth=50", "origin", PR]);
            run(&clone, &["checkout", "-q", "-B", "pr", "origin/pr"]);
            clone
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.root).ok();
        }
    }

    /// x.rs: lines 1 to 10, `changes` replacing some.
    fn lines(changes: &[(usize, &str)]) -> String {
        (1..=10)
            .map(|n| {
                let text = changes
                    .iter()
                    .find(|(l, _)| *l == n)
                    .map_or(format!("line {n}"), |(_, t)| (*t).to_owned());
                format!("{text}\n")
            })
            .collect()
    }

    fn pr() -> PullRequest {
        PullRequest {
            repository: "api".to_owned(),
            github: "example/api".to_owned(),
            number: 7,
            url: "https://GitHub.com/example/api/pull/7".to_owned(),
        }
    }

    fn scoped_files(since: &Since) -> Vec<String> {
        match since {
            Since::Scoped { files, .. } => files.clone(),
            Since::Whole(why) => panic!("the whole pull request: {why}"),
        }
    }

    #[tokio::test]
    async fn a_fix_round_reads_only_its_own_files_changed_since_the_last_head() {
        let repo = Repo::new();
        let d = &repo.dir;
        commit(d, "a.rs", "a\n");
        let reviewed = commit(d, "b.rs", "b\n");
        commit(d, "b.rs", "b fixed\n");
        let since = since(d, "main", PR, Some(&reviewed)).await;
        assert_eq!(
            since,
            Since::Scoped {
                sha: reviewed.clone(),
                from: reviewed.clone(),
                base_in_diff: false,
                files: vec!["b.rs".to_owned()],
            }
        );
        assert_eq!(
            since_note(&pr(), &since),
            format!(
                "api: pull request #7: the last review read it at `{0}`. Review for new findings \
                 only what changed since, in its own files: `git diff {0}..HEAD -- b.rs`. Code \
                 untouched since that head was reviewed already: report no new finding there, \
                 though a same-pattern search may still list it as a place of a new finding.",
                reviewed
            )
        );
        let same = since_note(
            &pr(),
            &Since::Scoped {
                sha: "abc".to_owned(),
                from: "abc".to_owned(),
                base_in_diff: false,
                files: Vec::new(),
            },
        );
        assert!(
            same.contains("none of its own files changed since"),
            "{same}"
        );
    }

    #[tokio::test]
    async fn a_merge_of_the_base_is_left_out_of_what_changed_since() {
        let repo = Repo::new();
        let d = &repo.dir;
        let reviewed = commit(d, "x.rs", &lines(&[(2, "pr 2")]));
        repo.push("pr");
        // The base changed line 9 of the pull request's own file, and was merged in.
        repo.merge_base_change(&[(9, "base 9")]);
        run(d, &["merge", "-q", "--no-edit", "origin/main"]);
        let merged = since(d, "main", PR, Some(&reviewed)).await;
        assert_eq!(scoped_files(&merged), Vec::<String>::new());
        // Then the pull request changes line 4: only that is new.
        commit(
            d,
            "x.rs",
            &lines(&[(2, "pr 2"), (4, "pr 4"), (9, "base 9")]),
        );
        let fixed = since(d, "main", PR, Some(&reviewed)).await;
        let Since::Scoped {
            from,
            base_in_diff,
            files,
            ..
        } = &fixed
        else {
            panic!("{fixed:?}");
        };
        assert_ne!(from, &reviewed);
        assert!(!base_in_diff);
        assert_eq!(files, &["x.rs"]);
        let diff = run(d, &["diff", "-U0", &format!("{from}..HEAD"), "--", "x.rs"]);
        assert!(diff.contains("-line 4\n+pr 4"), "{diff}");
        assert!(!diff.contains("base 9"), "{diff}");
        let note = since_note(&pr(), &fixed);
        assert!(
            note.contains(&format!(
                "`git diff {from}..HEAD -- x.rs` (`{from}` is that head with the base merged in \
                 since folded in by the runner, so the diff leaves out what the merge brought)"
            )),
            "{note}"
        );
    }

    #[tokio::test]
    async fn a_base_merge_that_conflicts_with_the_head_is_said_to_show_in_the_diff() {
        let repo = Repo::new();
        let d = &repo.dir;
        let reviewed = commit(d, "x.rs", &lines(&[(2, "pr 2")]));
        repo.push("pr");
        repo.merge_base_change(&[(2, "base 2")]);
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(d)
                .args(["-c", "user.name=t", "-c", "user.email=t@e"])
                .args(["merge", "-q", "--no-edit", "origin/main"])
                .output()
                .is_ok_and(|o| !o.status.success())
        );
        commit(d, "x.rs", &lines(&[(2, "both 2")]));
        let since = since(d, "main", PR, Some(&reviewed)).await;
        assert!(
            matches!(&since, Since::Scoped { from, base_in_diff: true, .. } if *from == reviewed),
            "{since:?}"
        );
        assert!(since_note(&pr(), &since).ends_with(
            "The base was merged in since that head, and its changes show in this diff too: \
                 they are not the pull request's."
        ));
    }

    #[tokio::test]
    async fn without_a_usable_head_the_whole_pull_request_is_reviewed() {
        let repo = Repo::new();
        let d = &repo.dir;
        commit(d, "a.rs", "a\n");
        let none = since(d, "main", PR, None).await;
        assert_eq!(
            since_note(&pr(), &none),
            "api: pull request #7: review the whole pull request, as in round 1, and say so in \
             your answer: the last review recorded no head for this pull request."
        );
        let gone = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            since(d, "main", PR, Some(gone)).await,
            Since::Whole(format!(
                "the clone has no commit `{gone}`, the head the last review read, and the clone \
                 holds the whole history (a force-push)"
            ))
        );
        // A force-push: the old head is no ancestor of the new one.
        run(d, &["checkout", "-q", "-b", "old", "main"]);
        let pushed_over = commit(d, "c.rs", "c\n");
        run(d, &["checkout", "-q", "pr"]);
        assert!(matches!(
            since(d, "main", PR, Some(&pushed_over)).await,
            Since::Whole(why) if why.contains("is not in the history of HEAD")
        ));
    }

    #[test]
    fn the_whole_pull_requests_reason_says_what_was_missing_and_how_deepening_ended() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            whole_reason(
                sha,
                "main",
                Gap::NotAncestor,
                Stop::FetchFailed("fatal: the remote end hung up".to_owned())
            ),
            format!(
                "the head the last review read, `{sha}`, is not in the history of HEAD, and \
                 deepening the clone failed (fatal: the remote end hung up)"
            )
        );
        assert_eq!(
            whole_reason(sha, "main", Gap::Base, Stop::Deepened),
            "the clone does not reach where HEAD leaves `origin/main`, even with the clone deepened"
        );
        assert_eq!(
            whole_reason(sha, "main", Gap::Head, Stop::Deepened),
            format!(
                "the clone has no commit `{sha}`, the head the last review read, even with the \
                 clone deepened (a force-push, or a head too far back)"
            )
        );
    }

    #[tokio::test]
    async fn a_base_merge_past_the_clones_depth_is_still_left_out() {
        let repo = Repo::new();
        let d = &repo.dir;
        let reviewed = commit(d, "x.rs", &lines(&[(2, "pr 2")]));
        repo.push("pr");
        // Sixty commits on the base, past the clone's 50, the first changing line 9.
        run(d, &["checkout", "-q", "main"]);
        commit(d, "x.rs", &lines(&[(9, "base 9")]));
        for n in 2..=60 {
            commit(d, "m.rs", &format!("{n}\n"));
        }
        repo.push("main");
        run(d, &["checkout", "-q", "pr"]);
        run(d, &["merge", "-q", "--no-edit", "main"]);
        commit(
            d,
            "x.rs",
            &lines(&[(2, "pr 2"), (4, "pr 4"), (9, "base 9")]),
        );
        repo.push("pr");
        let clone = repo.runner_clone("merged").await;
        let since = since(&clone, "main", PR, Some(&reviewed)).await;
        let Since::Scoped {
            from,
            base_in_diff,
            files,
            ..
        } = &since
        else {
            panic!("{since:?}");
        };
        assert!(!base_in_diff, "{since:?}");
        assert_eq!(files, &["x.rs"]);
        let diff = run(
            &clone,
            &["diff", "-U0", &format!("{from}..HEAD"), "--", "x.rs"],
        );
        assert!(diff.contains("-line 4\n+pr 4"), "{diff}");
        assert!(!diff.contains("base 9"), "{diff}");
    }

    #[tokio::test]
    async fn a_shallow_clone_is_deepened_to_a_head_far_back() {
        let repo = Repo::new();
        let d = &repo.dir;
        run(d, &["checkout", "-q", "main"]);
        for n in 1..=60 {
            commit(d, "m.rs", &format!("{n}\n"));
        }
        repo.push("main");
        run(d, &["checkout", "-q", "-B", "pr", "main"]);
        let reviewed = commit(d, "a.rs", "0\n");
        commit(d, "a.rs", "1\n");
        commit(d, "b.rs", "b\n");
        repo.push("pr");
        // Two commits back: in the clone, nothing is fetched.
        let clone = repo.runner_clone("near").await;
        let shallow = clone.join(".git/shallow");
        let before = std::fs::read_to_string(&shallow).unwrap();
        let near = since(&clone, "main", PR, Some(&reviewed)).await;
        assert_eq!(scoped_files(&near), ["a.rs", "b.rs"]);
        assert_eq!(std::fs::read_to_string(&shallow).unwrap(), before);
        // Sixty-two back, past the clone's 50: deepened, then scoped.
        for n in 2..=61 {
            commit(d, "a.rs", &format!("{n}\n"));
        }
        repo.push("pr");
        let clone = repo.runner_clone("far").await;
        // Else git's background maintenance rewrites `.git/shallow` under the deepening fetch.
        let auto = git(&clone, &["config", "maintenance.auto"]).await;
        assert_eq!(auto.unwrap(), "false");
        let missing = format!("{reviewed}^{{commit}}");
        assert!(git(&clone, &["cat-file", "-e", &missing]).await.is_err());
        let far = since(&clone, "main", PR, Some(&reviewed)).await;
        assert_eq!(scoped_files(&far), ["a.rs", "b.rs"]);
    }

    #[test]
    fn a_head_is_found_by_the_parsed_url_of_its_pull_request() {
        let sha = "4f1c2a9e0b7d3c5a8e6f1b2d4c7a9e0f3b5d8c1a";
        let last = LastReview {
            artifact_id: uuid::Uuid::nil(),
            findings: Vec::new(),
            heads: vec![thrum_protocol::ReviewedHead {
                url: "https://github.com/example/api/pull/7".parse().unwrap(),
                repository: "api".to_owned(),
                head_sha: sha.to_owned(),
            }],
        };
        assert_eq!(last_head(&last, &pr()), Some(sha));
        let other = PullRequest {
            number: 8,
            url: "https://github.com/example/api/pull/8".to_owned(),
            ..pr()
        };
        assert_eq!(last_head(&last, &other), None);
    }

    #[test]
    fn the_hunks_hold_the_right_side_lines_of_each_file() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n\
                    @@ -1,3 +1,4 @@ fn main\n x\n+y\n@@ -20 +21 @@\n-z\n+w\n\
                    diff --git a/gone.rs b/gone.rs\n--- a/gone.rs\n+++ /dev/null\n@@ -1,2 +0,0 @@\n\
                    diff --git a/new.rs b/new.rs\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1,2 @@\n";
        let hunks = Hunks::parse(diff);
        assert!(hunks.contains("src/a.rs", 1) && hunks.contains("src/a.rs", 4));
        assert!(!hunks.contains("src/a.rs", 5) && !hunks.contains("src/a.rs", 20));
        assert!(hunks.contains("src/a.rs", 21) && !hunks.contains("src/a.rs", 22));
        assert!(hunks.contains("./new.rs", 2) && !hunks.contains("new.rs", 3));
        assert!(!hunks.contains("gone.rs", 1));
    }

    #[tokio::test]
    async fn the_hunks_read_every_header_git_writes() {
        let repo = Repo::new();
        let d = &repo.dir;
        commit(d, "sp ace.rs", "1\n2\n");
        commit(d, "é.rs", "1\n2\n");
        commit(d, "dash.rs", "-- c\nkeep\n");
        run(d, &["config", "diff.noprefix", "true"]);
        commit(d, "sp ace.rs", "1\nTWO\n");
        commit(d, "é.rs", "1\nTWO\n");
        // A removed `-- c` and an added `++ d` read like headers in a hunk.
        commit(d, "dash.rs", "++ d\nkeep\nmore\n");
        let diff = run(
            d,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "-U0",
                "HEAD~3..HEAD",
            ],
        );
        let hunks = Hunks::parse(&diff);
        assert!(hunks.contains("sp ace.rs", 2), "{diff}");
        assert!(hunks.contains("é.rs", 2), "{diff}");
        assert!(hunks.contains("dash.rs", 3), "{diff}");
    }
}
