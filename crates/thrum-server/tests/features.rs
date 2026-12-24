//! Features: the board reads `.thrum/features/` from each project repository's
//! default branch through GitHub, keeps every file with its problems, links their screens to
//! the feature map, and reads again on a push, a refresh, or when staff read stale features.

mod common;

use base64::Engine as _;
use common::{Org, TestApp, org, signed};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub const FEATURE: &str = "---
id: issue-invoice
title: Issue an invoice
area: Sales
screens: [invoices, nowhere]
---

# Issue an invoice

A user issues an invoice to a customer.

## Sub-features

- `add-line` adds a line.
- `save-draft` saves it as a draft.

## How to get to it (user POV)

- Invoices › `New`.

## Driving it

Preconditions:

- Signed in with a customer.

- **Open.** Choose Invoices › `New`. Handle: route `/invoices/new`. Expect: a form `New Invoice`.

## Proof

- End state: a draft.
- Second view (read-only): the Invoices list shows it.
- Side effects: a draft invoice is stored.

## Gotchas

- None known.
";

const BROKEN: &str = "---
id: refund
title: Refund
---

# Refund
";

const INDEX: &str =
    "# Features\n\n## Features\n\n- [Issue an invoice](./issue-invoice.md) issues.\n";

fn b64(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(text)
}

/// GitHub's view of `example/api` at `sha` with `files` in `.thrum/features/`.
async fn repository(github: &MockServer, sha: &str, files: &[(&str, &str)]) {
    github.reset().await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "default_branch": "main" })))
        .mount(github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api/commits/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "sha": sha })))
        .mount(github)
        .await;
    let listing: Vec<Value> = files
        .iter()
        .map(|(name, text)| {
            json!({ "name": name, "type": "file", "size": text.len(),
                    "path": format!(".thrum/features/{name}") })
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/repos/example/api/contents/.thrum/features"))
        .and(query_param("ref", sha))
        .respond_with(ResponseTemplate::new(200).set_body_json(listing))
        .mount(github)
        .await;
    for (name, text) in files {
        Mock::given(method("GET"))
            .and(path(format!(
                "/repos/example/api/contents/.thrum/features/{name}"
            )))
            .and(query_param("ref", sha))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "encoding": "base64", "content": b64(text) })),
            )
            .mount(github)
            .await;
    }
    // The web repository has no features directory.
    Mock::given(method("GET"))
        .and(path("/repos/example/web"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "default_branch": "dev" })))
        .mount(github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/web/commits/dev"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "sha": "w1" })))
        .mount(github)
        .await;
}

async fn board(pool: PgPool) -> (TestApp, MockServer, Org) {
    let github = MockServer::start().await;
    let uri = github.uri();
    let app = common::spawn_with(pool, move |c| {
        c.github_api = uri;
        c.vars
            .insert("THRUM_GITHUB_TOKEN".to_owned(), "gh-token".to_owned());
    })
    .await;
    let p = org(&app).await;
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
    (app, github, p)
}

fn features_path(p: &Org) -> String {
    format!("/orgs/{}/projects/main/feature-map/features", p.key)
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_board_reads_each_repositorys_features_with_their_problems(pool: PgPool) {
    let (app, github, p) = board(pool).await;
    repository(
        &github,
        "a1",
        &[
            ("README.md", INDEX),
            ("issue-invoice.md", FEATURE),
            ("refund.md", BROKEN),
        ],
    )
    .await;
    // The map knows one of the feature's two screens.
    let (status, _) = app
        .put(
            &format!("/orgs/{}/projects/main/feature-map/entries/invoices", p.key),
            &p.staff,
            json!({ "title": "Invoices" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Staff's first read finds nothing read yet, and reads.
    let (status, got) = app.get(&features_path(&p), &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["counts"]["features"], 2);
    assert_eq!(got["counts"]["with_problems"], 1);
    assert_eq!(got["counts"]["untested"], 2);
    let api = &got["sources"][0];
    assert_eq!(api["repository"], "api");
    assert_eq!(api["sha"], "a1");
    assert_eq!(api["branch"], "main");
    assert_eq!(api["trigger"], "lazy");
    assert_eq!(
        api["readme_problems"],
        json!([]),
        "the index lists issue-invoice and refund is only a warning"
    );
    let web = &got["sources"][1];
    assert_eq!(web["sha"], "w1");
    assert_eq!(web["error"], Value::Null);

    let issue = got["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "issue-invoice")
        .unwrap();
    assert_eq!(issue["title"], "Issue an invoice");
    assert_eq!(issue["area"], "Sales");
    assert_eq!(
        issue["url"],
        "https://github.com/example/api/blob/a1/.thrum/features/issue-invoice.md"
    );
    assert_eq!(
        issue["screens"],
        json!([{ "slug": "invoices", "title": "Invoices" }, { "slug": "nowhere", "title": null }])
    );
    assert_eq!(
        issue["warnings"],
        json!(["the feature map has no screen nowhere"])
    );
    assert_eq!(issue["sub_features"][0]["id"], "add-line");
    assert_eq!(issue["sub_features"][0]["last"], Value::Null);
    assert_eq!(issue["problems"], json!([]));
    assert!(issue.get("text").is_none());

    let refund = got["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "refund")
        .unwrap();
    assert_eq!(
        refund["title"], "refund",
        "a file with problems shows its slug"
    );
    assert_eq!(refund["warnings"], json!(["README.md does not list it"]));
    let problems: Vec<String> = refund["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| format!("{}: {}", p["line"], p["message"].as_str().unwrap()))
        .collect();
    assert_eq!(problems[0], "0: `## Sub-features` is missing");
    assert!(
        problems.contains(&"1: area is missing".to_owned()),
        "{problems:?}"
    );

    // One feature in full.
    let (status, one) = app
        .get(&format!("{}/issue-invoice", features_path(&p)), &p.staff)
        .await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["text"], FEATURE);
    assert_eq!(one["parsed"]["steps"][0]["name"], "Open");
    assert_eq!(one["parsed"]["changes_data"], true);
    assert_eq!(one["sub_features"][1]["history"], json!([]));
    assert_eq!(one["notes"], json!([]));
    let (status, _) = app
        .get(&format!("{}/nothing", features_path(&p)), &p.staff)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Staff only.
    let (status, _) = app.get(&features_path(&p), &p.tester).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = app
        .post(
            &format!("{}/refresh", features_path(&p)),
            &p.reporter,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_push_to_the_default_branch_or_a_refresh_reads_them_again(pool: PgPool) {
    let (app, github, p) = board(pool).await;
    repository(
        &github,
        "a1",
        &[("issue-invoice.md", FEATURE), ("refund.md", BROKEN)],
    )
    .await;
    let (status, read) = app
        .post(
            &format!("{}/refresh", features_path(&p)),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["refreshed"][0]["outcome"], "read");
    assert_eq!(read["refreshed"][0]["features"], 2);
    assert_eq!(read["features"]["counts"]["features"], 2);

    // A push to another branch changes nothing; one to main reads it, with refund gone.
    repository(&github, "b2", &[("issue-invoice.md", FEATURE)]).await;
    let push = |r: &str| json!({ "ref": r, "repository": { "full_name": "example/api", "default_branch": "main" } });
    let (status, answer) = webhook(&app, &p, "push", push("refs/heads/feature")).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["features"], "not the default branch");
    let (status, answer) = webhook(&app, &p, "push", push("refs/heads/main")).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["features"][0]["outcome"], "read");
    assert_eq!(answer["features"][0]["sha"], "b2");
    let (_, got) = app.get(&features_path(&p), &p.staff).await;
    assert_eq!(got["counts"]["features"], 1);
    assert_eq!(got["sources"][0]["trigger"], "push");

    // GitHub failing keeps what was read, and says why.
    github.reset().await;
    let (status, read) = app
        .post(
            &format!("{}/refresh", features_path(&p)),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["refreshed"][0]["outcome"], "failed");
    assert_eq!(read["features"]["counts"]["features"], 1);
    assert!(
        read["features"]["sources"][0]["error"]
            .as_str()
            .unwrap()
            .contains("example/api"),
        "{read}"
    );
    assert_eq!(read["features"]["sources"][0]["sha"], "b2");
}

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

async fn lease_reading(app: &TestApp, runner: &str) -> Option<common::Leased> {
    let (status, body) = app
        .post(
            "/runner/lease",
            runner,
            json!({ "flows": true, "features": true }),
        )
        .await;
    match status {
        StatusCode::NO_CONTENT => None,
        StatusCode::OK => Some(common::Leased {
            job: serde_json::from_value(body["job"].clone()).unwrap(),
            token: body["job_token"].as_str().unwrap().to_owned(),
        }),
        other => panic!("lease answered {other}: {body}"),
    }
}

async fn upload(
    app: &TestApp,
    leased: &common::Leased,
    name: &str,
    media: &str,
    bytes: &[u8],
) -> thrum_protocol::FileRef {
    let (status, body) = app
        .post_raw(
            &format!(
                "/runner/jobs/{}/files?name={name}&media_type={media}",
                leased.job.id
            ),
            &[("authorization", format!("Bearer {}", leased.token))],
            bytes.to_vec(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    thrum_protocol::FileRef {
        name: name.to_owned(),
        media_type: media.to_owned(),
        sha256: thrum_protocol::Sha256::of(bytes),
        bytes: bytes.len() as u64,
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_stations_carry_the_features_and_verify_keeps_what_it_proved(pool: PgPool) {
    use thrum_protocol::{
        ArtifactSchema, FeatureChange, FeatureChangeKind, FeatureResult, FeatureResults,
        StationKind, SubFeatureResult, SubFeatureStatus, Verdict,
    };
    let (app, github, p) = board(pool).await;
    repository(
        &github,
        "a1",
        &[("README.md", INDEX), ("issue-invoice.md", FEATURE)],
    )
    .await;
    let (status, _) = app
        .post(
            &format!("{}/refresh", features_path(&p)),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    common::file(
        &app,
        &p,
        &p.reporter,
        "Issue an invoice saves no draft line",
    )
    .await;
    common::answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        common::TRIAGE_PASS,
    )
    .await;
    common::answer(
        &app,
        &p.runner,
        StationKind::Plan,
        Verdict::Pass,
        common::PLAN_PASS,
    )
    .await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;

    // Before a spec, the spec gets the features like the item in full.
    let spec = lease_reading(&app, &p.runner).await.expect("a spec job");
    assert_eq!(spec.job.station.kind, StationKind::Spec);
    let carried = spec.job.features.clone().expect("features");
    assert_eq!(carried.named[0].id, "issue-invoice");
    assert_eq!(carried.named[0].change, None);
    assert!(carried.named[0].prove.is_empty());
    assert!(carried.readme.is_empty(), "the index is verify's");
    let mut a = common::artifact(&spec.job, Verdict::Pass, common::SPEC_PASS);
    a.schema = ArtifactSchema::V3;
    a.features = vec![FeatureChange {
        id: "issue-invoice".to_owned(),
        repository: None,
        change: FeatureChangeKind::Change,
        sub_features: vec!["save-draft".to_owned()],
    }];
    let (status, body) = common::submit(&app, &spec, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, moved) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{moved}");

    // The build gets the spec's feature, named.
    let (_, pusher) = app
        .post(
            &format!("/orgs/{}/runners", p.key),
            &p.staff,
            json!({ "name": "pusher", "kind": "device", "labels": ["build", "push", "stage-access"] }),
        )
        .await;
    let pusher = pusher["token"].as_str().unwrap().to_owned();
    let build = lease_reading(&app, &pusher).await.expect("a build job");
    assert_eq!(build.job.station.kind, StationKind::Build);
    let named = &build.job.features.as_ref().unwrap().named[0];
    assert_eq!(named.change, Some(FeatureChangeKind::Change));
    assert_eq!(named.prove, ["save-draft"]);
    assert_eq!(named.repository, "api");
    for to in ["review", "test"] {
        app.post("/items/AC-1/moves", &p.staff, json!({ "to": to }))
            .await;
    }
    let verify = lease_reading(&app, &pusher).await.expect("a verify job");
    assert_eq!(verify.job.station.kind, StationKind::Verify);
    let f = verify.job.features.clone().unwrap();
    assert_eq!(
        f.to_prove(),
        [("api", "issue-invoice", &["save-draft".to_owned()][..])]
    );
    assert_eq!(f.readme[0].repository, "api");

    // Verify proves it, with a picture, and names a picture it never saved.
    let shot = upload(&app, &verify, "01-draft.png", "image/png", b"png").await;
    let mut results = FeatureResults::new(vec![FeatureResult {
        id: "issue-invoice".to_owned(),
        repository: Some("api".to_owned()),
        sub_features: vec![SubFeatureResult {
            id: "save-draft".to_owned(),
            status: SubFeatureStatus::Proved,
            entry_points: vec!["Invoices › `New`.".to_owned()],
            evidence: vec!["01-draft.png".to_owned(), "02-none.png".to_owned()],
            requests: Vec::new(),
            second_view: Some("The Invoices list shows the draft.".to_owned()),
            reason: None,
        }],
    }]);
    results.notes = vec![thrum_protocol::FeatureNote {
        feature: "issue-invoice".to_owned(),
        repository: None,
        kind: thrum_protocol::NoteKind::Gotcha,
        text: "Pick the branch first.".to_owned(),
    }];
    let bytes = serde_json::to_vec(&results).unwrap();
    let file = upload(
        &app,
        &verify,
        "feature-results.json",
        "application/json",
        &bytes,
    )
    .await;
    let mut a = common::artifact(
        &verify.job,
        Verdict::Pass,
        "## Steps\n1. Saved a draft.\n\n## Evidence\n1. `01-draft.png`.\n",
    );
    a.schema = ArtifactSchema::V3;
    a.files = vec![shot, file];
    let (status, body) = common::submit(&app, &verify, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (_, got) = app.get(&features_path(&p), &p.staff).await;
    let issue = &got["features"][0];
    let save = &issue["sub_features"][1];
    assert_eq!(save["id"], "save-draft");
    assert_eq!(save["last"]["status"], "proved");
    assert_eq!(save["last"]["item"], "AC-1");
    assert_eq!(save["last"]["evidence"][0]["name"], "01-draft.png");
    assert_eq!(save["last_proved"]["item"], "AC-1");
    assert_eq!(issue["sub_features"][0]["last"], Value::Null);
    assert_eq!(got["counts"]["proved"], 1);
    let (_, one) = app
        .get(&format!("{}/issue-invoice", features_path(&p)), &p.staff)
        .await;
    assert_eq!(one["notes"][0]["text"], "Pick the branch first.");
    assert_eq!(
        one["sub_features"][1]["history"].as_array().unwrap().len(),
        1
    );

    let (status, item) = app.get("/items/AC-1/features", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["named"][0]["title"], "Issue an invoice");
    assert_eq!(item["named"][0]["sub_features"], json!(["save-draft"]));
    let run = &item["runs"][0];
    assert_eq!(run["artifact_id"], a.id.to_string());
    assert_eq!(run["results"][0]["feature"], "issue-invoice");
    assert_eq!(run["results"][0]["status"], "proved");
    assert_eq!(
        run["left_out"],
        json!(["issue-invoice › save-draft: evidence 02-none.png is no file of the run"])
    );
    assert_eq!(item["deploy"], Value::Null);
}
