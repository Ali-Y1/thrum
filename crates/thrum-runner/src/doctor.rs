//! The doctor: before verify's agent runs, whether what stage runs contains the
//! item's merged commits.
//!
//! For each repository the job's `doctor` names, the runner reads the URL that says what
//! commit the app runs (the JSON pointer into its answer), then asks its own checkout whether
//! each merge commit is an ancestor of it (`git merge-base --is-ancestor`), fetching a commit
//! the shallow clone lacks. A merge not contained yet makes the run wait: no agent runs, and
//! the board queues verify again later. What the doctor cannot read (no answer, no commit at
//! the pointer, a commit the clone cannot find) is noted, and verify runs anyway.

use std::path::{Path, PathBuf};
use std::time::Duration;

use thrum_protocol::doctor::{at_pointer, is_sha};
use thrum_protocol::{DoctorReading, DoctorReport, Job, MergeReading, Repository};

/// How long the doctor waits for an app's answer.
const TIMEOUT: Duration = Duration::from_secs(10);
/// How deep the doctor fetches a commit the clone lacks.
const FETCH_DEPTH: u32 = 200;

/// What the doctor found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doctored {
    pub report: DoctorReport,
    /// Each merge not deployed yet, as staff read it: `api#12 (stage runs 372c9eb)`.
    pub waiting: Vec<String>,
    /// Each thing it could not read: `doctor could not read …`.
    pub unread: Vec<String>,
}

/// The commit `url` says it runs, at `pointer`.
async fn deployed(http: &reqwest::Client, url: &str, pointer: &str) -> Result<String, String> {
    let res = http
        .get(url)
        .header("accept", "application/json")
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("it did not answer: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("it answered {}", res.status()));
    }
    let body: serde_json::Value = res
        .json()
        .await
        .map_err(|e| format!("its answer is not JSON: {e}"))?;
    match at_pointer(&body, pointer).and_then(serde_json::Value::as_str) {
        Some(sha) if is_sha(sha.trim()) => Ok(sha.trim().to_ascii_lowercase()),
        Some(other) => Err(format!("{pointer} is {other:?}, not a commit")),
        None => Err(format!("its answer has no text at {pointer}")),
    }
}

async fn git(dir: &Path, args: &[&str]) -> Option<std::process::ExitStatus> {
    tokio::process::Command::new("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .ok()
}

/// Whether the clone at `dir` has commit `sha`, fetching it when it does not.
async fn has_commit(dir: &Path, sha: &str) -> bool {
    let object = format!("{sha}^{{commit}}");
    if git(dir, &["cat-file", "-e", &object])
        .await
        .is_some_and(|s| s.success())
    {
        return true;
    }
    let depth = format!("--depth={FETCH_DEPTH}");
    let _ = git(dir, &["fetch", "--quiet", &depth, "origin", sha]).await;
    git(dir, &["cat-file", "-e", &object])
        .await
        .is_some_and(|s| s.success())
}

/// Whether `merge` is in `deployed`'s history at `dir`: `None` when git could not tell.
async fn contains(dir: &Path, merge: &str, deployed: &str) -> Option<bool> {
    if !has_commit(dir, merge).await || !has_commit(dir, deployed).await {
        return None;
    }
    let status = git(dir, &["merge-base", "--is-ancestor", merge, deployed]).await?;
    match status.code() {
        Some(0) => Some(true),
        Some(1) => {
            // A shallow history may end before the merge: deepen once and ask again.
            let _ = git(dir, &["fetch", "--quiet", "--deepen=500", "origin"]).await;
            match git(dir, &["merge-base", "--is-ancestor", merge, deployed])
                .await?
                .code()
            {
                Some(0) => Some(true),
                Some(1) => Some(false),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Run the doctor of `job` against its checkouts; `None` when the job names none.
pub async fn check(
    http: &reqwest::Client,
    job: &Job,
    checkouts: &[(Repository, PathBuf)],
) -> Option<Doctored> {
    let doctor = job.doctor.as_ref()?;
    let mut readings = Vec::new();
    for c in &doctor.checks {
        let mut reading = DoctorReading {
            repository: c.repository.clone(),
            url: c.url.clone(),
            label: c.label.clone(),
            deployed: None,
            problem: None,
            merges: c
                .merges
                .iter()
                .map(|m| MergeReading {
                    pull: m.pull.clone(),
                    name: m.name.clone(),
                    sha: m.sha.clone(),
                    deployed: None,
                })
                .collect(),
        };
        match deployed(http, &c.url, &c.pointer).await {
            Ok(sha) => {
                let dir = checkouts
                    .iter()
                    .find(|(r, _)| r.name == c.repository)
                    .map(|(_, p)| p.clone());
                match dir {
                    Some(dir) => {
                        let mut unknown = Vec::new();
                        for m in &mut reading.merges {
                            m.deployed = contains(&dir, &m.sha, &sha).await;
                            if m.deployed.is_none() {
                                unknown.push(m.name.clone());
                            }
                        }
                        if !unknown.is_empty() {
                            reading.problem = Some(format!(
                                "the clone could not tell whether {} runs {}",
                                thrum_protocol::doctor::short(&sha),
                                unknown.join(", ")
                            ));
                        }
                    }
                    None => {
                        reading.problem =
                            Some(format!("the runner has no checkout of {}", c.repository));
                    }
                }
                reading.deployed = Some(sha);
            }
            Err(why) => reading.problem = Some(why),
        }
        readings.push(reading);
    }
    let report = DoctorReport::new(readings);
    Some(Doctored {
        waiting: report.waiting(),
        unread: report.unread(),
        report,
    })
}

/// The error a waiting run ends with: what waits for what.
pub fn waiting_body(waiting: &[String]) -> String {
    format!(
        "Waiting for deploy of {}. No agent ran; the board runs verify again later.",
        waiting.join(", ")
    )
}

/// What the artifact's body says of what the doctor could not read.
pub fn unread_section(unread: &[String]) -> String {
    if unread.is_empty() {
        return String::new();
    }
    format!("\n\n## Doctor\n\n- {}\n", unread.join("\n- "))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use thrum_protocol::{DoctorCheck, DoctorMerge, JobDoctor};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn run(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// A repository with three commits: the deployed one, the merge, a later one.
    fn repository() -> (PathBuf, [String; 3]) {
        let dir = std::env::temp_dir().join(format!("thrum-doctor-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        run(&dir, &["init", "--quiet", "-b", "main"]);
        let mut shas = Vec::new();
        for n in 0..3 {
            std::fs::write(dir.join("f.txt"), format!("{n}")).unwrap();
            run(&dir, &["add", "f.txt"]);
            run(
                &dir,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.com",
                    "commit",
                    "--quiet",
                    "-m",
                    &format!("c{n}"),
                ],
            );
            shas.push(run(&dir, &["rev-parse", "HEAD"]));
        }
        (dir, [shas[0].clone(), shas[1].clone(), shas[2].clone()])
    }

    fn job(url: &str, merge: &str) -> Job {
        let mut job: Job = serde_json::from_str(include_str!(
            "../../../schemas/examples/job.v3.verify-features.json"
        ))
        .unwrap();
        job.doctor = Some(JobDoctor {
            checks: vec![DoctorCheck {
                repository: "example-app".to_owned(),
                url: url.to_owned(),
                pointer: "/git_sha".to_owned(),
                label: "stage".to_owned(),
                merges: vec![DoctorMerge {
                    pull: "https://github.com/example/example-app/pull/42".to_owned(),
                    name: "example-app#42".to_owned(),
                    sha: merge.to_owned(),
                }],
            }],
        });
        job
    }

    #[tokio::test]
    async fn a_merge_stage_does_not_run_yet_waits_and_an_unread_doctor_is_noted() {
        let (dir, [first, merge, later]) = repository();
        let repo: Repository = serde_json::from_value(json!({
            "name": "example-app", "url": "https://github.com/example/example-app.git"
        }))
        .unwrap();
        let checkouts = vec![(repo, dir.clone())];
        let http = reqwest::Client::new();
        let stage = MockServer::start().await;
        let url = format!("{}/version", stage.uri());
        for (deployed, expect) in [(&first, Some(false)), (&later, Some(true))] {
            stage.reset().await;
            Mock::given(method("GET"))
                .and(path("/version"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(json!({ "git_sha": deployed })),
                )
                .mount(&stage)
                .await;
            let d = check(&http, &job(&url, &merge), &checkouts).await.unwrap();
            assert_eq!(d.report.checks[0].merges[0].deployed, expect);
            assert_eq!(d.unread, Vec::<String>::new());
            if expect == Some(false) {
                assert_eq!(
                    d.waiting,
                    [format!("example-app#42 (stage runs {})", &first[..7])]
                );
                assert_eq!(
                    waiting_body(&d.waiting),
                    format!(
                        "Waiting for deploy of example-app#42 (stage runs {}). No agent ran; \
                         the board runs verify again later.",
                        &first[..7]
                    )
                );
            } else {
                assert!(d.waiting.is_empty());
            }
        }
        // An answer without a commit, and an address that does not answer: noted, not waited on.
        stage.reset().await;
        Mock::given(method("GET"))
            .and(path("/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "version": "1.8.0" })))
            .mount(&stage)
            .await;
        let d = check(&http, &job(&url, &merge), &checkouts).await.unwrap();
        assert!(d.waiting.is_empty());
        assert_eq!(
            d.unread,
            [format!(
                "doctor could not read {url} for example-app: its answer has no text at /git_sha"
            )]
        );
        assert!(unread_section(&d.unread).starts_with("\n\n## Doctor\n\n- doctor could not read"));
        let gone = check(
            &http,
            &job("http://127.0.0.1:9/version", &merge),
            &checkouts,
        )
        .await
        .unwrap();
        assert!(
            gone.unread[0].contains("it did not answer"),
            "{:?}",
            gone.unread
        );
        let mut none = job(&url, &merge);
        none.doctor = None;
        assert!(check(&http, &none, &checkouts).await.is_none());
        std::fs::remove_dir_all(dir).ok();
    }
}
