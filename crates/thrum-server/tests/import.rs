//! Importing Jira issues once, into the states their statuses mean.

mod common;

use common::{kinds, org, spawn};
use serde_json::json;
use sqlx::PgPool;
use thrum_lifecycle::State;
use thrum_server::integrations::import::{Outcome, parse_issues, run};
use uuid::Uuid;

const ISSUES: &str = r#"{"issues": [
  {"key": "OPS-701", "fields": {"summary": "Bank report misses the opening row",
     "issuetype": {"name": "Bug"}, "labels": ["reports"],
     "status": {"name": "Triage", "statusCategory": {"key": "indeterminate"}},
     "description": {"type": "doc", "version": 1, "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": "The opening balance row is gone."}]}]}}},
  {"key": "OPS-702", "fields": {"summary": "Rename the export file",
     "issuetype": {"name": "Task"},
     "status": {"name": "To Do", "statusCategory": {"key": "new"}}, "description": null}},
  {"key": "OPS-703", "fields": {"summary": "Statement colours",
     "issuetype": {"name": "Story"},
     "status": {"name": "DEV Done", "statusCategory": {"key": "indeterminate"}}}},
  {"key": "OPS-600", "fields": {"summary": "Old fixed thing",
     "issuetype": {"name": "Bug"},
     "status": {"name": "Fixed", "statusCategory": {"key": "done"}}}}
]}"#;

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn jira_issues_are_imported_once(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let issues = parse_issues(ISSUES).unwrap();
    let mut conn = app.state.db.acquire().await.unwrap();
    let org_row = thrum_server::db::org_by_key(&mut conn, "SB")
        .await
        .unwrap()
        .unwrap();
    let space: Uuid = p.acme.parse().unwrap();
    let project = thrum_server::db::project_for_filing(&mut conn, org_row.id, None)
        .await
        .unwrap();

    // A dry run writes nothing.
    let dry = run(
        &mut conn,
        &org_row,
        &project,
        Some(space),
        "https://x.atlassian.net",
        &issues,
        false,
        true,
    )
    .await
    .unwrap();
    assert_eq!(
        dry.iter()
            .filter(|o| matches!(o, Outcome::Imported { .. }))
            .count(),
        3
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM items")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(count, 0);

    let outcomes = run(
        &mut conn,
        &org_row,
        &project,
        Some(space),
        "https://x.atlassian.net/",
        &issues,
        false,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        outcomes,
        [
            Outcome::Imported {
                jira: "OPS-701".into(),
                key: "SB-1".into(),
                state: State::Plan,
                pull_requests: vec![]
            },
            Outcome::Imported {
                jira: "OPS-702".into(),
                key: "SB-2".into(),
                state: State::Plan,
                pull_requests: vec![]
            },
            Outcome::Imported {
                jira: "OPS-703".into(),
                key: "SB-3".into(),
                state: State::Test,
                pull_requests: vec![]
            },
            Outcome::Skipped {
                jira: "OPS-600".into(),
                status: "Fixed".into()
            },
        ]
    );

    let item = app.item("SB-1", &p.reporter).await;
    assert_eq!(item["state"], "plan");
    assert_eq!(item["kind"], "bug");
    assert_eq!(item["body"], "The opening balance row is gone.");
    // Labels and priority are staff's marks: the reporter reads neither.
    assert_eq!(item["labels"], json!([]));
    let staff_view = app.item("SB-1", &p.staff).await;
    assert_eq!(staff_view["labels"], json!(["jira", "reports"]));
    assert_eq!(staff_view["priority"], "normal");
    assert_eq!(item["context"]["jira_key"], "OPS-701");
    assert_eq!(
        item["links"][0]["url"],
        "https://x.atlassian.net/browse/OPS-701"
    );
    // History, not new work: no station was queued.
    assert_eq!(kinds(&item), ["imported"]);
    assert_eq!(app.item("SB-3", &p.staff).await["kind"], "feature");
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(jobs, 0);

    // Again: nothing new; and the finished one comes in when asked.
    let again = run(
        &mut conn,
        &org_row,
        &project,
        Some(space),
        "https://x.atlassian.net",
        &issues,
        true,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        again,
        [
            Outcome::AlreadyThere {
                jira: "OPS-701".into(),
                key: "SB-1".into(),
                pull_requests: vec![]
            },
            Outcome::AlreadyThere {
                jira: "OPS-702".into(),
                key: "SB-2".into(),
                pull_requests: vec![]
            },
            Outcome::AlreadyThere {
                jira: "OPS-703".into(),
                key: "SB-3".into(),
                pull_requests: vec![]
            },
            Outcome::Imported {
                jira: "OPS-600".into(),
                key: "SB-4".into(),
                state: State::Close,
                pull_requests: vec![]
            },
        ]
    );

    assert_eq!(app.item("SB-4", &p.staff).await["outcome"], "done");

    // Imported items move on like any other: staff run the plan of the one still in Jira's
    // triage.
    let (status, item) = app
        .post("/items/SB-1/rerun", &p.staff, json!({ "station": "plan" }))
        .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{item}");
    assert_eq!(item["jobs"][0]["station"], "plan");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn open_pull_requests_carrying_the_jira_key_are_linked(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, body) = app
        .post(
            "/orgs/SB/projects/main/repositories",
            &p.staff,
            json!({ "name": "web", "url": "https://github.com/example/web",
                     "github_full_name": "example/web" }),
        )
        .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    let pull = |number: i32, title: &str, state: &str| {
        format!(
            "INSERT INTO forge_pull_requests (org_id, repository, number, url, title, state, draft, created_at, updated_at) \
             SELECT id, 'example/web', {number}, 'https://github.com/example/web/pull/{number}', '{title}', '{state}', false, now(), now() \
             FROM orgs WHERE key = 'SB'"
        )
    };
    for (number, title, state) in [
        (239, "fix(reports): the opening row (OPS-701)", "open"),
        (240, "OPS-701 first try", "closed"),
        (241, "fix: OPS-7010 something else", "open"),
        (242, "chore: tidy", "open"),
    ] {
        app.sql(&pull(number, title, state)).await;
    }
    // Another project's repository is not the item's.
    app.sql(
        "INSERT INTO forge_pull_requests (org_id, repository, number, url, title, state, draft, created_at, updated_at) \
         SELECT id, 'example/other', 9, 'https://github.com/example/other/pull/9', 'OPS-701 elsewhere', 'open', false, now(), now() \
         FROM orgs WHERE key = 'SB'",
    )
    .await;

    let issues = parse_issues(ISSUES).unwrap();
    let mut conn = app.state.db.acquire().await.unwrap();
    let org_row = thrum_server::db::org_by_key(&mut conn, "SB")
        .await
        .unwrap()
        .unwrap();
    let project = thrum_server::db::project_for_filing(&mut conn, org_row.id, None)
        .await
        .unwrap();
    let import = |dry_run: bool| {
        let (org_row, project, issues) = (org_row.clone(), project.clone(), issues.clone());
        let db = app.state.db.clone();
        async move {
            let mut conn = db.acquire().await.unwrap();
            run(
                &mut conn,
                &org_row,
                &project,
                None,
                "https://x.atlassian.net",
                &issues[..2],
                false,
                dry_run,
            )
            .await
            .unwrap()
        }
    };
    drop(conn);
    let pr = |n: u32| format!("https://github.com/example/web/pull/{n}");

    let dry = import(true).await;
    assert_eq!(
        dry[0],
        Outcome::Imported {
            jira: "OPS-701".into(),
            key: String::new(),
            state: State::Plan,
            pull_requests: vec![pr(239)]
        }
    );
    let outcomes = import(false).await;
    assert_eq!(
        outcomes,
        [
            Outcome::Imported {
                jira: "OPS-701".into(),
                key: "SB-1".into(),
                state: State::Plan,
                pull_requests: vec![pr(239)]
            },
            Outcome::Imported {
                jira: "OPS-702".into(),
                key: "SB-2".into(),
                state: State::Plan,
                pull_requests: vec![]
            },
        ]
    );
    let item = app.item("SB-1", &p.staff).await;
    let links: Vec<(&str, &str)> = item["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (l["kind"].as_str().unwrap(), l["url"].as_str().unwrap()))
        .collect();
    assert_eq!(
        links,
        [
            ("item", "https://x.atlassian.net/browse/OPS-701"),
            ("pull_request", pr(239).as_str())
        ]
    );
    assert_eq!(item["state"], "plan", "a linked pull request moves nothing");

    // A pull request opened since: importing again links it, and only it.
    app.sql(&pull(243, "feat: rename the export (ops-702)", "open"))
        .await;
    for dry_run in [true, false] {
        assert_eq!(
            import(dry_run).await,
            [
                Outcome::AlreadyThere {
                    jira: "OPS-701".into(),
                    key: "SB-1".into(),
                    pull_requests: vec![]
                },
                Outcome::AlreadyThere {
                    jira: "OPS-702".into(),
                    key: "SB-2".into(),
                    pull_requests: vec![pr(243)]
                },
            ],
            "dry run {dry_run}"
        );
    }
    let again = import(false).await;
    assert!(
        again.iter().all(
            |o| matches!(o, Outcome::AlreadyThere { pull_requests, .. } if pull_requests.is_empty())
        ),
        "{again:?}"
    );
}
