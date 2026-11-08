//! The board and the runner together: a scripted agent answers real jobs.

use std::path::{Path, PathBuf};

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{RunnerKind, Verdict};
use thrum_runner::agent::{AgentSpec, Format};
use thrum_runner::{Outcome, RunnerConfig, run_once};
use thrum_server::{AppState, Config, router};
use uuid::Uuid;

struct Board {
    url: String,
    http: reqwest::Client,
    staff: String,
    reporter: String,
    runner_token: String,
    webhook_secret: String,
    dir: PathBuf,
}

impl Board {
    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = self
            .http
            .request(method, format!("{}/api/v1{path}", self.url))
            .bearer_auth(token);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let res = req.send().await.unwrap();
        let status = res.status();
        let text = res.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn ok(
        &self,
        method: reqwest::Method,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> Value {
        let (status, value) = self.call(method, path, token, body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {value}");
        value
    }

    fn runner(&self, argv: &[&str], checkout: bool) -> RunnerConfig {
        RunnerConfig {
            server: self.url.clone(),
            token: self.runner_token.clone(),
            name: "test-device".to_owned(),
            kind: RunnerKind::Device,
            agent: AgentSpec {
                argv: argv.iter().map(|s| (*s).to_owned()).collect(),
                format: Format::Plain,
                model: Some("scripted".to_owned()),
            },
            checkout,
            work_dir: self.dir.join("work"),
            run_url: None,
            parallel: 1,
            wait_seconds: 0,
            allowed: Vec::new(),
            github_api: "https://api.github.invalid".to_owned(),
            github_token: None,
            chat: false,
            chat_seconds: 60,
            tasks: false,
            task_seconds: 60,
            routines: false,
            mcp_commands: false,
        }
    }

    /// A shell script agent in the test's directory.
    fn script(&self, name: &str, body: &str) -> String {
        let path = self.dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\nset -e\n{body}\n")).unwrap();
        path.display().to_string()
    }

    async fn file(&self, title: &str) -> String {
        let item = self
            .ok(
                reqwest::Method::POST,
                "/orgs/SB/items",
                &self.reporter,
                Some(json!({ "title": title, "body": "The totals sit outside the box.", "kind": "bug" })),
            )
            .await;
        item["key"].as_str().unwrap().to_owned()
    }

    async fn item(&self, key: &str) -> Value {
        self.ok(
            reqwest::Method::GET,
            &format!("/items/{key}"),
            &self.staff,
            None,
        )
        .await
    }

    async fn last_artifact(&self, key: &str) -> Value {
        let item = self.item(key).await;
        let entry = item["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|e| e["kind"] == "artifact")
            .unwrap()
            .clone();
        let id = entry["data"]["artifact_id"].as_str().unwrap().to_owned();
        self.ok(
            reqwest::Method::GET,
            &format!("/artifacts/{id}"),
            &self.staff,
            None,
        )
        .await
    }
}

async fn board(pool: PgPool) -> Board {
    board_with(pool, |_| {}).await
}

async fn board_with(pool: PgPool, tune: impl FnOnce(&mut Config)) -> Board {
    let dir = std::env::temp_dir().join(format!("thrum-e2e-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = Config::for_tests(dir.join("files"));
    tune(&mut config);
    let state = AppState::new(pool, config);
    thrum_server::notices::listen(&state).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = router(state.clone());
    // A test pool hands the connections it took back to the binary's shared twenty only when
    // its last clone drops: end the server with the pool, or sqlx::test's cleanup waits for
    // them (30 s) while other tests' boards still hold theirs.
    let closed = state.db.close_event();
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(closed)
            .await
            .unwrap()
    });
    let mut conn = state.db.acquire().await.unwrap();
    thrum_server::http::create_user(
        &mut conn,
        "admin@example.com",
        "Admin",
        Some("admin-password"),
        true,
    )
    .await
    .unwrap();
    // The test pools of every test in this binary share twenty connections: give this one
    // back before the board needs its own.
    drop(conn);
    let http = reqwest::Client::new();
    let login = |email: &'static str, password: &'static str| {
        let http = http.clone();
        let url = url.clone();
        async move {
            let res: Value = http
                .post(format!("{url}/api/v1/auth/login"))
                .json(&json!({ "email": email, "password": password }))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            res["token"]
                .as_str()
                .unwrap_or_else(|| panic!("login {email}: {res}"))
                .to_owned()
        }
    };
    let admin = login("admin@example.com", "admin-password").await;
    let mut b = Board {
        url: url.clone(),
        http: http.clone(),
        staff: admin.clone(),
        reporter: String::new(),
        runner_token: String::new(),
        webhook_secret: String::new(),
        dir,
    };
    let org = b
        .ok(
            reqwest::Method::POST,
            "/orgs",
            &admin,
            Some(json!({ "key": "SB", "name": "Sample" })),
        )
        .await;
    b.webhook_secret = org["webhook_secret"].as_str().unwrap().to_owned();
    let space = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/spaces",
            &admin,
            Some(json!({ "name": "Acme" })),
        )
        .await;
    b.ok(
        reqwest::Method::POST,
        "/orgs/SB/members",
        &admin,
        Some(
            json!({ "email": "ana@acme.example", "name": "Ana", "password": "long-enough-password-123",
                     "role": "reporter", "space_id": space["id"] }),
        ),
    )
    .await;
    b.reporter = login("ana@acme.example", "long-enough-password-123").await;
    let runner = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/runners",
            &admin,
            Some(json!({ "name": "test-device", "kind": "device", "labels": [] })),
        )
        .await;
    b.runner_token = runner["token"].as_str().unwrap().to_owned();
    b
}

const PLAN_ANSWER: &str = r###"{"verdict":"pass","summary":"Finish the pull request.","body":"## Approach\nFinish #239.\n\n## Files\nform.tsx\n\n## Risks\nNone.\n\n## Size\nS"}"###;

const TRIAGE_ANSWER: &str = r###"{"verdict":"pass","summary":"Defined: header totals overflow at narrow widths.","body":"## Directive\nTotals fit their box.\n\n## Context\nThe statement header.\n\n## Verification\nOpen a statement at 390 px.\n\n## Severity\nLow."}"###;

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_scripted_triage_runs_end_to_end(pool: PgPool) {
    let b = board(pool).await;
    let cfg = b.runner(&[], false);
    assert_eq!(run_once(&cfg, None).await.unwrap(), Outcome::Idle);

    let key = b.file("Totals outside the box").await;
    let prompt_copy = b.dir.join("prompt.txt");
    // The agent reads its variables under both names: CAIRN_* is what a station file written
    // before the rename names.
    let agent = b.script(
        "triage.sh",
        &format!(
            "cat > {prompt}\necho \"station=$THRUM_STATION item=$CAIRN_ITEM_KEY\" > \"$THRUM_OUT_DIR/notes.txt\"\ntest -s \"$CAIRN_JOB_FILE\"\ncat <<'JSON'\n{TRIAGE_ANSWER}\nJSON",
            prompt = prompt_copy.display()
        ),
    );
    let cfg = b.runner(&["sh", &agent], false);
    let outcome = run_once(&cfg, None).await.unwrap();
    let Outcome::Done { verdict, flags, .. } = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!((verdict, flags), (Verdict::Pass, Vec::<String>::new()));

    let prompt = std::fs::read_to_string(&prompt_copy).unwrap();
    assert!(prompt.contains(
        "You are the triage station of thrum, working on item SB-1: Totals outside the box."
    ));
    assert!(prompt.contains("The totals sit outside the box."));
    assert!(
        prompt.contains("## Directive"),
        "the instructions name the sections"
    );
    assert!(prompt.contains("Reply with exactly one JSON object"));

    let item = b.item(&key).await;
    assert_eq!(item["contract"]["directive"], "Totals fit their box.");
    let artifact = b.last_artifact(&key).await;
    assert_eq!(artifact["runner"]["id"], "test-device");
    assert_eq!(artifact["model"]["name"], "scripted");
    assert_eq!(artifact["files"][0]["name"], "notes.txt");
    assert_eq!(artifact["files"][0]["media_type"], "text/plain");
    let id = artifact["id"].as_str().unwrap();
    let notes = b
        .http
        .get(format!("{}/api/v1/artifacts/{id}/files/notes.txt", b.url))
        .bearer_auth(&b.reporter)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(notes, "station=triage item=SB-1\n");
    assert!(
        !b.dir
            .join("work")
            .join(format!("job-{}", artifact["job"].as_str().unwrap()))
            .exists(),
        "work dir removed"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_station_runs_with_its_secrets_and_reports_none_of_them(pool: PgPool) {
    let b = board_with(pool, |c| {
        c.secrets_key = Some(
            thrum_server::vault::SecretsKey::parse(
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            )
            .unwrap(),
        );
    })
    .await;
    const VALUE: &str = "stage-token-0123456789";
    for (name, stations) in [
        ("STAGE_TOKEN", json!(["triage"])),
        ("BUILD_ONLY", json!(["build"])),
    ] {
        b.ok(
            reqwest::Method::PUT,
            &format!("/orgs/SB/secrets/{name}"),
            &b.staff,
            Some(json!({ "value": VALUE, "stations": stations })),
        )
        .await;
    }
    let key = b.file("Totals outside the box").await;
    let seen = b.dir.join("seen.txt");
    let prompt_copy = b.dir.join("prompt.txt");
    let answer = TRIAGE_ANSWER.replace("Defined:", "Defined with $STAGE_TOKEN:");
    let agent = b.script(
        "triage.sh",
        &format!(
            "cat > {prompt}\nprintf '%s|%s' \"$STAGE_TOKEN\" \"${{BUILD_ONLY:-none}}\" > {seen}\necho \"token=$STAGE_TOKEN\" > \"$CAIRN_OUT_DIR/notes.txt\"\ncat <<JSON\n{answer}\nJSON",
            prompt = prompt_copy.display(),
            seen = seen.display(),
        ),
    );
    let cfg = b.runner(&["sh", &agent], false);
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::Pass,
                ..
            }
        ),
        "{outcome:?}"
    );
    // The run had its station's secret in its environment, and only that one.
    assert_eq!(
        std::fs::read_to_string(&seen).unwrap(),
        format!("{VALUE}|none")
    );
    assert!(
        !std::fs::read_to_string(&prompt_copy)
            .unwrap()
            .contains(VALUE)
    );
    // What it reported carries the name, never the value.
    let artifact = b.last_artifact(&key).await;
    assert_eq!(
        artifact["summary"],
        "Defined with [secret STAGE_TOKEN]: header totals overflow at narrow widths."
    );
    let id = artifact["id"].as_str().unwrap();
    let notes = b
        .http
        .get(format!("{}/api/v1/artifacts/{id}/files/notes.txt", b.url))
        .bearer_auth(&b.staff)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(notes, "token=[secret STAGE_TOKEN]\n");
    assert!(!b.item(&key).await.to_string().contains(VALUE));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn encoded_secrets_are_redacted_and_a_binary_file_holding_one_is_refused(pool: PgPool) {
    let b = board_with(pool, |c| {
        c.secrets_key = Some(
            thrum_server::vault::SecretsKey::parse(
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            )
            .unwrap(),
        );
    })
    .await;
    const VALUE: &str = "stage-token-0123456789";
    b.ok(
        reqwest::Method::PUT,
        "/orgs/SB/secrets/STAGE_TOKEN",
        &b.staff,
        Some(json!({ "value": VALUE, "stations": ["triage"] })),
    )
    .await;

    // Both filed first: each triage is leased before the plan the first one queues.
    let key = b.file("Encoded").await;
    let binary = b.file("Binary").await;
    // Text: the summary carries it as base64 and as hex.
    let answer = TRIAGE_ANSWER.replace(
        "Defined:",
        "Defined with $(printf %s \"$STAGE_TOKEN\" | base64) and $(printf %s \"$STAGE_TOKEN\" | od -An -tx1 | tr -d ' \\n'):",
    );
    let agent = b.script(
        "encoded.sh",
        &format!("cat > /dev/null\ncat <<JSON\n{answer}\nJSON"),
    );
    let outcome = run_once(&b.runner(&["sh", &agent], false), None)
        .await
        .unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::Pass,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(
        b.last_artifact(&key).await["summary"],
        "Defined with [secret STAGE_TOKEN] and [secret STAGE_TOKEN]: header totals overflow at narrow widths."
    );

    // Binary: a file that holds it cannot be redacted, so the answer becomes an error and
    // no file is stored.
    let key = binary;
    let agent = b.script(
        "binary.sh",
        &format!(
            "cat > /dev/null\nprintf '\\377\\376%s\\000' \"$STAGE_TOKEN\" > \"$CAIRN_OUT_DIR/dump.bin\"\ncat <<'JSON'\n{TRIAGE_ANSWER}\nJSON"
        ),
    );
    let outcome = run_once(&b.runner(&["sh", &agent], false), None)
        .await
        .unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::Error,
                ..
            }
        ),
        "{outcome:?}"
    );
    let artifact = b.last_artifact(&key).await;
    assert!(
        artifact["files"].as_array().is_none_or(Vec::is_empty),
        "{artifact}"
    );
    assert!(
        artifact["body"]
            .as_str()
            .unwrap()
            .contains("the file dump.bin holds the value of the secret STAGE_TOKEN (as it is)"),
        "{artifact}"
    );
    assert!(!b.item(&key).await.to_string().contains(VALUE));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn every_failure_still_leaves_one_artifact(pool: PgPool) {
    let b = board(pool).await;

    // Garbage on standard output, also when asked once again.
    let key = b.file("One").await;
    let cfg = b.runner(&["sh", "-c", "cat > /dev/null; echo hello"], false);
    assert!(matches!(
        run_once(&cfg, None).await.unwrap(),
        Outcome::Done {
            verdict: Verdict::Error,
            ..
        }
    ));
    let a = b.last_artifact(&key).await;
    let body = a["body"].as_str().unwrap();
    assert!(
        body.starts_with(
            "## Error\n\nThe agent's answer was malformed:\n\n- the agent's answer is not a \
             station output"
        ),
        "{a}"
    );
    assert!(
        body.contains(
            "Asked once to correct it, it failed: the agent's answer is not a station output"
        ),
        "{a}"
    );

    // A well-formed answer without the sections of its kind.
    let key = b.file("Two").await;
    let answer = r###"{"verdict":"pass","summary":"Done.","body":"## Notes\nnothing"}"###;
    let cmd = format!("cat > /dev/null; printf '%s' '{answer}'");
    let cfg = b.runner(&["sh", "-c", &cmd], false);
    run_once(&cfg, None).await.unwrap();
    let a = b.last_artifact(&key).await;
    assert_eq!(a["verdict"], "error");
    assert!(
        a["body"]
            .as_str()
            .unwrap()
            .contains("The agent's answer was malformed"),
        "{a}"
    );
    assert!(
        a["body"].as_str().unwrap().contains("lacks the sections"),
        "{a}"
    );

    // An agent that cannot be started.
    let key = b.file("Three").await;
    let cfg = b.runner(&["/nonexistent/agent"], false);
    run_once(&cfg, None).await.unwrap();
    let a = b.last_artifact(&key).await;
    assert!(
        a["body"]
            .as_str()
            .unwrap()
            .contains("could not start `/nonexistent/agent`"),
        "{a}"
    );

    // An agent that runs past its budget.
    let mut workflow = serde_json::to_value(thrum_lifecycle::Workflow::standard()).unwrap();
    workflow["stations"]["plan"][0]["budget"]["seconds"] = json!(1);
    b.ok(
        reqwest::Method::PUT,
        "/orgs/SB/workflow",
        &b.staff,
        Some(workflow),
    )
    .await;
    let key = b.file("Four").await;
    let cfg = b.runner(&["sleep", "600"], false);
    let started = std::time::Instant::now();
    run_once(&cfg, None).await.unwrap();
    // Far under the agent's own 600 s, with room for a busy machine.
    assert!(started.elapsed().as_secs() < 300, "stopped at its budget");
    let a = b.last_artifact(&key).await;
    assert!(
        a["body"]
            .as_str()
            .unwrap()
            .contains("ran past the conversation's budget of 1 s"),
        "{a}"
    );
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_runner_checks_out_the_repositories(pool: PgPool) {
    let b = board(pool).await;
    let repo = b.dir.join("demo-src");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "the demo repository\n").unwrap();
    git(&repo, &["add", "README.md"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    b.ok(
        reqwest::Method::POST,
        "/orgs/SB/projects/main/repositories",
        &b.staff,
        Some(json!({ "name": "demo", "url": format!("file://{}", repo.display()) })),
    )
    .await;

    let key = b.file("Read the repo").await;
    let agent = b.script(
        "reader.sh",
        "cat > /dev/null\nreadme=$(cat \"$THRUM_WORKDIR/demo/README.md\")\nprintf '{\"verdict\":\"needs_human\",\"summary\":\"Read it.\",\"body\":\"## Handover\\\\n%s\"}' \"$readme\"",
    );
    let cfg = b.runner(&["sh", &agent], true);
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::NeedsHuman,
                ..
            }
        ),
        "{outcome:?}"
    );
    let a = b.last_artifact(&key).await;
    assert_eq!(a["body"], "## Handover\nthe demo repository");
    // A handover without questions leaves the item where it was.
    assert_eq!(b.item(&key).await["state"], "plan");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_clone_that_keeps_failing_says_why(pool: PgPool) {
    let b = board(pool).await;
    let missing = b.dir.join("no-such-repo");
    b.ok(
        reqwest::Method::POST,
        "/orgs/SB/projects/main/repositories",
        &b.staff,
        Some(json!({ "name": "gone", "url": format!("file://{}", missing.display()) })),
    )
    .await;
    let key = b.file("Read the repo").await;
    let cfg = b.runner(&["sh", "-c", "cat > /dev/null; echo never"], true);
    run_once(&cfg, None).await.unwrap();
    let a = b.last_artifact(&key).await;
    let body = a["body"].as_str().unwrap();
    assert!(body.contains("failed 3 times"), "{body}");
    assert!(
        body.contains("does not appear to be a git repository"),
        "git's own words: {body}"
    );
}

/// A scripted conversation: the agent asks until the prompt carries the reporter's answer.
const TALKER: &str = r###"prompt=$(cat)
case "$prompt" in
  *"March, on my phone"*)
    cat <<'JSON'
{"verdict":"pass","summary":"Defined: the March statement's totals overflow on a phone.","body":"## Directive\nTotals fit their box.\n\n## Context\nThe statement header.\n\n## Verification\nOpen the March statement at 390 px.\n\n## Severity\nLow.","reply":"Thank you, that is all I need. Staff plan it next."}
JSON
    ;;
  *) printf '%s' '{"reply":"Which statement is it, and on which screen?"}' ;;
esac"###;

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_conversation_validates_the_report(pool: PgPool) {
    let b = board(pool).await;
    let key = b.file("Totals outside the box").await;
    let agent = b.script("talker.sh", TALKER);
    let cfg = b.runner(&["sh", &agent], false);
    let running = tokio::spawn(async move { run_once(&cfg, None).await.unwrap() });

    // The reporter waits for the question, as the app does: each answer comes when the item
    // changes (the lease wakes it too), until a message is there.
    let mut asked = Value::Null;
    for _ in 0..10 {
        asked = b
            .ok(
                reqwest::Method::GET,
                &format!("/items/{key}/messages?wait=20"),
                &b.reporter,
                None,
            )
            .await;
        if !asked["messages"].as_array().unwrap().is_empty() {
            break;
        }
    }
    assert_eq!(
        asked["messages"][0]["body"],
        "Which statement is it, and on which screen?"
    );
    assert_eq!(asked["messages"][0]["from"], "agent");
    b.ok(
        reqwest::Method::POST,
        &format!("/items/{key}/messages"),
        &b.reporter,
        Some(json!({ "body": "March, on my phone." })),
    )
    .await;
    let outcome = running.await.unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::Pass,
                ..
            }
        ),
        "{outcome:?}"
    );

    let item = b.item(&key).await;
    assert_eq!(item["state"], "plan");
    assert_eq!(item["jobs"][0]["station"], "plan", "the plan runs next");
    assert_eq!(
        item["contract"]["verification"],
        "Open the March statement at 390 px."
    );
    let said = b
        .ok(
            reqwest::Method::GET,
            &format!("/items/{key}/messages"),
            &b.reporter,
            None,
        )
        .await;
    let lines: Vec<String> = said["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            format!(
                "{}: {}",
                m["from"].as_str().unwrap(),
                m["body"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        lines,
        [
            "agent: Which statement is it, and on which screen?",
            "reporter: March, on my phone.",
            "agent: Thank you, that is all I need. Staff plan it next.",
        ]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_quiet_reporter_leaves_the_item_waiting(pool: PgPool) {
    let b = board_with(pool, |c| c.chat_idle_seconds = 1).await;
    let key = b.file("Totals outside the box").await;
    let agent = b.script("talker.sh", TALKER);
    let cfg = b.runner(&["sh", &agent], false);
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::NeedsHuman,
                ..
            }
        ),
        "{outcome:?}"
    );
    let item = b.item(&key).await;
    assert_eq!(item["state"], "plan");
    assert_eq!(
        item["waiting"],
        json!({ "kind": "reporter", "on": "reporter" })
    );
    let a = b.last_artifact(&key).await;
    assert!(
        a["body"]
            .as_str()
            .unwrap()
            .starts_with("## Questions\n\nWhich statement is it, and on which screen?"),
        "{a}"
    );

    // Their answer, later, takes it back; the next run reads the whole conversation.
    b.ok(
        reqwest::Method::POST,
        &format!("/items/{key}/messages"),
        &b.reporter,
        Some(json!({ "body": "March, on my phone." })),
    )
    .await;
    assert_eq!(b.item(&key).await["state"], "plan");
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::Pass,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(b.item(&key).await["jobs"][0]["station"], "plan");
}

/// One script for every station: what each writes, and the build's change and commit.
const STATIONS: &str = r###"cat > /dev/null
case "$THRUM_STATION" in
  triage) printf '%s' '{"verdict":"pass","summary":"Defined.","body":"## Directive\nTotals fit.\n\n## Context\nThe header.\n\n## Verification\nOpen it at 390 px.\n\n## Severity\nLow."}' ;;
  plan) printf '%s' '{"verdict":"pass","summary":"Grow the box.","body":"## Approach\nGrow it.\n\n## Files\nREADME.md\n\n## Risks\nNone.\n\n## Size\nS"}' ;;
  spec) printf '%s' '{"verdict":"pass","summary":"One requirement.","body":"## Why\nThey overflow.\n\n## Requirements\n- Given a phone, when the statement opens, then the totals fit.\n\n## Design\nThe box grows.\n\n## Tasks\n- [ ] Grow the box\n\n## Verification\nOpen it at 390 px."}' ;;
  build)
    cd "$THRUM_WORKDIR/app"
    test "$(git rev-parse --abbrev-ref HEAD)" = "$THRUM_BRANCH"
    test -s "specs/$THRUM_ITEM_KEY/spec.md"
    echo "the box grows" >> README.md
    git add README.md
    git -c user.name=agent -c user.email=agent@example.com commit -q -m "fix(statement): grow the totals box"
    printf '%s' '{"verdict":"pass","summary":"The box grows.","body":"## Changes\nREADME.md\n\n## Tests\nnone needed: 0 run","pull_request":{"title":"fix(statement): keep the totals inside their box","body":"Grows the box."}}' ;;
esac"###;

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_build_pushes_its_branch_and_opens_a_draft_pull_request(pool: PgPool) {
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let b = board(pool).await;
    // The remote: a bare repository with one commit on main.
    let bare = b.dir.join("app.git");
    let seed = b.dir.join("seed");
    git(
        &b.dir,
        &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
    );
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q", "-b", "main"]);
    std::fs::write(seed.join("README.md"), "the app\n").unwrap();
    git(&seed, &["add", "README.md"]);
    git(&seed, &["commit", "-q", "-m", "first"]);
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
    b.ok(
        reqwest::Method::POST,
        "/orgs/SB/projects/main/repositories",
        &b.staff,
        Some(
            json!({ "name": "app", "url": format!("file://{}", bare.display()),
                     "github_full_name": "example/app" }),
        ),
    )
    .await;
    let github = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/example/app/pulls"))
        .and(header("authorization", "Bearer gh-test-token"))
        .and(body_partial_json(json!({
            "head": "thrum/sb-1", "base": "main", "draft": true,
            "title": "fix(statement): keep the totals inside their box",
        })))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(json!({ "html_url": "https://github.com/example/app/pull/3" })),
        )
        .expect(1)
        .mount(&github)
        .await;

    let key = b.file("Totals outside the box").await;
    let agent = b.script("stations.sh", STATIONS);
    let cfg = b.runner(&["sh", &agent], true);
    let done = |o: Outcome| {
        matches!(
            o,
            Outcome::Done {
                verdict: Verdict::Pass,
                ..
            }
        )
    };
    assert!(done(run_once(&cfg, None).await.unwrap()), "triage");
    assert!(done(run_once(&cfg, None).await.unwrap()), "plan");
    b.ok(
        reqwest::Method::POST,
        &format!("/items/{key}/moves"),
        &b.staff,
        Some(json!({ "to": "spec" })),
    )
    .await;
    assert!(done(run_once(&cfg, None).await.unwrap()), "spec");
    b.ok(
        reqwest::Method::POST,
        &format!("/items/{key}/moves"),
        &b.staff,
        Some(json!({ "to": "build" })),
    )
    .await;

    // Only a runner that may push takes the build.
    assert_eq!(run_once(&cfg, None).await.unwrap(), Outcome::Idle);
    let pusher = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/runners",
            &b.staff,
            Some(json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] })),
        )
        .await;
    let mut cfg = b.runner(&["sh", &agent], true);
    cfg.token = pusher["token"].as_str().unwrap().to_owned();
    cfg.github_api = github.uri();
    cfg.github_token = Some("gh-test-token".to_owned());
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(done(outcome), "build");

    let item = b.item(&key).await;
    assert_eq!(item["state"], "build");
    assert_eq!(
        item["links"][0]["url"],
        "https://github.com/example/app/pull/3"
    );
    let a = b.last_artifact(&key).await;
    assert_eq!(a["station"]["kind"], "build");
    assert!(
        a["body"]
            .as_str()
            .unwrap()
            .contains("## Pull requests\n\n- https://github.com/example/app/pull/3"),
        "{a}"
    );

    // The branch on the remote: the agent's commit, then the spec the runner committed for it.
    let git_dir = format!("--git-dir={}", bare.display());
    let log = git_out(&b.dir, &[&git_dir, "log", "--format=%s", "thrum/sb-1"]);
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            "docs(specs): record the spec of SB-1",
            "fix(statement): grow the totals box",
            "first"
        ]
    );
    let spec = git_out(&b.dir, &[&git_dir, "show", "thrum/sb-1:specs/SB-1/spec.md"]);
    assert!(spec.starts_with("# SB-1: Totals outside the box"), "{spec}");
    assert!(spec.contains("## Requirements"), "{spec}");
    let main = git_out(&b.dir, &[&git_dir, "log", "--format=%s", "main"]);
    assert_eq!(main.trim(), "first", "main is untouched");
}

/// The spec splits the item: the api part first, then the web part that waits for it. Each
/// part's build changes its own repository only.
const SPLIT: &str = r###"cat > /dev/null
case "$THRUM_STATION" in
  triage) printf '%s' '{"verdict":"pass","summary":"Defined.","body":"## Directive\nProfit in XOF.\n\n## Context\nThe invoice.\n\n## Verification\nOpen it.\n\n## Severity\nLow."}' ;;
  plan) printf '%s' '{"verdict":"pass","summary":"Two repositories.","body":"## Approach\nA function, then the table.\n\n## Files\napi, web\n\n## Risks\nThe package must be published first.\n\n## Size\nM"}' ;;
  spec) printf '%s' '{"verdict":"pass","summary":"Two parts.","body":"## Why\nProfit.\n\n## Requirements\n- Given XOF, when the invoice opens, then profit is in XOF.\n\n## Design\nA function.\n\n## Tasks\n- [ ] function\n- [ ] table\n\n## Verification\nOpen it.","parts":[{"title":"calc-core profit","repository":"api","tasks":"- [ ] function"},{"title":"invoice table","repository":"web","tasks":"- [ ] table","after":[1]}]}' ;;
  build)
    case "$THRUM_ITEM_KEY" in
      SB-1.1) mine=api; other=web ;;
      SB-1.2) mine=web; other=api ;;
    esac
    # The agent starts inside its own repository: git run from beside it is never approved.
    test "$(pwd -P)" = "$(cd "$THRUM_WORKDIR/$mine" && pwd -P)"
    cd "$THRUM_WORKDIR/$mine"
    test "$(git rev-parse --abbrev-ref HEAD)" = "$THRUM_BRANCH"
    test -s "specs/$THRUM_ITEM_KEY/spec.md"
    test "$(git -C "$THRUM_WORKDIR/$other" rev-parse --abbrev-ref HEAD)" = main
    test ! -e "$THRUM_WORKDIR/$other/specs"
    echo "profit in XOF" >> README.md
    git add README.md
    git -c user.name=agent -c user.email=agent@example.com commit -q -m "feat(profit): show it in XOF"
    printf '%s' '{"verdict":"pass","summary":"Done.","body":"## Changes\nREADME.md\n\n## Tests\nnone needed: 0 run","pull_request":{"title":"feat(profit): show it in XOF","body":"One part."}}' ;;
esac"###;

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn each_part_builds_in_its_own_repository_in_turn(pool: PgPool) {
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let b = board(pool).await;
    let mut bares = Vec::new();
    for name in ["api", "web"] {
        let bare = b.dir.join(format!("{name}.git"));
        let seed = b.dir.join(format!("seed-{name}"));
        git(
            &b.dir,
            &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
        );
        std::fs::create_dir_all(&seed).unwrap();
        git(&seed, &["init", "-q", "-b", "main"]);
        std::fs::write(seed.join("README.md"), format!("the {name}\n")).unwrap();
        git(&seed, &["add", "README.md"]);
        git(&seed, &["commit", "-q", "-m", "first"]);
        git(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
        b.ok(
            reqwest::Method::POST,
            "/orgs/SB/projects/main/repositories",
            &b.staff,
            Some(
                json!({ "name": name, "url": format!("file://{}", bare.display()),
                         "github_full_name": format!("example/{name}") }),
            ),
        )
        .await;
        bares.push(bare);
    }
    let github = MockServer::start().await;
    for (name, n, key) in [("api", 5, "sb-1.1"), ("web", 6, "sb-1.2")] {
        Mock::given(method("POST"))
            .and(path(format!("/repos/example/{name}/pulls")))
            .and(body_partial_json(
                json!({ "head": format!("thrum/{key}"), "draft": true }),
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                json!({ "html_url": format!("https://github.com/example/{name}/pull/{n}") }),
            ))
            .expect(1)
            .mount(&github)
            .await;
    }

    let key = b.file("Profit in the client's currency").await;
    let agent = b.script("split.sh", SPLIT);
    let cfg = b.runner(&["sh", &agent], true);
    for (station, then) in [
        ("triage", None),
        ("plan", Some("spec")),
        ("spec", Some("build")),
    ] {
        let outcome = run_once(&cfg, None).await.unwrap();
        assert!(
            matches!(
                outcome,
                Outcome::Done {
                    verdict: Verdict::Pass,
                    ..
                }
            ),
            "{station}: {outcome:?}"
        );
        if let Some(to) = then {
            b.ok(
                reqwest::Method::POST,
                &format!("/items/{key}/moves"),
                &b.staff,
                Some(json!({ "to": to })),
            )
            .await;
        }
    }
    let parent = b.item(&key).await;
    assert_eq!(parent["parts"].as_array().unwrap().len(), 2, "{parent}");

    let pusher = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/runners",
            &b.staff,
            Some(json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] })),
        )
        .await;
    let mut cfg = b.runner(&["sh", &agent], true);
    cfg.token = pusher["token"].as_str().unwrap().to_owned();
    cfg.github_api = github.uri();
    cfg.github_token = Some("gh-test-token".to_owned());
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::Pass,
                ..
            }
        ),
        "the api part: {outcome:?}"
    );
    assert_eq!(b.item("SB-1.1").await["state"], "build");
    assert_eq!(b.item(&key).await["state"], "build");
    // The web part waits for the api part's merge; nothing else is queued for this runner.
    assert_eq!(run_once(&cfg, None).await.unwrap(), Outcome::Idle);
    let branches = |bare: &std::path::PathBuf| {
        git_out(
            &b.dir,
            &[&format!("--git-dir={}", bare.display()), "branch", "--list"],
        )
    };
    assert!(branches(&bares[0]).contains("thrum/sb-1.1"));
    assert!(
        !branches(&bares[1]).contains("thrum/sb-1.1"),
        "the web is untouched"
    );

    // The board cannot see the merge here; staff say so and the web part builds.
    b.ok(
        reqwest::Method::POST,
        "/items/SB-1.2/unblock",
        &b.staff,
        Some(json!({ "blocker": "SB-1.1", "reason": "api#5 is merged" })),
    )
    .await;
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::Pass,
                ..
            }
        ),
        "the web part: {outcome:?}"
    );
    let web = b.item("SB-1.2").await;
    assert_eq!(
        web["links"][0]["url"],
        "https://github.com/example/web/pull/6"
    );
    let spec = git_out(
        &b.dir,
        &[
            &format!("--git-dir={}", bares[1].display()),
            "show",
            "thrum/sb-1.2:specs/SB-1.2/spec.md",
        ],
    );
    assert!(spec.contains("part 2 of SB-1"), "{spec}");
    assert!(
        !branches(&bares[0]).contains("thrum/sb-1.2"),
        "the api is untouched"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_agent_gets_the_screenshots(pool: PgPool) {
    let b = board(pool).await;
    let shot = b
        .http
        .post(format!(
            "{}/api/v1/orgs/SB/files?name=totals%20box.png&media_type=image/png",
            b.url
        ))
        .bearer_auth(&b.reporter)
        .body(b"\x89PNG the totals".to_vec())
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let item = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/items",
            &b.reporter,
            Some(
                json!({ "title": "Totals overflow", "body": "See the picture.", "kind": "bug",
                         "files": [shot] }),
            ),
        )
        .await;
    let key = item["key"].as_str().unwrap().to_owned();
    // The agent finds the file the prompt names and copies it out, so the test can see it.
    let agent = b.script(
        "looker.sh",
        r###"prompt=$(cat)
path=$(printf '%s' "$prompt" | sed -n 's/.*saved at \(.*\): open it with the Read tool.*/\1/p' | head -1)
cp "$path" "$THRUM_OUT_DIR/seen.png"
printf '%s' '{"verdict":"pass","summary":"Seen.","body":"## Directive\nFit.\n\n## Context\nThe header.\n\n## Verification\nLook.\n\n## Severity\nLow."}'"###,
    );
    let cfg = b.runner(&["sh", &agent], false);
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::Pass,
                ..
            }
        ),
        "{outcome:?}"
    );
    let a = b.last_artifact(&key).await;
    assert_eq!(a["files"][0]["name"], "seen.png");
    assert_eq!(
        a["files"][0]["bytes"], 15,
        "the same bytes the reporter attached"
    );
}

// ---------------------------------------------------------------------------------------
// stacked parts, behind, conflicts, the correction, the thinking chain

/// Two api parts in a stack: the spec asks `stack` (by leaving `wait` out), the upper part's
/// build thinking, and the next station's. Each build copies its job and prompt out, and the
/// upper part checks that the lower part's change is in its tree.
fn stack_script(dir: &Path) -> String {
    let d = dir.display();
    format!(
        r###"case "$THRUM_STATION" in
  build) cat > "{d}/prompt-$THRUM_ITEM_KEY.txt"; cp "$THRUM_JOB_FILE" "{d}/job-$THRUM_ITEM_KEY.json"; echo run >> "{d}/runs-$THRUM_ITEM_KEY" ;;
  *) cat > /dev/null ;;
esac
case "$THRUM_STATION" in
  triage) printf '%s' '{{"verdict":"pass","summary":"Defined.","body":"## Directive\nProfit.\n\n## Context\nThe invoice.\n\n## Verification\nOpen it.\n\n## Severity\nLow."}}' ;;
  plan) printf '%s' '{{"verdict":"pass","summary":"Two steps.","body":"## Approach\nA function, then the table.\n\n## Files\nlib.txt, table.txt\n\n## Risks\nNone.\n\n## Size\nM"}}' ;;
  spec) printf '%s' '{{"verdict":"pass","summary":"Two parts in a stack.","body":"## Why\nProfit.\n\n## Requirements\n- Given XOF, then profit is in XOF.\n\n## Design\nA function.\n\n## Tasks\n- [ ] function\n- [ ] table\n\n## Verification\nOpen it.","parts":[{{"title":"profit function","repository":"api","tasks":"- [ ] function"}},{{"title":"profit table","repository":"api","tasks":"- [ ] table","after":[{{"part":1}}],"thinking":{{"effort":"low"}}}}],"next":{{"model":"sonnet","effort":"medium"}}}}' ;;
  build)
    cd "$THRUM_WORKDIR/api"
    test "$(git rev-parse --abbrev-ref HEAD)" = "$THRUM_BRANCH"
    case "$THRUM_ITEM_KEY" in
      SB-1.1)
        echo "the function" >> lib.txt
        git add lib.txt
        git -c user.name=agent -c user.email=agent@example.com commit -q -m "feat(profit): add the function"
        printf '%s' '{{"verdict":"pass","summary":"Done.","body":"## Changes\nlib.txt\n\n## Tests\nnone needed: 0 run","pull_request":{{"title":"feat(profit): add the function"}}}}' ;;
      SB-1.2)
        test -s lib.txt
        echo "the table" >> table.txt
        git add table.txt
        git -c user.name=agent -c user.email=agent@example.com commit -q -m "feat(profit): show the table"
        printf '%s' '{{"verdict":"pass","summary":"Done.","body":"## Changes\ntable.txt\n\n## Tests\nnone needed: 0 run","links":[{{"kind":"pull_request","url":"https://github.com/example/api/pull/5","title":"the part below"}}],"pull_request":{{"title":"[api 2/2] feat(profit): show the table"}}}}' ;;
    esac ;;
esac"###
    )
}

/// A bare repository `name.git` with one commit on main, and a clone of it to push from.
fn remote(b: &Board, name: &str) -> (PathBuf, PathBuf) {
    let bare = b.dir.join(format!("{name}.git"));
    let seed = b.dir.join(format!("seed-{name}"));
    git(
        &b.dir,
        &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
    );
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q", "-b", "main"]);
    std::fs::write(seed.join("README.md"), format!("the {name}\n")).unwrap();
    git(&seed, &["add", "README.md"]);
    git(&seed, &["commit", "-q", "-m", "first"]);
    git(&seed, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&seed, &["push", "-q", "origin", "main"]);
    (bare, seed)
}

/// A commit on `branch` of the remote, as a person or another session would push it.
fn push_to(seed: &Path, branch: &str, file: &str, text: &str, subject: &str) {
    git(seed, &["fetch", "-q", "origin", branch]);
    git(seed, &["checkout", "-q", "-B", branch, "FETCH_HEAD"]);
    std::fs::write(seed.join(file), text).unwrap();
    git(seed, &["add", file]);
    git(seed, &["commit", "-q", "-m", subject]);
    git(
        seed,
        &["push", "-q", "origin", &format!("HEAD:refs/heads/{branch}")],
    );
}

fn passed(o: &Outcome) -> bool {
    matches!(
        o,
        Outcome::Done {
            verdict: Verdict::Pass,
            ..
        }
    )
}

struct Stack {
    b: Board,
    bare: PathBuf,
    seed: PathBuf,
    github: wiremock::MockServer,
    builder: RunnerConfig,
}

impl Stack {
    fn job(&self, key: &str) -> Value {
        let text = std::fs::read_to_string(self.b.dir.join(format!("job-{key}.json"))).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn runs(&self, key: &str) -> usize {
        std::fs::read_to_string(self.b.dir.join(format!("runs-{key}")))
            .map(|t| t.lines().count())
            .unwrap_or(0)
    }

    fn log(&self, branch: &str, extra: &[&str]) -> Vec<String> {
        let git_dir = format!("--git-dir={}", self.bare.display());
        let mut args = vec![git_dir.as_str(), "log", "--format=%s"];
        args.extend_from_slice(extra);
        args.push(branch);
        git_out(&self.b.dir, &args)
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

/// SB-1 split by its spec into SB-1.1 and SB-1.2, both in api, the second stacked on the
/// first; both built, each with its draft pull request (api#5, api#6).
async fn stacked(pool: PgPool) -> Stack {
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let b = board(pool).await;
    let (bare, seed) = remote(&b, "api");
    b.ok(
        reqwest::Method::POST,
        "/orgs/SB/projects/main/repositories",
        &b.staff,
        Some(
            json!({ "name": "api", "url": format!("file://{}", bare.display()),
                     "github_full_name": "example/api" }),
        ),
    )
    .await;
    let github = MockServer::start().await;
    for (head, base, title, n) in [
        (
            "thrum/sb-1.1",
            "main",
            "[api 1/2] feat(profit): add the function",
            5,
        ),
        (
            "thrum/sb-1.2",
            "thrum/sb-1.1",
            "[api 2/2] feat(profit): show the table",
            6,
        ),
    ] {
        Mock::given(method("POST"))
            .and(path("/repos/example/api/pulls"))
            .and(header("authorization", "Bearer gh-test-token"))
            .and(body_partial_json(
                json!({ "head": head, "base": base, "title": title, "draft": true }),
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(
                json!({ "html_url": format!("https://github.com/example/api/pull/{n}") }),
            ))
            .up_to_n_times(1)
            .expect(1)
            .mount(&github)
            .await;
    }

    let key = b.file("Profit in the client's currency").await;
    let agent = b.script("stack.sh", &stack_script(&b.dir));
    let cfg = b.runner(&["sh", &agent], true);
    for (station, then) in [
        ("triage", None),
        ("plan", Some("spec")),
        ("spec", Some("build")),
    ] {
        let outcome = run_once(&cfg, None).await.unwrap();
        assert!(passed(&outcome), "{station}: {outcome:?}");
        if let Some(to) = then {
            b.ok(
                reqwest::Method::POST,
                &format!("/items/{key}/moves"),
                &b.staff,
                Some(json!({ "to": to })),
            )
            .await;
        }
    }
    let pusher = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/runners",
            &b.staff,
            Some(json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] })),
        )
        .await;
    let mut builder = b.runner(&["sh", &agent], true);
    builder.token = pusher["token"].as_str().unwrap().to_owned();
    builder.github_api = github.uri();
    builder.github_token = Some("gh-test-token".to_owned());
    for part in ["SB-1.1", "SB-1.2"] {
        let outcome = run_once(&builder, None).await.unwrap();
        assert!(passed(&outcome), "{part}: {outcome:?}");
    }
    Stack {
        b,
        bare,
        seed,
        github,
        builder,
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_stacked_part_builds_on_its_base_and_targets_it(pool: PgPool) {
    let s = stacked(pool).await;
    let b = &s.b;

    // The spec's answer, read in the v3 shape: a stack wait by default, the part's thinking,
    // and the next station's.
    let spec = b
        .ok(
            reqwest::Method::GET,
            &format!(
                "/artifacts/{}",
                b.item("SB-1").await["stations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|st| st["station"] == "spec")
                    .unwrap()["artifact_id"]
                    .as_str()
                    .unwrap()
            ),
            &b.staff,
            None,
        )
        .await;
    assert_eq!(spec["schema"], "artifact/v3");
    assert_eq!(
        spec["next"],
        json!({ "model": "sonnet", "effort": "medium" })
    );
    assert_eq!(
        spec["parts"][1]["after"],
        json!([{ "part": 1, "wait": "stack" }])
    );
    assert_eq!(spec["parts"][1]["thinking"], json!({ "effort": "low" }));

    // The lower part: on main, titled with its place, its build run as the spec's next asked.
    let lower = s.job("SB-1.1");
    assert_eq!(lower["schema"], "job/v3");
    assert_eq!(lower["item"]["repositories"][0].get("base"), None);
    assert_eq!(
        (
            &lower["station"]["model"],
            &lower["station"]["effort"],
            &lower["station"]["chosen_by"]
        ),
        (&json!("sonnet"), &json!("medium"), &json!("artifact"))
    );
    // The upper part: on the lower part's branch, with its own thinking.
    let upper = s.job("SB-1.2");
    assert_eq!(upper["item"]["repositories"][0]["base"], "thrum/sb-1.1");
    assert_eq!(
        upper["item"]["part_of"]["stack"],
        json!({ "index": 2, "size": 2 })
    );
    assert_eq!(
        (&upper["station"]["effort"], &upper["station"]["chosen_by"]),
        (&json!("low"), &json!("artifact"))
    );
    let prompt = std::fs::read_to_string(b.dir.join("prompt-SB-1.2.txt")).unwrap();
    assert!(
        prompt.contains("It builds on `thrum/sb-1.1`, the branch of the part below it in api"),
        "{prompt}"
    );
    assert!(prompt.contains("Never rebase"), "{prompt}");
    assert!(
        prompt.contains("Your share is this part's tasks above"),
        "{prompt}"
    );

    // The branch on the remote starts from the lower part's, which stays as it was.
    assert_eq!(
        s.log("thrum/sb-1.2", &[]),
        [
            "docs(specs): record the spec of SB-1.2",
            "feat(profit): show the table",
            "docs(specs): record the spec of SB-1.1",
            "feat(profit): add the function",
            "first"
        ]
    );
    assert_eq!(s.log("thrum/sb-1.1", &[]).len(), 3);
    let part = b.item("SB-1.2").await;
    assert_eq!(
        part["links"],
        json!([{ "kind": "pull_request", "url": "https://github.com/example/api/pull/6",
                 "title": "[api 2/2] feat(profit): show the table" }]),
        "only the pull request the runner opened, not the base the agent named"
    );
    assert_eq!(
        part["links"][0]["title"], "[api 2/2] feat(profit): show the table",
        "the agent's prefix is not doubled"
    );
    s.github.verify().await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_part_behind_its_base_merges_it_before_building(pool: PgPool) {
    use wiremock::matchers::{body_partial_json, method, path, query_param};
    use wiremock::{Mock, ResponseTemplate};

    let s = stacked(pool).await;
    let b = &s.b;
    // Its pull request is open already: the runner finds it again.
    Mock::given(method("POST"))
        .and(path("/repos/example/api/pulls"))
        .and(body_partial_json(json!({ "head": "thrum/sb-1.2" })))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({ "message": "exists" })))
        .mount(&s.github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls"))
        .and(query_param("head", "example:thrum/sb-1.2"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([{ "html_url": "https://github.com/example/api/pull/6" }])),
        )
        .expect(1)
        .mount(&s.github)
        .await;

    // The lower part's review sent it back, and it got a commit; GitHub says so.
    push_to(
        &s.seed,
        "thrum/sb-1.1",
        "rounding.txt",
        "rounded\n",
        "fix(profit): round the function",
    );
    let event = json!({
        "action": "synchronize",
        "pull_request": {
            "html_url": "https://github.com/example/api/pull/5", "title": "x", "draft": true,
            "merged": false, "head": { "ref": "thrum/sb-1.1" },
        },
    });
    let bytes = serde_json::to_vec(&event).unwrap();
    let res = b
        .http
        .post(format!("{}/api/v1/forge/github/SB", b.url))
        .header("x-github-event", "pull_request")
        .header(
            "x-hub-signature-256",
            thrum_server::identity::secrets::sign(&b.webhook_secret, &bytes),
        )
        .body(bytes)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(b.item("SB-1.2").await["part_of"]["behind"], true);

    b.ok(
        reqwest::Method::POST,
        "/items/SB-1.2/rerun",
        &b.staff,
        Some(json!({ "station": "build" })),
    )
    .await;
    let outcome = run_once(&s.builder, None).await.unwrap();
    assert!(passed(&outcome), "{outcome:?}");
    assert_eq!(s.job("SB-1.2")["item"]["part_of"]["behind"], true);
    let prompt = std::fs::read_to_string(b.dir.join("prompt-SB-1.2.txt")).unwrap();
    assert!(
        prompt.contains("the runner merged `origin/thrum/sb-1.1` into `thrum/sb-1.2`"),
        "{prompt}"
    );

    // A merge commit, then the agent's work on top; nothing rewritten.
    let log = s.log("thrum/sb-1.2", &["--first-parent"]);
    assert_eq!(
        log[..3],
        [
            "feat(profit): show the table",
            "Merge remote-tracking branch 'origin/thrum/sb-1.1' into thrum/sb-1.2",
            "docs(specs): record the spec of SB-1.2",
        ]
    );
    assert_eq!(s.log("thrum/sb-1.2", &["--merges"]).len(), 1);
    assert!(
        s.log("thrum/sb-1.2", &[])
            .contains(&"fix(profit): round the function".to_owned())
    );
    let part = b.item("SB-1.2").await;
    assert_eq!(part["part_of"]["behind"], false, "caught up");
    s.github.verify().await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_conflict_with_the_base_hands_over_without_the_agent(pool: PgPool) {
    let s = stacked(pool).await;
    let b = &s.b;
    let before = s.log("thrum/sb-1.2", &[]);
    // The lower part now writes the file the upper part wrote, differently.
    push_to(
        &s.seed,
        "thrum/sb-1.1",
        "table.txt",
        "another table\n",
        "fix(profit): a table of its own",
    );
    b.ok(
        reqwest::Method::POST,
        "/items/SB-1.2/rerun",
        &b.staff,
        Some(json!({ "station": "build" })),
    )
    .await;
    let outcome = run_once(&s.builder, None).await.unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::NeedsHuman,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(s.runs("SB-1.2"), 1, "the agent did not run again");
    let a = b.last_artifact("SB-1.2").await;
    let body = a["body"].as_str().unwrap();
    assert!(body.starts_with("## Handover\n\n"), "{body}");
    assert!(body.contains("- `table.txt`"), "{body}");
    assert!(
        body.contains("git merge --no-ff origin/thrum/sb-1.1"),
        "{body}"
    );
    assert!(body.contains("thrumctl run SB-1.2 build"), "{body}");
    assert_eq!(s.log("thrum/sb-1.2", &[]), before, "nothing was pushed");
    assert_eq!(
        b.item("SB-1.2").await["waiting"],
        json!({ "kind": "held", "station": "build", "verdict": "needs_human", "on": "staff" })
    );
}

/// Claude Code's JSON result around a station output, at one cent a run.
fn claude_result(output: &Value) -> String {
    json!({
        "type": "result", "is_error": false, "result": output.to_string(),
        "total_cost_usd": 0.01,
        "usage": { "input_tokens": 100, "output_tokens": 10 },
        "modelUsage": { "claude-sonnet-5-5": {} },
    })
    .to_string()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_malformed_answer_is_corrected_once_in_the_same_session(pool: PgPool) {
    let b = board(pool).await;
    let key = b.file("Totals outside the box").await;
    let answer = |summary: String| {
        json!({
            "verdict": "pass", "summary": summary,
            "body": "## Directive\nTotals fit.\n\n## Context\nThe header.\n\n## Verification\nOpen it at 390 px.\n\n## Severity\nLow.",
            "reply": "Thank you, staff plan it next.",
            "next": { "model": "sonnet", "effort": "low" },
        })
    };
    let long = format!("Defined. {}", "x".repeat(811));
    assert_eq!(long.chars().count(), 820);
    std::fs::write(b.dir.join("first.json"), claude_result(&answer(long))).unwrap();
    std::fs::write(
        b.dir.join("second.json"),
        claude_result(&answer(
            "Defined: the totals overflow on a phone.".to_owned(),
        )),
    )
    .unwrap();
    // The first run overshoots the summary; resumed, it answers within the limit.
    let d = b.dir.display();
    let agent = b.script(
        "claude.sh",
        &format!(
            r#"echo "$*" >> "{d}/args.txt"
case "$*" in
  *--resume*) cat > "{d}/retry-prompt.txt"; cat "{d}/second.json" ;;
  *) cat > /dev/null; cat "{d}/first.json" ;;
esac"#
        ),
    );
    let mut cfg = b.runner(&["sh", &agent], false);
    cfg.agent.format = Format::Claude;
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(passed(&outcome), "{outcome:?}");

    let args = std::fs::read_to_string(b.dir.join("args.txt")).unwrap();
    let runs: Vec<&str> = args.lines().collect();
    assert_eq!(runs.len(), 2, "{args}");
    // The fresh run and the resumed one both leave the runner user's own setup out.
    for run in &runs {
        assert!(
            run.starts_with("--strict-mcp-config --setting-sources project "),
            "{run}"
        );
    }
    let session = |line: &str, flag: &str| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let at = words.iter().position(|w| *w == flag).unwrap();
        words[at + 1].to_owned()
    };
    assert_eq!(
        session(runs[0], "--session-id"),
        session(runs[1], "--resume"),
        "the same session"
    );
    let retry = std::fs::read_to_string(b.dir.join("retry-prompt.txt")).unwrap();
    assert!(
        retry.contains("- the summary is 820 characters; at most 800"),
        "{retry}"
    );

    let a = b.last_artifact(&key).await;
    assert_eq!(a["summary"], "Defined: the totals overflow on a phone.");
    assert_eq!(
        a["cost"],
        json!({ "tokens_in": 200, "tokens_out": 20, "usd_micros": 20_000 }),
        "both runs are paid for"
    );
    assert_eq!(a["model"]["name"], "claude-sonnet-5-5");
    // The thinking chain: the triage asked the plan for its model and effort.
    assert_eq!(a["next"], json!({ "model": "sonnet", "effort": "low" }));
    let item = b.item(&key).await;
    let plan = item["thinking"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["station"] == "plan")
        .unwrap()
        .clone();
    assert_eq!(
        (&plan["model"], &plan["effort"], &plan["chosen_by"]),
        (&json!("sonnet"), &json!("low"), &json!("artifact"))
    );
    // The last message is said once, from the answer that stood.
    let said = b
        .ok(
            reqwest::Method::GET,
            &format!("/items/{key}/messages"),
            &b.reporter,
            None,
        )
        .await;
    let bodies: Vec<&str> = said["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["body"].as_str().unwrap())
        .collect();
    assert_eq!(bodies, ["Thank you, staff plan it next."]);
}

/// A triage that writes its question as prose, not as `{"reply": …}` (SB-170): nothing reaches
/// the reporter, and the same session is asked once for the JSON object.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn prose_in_a_conversation_is_asked_again_and_never_posted(pool: PgPool) {
    let b = board(pool).await;
    let key = b.file("Totals outside the box").await;
    let prose = "Thanks. Which statement is it, and on which screen?";
    std::fs::write(b.dir.join("first.json"), claude_result(&json!(prose))).unwrap();
    std::fs::write(
        b.dir.join("second.json"),
        claude_result(&json!({
            "verdict": "pass", "summary": "Defined: the totals overflow on a phone.",
            "body": "## Directive\nTotals fit.\n\n## Context\nThe header.\n\n## Verification\nOpen it at 390 px.\n\n## Severity\nLow.",
            "reply": "Thank you, staff plan it next.",
        })),
    )
    .unwrap();
    let d = b.dir.display();
    let agent = b.script(
        "claude.sh",
        &format!(
            r#"echo "$*" >> "{d}/args.txt"
case "$*" in
  *--resume*) cat > "{d}/retry-prompt.txt"; cat "{d}/second.json" ;;
  *) cat > /dev/null; cat "{d}/first.json" ;;
esac"#
        ),
    );
    let mut cfg = b.runner(&["sh", &agent], false);
    cfg.agent.format = Format::Claude;
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(passed(&outcome), "{outcome:?}");

    let args = std::fs::read_to_string(b.dir.join("args.txt")).unwrap();
    let runs: Vec<&str> = args.lines().collect();
    assert_eq!(runs.len(), 2, "{args}");
    let session = |line: &str, flag: &str| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let at = words.iter().position(|w| *w == flag).unwrap();
        words[at + 1].to_owned()
    };
    assert_eq!(
        session(runs[0], "--session-id"),
        session(runs[1], "--resume"),
        "the same session"
    );
    let retry = std::fs::read_to_string(b.dir.join("retry-prompt.txt")).unwrap();
    assert!(retry.starts_with("# Your answer was not read"), "{retry}");
    assert!(
        retry.contains("the agent's answer is not a station output"),
        "{retry}"
    );
    assert!(
        retry.contains("Nothing of your last answer reached them"),
        "{retry}"
    );

    let a = b.last_artifact(&key).await;
    assert_eq!(a["verdict"], "pass");
    assert_eq!(
        a["cost"],
        json!({ "tokens_in": 200, "tokens_out": 20, "usd_micros": 20_000 }),
        "both runs are paid for"
    );
    let said = b
        .ok(
            reqwest::Method::GET,
            &format!("/items/{key}/messages"),
            &b.reporter,
            None,
        )
        .await;
    let bodies: Vec<&str> = said["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["body"].as_str().unwrap())
        .collect();
    assert_eq!(
        bodies,
        ["Thank you, staff plan it next."],
        "the prose never reached them"
    );
}

/// A station without a conversation that answers in prose is asked once again too.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn prose_from_a_plan_is_asked_again_once(pool: PgPool) {
    let b = board(pool).await;
    let key = b.file("Totals outside the box").await;
    let triage = b.script(
        "triage.sh",
        &format!("cat > /dev/null\ncat <<'JSON'\n{TRIAGE_ANSWER}\nJSON"),
    );
    run_once(&b.runner(&["sh", &triage], false), None)
        .await
        .unwrap();
    assert_eq!(b.item(&key).await["jobs"][0]["station"], "plan");

    let d = b.dir.display();
    let plan = b.script(
        "plan.sh",
        &format!(
            r#"echo run >> "{d}/plan-runs.txt"
if [ "$THRUM_RETRY" = 1 ]; then
  cat > "{d}/plan-retry.txt"
  cat <<'JSON'
{PLAN_ANSWER}
JSON
else
  cat > /dev/null
  echo "I would finish the open pull request."
fi"#
        ),
    );
    let outcome = run_once(&b.runner(&["sh", &plan], false), None)
        .await
        .unwrap();
    assert!(passed(&outcome), "{outcome:?}");
    let runs = std::fs::read_to_string(b.dir.join("plan-runs.txt")).unwrap();
    assert_eq!(runs.lines().count(), 2, "{runs}");
    let retry = std::fs::read_to_string(b.dir.join("plan-retry.txt")).unwrap();
    assert!(
        retry.contains("# Your answer was not read")
            && retry.contains("the station output, as asked"),
        "{retry}"
    );
    assert_eq!(
        b.last_artifact(&key).await["summary"],
        "Finish the pull request."
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_station_that_needs_a_choice_asks_staff_a_decision(pool: PgPool) {
    let b = board(pool).await;
    let key = b.file("Totals outside the box").await;
    let triage = b.script(
        "triage.sh",
        &format!("cat > /dev/null\ncat <<'JSON'\n{TRIAGE_ANSWER}\nJSON"),
    );
    run_once(&b.runner(&["sh", &triage], false), None)
        .await
        .unwrap();

    // The plan stops for staff with one decision, and the prompt said how to ask it.
    let asked = r###"{"verdict":"needs_human","summary":"Which header is in scope?","body":"## Handover\nOne choice for staff.","decisions":[{"id":"header-scope","question":"Fix the PDF header too?","why":"The PDF shares the layout.","options":[{"label":"Screen and PDF","effect":"Two files change.","recommended":true},{"label":"Screen only"}],"other":false}]}"###;
    let prompt_copy = b.dir.join("plan-prompt.txt");
    let plan = b.script(
        "plan.sh",
        &format!(
            "cat > {}\ncat <<'JSON'\n{asked}\nJSON",
            prompt_copy.display()
        ),
    );
    let outcome = run_once(&b.runner(&["sh", &plan], false), None)
        .await
        .unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Done {
                verdict: Verdict::NeedsHuman,
                ..
            }
        ),
        "{outcome:?}"
    );
    let prompt = std::fs::read_to_string(&prompt_copy).unwrap();
    assert!(
        prompt.contains("ask it as a decision with its options and your recommendation"),
        "{prompt}"
    );
    assert!(prompt.contains("\"decisions\": [{\"id\": \"short-kebab-case\""));
    let artifact = b.last_artifact(&key).await;
    assert_eq!(artifact["schema"], "artifact/v3");
    assert_eq!(
        artifact["decisions"],
        json!([{
            "id": "header-scope", "question": "Fix the PDF header too?",
            "why": "The PDF shares the layout.",
            "options": [
                { "label": "Screen and PDF", "effect": "Two files change.", "recommended": true },
                { "label": "Screen only" },
            ],
            "other": false,
        }])
    );

    // Staff answer; the plan runs again and reads the answer.
    let item = b.item(&key).await;
    let id = item["decisions"][0]["id"].as_str().unwrap().to_owned();
    let item = b
        .ok(
            reqwest::Method::POST,
            &format!("/items/{key}/decisions/{id}/answer"),
            &b.staff,
            Some(json!({ "choice": 1, "note": "The PDF is another item." })),
        )
        .await;
    assert_eq!(item["jobs"][0]["station"], "plan");
    let again = b.dir.join("plan-again.txt");
    let pass = r###"{"verdict":"pass","summary":"Grow the screen header box.","body":"## Approach\nGrow it.\n\n## Files\nheader.dart\n\n## Risks\nNone.\n\n## Size\nS"}"###;
    let plan = b.script(
        "plan-again.sh",
        &format!("cat > {}\ncat <<'JSON'\n{pass}\nJSON", again.display()),
    );
    run_once(&b.runner(&["sh", &plan], false), None)
        .await
        .unwrap();
    let prompt = std::fs::read_to_string(&again).unwrap();
    assert!(
        prompt.contains(
            "## Decisions made\n\nStaff answered these questions on this item; they stand."
        ),
        "{prompt}"
    );
    assert!(
        prompt
            .contains("- (plan) Fix the PDF header too? → Screen only (The PDF is another item.)")
    );
    assert!(prompt.contains(
        "Decisions:\n- Fix the PDF header too? → Screen only (The PDF is another item.)"
    ));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_members_plan_reads_its_epic_under_epic(pool: PgPool) {
    let b = board(pool).await;
    let key = b.file("Totals outside the box").await;
    let sibling = b.file("Lines wrap their descriptions").await;
    let epic = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/items",
            &b.staff,
            Some(
                json!({ "title": "Statements fit on a phone", "kind": "epic",
                         "body": "Every statement reads at 390 px." }),
            ),
        )
        .await;
    let epic = epic["key"].as_str().unwrap().to_owned();
    for k in [&key, &sibling] {
        b.ok(
            reqwest::Method::PUT,
            &format!("/items/{k}/epic"),
            &b.staff,
            Some(json!({ "epic": epic })),
        )
        .await;
    }
    let triage = b.script(
        "triage.sh",
        &format!("cat > /dev/null\ncat <<'JSON'\n{TRIAGE_ANSWER}\nJSON"),
    );
    // Both chats were queued before they joined; the plans after.
    for _ in [&key, &sibling] {
        run_once(&b.runner(&["sh", &triage], false), None)
            .await
            .unwrap();
    }
    let prompt_copy = b.dir.join("plan-prompt.txt");
    let pass = r###"{"verdict":"pass","summary":"Grow the header box.","body":"## Approach\nGrow it.\n\n## Files\nheader.dart\n\n## Risks\nNone.\n\n## Size\nS"}"###;
    let plan = b.script(
        "plan.sh",
        &format!(
            "cat > {}\ncat <<'JSON'\n{pass}\nJSON",
            prompt_copy.display()
        ),
    );
    run_once(&b.runner(&["sh", &plan], false), None)
        .await
        .unwrap();
    let prompt = std::fs::read_to_string(&prompt_copy).unwrap();
    assert!(
        prompt.contains(&format!(
            "## Epic\n\nThis item belongs to the epic {epic}: Statements fit on a phone. Work on \
             it as one step towards the epic's goal"
        )),
        "{prompt}"
    );
    assert!(prompt.contains("Every statement reads at 390 px.\n\nThe other members:\n"));
    assert!(
        prompt.contains(&format!("- {sibling} Lines wrap their descriptions (plan)")),
        "{prompt}"
    );
    assert!(
        !prompt.contains(&format!("- {key} ")),
        "the item is not its own sibling"
    );
}

/// A runner set up before the rename: `CAIRN_SERVER` and `CAIRN_RUNNER_TOKEN` still
/// reach the board, with a warning, and a `THRUM_*` variable wins over its twin.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_binary_reads_its_cairn_variables_with_a_warning(pool: PgPool) {
    let b = board(pool).await;
    let run = |vars: Vec<(&'static str, String)>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_thrum-runner"));
        cmd.args(["--once", "--wait-seconds", "0", "--work-dir"])
            .arg(b.dir.join("binary-work"));
        for name in [
            "THRUM_SERVER",
            "THRUM_RUNNER_TOKEN",
            "CAIRN_SERVER",
            "CAIRN_RUNNER_TOKEN",
        ] {
            cmd.env_remove(name);
        }
        cmd.envs(vars);
        cmd.output()
    };

    // No job waits: the runner asked the board and exits 3.
    let old = run(vec![
        ("CAIRN_SERVER", b.url.clone()),
        ("CAIRN_RUNNER_TOKEN", b.runner_token.clone()),
    ])
    .await
    .unwrap();
    let stderr = String::from_utf8_lossy(&old.stderr);
    assert_eq!(old.status.code(), Some(3), "{stderr}");
    assert!(
        stderr.contains("THRUM_SERVER is not set; reading CAIRN_SERVER instead."),
        "{stderr}"
    );
    assert!(
        stderr.contains("THRUM_RUNNER_TOKEN is not set; reading CAIRN_RUNNER_TOKEN instead."),
        "{stderr}"
    );
    assert!(!stderr.contains(&b.runner_token), "never the token itself");

    let both = run(vec![
        ("THRUM_SERVER", b.url.clone()),
        ("CAIRN_SERVER", "http://127.0.0.1:9".to_owned()),
        ("THRUM_RUNNER_TOKEN", b.runner_token.clone()),
    ])
    .await
    .unwrap();
    let stderr = String::from_utf8_lossy(&both.stderr);
    assert_eq!(both.status.code(), Some(3), "{stderr}");
    assert!(
        stderr.contains("CAIRN_SERVER is set but ignored: THRUM_SERVER is set too and wins."),
        "{stderr}"
    );
}

/// The stations of the fix loop: the build grows the box, the check and the review
/// read the pull request's head, the first review fails on a major finding, the build fixes
/// it on the same branch, and the second review passes with a minor one.
const LOOP: &str = r###"cat > /dev/null
case "$THRUM_STATION" in
  triage) printf '%s' '{"verdict":"pass","summary":"Defined.","body":"## Directive\nTotals fit.\n\n## Context\nThe header.\n\n## Verification\nOpen it at 390 px.\n\n## Severity\nLow."}' ;;
  plan) printf '%s' '{"verdict":"pass","summary":"Grow the box.","body":"## Approach\nGrow it.\n\n## Files\nREADME.md\n\n## Risks\nNone.\n\n## Size\nS"}' ;;
  spec) printf '%s' '{"verdict":"pass","summary":"One requirement.","body":"## Why\nThey overflow.\n\n## Requirements\n- Given a phone, when the statement opens, then the totals fit.\n\n## Design\nThe box grows.\n\n## Tasks\n- [ ] Grow the box\n\n## Verification\nOpen it at 390 px."}' ;;
  build)
    test "$(git rev-parse --abbrev-ref HEAD)" = "$THRUM_BRANCH"
    if grep -q 'fix round 1 of 3' "$THRUM_JOB_FILE"; then
      grep -q 'README.md:2: the box ignores the sign' "$THRUM_JOB_FILE"
      echo "the sign counts" >> README.md
      git add README.md
      git -c user.name=agent -c user.email=agent@example.com commit -q -m "fix(statement): count the sign"
    else
      echo "the box grows" >> README.md
      git add README.md
      git -c user.name=agent -c user.email=agent@example.com commit -q -m "fix(statement): grow the totals box"
    fi
    printf '%s' '{"verdict":"pass","summary":"The box grows.","body":"## Changes\nREADME.md\n\n## Tests\nnone needed: 0 run","pull_request":{"title":"fix(statement): keep the totals inside their box","body":"Grows the box."}}' ;;
  check)
    test "$(git rev-parse --abbrev-ref HEAD)" = thrum/sb-1
    printf '%s' '{"verdict":"pass","summary":"Gates pass.","body":"## Gates\nnone: 0 run\n\n## Diff summary\nREADME.md","links":[{"kind":"pull_request","url":"https://github.com/example/app/pull/3"}]}' ;;
  review)
    test "$(git rev-parse --abbrev-ref HEAD)" = thrum/sb-1
    git diff origin/main...HEAD | grep -q 'the box grows'
    if grep -q '"rounds": 0' "$THRUM_JOB_FILE"; then
      printf '%s' '{"verdict":"fail","summary":"The box ignores the sign.","body":"## Findings\n- major README.md:2\n- nit README.md:1\n\n## Contracts\nUnchanged.","findings":[{"severity":"major","file":"README.md","line":2,"problem":"the box ignores the sign","fix":"count it"},{"severity":"nit","file":"README.md","line":1,"problem":"terse","fix":"say more"}]}'
    else
      git log --format=%s origin/main..HEAD | grep -q 'count the sign'
      printf '%s' '{"verdict":"pass","summary":"Fixed.","body":"## Findings\n- minor README.md\n\n## Contracts\nUnchanged.","findings":[{"severity":"minor","file":"README.md","problem":"no tests","fix":"add one"}]}'
    fi ;;
esac"###;

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_failing_review_is_posted_on_github_and_fixed_on_the_same_branch(pool: PgPool) {
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    let b = board(pool).await;
    let bare = b.dir.join("app.git");
    let seed = b.dir.join("seed");
    git(
        &b.dir,
        &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
    );
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q", "-b", "main"]);
    std::fs::write(seed.join("README.md"), "the app\n").unwrap();
    git(&seed, &["add", "README.md"]);
    git(&seed, &["commit", "-q", "-m", "first"]);
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
    b.ok(
        reqwest::Method::POST,
        "/orgs/SB/projects/main/repositories",
        &b.staff,
        Some(
            json!({ "name": "app", "url": format!("file://{}", bare.display()),
                     "github_full_name": "example/app" }),
        ),
    )
    .await;
    b.ok(
        reqwest::Method::PATCH,
        "/orgs/SB/projects/main",
        &b.staff,
        Some(json!({ "auto_fix": true })),
    )
    .await;
    let github = MockServer::start().await;
    let pull = "https://github.com/example/app/pull/3";
    Mock::given(method("POST"))
        .and(path("/repos/example/app/pulls"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "html_url": pull })))
        .up_to_n_times(1)
        .expect(1)
        .mount(&github)
        .await;
    // The fix's build: the branch has its pull request already.
    Mock::given(method("POST"))
        .and(path("/repos/example/app/pulls"))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({ "message": "exists" })))
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/app/pulls"))
        .and(query_param("head", "example:thrum/sb-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "html_url": pull }])))
        .mount(&github)
        .await;
    let review = |r: &Request| serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null);
    // The failing review: one review, COMMENT, each finding on its line.
    Mock::given(method("POST"))
        .and(path("/repos/example/app/pulls/3/reviews"))
        .and(header("authorization", "Bearer gh-test-token"))
        .and(move |r: &Request| {
            let v = review(r);
            v["event"] == "COMMENT"
                && v["comments"]
                    == json!([
                        { "path": "README.md", "line": 2, "side": "RIGHT",
                          "body": "**major**: the box ignores the sign\n\n**Fix:** count it" },
                        { "path": "README.md", "line": 1, "side": "RIGHT",
                          "body": "**nit**: terse\n\n**Fix:** say more" },
                    ])
                && v["body"]
                    .as_str()
                    .is_some_and(|b| b.starts_with("**thrum review** of SB-1 · fail"))
        })
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "html_url": format!("{pull}#pullrequestreview-11") })),
        )
        .expect(1)
        .mount(&github)
        .await;
    // The passing one, after the fix: a new review, its finding without a line in the body.
    Mock::given(method("POST"))
        .and(path("/repos/example/app/pulls/3/reviews"))
        .and(move |r: &Request| {
            let v = review(r);
            v["event"] == "COMMENT"
                && v["comments"] == json!([])
                && v["body"].as_str().is_some_and(|b| {
                    b.starts_with("**thrum review** of SB-1 · pass · after 1 of 3 fix rounds")
                        && b.contains("- **minor** `README.md`: no tests **Fix:** add one")
                })
        })
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "html_url": format!("{pull}#pullrequestreview-12") })),
        )
        .expect(1)
        .mount(&github)
        .await;

    let key = b.file("Totals outside the box").await;
    let agent = b.script("loop.sh", LOOP);
    let pusher = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/runners",
            &b.staff,
            Some(json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] })),
        )
        .await;
    let mut cfg = b.runner(&["sh", &agent], true);
    cfg.token = pusher["token"].as_str().unwrap().to_owned();
    cfg.github_api = github.uri();
    cfg.github_token = Some("gh-test-token".to_owned());
    let mv = |to: &'static str| {
        let b = &b;
        let key = key.clone();
        async move {
            b.ok(
                reqwest::Method::POST,
                &format!("/items/{key}/moves"),
                &b.staff,
                Some(json!({ "to": to })),
            )
            .await
        }
    };
    assert!(passed(&run_once(&cfg, None).await.unwrap()), "triage");
    assert!(passed(&run_once(&cfg, None).await.unwrap()), "plan");
    mv("spec").await;
    assert!(passed(&run_once(&cfg, None).await.unwrap()), "spec");
    mv("build").await;
    assert!(passed(&run_once(&cfg, None).await.unwrap()), "build");
    // The pull request is ready for review: the forge's move, made here by staff.
    mv("review").await;
    assert!(passed(&run_once(&cfg, None).await.unwrap()), "check");
    let failed = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(
            failed,
            Outcome::Done {
                verdict: Verdict::Fail,
                ..
            }
        ),
        "{failed:?}"
    );
    let a = b.last_artifact(&key).await;
    assert_eq!(a["station"]["kind"], "review");
    assert_eq!(a["findings"][0]["severity"], "major");
    assert!(
        a["body"].as_str().unwrap().ends_with(&format!(
            "## GitHub review\n\n- {pull}#pullrequestreview-11\n"
        )),
        "{a}"
    );
    let item = b.item(&key).await;
    assert_eq!(item["state"], "build", "the failing review sent it back");

    assert!(passed(&run_once(&cfg, None).await.unwrap()), "the fix");
    let item = b.item(&key).await;
    assert_eq!(item["state"], "review", "the fix brought it back");
    assert!(passed(&run_once(&cfg, None).await.unwrap()), "check again");
    assert!(passed(&run_once(&cfg, None).await.unwrap()), "review again");
    let item = b.item(&key).await;
    assert_eq!(item["state"], "review", "it waits for the merge");
    let reviews: Vec<&str> = item["links"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["kind"] == "other")
        .map(|l| l["url"].as_str().unwrap())
        .collect();
    assert_eq!(
        reviews,
        [
            format!("{pull}#pullrequestreview-11"),
            format!("{pull}#pullrequestreview-12")
        ]
    );

    // The fix is a commit on top of the branch: nothing was rebased or forced.
    let git_dir = format!("--git-dir={}", bare.display());
    let log = git_out(&b.dir, &[&git_dir, "log", "--format=%s", "thrum/sb-1"]);
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            "fix(statement): count the sign",
            "docs(specs): record the spec of SB-1",
            "fix(statement): grow the totals box",
            "first"
        ]
    );
}

/// SB-1, imported from Jira OPS-685, already has a pull request and a branch in web: the triage
/// and the plan are told before they start, and what the triage links stays on the item.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn triage_and_plan_see_the_work_already_started(pool: PgPool) {
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let b = board(pool).await;
    let (bare, seed) = remote(&b, "web");
    git(
        &seed,
        &["push", "-q", "origin", "main:refs/heads/wip/OPS-685-try"],
    );
    git(
        &seed,
        &[
            "push",
            "-q",
            "origin",
            "main:refs/heads/fix/OPS-685-account-form",
        ],
    );
    git(
        &seed,
        &["push", "-q", "origin", "main:refs/heads/fix/OPS-6850"],
    );
    push_to(
        &seed,
        "fix/OPS-685-account-form",
        "form.tsx",
        "the form from the party\n",
        "fix: account form from party",
    );
    git(&seed, &["push", "-q", "origin", "HEAD:refs/pull/239/head"]);
    push_to(&seed, "wip/OPS-685-try", "try.txt", "a try\n", "wip");
    b.ok(
        reqwest::Method::POST,
        "/orgs/SB/projects/main/repositories",
        &b.staff,
        Some(
            json!({ "name": "web", "url": format!("file://{}", bare.display()),
                     "github_full_name": "example/web" }),
        ),
    )
    .await;
    let github = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/example/web/pulls"))
        .and(query_param("state", "open"))
        .and(header("authorization", "Bearer gh-test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "number": 241, "html_url": "https://github.com/example/web/pull/241",
              "title": "feat: invoices", "body": null, "head": { "ref": "feat/invoices" },
              "draft": false, "created_at": "2026-10-20T08:00:00Z" },
            { "number": 239, "html_url": "https://github.com/example/web/pull/239",
              "title": "fix: account form from party", "body": "Jira OPS-685",
              "head": { "ref": "fix/OPS-685-account-form" }, "draft": true,
              "created_at": "2026-10-14T08:00:00Z" },
        ])))
        .expect(2)
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/web/pulls/239/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "filename": "form.tsx" }])))
        .expect(2)
        .mount(&github)
        .await;
    let item = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/items",
            &b.reporter,
            Some(
                json!({ "title": "Account form from the party", "body": "Prefill it.",
                         "kind": "bug", "context": { "jira_key": "OPS-685" } }),
            ),
        )
        .await;
    let key = item["key"].as_str().unwrap().to_owned();

    let answer = TRIAGE_ANSWER.replace(
        "\"body\"",
        "\"links\":[{\"kind\":\"pull_request\",\"url\":\"https://github.com/example/web/pull/239\"}],\"body\"",
    );
    let prompts = b.dir.join("prompts");
    std::fs::create_dir_all(&prompts).unwrap();
    let agent = b.script(
        "found.sh",
        &format!(
            "cat > {dir}/$THRUM_STATION.txt\ncat \"$THRUM_WORKDIR/web@pr-239/form.tsx\" \"$THRUM_WORKDIR/web@wip-OPS-685-try/try.txt\" > {dir}/$THRUM_STATION.read\nif [ \"$THRUM_STATION\" = triage ]; then cat <<'JSON'\n{answer}\nJSON\nelse cat <<'JSON'\n{PLAN_ANSWER}\nJSON\nfi",
            dir = prompts.display()
        ),
    );
    let mut cfg = b.runner(&["sh", &agent], true);
    cfg.github_api = github.uri();
    cfg.github_token = Some("gh-test-token".to_owned());
    for station in ["triage", "plan"] {
        let outcome = run_once(&cfg, None).await.unwrap();
        assert!(passed(&outcome), "{station}: {outcome:?}");
        let prompt = std::fs::read_to_string(prompts.join(format!("{station}.txt"))).unwrap();
        assert!(
            prompt.contains("## Work that may already exist"),
            "{station}: {prompt}"
        );
        assert!(prompt.contains("`SB-1`, `OPS-685`"), "{station}: {prompt}");
        assert!(
            prompt.contains(
                "- Pull request #239 https://github.com/example/web/pull/239, draft: fix: account \
                 form from party (branch `fix/OPS-685-account-form`, opened 2026-10-14; carries \
                 `OPS-685`); its head is checked out at "
            ),
            "{station}: {prompt}"
        );
        assert!(
            prompt.contains("web@pr-239, to read\n  - Changes `form.tsx`\n"),
            "{station}: {prompt}"
        );
        assert!(
            prompt.contains("- Branch `wip/OPS-685-try`, with no open pull request; its head is"),
            "{station}: {prompt}"
        );
        assert_eq!(
            std::fs::read_to_string(prompts.join(format!("{station}.read"))).unwrap(),
            "the form from the party\na try\n",
            "{station} reads the heads"
        );
        assert!(!prompt.contains("OPS-6850"), "{station}: {prompt}");
        assert!(
            prompt.contains("- #241 feat: invoices (`feat/invoices`)"),
            "{station}: {prompt}"
        );
        assert!(!prompt.contains("Not searched"), "{station}: {prompt}");
    }
    let item = b.item(&key).await;
    assert_eq!(
        item["links"],
        json!([{ "kind": "pull_request", "url": "https://github.com/example/web/pull/239", "title": null }])
    );
}

/// A follow-up's chat reads the released item it follows up under "Follows up".
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_follow_ups_triage_reads_what_its_origin_shipped_as(pool: PgPool) {
    let b = board(pool.clone()).await;
    let origin = b.file("Totals outside the box").await;
    for sql in [
        "UPDATE jobs SET status = 'cancelled'",
        "UPDATE items SET state = 'close', outcome = 'done', released_version = 'v1.5.0'",
        "INSERT INTO item_links (item_id, kind, url, title) SELECT id, 'release', \
         'https://github.com/example/app/releases/tag/v1.5.0', 'v1.5.0' FROM items",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    let item = b
        .ok(
            reqwest::Method::POST,
            &format!("/items/{origin}/follow-ups"),
            &b.reporter,
            Some(
                json!({ "title": "Problem after release: Totals outside the box",
                         "body": "The closing total is cut off again." }),
            ),
        )
        .await;
    let key = item["key"].as_str().unwrap().to_owned();
    let prompt_copy = b.dir.join("follow-up-prompt.txt");
    let triage = b.script(
        "triage.sh",
        &format!(
            "cat > {}\ncat <<'JSON'\n{TRIAGE_ANSWER}\nJSON",
            prompt_copy.display()
        ),
    );
    run_once(&b.runner(&["sh", &triage], false), None)
        .await
        .unwrap();
    let prompt = std::fs::read_to_string(&prompt_copy).unwrap();
    assert!(
        prompt.contains(&format!(
            "## Follows up\n\nThis item follows up {origin}: Totals outside the box (released \
             in v1.5.0). Someone found a problem with {origin} after it shipped"
        )),
        "{prompt}"
    );
    assert!(prompt.contains("Judge first whether this is a regression"));
    assert!(
        prompt.contains(
            "What it shipped as:\n\n- Release: \
             https://github.com/example/app/releases/tag/v1.5.0 (v1.5.0)\n"
        ),
        "{prompt}"
    );
    assert!(prompt.contains(&format!("Follow-up of {origin}: Totals outside the box")));
    assert!(prompt.contains(&format!("working on item {key}")));
}

// ---------------------------------------------------------------------------------------
// The board chat

/// The org's chat file (SB's example), and a chat of the reporter's with one message in it.
async fn chat_with(b: &Board, message: &str) -> String {
    let file: Value =
        serde_json::from_str(include_str!("../../../docs/examples/chat-example.json")).unwrap();
    b.ok(reqwest::Method::PUT, "/orgs/SB/chat", &b.staff, Some(file))
        .await;
    let chat = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/chats",
            &b.reporter,
            Some(json!({})),
        )
        .await;
    let id = chat["id"].as_str().unwrap().to_owned();
    write_in(b, &id, message).await;
    id
}

async fn write_in(b: &Board, chat: &str, message: &str) {
    b.ok(
        reqwest::Method::POST,
        &format!("/chats/{chat}/messages"),
        &b.reporter,
        Some(json!({ "body": message })),
    )
    .await;
}

async fn chat_page(b: &Board, chat: &str) -> Value {
    b.ok(
        reqwest::Method::GET,
        &format!("/chats/{chat}/messages"),
        &b.reporter,
        None,
    )
    .await
}

fn last_line(page: &Value) -> Value {
    page["messages"].as_array().unwrap().last().unwrap().clone()
}

/// A stand-in for Claude Code: it keeps its arguments, prompt, directory and environment per
/// run, and answers with Claude Code's JSON result in the session it was given, naming the chat
/// on its last line as the first turn's prompt asks.
fn claude_chat_script(b: &Board) -> String {
    let d = b.dir.display();
    b.script(
        "chat-claude.sh",
        &format!(
            r#"n=$(( $(cat "{d}/runs" 2>/dev/null || echo 0) + 1 )); echo $n > "{d}/runs"
echo "$*" >> "{d}/chat-args.txt"
cat > "{d}/chat-prompt-$n.txt"
env > "{d}/chat-env-$n.txt"
pwd > "{d}/chat-dir-$n.txt"; ls -A | wc -l >> "{d}/chat-dir-$n.txt"
sid=""; prev=""
for a in "$@"; do
  case "$prev" in
    --session-id|--resume) sid="$a" ;;
    --mcp-config) cp "$a" "{d}/chat-mcp-$n.json"; stat -c %a "$a" > "{d}/chat-mcp-mode-$n.txt" ;;
  esac
  prev="$a"
done
printf '{{"type":"result","subtype":"success","is_error":false,"result":"Nothing is filed about refunds (token %s).\\n<chat-title>Refund bugs</chat-title>","total_cost_usd":0.0123,"session_id":"%s","modelUsage":{{"claude-sonnet-5-5":{{}}}}}}' "$THRUM_TOKEN" "$sid""#
        ),
    )
}

fn flag(line: &str, name: &str) -> String {
    let words: Vec<&str> = line.split_whitespace().collect();
    let at = words
        .iter()
        .position(|w| *w == name)
        .unwrap_or_else(|| panic!("{name} in {line}"));
    words[at + 1].to_owned()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_chat_turn_runs_on_its_own_token_and_the_next_one_resumes_it(pool: PgPool) {
    let b = board(pool).await;
    let chat = chat_with(&b, "Is anything filed about refunds?").await;
    let script = claude_chat_script(&b);
    let mut cfg = b.runner(&["sh", &script], false);
    cfg.agent.format = Format::Claude;

    // Not configured for chat: the turn is never leased.
    assert_eq!(run_once(&cfg, None).await.unwrap(), Outcome::Idle);
    assert_eq!(chat_page(&b, &chat).await["assistant"]["state"], "queued");
    assert!(!b.dir.join("runs").exists(), "the agent never ran");

    cfg.chat = true;
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(outcome, Outcome::Chat { error: false, .. }),
        "{outcome:?}"
    );
    let env = std::fs::read_to_string(b.dir.join("chat-env-1.txt")).unwrap();
    let token = env
        .lines()
        .find_map(|l| l.strip_prefix("THRUM_TOKEN="))
        .expect("the chat token")
        .to_owned();
    assert!(!token.is_empty() && token != b.runner_token);
    assert!(env.contains(&format!("THRUM_URL={}\n", b.url)), "{env}");
    assert!(!env.contains(&b.runner_token), "never the runner's token");
    for line in env.lines() {
        let name = line.split('=').next().unwrap();
        assert!(
            !name.starts_with("CARGO") && !name.starts_with("DATABASE") && !name.contains("GITHUB"),
            "the runner's own environment stays out: {line}"
        );
    }
    let dir = std::fs::read_to_string(b.dir.join("chat-dir-1.txt")).unwrap();
    assert!(dir.ends_with("\n0\n"), "an empty directory: {dir}");
    let args = std::fs::read_to_string(b.dir.join("chat-args.txt")).unwrap();
    let first = args.lines().next().unwrap();
    assert_eq!(flag(first, "--model"), "claude-sonnet-5-5");
    assert_eq!(flag(first, "--effort"), "medium");
    // The example's turn has no ceiling of its own: the chat's $2 is all it has left.
    assert_eq!(flag(first, "--max-budget-usd"), "2");
    assert_eq!(flag(first, "--max-turns"), "12");
    // The board's search and read as MCP tools, only the board's server, then
    // thrumctl; Bash is the one built-in.
    assert_eq!(flag(first, "--tools"), "Bash");
    let allowed: Vec<&str> = first
        .split(" --allowedTools ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .collect();
    assert_eq!(
        allowed,
        [
            "mcp__thrum__search_items",
            "mcp__thrum__read_item",
            "Bash(thrumctl:*)"
        ]
    );
    assert!(
        first.starts_with("--strict-mcp-config --mcp-config "),
        "{first}"
    );
    let config_path = flag(first, "--mcp-config");
    assert!(
        config_path.ends_with(&format!("chat-{chat}.mcp.json")),
        "beside the chat's directory: {config_path}"
    );
    assert!(
        !std::path::Path::new(&config_path).exists(),
        "removed when the run ended"
    );
    let config: Value =
        serde_json::from_str(&std::fs::read_to_string(b.dir.join("chat-mcp-1.json")).unwrap())
            .unwrap();
    let server = &config["mcpServers"]["thrum"];
    assert_eq!(server["args"], json!(["mcp"]));
    assert_eq!(
        server["env"],
        json!({ "THRUM_SERVER": b.url, "THRUM_CHAT_ORG": "SB", "THRUM_CHAT_TOKEN": token })
    );
    assert_eq!(
        std::fs::read_to_string(b.dir.join("chat-mcp-mode-1.txt"))
            .unwrap()
            .trim(),
        "600",
        "it holds the chat token"
    );
    assert!(
        !first.contains("dangerously") && !first.contains("permission-mode"),
        "{first}"
    );
    let prompt = std::fs::read_to_string(b.dir.join("chat-prompt-1.txt")).unwrap();
    assert!(prompt.contains("Ana, a reporter of Acme"), "{prompt}");
    assert!(prompt.contains("thrumctl chat propose "));
    assert!(prompt.contains("**Find items with the board's tools first.**"));
    assert!(prompt.contains("- `search_items` —"));
    assert!(prompt.contains("Is anything filed about refunds?"));
    assert!(
        prompt.contains("# Naming the chat"),
        "the first turn names the chat"
    );
    assert!(!prompt.contains(&token), "never the token in the prompt");

    let page = chat_page(&b, &chat).await;
    let reply = last_line(&page);
    assert_eq!(reply["author"], "assistant");
    assert_eq!(
        reply["body"], "Nothing is filed about refunds (token [secret THRUM_TOKEN]).",
        "the title's line taken out"
    );
    // Model and cost are staff's: the reporter reads neither, and the day's spend counts it.
    assert_eq!(reply["model"], Value::Null);
    assert_eq!(reply["cost_usd_micros"], Value::Null);
    let (_, chats) = b
        .call(reqwest::Method::GET, "/orgs/SB/chats", &b.reporter, None)
        .await;
    assert_eq!(chats["today"]["spent_usd_micros"], 12_300);
    assert_eq!(chats["chats"][0]["title"], "Refund bugs");
    assert_eq!(page["assistant"]["state"], "idle");
    // The turn's token died with its reply.
    let (status, _) = b
        .call(reqwest::Method::GET, "/orgs/SB/items", &token, None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // The next turn of the chat resumes the session this runner kept, without the history.
    write_in(&b, &chat, "And invoices?").await;
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(matches!(outcome, Outcome::Chat { error: false, .. }));
    let args = std::fs::read_to_string(b.dir.join("chat-args.txt")).unwrap();
    let runs: Vec<&str> = args.lines().collect();
    assert_eq!(runs.len(), 2, "{args}");
    assert_eq!(flag(runs[1], "--resume"), flag(runs[0], "--session-id"));
    let again = std::fs::read_to_string(b.dir.join("chat-prompt-2.txt")).unwrap();
    assert!(again.contains("And invoices?"));
    assert!(!again.contains("# The chat so far"), "{again}");
    assert!(!again.contains("chat-title"), "named once");
    let reply = last_line(&chat_page(&b, &chat).await);
    assert_eq!(
        reply["body"],
        "Nothing is filed about refunds (token [secret THRUM_TOKEN])."
    );
    let second = std::fs::read_to_string(b.dir.join("chat-env-2.txt")).unwrap();
    assert!(
        !second.contains(&format!("THRUM_TOKEN={token}\n")),
        "a new token per turn"
    );
    assert_eq!(
        chat_page(&b, &chat).await["messages"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_failing_chat_turn_still_ends_in_one_reply_that_says_why(pool: PgPool) {
    let b = board(pool).await;
    let chat = chat_with(&b, "Hello?").await;
    let crash = b.script("crash.sh", "cat > /dev/null\necho boom >&2\nexit 4");
    let mut cfg = b.runner(&["sh", &crash], false);
    cfg.chat = true;
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(outcome, Outcome::Chat { error: true, .. }),
        "{outcome:?}"
    );
    let page = chat_page(&b, &chat).await;
    let reply = last_line(&page);
    let body = reply["body"].as_str().unwrap();
    assert!(
        body.starts_with("The assistant could not answer: the agent exited with exit status: 4"),
        "{body}"
    );
    assert!(body.ends_with("boom"), "{body}");
    assert_eq!(page["assistant"]["state"], "failed");
    assert_eq!(
        page["messages"].as_array().unwrap().len(),
        2,
        "exactly one reply"
    );

    // Claude Code stopped at the turn's budget, exiting non-zero: the cost still counts.
    write_in(&b, &chat, "Again?").await;
    let budget = b.script(
        "budget.sh",
        r#"cat > /dev/null
printf '%s' '{"type":"result","subtype":"error_max_budget_usd","is_error":true,"total_cost_usd":0.06,"session_id":"s-1"}'
exit 1"#,
    );
    let mut cfg = b.runner(&["sh", &budget], false);
    cfg.agent.format = Format::Claude;
    cfg.chat = true;
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(matches!(outcome, Outcome::Chat { error: true, .. }));
    let reply = last_line(&chat_page(&b, &chat).await);
    assert_eq!(
        reply["body"],
        "The assistant could not answer: the assistant used up its budget for this turn"
    );
    let (_, chats) = b
        .call(reqwest::Method::GET, "/orgs/SB/chats", &b.reporter, None)
        .await;
    assert_eq!(chats["today"]["spent_usd_micros"], 60_000);
    assert_eq!(
        chats["chats"][0]["title"],
        Value::Null,
        "a failed turn names nothing"
    );

    // One that runs past the runner's limit is stopped.
    write_in(&b, &chat, "Still there?").await;
    let slow = b.script("slow.sh", "cat > /dev/null\nsleep 5");
    let mut cfg = b.runner(&["sh", &slow], false);
    cfg.chat = true;
    cfg.chat_seconds = 1;
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(matches!(outcome, Outcome::Chat { error: true, .. }));
    let reply = last_line(&chat_page(&b, &chat).await);
    assert_eq!(
        reply["body"],
        "The assistant could not answer: the agent ran past its budget of 1 s and was stopped"
    );
    assert_eq!(
        chat_page(&b, &chat).await["messages"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_binary_takes_chat_turns_only_when_configured(pool: PgPool) {
    let b = board(pool).await;
    let chat = chat_with(&b, "Anything new?").await;
    let dump = b.dir.join("binary-env.txt");
    let agent = b.script(
        "plain-chat.sh",
        &format!(
            "cat > /dev/null\nenv > {}\necho 'Nothing new since Monday.'",
            dump.display()
        ),
    );
    let run = |chat: Option<&'static str>| {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_thrum-runner"));
        cmd.args(["--once", "--wait-seconds", "0", "--work-dir"])
            .arg(b.dir.join("binary-work"))
            .args(["--", "sh", &agent]);
        for name in [
            "THRUM_RUNNER_CHAT",
            "CAIRN_RUNNER_CHAT",
            "CAIRN_SERVER",
            "CAIRN_RUNNER_TOKEN",
        ] {
            cmd.env_remove(name);
        }
        cmd.env("THRUM_SERVER", &b.url)
            .env("THRUM_RUNNER_TOKEN", &b.runner_token)
            .env("THRUM_GITHUB_TOKEN", "ghp-the-runners-own-1234");
        if let Some(on) = chat {
            cmd.env("THRUM_RUNNER_CHAT", on);
        }
        cmd.output()
    };
    let off = run(None).await.unwrap();
    assert_eq!(
        off.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&off.stderr)
    );
    let off = run(Some("false")).await.unwrap();
    assert_eq!(off.status.code(), Some(3));
    assert_eq!(chat_page(&b, &chat).await["assistant"]["state"], "queued");

    let on = run(Some("true")).await.unwrap();
    let stdout = String::from_utf8_lossy(&on.stdout);
    assert!(
        on.status.success(),
        "{}",
        String::from_utf8_lossy(&on.stderr)
    );
    // The last line; the log goes to standard output too.
    let said = stdout.lines().last().unwrap_or_default();
    assert!(
        said.starts_with("chat turn ") && said.ends_with(" answered"),
        "{stdout}"
    );
    let env = std::fs::read_to_string(&dump).unwrap();
    assert!(env.contains("THRUM_TOKEN="));
    assert!(!env.contains(&b.runner_token), "{env}");
    assert!(!env.contains("ghp-the-runners-own-1234"), "{env}");
    assert!(!env.contains("THRUM_SERVER="), "{env}");
    let reply = last_line(&chat_page(&b, &chat).await);
    assert_eq!(reply["body"], "Nothing new since Monday.");
    assert_eq!(reply["model"], Value::Null, "staff's only");
    assert_eq!(reply["cost_usd_micros"], Value::Null, "staff's only");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_mcp_server_answers_a_stations_search_through_the_board(pool: PgPool) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let b = board(pool).await;
    let earlier = b.file("Statement totals overflow").await;
    // The second report's triage, leased as a runner would: its token is the MCP server's.
    let (_, _) = b
        .call(
            reqwest::Method::POST,
            "/runner/lease",
            &b.runner_token,
            Some(json!({})),
        )
        .await;
    b.file("Totals outside the box").await;
    let leased = b
        .ok(
            reqwest::Method::POST,
            "/runner/lease",
            &b.runner_token,
            Some(json!({})),
        )
        .await;
    let job = leased["job"]["id"].as_str().unwrap().to_owned();
    let token = leased["job_token"].as_str().unwrap().to_owned();

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_thrum-runner"))
        .arg("mcp")
        .env("THRUM_SERVER", &b.url)
        .env("THRUM_JOB_ID", &job)
        .env("THRUM_JOB_TOKEN", &token)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    for message in [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "search_items", "arguments": { "query": "statement totals" } } }),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "read_item", "arguments": { "key": earlier } } }),
    ] {
        stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }
    stdin.shutdown().await.unwrap();
    drop(stdin);
    let mut replies = Vec::new();
    while let Some(line) = lines.next_line().await.unwrap() {
        replies.push(serde_json::from_str::<Value>(&line).unwrap());
    }
    assert!(child.wait().await.unwrap().success());
    // Three answers: the notification gets none.
    assert_eq!(replies.len(), 3, "{replies:?}");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "thrum");
    let found = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(found.contains(&earlier), "{found}");
    let read = replies[2]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(read.contains("Statement totals overflow"), "{read}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_mcp_server_answers_a_chats_search_as_its_owner(pool: PgPool) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let b = board(pool).await;
    let own = b.file("Statement totals overflow").await;
    let internal = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/items",
            &b.staff,
            Some(json!({ "title": "Statement totals in exports", "body": "Internal.", "kind": "task" })),
        )
        .await["key"]
        .as_str()
        .unwrap()
        .to_owned();
    chat_with(&b, "Is anything filed about statement totals?").await;
    // The reporter's turn, leased as a runner that takes chat turns would: its token is the
    // MCP server's.
    let leased = b
        .ok(
            reqwest::Method::POST,
            "/runner/lease",
            &b.runner_token,
            Some(json!({ "chat": true })),
        )
        .await;
    let token = leased["chat_token"]
        .as_str()
        .expect("the turn goes before the triages")
        .to_owned();

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_thrum-runner"))
        .arg("mcp")
        .env("THRUM_SERVER", &b.url)
        .env("THRUM_CHAT_ORG", "SB")
        .env("THRUM_CHAT_TOKEN", &token)
        .env_remove("THRUM_JOB_ID")
        .env_remove("THRUM_JOB_TOKEN")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    for message in [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "search_items", "arguments": { "query": "statement totals" } } }),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "read_item", "arguments": { "key": own } } }),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": { "name": "read_item", "arguments": { "key": internal } } }),
        json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": { "name": "list_decisions", "arguments": {} } }),
    ] {
        stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }
    stdin.shutdown().await.unwrap();
    drop(stdin);
    let mut replies = Vec::new();
    while let Some(line) = lines.next_line().await.unwrap() {
        replies.push(serde_json::from_str::<Value>(&line).unwrap());
    }
    assert!(child.wait().await.unwrap().success());
    assert_eq!(replies.len(), 5, "{replies:?}");
    let names: Vec<&str> = replies[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["search_items", "read_item"]);
    // The person's search: their own item as the list shows it, never the internal one.
    let found: Value =
        serde_json::from_str(replies[1]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let keys: Vec<&str> = found
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["item"]["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, [own.as_str()], "{found}");
    assert_eq!(found[0]["item"]["kind"], "bug", "an ItemSummary");
    assert!(
        found[0]["similarity"].is_null(),
        "by words: the board does not embed here"
    );
    let read = replies[2]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(read.contains("Statement totals overflow"), "{read}");
    assert_eq!(replies[3]["result"]["isError"], true);
    let hidden = replies[3]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(hidden.contains("404"), "{hidden}");
    assert_eq!(replies[4]["result"]["isError"], true);
    assert_eq!(
        replies[4]["result"]["content"][0]["text"],
        "no tool list_decisions"
    );
}

/// A related-items tuning's judge is a board task: a runner that takes
/// tasks judges the items a few at a time with its agent and sends the verdicts as it goes.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_runner_that_takes_tasks_judges_a_tuning(pool: PgPool) {
    let db = pool.clone();
    let b = board_with(pool, |c| {
        c.vars.insert(
            thrum_server::triage::embeddings::URL_NAME.to_owned(),
            "http://127.0.0.1:9/v1/embeddings".to_owned(),
        );
        c.vars.insert(
            thrum_server::triage::embeddings::MODEL_NAME.to_owned(),
            "test".to_owned(),
        );
    })
    .await;
    let mut keys = Vec::new();
    for (n, title) in [
        "Alpha one",
        "Alpha two",
        "Alpha three",
        "Bravo one",
        "Bravo two",
        "Bravo three",
    ]
    .into_iter()
    .enumerate()
    {
        let key = b.file(title).await;
        let mut v = [0.0_f64; 8];
        v[n / 3] = 1.0;
        v[2 + n] = 0.3;
        let vector = format!(
            "[{}]",
            v.iter().map(f64::to_string).collect::<Vec<_>>().join(",")
        );
        sqlx::query(&format!(
            "INSERT INTO item_embeddings (item_id, org_id, model, content_md5, embedding) \
             SELECT id, org_id, 'test', 'x', '{vector}' FROM items WHERE key = '{key}'"
        ))
        .execute(&db)
        .await
        .unwrap();
        keys.push(key);
    }
    sqlx::query("UPDATE jobs SET status = 'cancelled' WHERE status = 'queued'")
        .execute(&db)
        .await
        .unwrap();
    let (status, _) = b
        .call(
            reqwest::Method::POST,
            "/orgs/SB/related/tune",
            &b.staff,
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let mut queued = 0_i64;
    // The test pools of the binary share their connections: a busy moment is tried again.
    for _ in 0..400 {
        if let Ok(n) =
            sqlx::query_scalar("SELECT count(*) FROM board_tasks WHERE status = 'queued'")
                .fetch_one(&db)
                .await
        {
            queued = n;
        }
        if queued == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(queued, 1);

    // The stand-in judge keeps each prompt and answers every item: same word, related. Its
    // first answer is prose, not the asked JSON: the part is asked again.
    let d = b.dir.display();
    let verdicts = json!({ "verdicts": keys.iter().enumerate().map(|(n, k)| json!({
        "item": k,
        "related": keys.iter().enumerate()
            .filter(|(m, _)| *m != n && m / 3 == n / 3).map(|(_, x)| x).collect::<Vec<_>>(),
    })).collect::<Vec<_>>() });
    let script = b.script(
        "judge.sh",
        &format!(
            r#"n=$(( $(cat "{d}/judge-runs" 2>/dev/null || echo 0) + 1 )); echo $n > "{d}/judge-runs"
cat > "{d}/judge-prompt-$n.txt"
if [ $n = 1 ]; then echo 'Alpha one and Alpha two look related.'; exit 0; fi
echo 'Here you go:'
echo '{verdicts}'"#
        ),
    );
    let mut cfg = b.runner(&["sh", &script], false);
    // Not configured for tasks: the judge is never leased.
    assert_eq!(run_once(&cfg, None).await.unwrap(), Outcome::Idle);
    cfg.tasks = true;
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(outcome, Outcome::Task { error: false, .. }),
        "{outcome:?}"
    );
    // Six items, five at a time: two parts, the first asked twice; every item judged once.
    let runs = std::fs::read_to_string(b.dir.join("judge-runs")).unwrap();
    assert_eq!(runs.trim(), "3");
    let first = std::fs::read_to_string(b.dir.join("judge-prompt-1.txt")).unwrap();
    assert!(first.contains("Below are 5 items"), "{first}");
    assert!(
        first.contains("Sharing a module"),
        "the board's instructions: {first}"
    );
    let again = std::fs::read_to_string(b.dir.join("judge-prompt-2.txt")).unwrap();
    assert!(again.contains("Below are 5 items"), "{again}");
    assert!(
        again.trim_end().ends_with("nothing before or after it."),
        "{again}"
    );
    let last = std::fs::read_to_string(b.dir.join("judge-prompt-3.txt")).unwrap();
    assert!(last.contains("Below are 1 items"), "{last}");
    let (status, judged): (String, i32) = sqlx::query_as(
        "SELECT bt.status, t.judged FROM board_tasks bt \
         JOIN related_tunings t ON t.task_id = bt.id",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((status.as_str(), judged), ("done", 6));
    let related: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM related_marks WHERE source = 'judge' AND verdict = 'related'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(related > 0);
}

/// A routine runs on a runner that says it runs routines: its MCP servers get the
/// secrets the lease delivered, in a file removed when the run ends, and its report reaches the
/// board without them.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_runner_that_runs_routines_reports_findings(pool: PgPool) {
    let b = board_with(pool, |c| {
        c.secrets_key = Some(
            thrum_server::vault::SecretsKey::parse(
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            )
            .unwrap(),
        );
    })
    .await;
    b.ok(
        reqwest::Method::PUT,
        "/orgs/SB/secrets/GRAFANA_TOKEN",
        &b.staff,
        Some(json!({ "value": "glsa_routine_secret", "connections": true })),
    )
    .await;
    b.ok(
        reqwest::Method::PUT,
        "/orgs/SB/connections/grafana",
        &b.staff,
        Some(
            json!({ "title": "Grafana", "description": "Production logs.",
                     "server": { "type": "http", "url": "https://grafana.example/mcp",
                                 "headers": { "Authorization": "Bearer ${GRAFANA_TOKEN}" } } }),
        ),
    )
    .await;
    let routine = json!({
        "title": "Production errors",
        "project": "main",
        "instructions": "Read the last day of error logs.",
        "schedule": "0 7 * * *",
        "max_usd_micros": 1_000_000,
        "connections": [{ "connection": "grafana" }]
    });
    b.ok(
        reqwest::Method::PUT,
        "/orgs/SB/routines/prod-errors",
        &b.staff,
        Some(routine),
    )
    .await;
    let (status, run) = b
        .call(
            reqwest::Method::POST,
            "/orgs/SB/routines/prod-errors/run",
            &b.staff,
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let d = b.dir.display();
    let script = b.script(
        "routine.sh",
        &format!(
            r#"cat > "{d}/routine-prompt.txt"
cat ../routine-*.mcp.json > "{d}/routine-mcp.json"
echo 'Checked.'
echo '{{"summary": "One problem.", "report": "Saw glsa_routine_secret in a log.", "findings": [{{"title": "Export times out", "body": "41 timeouts.", "severity": "high"}}]}}'"#
        ),
    );
    let mut cfg = b.runner(&["sh", &script], false);
    cfg.tasks = true;
    // Taking tasks is not enough: a routine runs only where its owner said so.
    assert_eq!(run_once(&cfg, None).await.unwrap(), Outcome::Idle);
    cfg.routines = true;
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(outcome, Outcome::Task { error: false, .. }),
        "{outcome:?}"
    );
    let prompt = std::fs::read_to_string(b.dir.join("routine-prompt.txt")).unwrap();
    assert!(
        prompt.contains("Read the last day of error logs."),
        "{prompt}"
    );
    assert!(
        prompt.contains("- `grafana` (Grafana): Production logs."),
        "{prompt}"
    );
    let mcp: Value =
        serde_json::from_str(&std::fs::read_to_string(b.dir.join("routine-mcp.json")).unwrap())
            .unwrap();
    assert_eq!(
        mcp["mcpServers"]["grafana"]["headers"]["Authorization"],
        "Bearer glsa_routine_secret"
    );
    let left: Vec<_> = std::fs::read_dir(b.dir.join("work"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("routine-"))
        .collect();
    assert!(left.is_empty(), "the run's files are gone: {left:?}");
    let view = b
        .ok(
            reqwest::Method::GET,
            &format!("/routine-runs/{}", run["id"].as_str().unwrap()),
            &b.staff,
            None,
        )
        .await;
    assert_eq!(view["status"], "done");
    assert_eq!(view["report"], "Saw [secret GRAFANA_TOKEN] in a log.");
    assert_eq!(view["findings"][0]["title"], "Export times out");
    assert_eq!(view["findings"][0]["status"], "proposed");
}

/// A connection that is a command is checked on a runner that may start commands: it
/// starts the command, asks it for its tools over stdio, and the board keeps them.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_runner_that_may_start_commands_checks_a_connection(pool: PgPool) {
    let b = board_with(pool, |c| {
        c.secrets_key = Some(
            thrum_server::vault::SecretsKey::parse(
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            )
            .unwrap(),
        );
    })
    .await;
    b.ok(
        reqwest::Method::PUT,
        "/orgs/SB/secrets/DB_PASSWORD",
        &b.staff,
        Some(json!({ "value": "pw-routine-1234", "connections": true })),
    )
    .await;
    // A stand-in MCP server: it answers only when its password came in its environment.
    let server = b.script(
        "db-mcp.sh",
        r#"[ "$DB_PASSWORD" = "pw-routine-1234" ] || exit 7
read -r init
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"db"}}}'
read -r ready
read -r list
echo '{"jsonrpc":"2.0","method":"notifications/message","params":{"level":"info"}}'
echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"query","description":"Run SQL."}]}}'
read -r rest"#,
    );
    b.ok(
        reqwest::Method::PUT,
        "/orgs/SB/connections/local-db",
        &b.staff,
        Some(
            json!({ "title": "Local DB", "server": { "type": "stdio", "command": "sh",
                     "args": [server], "env": { "DB_PASSWORD": "${DB_PASSWORD}" } } }),
        ),
    )
    .await;
    let checking = b
        .ok(
            reqwest::Method::POST,
            "/orgs/SB/connections/local-db/check",
            &b.staff,
            Some(json!({})),
        )
        .await;
    assert_eq!(checking["health"], "checking");
    let mut cfg = b.runner(&["true"], false);
    cfg.tasks = true;
    assert_eq!(run_once(&cfg, None).await.unwrap(), Outcome::Idle);
    cfg.mcp_commands = true;
    let outcome = run_once(&cfg, None).await.unwrap();
    assert!(
        matches!(outcome, Outcome::Task { error: false, .. }),
        "{outcome:?}"
    );
    let view = b
        .ok(
            reqwest::Method::GET,
            "/orgs/SB/connections/local-db",
            &b.staff,
            None,
        )
        .await;
    assert_eq!(view["health"], "ok", "{view}");
    assert_eq!(
        view["tools"],
        json!([{ "name": "query", "description": "Run SQL." }])
    );
}
