//! The doctor: a project names where its stage says what it runs; verify's job
//! carries the item's merges; a verify that finds them not deployed waits, queued again with a
//! not-before, and after 6 hours is staff's.

mod common;

use common::{Leased, Org, TestApp, accepted, artifact, lease, org, signed, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{
    ArtifactSchema, Cause, DoctorReading, DoctorReport, FileRef, Link, LinkKind, MergeReading,
    Sha256, StationKind, Verdict,
};

const API_PR: &str = "https://github.com/example/api/pull/5";
const MERGE: &str = "abc1234def5678abc1234def5678abc1234def56";
const STAGE: &str = "372c9eb0aa1b2c3d4e5f60718293a4b5c6d7e8f9";

async fn webhook(app: &TestApp, p: &Org, event: &str, body: Value) -> (StatusCode, Value) {
    let (bytes, signature) = signed(&p.webhook_secret, &body);
    app.post_raw(
        &format!("/forge/github/{}", p.key),
        &[
            ("x-github-event", event.to_owned()),
            ("x-hub-signature-256", signature),
        ],
        bytes,
    )
    .await
}

/// AC-1 built in the api repository and merged as [`MERGE`]: it stands in Test.
async fn merged_item(app: &TestApp, p: &Org) -> String {
    for name in ["api", "web"] {
        let (status, body) = app
            .post(
                &format!("/orgs/{}/projects/main/repositories", p.key),
                &p.staff,
                json!({ "name": name, "url": format!("https://github.com/example/{name}") }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, r) = app
        .post(
            &format!("/orgs/{}/runners", p.key),
            &p.staff,
            json!({ "name": "pusher", "kind": "device",
                    "labels": ["build", "push", "stage-access"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    let pusher = r["token"].as_str().unwrap().to_owned();
    accepted(app, p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let leased = lease(app, &pusher).await.expect("a build job");
    let mut built = artifact(
        &leased.job,
        Verdict::Pass,
        "## Changes\nDone.\n\n## Tests\n3 passed",
    );
    built.links.push(Link {
        kind: LinkKind::PullRequest,
        url: API_PR.parse().unwrap(),
        title: None,
    });
    let (status, body) = submit(app, &leased, &built).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = webhook(
        app,
        p,
        "pull_request",
        json!({ "action": "closed", "pull_request": {
            "html_url": API_PR, "title": "fix(x): y", "draft": false, "merged": true,
            "merge_commit_sha": MERGE, "head": { "ref": "thrum/ac-1" } } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "test");
    pusher
}

/// What a runner's doctor says when stage runs [`STAGE`]: verify answers `error`,
/// `not_deployed`, with `doctor.json`.
async fn waits(app: &TestApp, leased: &Leased) {
    let report = DoctorReport::new(vec![DoctorReading {
        repository: "api".to_owned(),
        url: "https://api.stage.example.com/version".to_owned(),
        label: "stage".to_owned(),
        deployed: Some(STAGE.to_owned()),
        problem: None,
        merges: vec![MergeReading {
            pull: API_PR.to_owned(),
            name: "api#5".to_owned(),
            sha: MERGE.to_owned(),
            deployed: Some(false),
        }],
    }]);
    let bytes = serde_json::to_vec(&report).unwrap();
    let (status, body) = app
        .post_raw(
            &format!(
                "/runner/jobs/{}/files?name=doctor.json&media_type=application/json",
                leased.job.id
            ),
            &[("authorization", format!("Bearer {}", leased.token))],
            bytes.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut a = artifact(
        &leased.job,
        Verdict::Error,
        "## Error\n\nWaiting for deploy of api#5 (stage runs 372c9eb). No agent ran.\n",
    );
    a.schema = ArtifactSchema::V3;
    a.cause = Some(Cause::NotDeployed);
    a.files.push(FileRef {
        name: "doctor.json".to_owned(),
        media_type: "application/json".to_owned(),
        sha256: Sha256::of(&bytes),
        bytes: bytes.len() as u64,
    });
    let (status, body) = submit(app, leased, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn verify_waits_for_the_deploy_and_is_staffs_after_six_hours(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let project = format!("/orgs/{}/projects/main", p.key);

    // Staff name the api's doctor; a wrong one says every problem.
    let (status, refused) = app
        .call(
            reqwest::Method::PATCH,
            &project,
            &p.staff,
            Some(json!({ "doctor": { "nope": { "url": "ftp://x", "pointer": "git_sha" } } })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["details"].as_array().unwrap().len(), 3, "{refused}");
    let pusher = merged_item(&app, &p).await;
    let (status, set) = app
        .call(
            reqwest::Method::PATCH,
            &project,
            &p.staff,
            Some(json!({ "doctor": { "api": {
                "url": "https://api.stage.example.com/version", "pointer": "/git_sha" } } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(set["doctor"]["api"]["pointer"], "/git_sha");

    // Verify's job carries the item's merge in the api.
    let leased = lease(&app, &pusher).await.expect("a verify job");
    assert_eq!(leased.job.station.kind, StationKind::Verify);
    let doctor = leased.job.doctor.clone().expect("a doctor");
    assert_eq!(doctor.checks.len(), 1);
    assert_eq!(doctor.checks[0].repository, "api");
    assert_eq!(doctor.checks[0].label, "stage");
    assert_eq!(doctor.checks[0].merges[0].name, "api#5");
    assert_eq!(doctor.checks[0].merges[0].sha, MERGE);

    // Not deployed yet: queued again for later, which no runner takes before then.
    waits(&app, &leased).await;
    assert!(lease(&app, &pusher).await.is_none());
    let (status, f) = app.get("/items/AC-1/features", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{f}");
    assert_eq!(f["deploy"]["state"], "waiting");
    assert_eq!(
        f["deploy"]["text"],
        "waiting for deploy of api#5 (stage runs 372c9eb)"
    );
    assert_eq!(f["deploy"]["attempts"], 1);
    let next: chrono::DateTime<chrono::Utc> =
        f["deploy"]["next_at"].as_str().unwrap().parse().unwrap();
    let wait = next - chrono::Utc::now();
    assert!(
        wait > chrono::Duration::minutes(4) && wait <= chrono::Duration::minutes(5),
        "{wait}"
    );
    // Staff only: the tester sees neither the wait nor its timeline entry.
    let (status, _) = app.get("/items/AC-1/features", &p.tester).await;
    assert!(matches!(
        status,
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ));
    let item = app.item("AC-1", &p.staff).await;
    assert!(common::kinds(&item).contains(&"deploy_waiting".to_owned()));

    // Its time comes; it waits again, ten minutes this time.
    app.sql("UPDATE jobs SET not_before = now() - interval '1 minute' WHERE status = 'queued'")
        .await;
    let again = lease(&app, &pusher).await.expect("verify again");
    waits(&app, &again).await;
    let (_, f) = app.get("/items/AC-1/features", &p.staff).await;
    assert_eq!(f["deploy"]["attempts"], 2);
    let next: chrono::DateTime<chrono::Utc> =
        f["deploy"]["next_at"].as_str().unwrap().parse().unwrap();
    assert!(next - chrono::Utc::now() > chrono::Duration::minutes(9));

    // Six hours after it began, the next wait is not queued: the item is staff's.
    app.sql(
        "UPDATE events SET created_at = now() - interval '7 hours' WHERE kind = 'deploy_waiting'",
    )
    .await;
    app.sql("UPDATE jobs SET not_before = now() - interval '1 minute' WHERE status = 'queued'")
        .await;
    let last = lease(&app, &pusher).await.expect("verify a third time");
    waits(&app, &last).await;
    assert!(lease(&app, &pusher).await.is_none());
    let (_, f) = app.get("/items/AC-1/features", &p.staff).await;
    assert_eq!(f["deploy"]["state"], "held");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["waiting"]["kind"], "held", "{}", item["waiting"]);
    assert!(common::kinds(&item).contains(&"deploy_wait_stopped".to_owned()));
    let (_, tester_view) = app.get("/items/AC-1", &p.tester).await;
    assert!(!common::kinds(&tester_view).contains(&"deploy_waiting".to_owned()));
    // The runner that reported the wait was never marked unhealthy.
    let (_, runners) = app.get(&format!("/orgs/{}/runners", p.key), &p.staff).await;
    assert!(
        runners
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["health"].is_null()),
        "{runners}"
    );
}
