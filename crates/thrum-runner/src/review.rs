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
//! fails answers `needs_human` instead, listing the open findings for staff.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use thrum_protocol::{Finding, Job, LinkKind, Repository, StationKind, Verdict};

use crate::agent::{OutputLink, StationOutput};
use crate::build::{fetch_branch, git};
use crate::client::GitHubTokens;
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

/// Put each checkout with a pull request on its head, for the check and the review. Returns
/// what the agent is told, and the one checkout to start in when only one has a pull request.
pub async fn checkout(
    job: &Job,
    checkouts: &[(Repository, PathBuf)],
) -> (Vec<String>, Option<PathBuf>) {
    let mut notes = Vec::new();
    let mut ready = Vec::new();
    for pr in pull_requests(job) {
        let Some((repo, dir)) = checkouts.iter().find(|(r, _)| r.name == pr.repository) else {
            continue;
        };
        match head(job, repo, dir, &pr).await {
            Ok((branch, base)) => {
                notes.push(format!(
                    "{}: pull request #{} ({}) is checked out at HEAD, on `{branch}`; it targets \
                     `{base}`. Its diff is `git diff origin/{base}...HEAD`, its commits `git log \
                     origin/{base}..HEAD`.",
                    pr.repository, pr.number, pr.url
                ));
                ready.push(dir.clone());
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
    (notes, start)
}

/// Check out `pr`'s head in `dir`: the item's branch when the remote has it (the build's), else
/// GitHub's pull request ref. Returns the branch and the branch it targets.
async fn head(
    job: &Job,
    repo: &Repository,
    dir: &Path,
    pr: &PullRequest,
) -> anyhow::Result<(String, String)> {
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
            git(dir, &["checkout", "--quiet", "-B", branch, &tracking]).await?;
            return Ok((branch.clone(), base));
        }
    }
    let local = format!("pr-{}", pr.number);
    let refspec = format!("+refs/pull/{}/head:refs/remotes/origin/{local}", pr.number);
    let depth = format!("--depth={}", crate::build::CLONE_DEPTH);
    git(dir, &["fetch", "--quiet", &depth, "origin", &refspec]).await?;
    let tracking = format!("origin/{local}");
    git(dir, &["checkout", "--quiet", "-B", &local, &tracking]).await?;
    Ok((local, base))
}

/// The last review of a spent loop: a fail becomes `needs_human`, with the findings still
/// open listed for staff, and the item stays in Review.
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
        .filter(|f| f.severity.blocks())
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
        out.body.trim(),
        fix.rounds
    );
    out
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

/// The findings for `pr`: those in its repository, or every one when the item has one pull
/// request. A finding that names no repository on an item with several goes in each review's
/// body, never inline.
fn findings_for<'a>(
    pr: &PullRequest,
    many: bool,
    findings: &'a [Finding],
) -> (Vec<&'a Finding>, Vec<&'a Finding>) {
    let mut inline = Vec::new();
    let mut body = Vec::new();
    for f in findings {
        match (&f.repository, many) {
            (Some(r), true) if *r != pr.repository => {}
            (None, true) => body.push(f),
            _ if f.line.is_some() => inline.push(f),
            _ => body.push(f),
        }
    }
    (inline, body)
}

fn comment_text(f: &Finding) -> String {
    format!(
        "**{}**: {}\n\n**Fix:** {}",
        f.severity,
        f.problem.trim(),
        f.fix.trim()
    )
}

/// The request body of one GitHub review: `COMMENT`, with `inline` as comments on the lines of
/// the pull request's version of each file and `listed` in the body.
pub fn review_request(
    job: &Job,
    out: &StationOutput,
    inline: &[&Finding],
    listed: &[&Finding],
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
    let mut body = format!(
        "**thrum review** of {} · {}{round}\n\n{}\n",
        job.item.key,
        out.verdict,
        out.summary.trim()
    );
    if !listed.is_empty() {
        body.push_str("\n**Findings**\n\n");
        for f in listed {
            let place = match f.line {
                Some(l) => format!("{}:{l}", f.file),
                None => f.file.clone(),
            };
            body.push_str(&format!(
                "- **{}** `{place}`: {} **Fix:** {}\n",
                f.severity,
                f.problem.trim(),
                f.fix.trim()
            ));
        }
    }
    if inline.is_empty() && listed.is_empty() {
        body.push_str("\nNo findings.\n");
    }
    body.push_str(
        "\n<sub>Posted by the thrum review station. Blocking and major findings send the item \
         back to its build on the board; minor and nit ones are advice. A person merges.</sub>\n",
    );
    let comments: Vec<Value> = inline
        .iter()
        .map(|f| {
            json!({
                "path": f.file, "line": f.line, "side": "RIGHT", "body": comment_text(f),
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
/// section and one link per review. A comment GitHub cannot place (a line outside the diff)
/// refuses the whole review, so it is posted again with every finding in its body.
pub async fn publish(
    cfg: &RunnerConfig,
    job: &Job,
    leased: &GitHubTokens,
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
        let (inline, listed) = findings_for(pr, many, &out.findings);
        let request = review_request(job, &out, &inline, &listed);
        let mut posted = post_review(cfg, token, pr, &request).await;
        if let Err((reqwest::StatusCode::UNPROCESSABLE_ENTITY, _)) = &posted {
            if !inline.is_empty() {
                let all: Vec<&Finding> = inline.iter().chain(&listed).copied().collect();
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
            problem: "p".to_owned(),
            fix: "f".to_owned(),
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
        let (inline, body) = findings_for(&pr("api"), true, &all);
        assert_eq!(inline, [&all[0]]);
        assert_eq!(body, [&all[2], &all[3]]);
        // One pull request takes every finding; one without a line goes in the body.
        let (inline, body) = findings_for(&pr("api"), false, &all);
        assert_eq!(inline, [&all[0], &all[1], &all[2]]);
        assert_eq!(body, [&all[3]]);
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
            duplicate_of: None,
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

    #[test]
    fn the_review_request_is_one_comment_review() {
        let out = failing();
        let (inline, listed) = (vec![&out.findings[0]], vec![&out.findings[1]]);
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
        let posted = publish(&cfg, &job, &leased, out).await;
        assert!(
            posted
                .body
                .contains(&format!("## GitHub review\n\n- {pull}#pullrequestreview-1")),
            "{}",
            posted.body
        );
    }
}
