//! Items split into parts, parts that wait for each other, and parents that follow their
//! parts.

mod common;

use common::{
    Org, PLAN_PASS, SPEC_PASS, TRIAGE_PASS, TestApp, accepted, answer, artifact, file, kinds,
    lease, org, signed, spawn, submit,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{
    After, ArtifactSchema, ChosenBy, Effort, Job, JobSchema, Link, LinkKind, PartPlan, StackPlace,
    StationKind, Thinking, Verdict,
};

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

/// A pull request event from a build's branch, whose name carries no key the forge scans.
fn pull_request(action: &str, url: &str, branch: &str, title: &str, merged: bool) -> Value {
    json!({
        "action": action,
        "pull_request": {
            "html_url": url, "title": title, "draft": false, "merged": merged,
            "head": { "ref": branch },
        },
    })
}

async fn repositories(app: &TestApp, p: &Org) {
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
}

/// A runner that may build and push, check and reach stage.
async fn pusher(app: &TestApp, p: &Org) -> String {
    let (status, r) = app
        .post(
            &format!("/orgs/{}/runners", p.key),
            &p.staff,
            json!({ "name": "pusher", "kind": "device",
                    "labels": ["build", "push", "stage-access"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    r["token"].as_str().unwrap().to_owned()
}

fn part(title: &str, repository: &str, after: &[u32]) -> PartPlan {
    PartPlan {
        title: title.to_owned(),
        repository: repository.to_owned(),
        tasks: format!("- [ ] {title}"),
        after: after.iter().copied().map(After::merged).collect(),
        thinking: None,
    }
}

fn pr(url: &str) -> Link {
    Link {
        kind: LinkKind::PullRequest,
        url: url.parse().unwrap(),
        title: None,
    }
}

const BUILT: &str = "## Changes\nDone.\n\n## Tests\n3 passed";

/// Lease the build `runner` may take next, which must be `key`'s, and pass it with `url`.
async fn build(app: &TestApp, runner: &str, key: &str, url: &str) -> Job {
    let leased = lease(app, runner).await.expect("a build job");
    assert_eq!(leased.job.station.kind, StationKind::Build);
    assert_eq!(leased.job.item.key.to_string(), key);
    let mut built = artifact(&leased.job, Verdict::Pass, BUILT);
    built.links.push(pr(url));
    let (status, body) = submit(app, &leased, &built).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    leased.job
}

/// The pull request at `url` opens for review; its check gate passes.
async fn reviewed(app: &TestApp, p: &Org, runner: &str, url: &str, branch: &str) {
    let (status, body) = webhook(
        app,
        p,
        "pull_request",
        pull_request("opened", url, branch, "fix(profit): show it in XOF", false),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let leased = lease(app, runner).await.expect("the check gate");
    assert_eq!(leased.job.station.kind, StationKind::Check);
    let mut checked = artifact(
        &leased.job,
        Verdict::Pass,
        "## Gates\nAll.\n\n## Diff summary\nSmall.",
    );
    checked.links.push(pr(url));
    let (status, body) = submit(app, &leased, &checked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The review runs on the plain runner; answer it so it does not wait in the queue.
    answer(
        app,
        &p.runner,
        StationKind::Review,
        Verdict::Pass,
        "## Findings\nNone.\n\n## Contracts\nKept.",
    )
    .await;
}

async fn merged(app: &TestApp, p: &Org, url: &str, branch: &str) {
    let (status, body) = webhook(
        app,
        p,
        "pull_request",
        pull_request("closed", url, branch, "fix(profit): show it in XOF", true),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn stations_queued(item: &Value) -> Vec<String> {
    item["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["station"].as_str().unwrap().to_owned())
        .collect()
}

const API_PR: &str = "https://github.com/example/api/pull/5";
const WEB_PR: &str = "https://github.com/example/web/pull/6";

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_spec_splits_its_item_into_parts_that_wait_and_the_item_follows_them(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    let builder = pusher(&app, &p).await;
    file(&app, &p, &p.reporter, "Profit in the client's currency").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    app.post("/items/SB-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;

    // The spec splits SB-1: the web part waits for the api part to be merged.
    let spec = lease(&app, &p.runner).await.expect("the spec");
    let mut written = artifact(&spec.job, Verdict::Pass, SPEC_PASS);
    written.parts = vec![
        part("calc-core profit", "api", &[]),
        part("invoice table", "web", &[1]),
    ];
    let mut elsewhere = written.clone();
    elsewhere.parts[1].repository = "mobile".to_owned();
    let (status, _) = submit(&app, &spec, &elsewhere).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "an unknown repository"
    );
    let (status, body) = submit(&app, &spec, &written).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, item) = app
        .post("/items/SB-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(
        stations_queued(&item),
        Vec::<String>::new(),
        "the parent builds nothing"
    );
    assert!(kinds(&item).contains(&"split".to_owned()));
    let parts = item["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0]["key"], "SB-1.1");
    assert_eq!(parts[0]["repository"], "api");
    assert_eq!(
        (parts[0]["blocked"].clone(), parts[0]["working"].clone()),
        (json!(false), json!(true))
    );
    assert_eq!(parts[1]["key"], "SB-1.2");
    assert_eq!(
        (parts[1]["blocked"].clone(), parts[1]["working"].clone()),
        (json!(true), json!(false))
    );
    let web = app.item("SB-1.2", &p.staff).await;
    assert_eq!(web["state"], "build");
    assert_eq!(web["part_of"]["key"], "SB-1");
    assert_eq!(web["waiting"], json!({ "kind": "blocked", "on": null }));
    assert_eq!(
        web["needs_you"], false,
        "a link waits for another item, not a person"
    );
    assert_eq!(web["blocked_by"][0]["key"], "SB-1.1");
    assert_eq!(web["blocked_by"][0]["until"], "merged");
    assert!(!web["reruns"].as_array().unwrap().contains(&json!("build")));
    let (status, refused) = app
        .post(
            "/items/SB-1.2/claim",
            &p.staff,
            json!({ "station": "build" }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("SB-1.1 to be merged")
    );

    // Reporters see the item they filed, not the parts staff split it into.
    let (status, _) = app.get("/items/SB-1.1", &p.reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, list) = app.get("/orgs/SB/items", &p.reporter).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    // A part's conversation is its parent's.
    app.post(
        "/items/SB-1/messages",
        &p.reporter,
        json!({ "body": "XOF on both sides." }),
    )
    .await;
    let (_, said) = app.get("/items/SB-1.1/messages", &p.staff).await;
    assert_eq!(said["messages"][0]["body"], "XOF on both sides.");

    // The api part's build reads its share, the parent's plan and spec, and the conversation.
    let job = build(&app, &builder, "SB-1.1", API_PR).await;
    let share = job.item.part_of.as_ref().expect("a part");
    assert_eq!(share.parent.to_string(), "SB-1");
    assert_eq!(share.repository, "api");
    assert_eq!(share.siblings[0].key.to_string(), "SB-1.2");
    let spec_id = job.approved[&StationKind::Spec];
    assert_eq!(spec_id, written.id);
    assert!(job.readable_artifacts.contains(&spec_id));
    assert!(
        job.conversation
            .unwrap()
            .messages
            .iter()
            .any(|m| m.body == "XOF on both sides.")
    );
    let parent = app.item("SB-1", &p.staff).await;
    assert_eq!(
        parent["state"], "build",
        "it stays in Build while its parts are built"
    );
    assert_eq!(
        parent["parts"][1]["after"],
        json!(["SB-1.1"]),
        "the graph's edge"
    );
    let (status, _) = app
        .post(
            "/items/SB-1/moves",
            &p.staff,
            json!({ "to": "spec", "reason": "x" }),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a parent follows its parts"
    );

    // The forge finds the part by its pull request; the merge starts the web part's build.
    reviewed(&app, &p, &builder, API_PR, "thrum/sb-1.1").await;
    assert_eq!(app.item("SB-1.1", &p.staff).await["state"], "review");
    merged(&app, &p, API_PR, "thrum/sb-1.1").await;
    let api = app.item("SB-1.1", &p.staff).await;
    assert_eq!(api["state"], "test");
    assert_eq!(
        stations_queued(&api),
        Vec::<String>::new(),
        "a part is tested with its parent"
    );
    let web = app.item("SB-1.2", &p.staff).await;
    assert_eq!(web["blocked"], false);
    assert_eq!(stations_queued(&web), ["build"]);
    assert_eq!(app.item("SB-1", &p.staff).await["state"], "build");

    // A pull request naming the parent does not move it or link to it.
    build(&app, &builder, "SB-1.2", WEB_PR).await;
    let (_, forge) = webhook(
        &app,
        &p,
        "pull_request",
        pull_request(
            "opened",
            WEB_PR,
            "thrum/sb-1.2",
            "fix(invoice): SB-1 profit",
            false,
        ),
    )
    .await;
    let ignored: Vec<&Value> = forge["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["key"] == "SB-1")
        .collect();
    assert!(ignored[0]["ignored"].as_str().unwrap().contains("parts"));
    let leased = lease(&app, &builder).await.expect("the check gate");
    let mut checked = artifact(
        &leased.job,
        Verdict::Pass,
        "## Gates\nAll.\n\n## Diff summary\nSmall.",
    );
    checked.links.push(pr(WEB_PR));
    submit(&app, &leased, &checked).await;
    answer(
        &app,
        &p.runner,
        StationKind::Review,
        Verdict::Pass,
        "## Findings\nNone.\n\n## Contracts\nKept.",
    )
    .await;
    merged(&app, &p, WEB_PR, "thrum/sb-1.2").await;
    let parent = app.item("SB-1", &p.staff).await;
    assert_eq!(parent["state"], "test", "every part is merged");
    assert_eq!(stations_queued(&parent), ["verify"]);
    assert!(parent["links"].as_array().unwrap().is_empty());

    // The tester passes the parent; its parts ship with it. Staff close what shipped (a
    // release does it by its commits, tests/releases.rs), and the parent follows.
    let (status, shipped) = app
        .post("/items/SB-1/moves", &p.tester, json!({ "to": "ship" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{shipped}");
    assert_eq!(app.item("SB-1.1", &p.staff).await["state"], "ship");
    assert_eq!(app.item("SB-1.2", &p.staff).await["state"], "ship");
    for part in ["SB-1.1", "SB-1.2"] {
        let (status, body) = app
            .post(
                &format!("/items/{part}/moves"),
                &p.staff,
                json!({ "to": "close" }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let parent = app.item("SB-1", &p.staff).await;
    assert_eq!(parent["state"], "close");
    assert_eq!(parent["outcome"], "done");
    let follows: Vec<&Value> = parent["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "moved" && e["data"]["follows"].is_string())
        .collect();
    assert_eq!(follows.len(), 2, "to test, to close");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_part_sent_back_to_spec_comes_back_on_its_parents_spec(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    file(&app, &p, &p.reporter, "Profit in the client's currency").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    app.post("/items/SB-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    let spec = lease(&app, &p.runner).await.expect("the spec");
    let mut written = artifact(&spec.job, Verdict::Pass, SPEC_PASS);
    written.parts = vec![
        part("calc-core profit", "api", &[]),
        part("invoice table", "web", &[1]),
    ];
    let (status, body) = submit(&app, &spec, &written).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, item) = app
        .post("/items/SB-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");

    // Staff hold the api part in Spec: its queued build is cancelled.
    let (status, part1) = app
        .post(
            "/items/SB-1.1/moves",
            &p.staff,
            json!({ "to": "spec", "reason": "hold it" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{part1}");
    assert_eq!(part1["state"], "spec");
    assert_eq!(stations_queued(&part1), Vec::<String>::new());

    // The part has no spec of its own; its parent's approved spec lets it back into Build.
    let (status, part1) = app
        .post("/items/SB-1.1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{part1}");
    assert_eq!(part1["state"], "build");
    assert_eq!(stations_queued(&part1), vec!["build".to_owned()]);
    assert_eq!(
        app.item("SB-1", &p.staff).await["parts"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "no second split"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_split_a_built_item_by_hand_and_drop_a_link(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    let builder = pusher(&app, &p).await;
    accepted(&app, &p).await;
    app.post("/items/SB-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    // SB-1's case: the build did the api half and left the rest under Remaining.
    build(&app, &builder, "SB-1", API_PR).await;
    assert_eq!(app.item("SB-1", &p.staff).await["state"], "build");

    let api = json!({ "title": "calc-core profit", "repository": "api", "tasks": "- [ ] item_profit",
                      "pull_request": API_PR });
    let web = json!({ "title": "invoice table", "repository": "web", "tasks": "- [ ] the column",
                      "after": [1] });
    let (status, _) = app
        .post(
            "/items/SB-1/parts",
            &p.reporter,
            json!({ "parts": [api, web] }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = app
        .post("/items/SB-1/parts", &p.staff, json!({ "parts": [web] }))
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "one part is the item itself"
    );
    let mut stranger = api.clone();
    stranger["pull_request"] = json!("https://github.com/example/api/pull/99");
    let (status, _) = app
        .post(
            "/items/SB-1/parts",
            &p.staff,
            json!({ "parts": [stranger, web] }),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a pull request SB-1 does not have"
    );

    let (status, item) = app
        .post(
            "/items/SB-1/parts",
            &p.staff,
            json!({ "parts": [api, web] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert!(
        item["links"].as_array().unwrap().is_empty(),
        "the part took the pull request"
    );
    let api = app.item("SB-1.1", &p.staff).await;
    assert_eq!(api["state"], "build");
    assert!(
        stations_queued(&api).is_empty(),
        "its build already ran on the item"
    );
    assert_eq!(api["links"][0]["url"], API_PR);
    let web = app.item("SB-1.2", &p.staff).await;
    assert_eq!(web["state"], "build");
    assert_eq!(web["blocked"], true);
    assert!(stations_queued(&web).is_empty());

    // A part is not split again, and waits for a sibling to be merged only.
    let (status, _) = app
        .post(
            "/items/SB-1.1/parts",
            &p.staff,
            json!({ "parts": [
            { "title": "a", "repository": "api", "tasks": "x" },
            { "title": "b", "repository": "api", "tasks": "y" } ] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, refused) = app
        .post(
            "/items/SB-1.2/blockers",
            &p.staff,
            json!({ "blocker": "SB-1.1", "until": "verified" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, _) = app
        .post(
            "/items/SB-1.1/blockers",
            &p.staff,
            json!({ "blocker": "SB-1", "until": "merged" }),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a part and its own item"
    );

    // The board cannot see the merge; staff say so, and the web build starts.
    let (status, _) = app
        .post(
            "/items/SB-1.2/unblock",
            &p.staff,
            json!({ "blocker": "SB-1.1", "reason": " " }),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a reason is needed"
    );
    let (status, web) = app
        .post(
            "/items/SB-1.2/unblock",
            &p.staff,
            json!({ "blocker": "SB-1.1", "reason": "api#5 is merged" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{web}");
    assert_eq!(web["blocked"], false);
    assert_eq!(stations_queued(&web), ["build"]);
    assert!(kinds(&web).contains(&"unblocked".to_owned()));

    // Closing the parent closes its open parts with it.
    let (status, closed) = app
        .post(
            "/items/SB-1/moves",
            &p.staff,
            json!({ "to": "close", "reason": "Replaced by SB-9." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    for key in ["SB-1.1", "SB-1.2"] {
        let part = app.item(key, &p.staff).await;
        assert_eq!(part["state"], "close", "{key}");
        assert_eq!(part["outcome"], "wont_do", "{key}");
        assert!(stations_queued(&part).is_empty(), "{key}");
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_item_waits_for_another_without_a_circle(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    accepted(&app, &p).await;
    let (_, item) = app
        .post("/items/SB-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(stations_queued(&item), ["build"]);
    file(&app, &p, &p.reporter, "Release notes").await;

    let (status, _) = app
        .post(
            "/items/SB-1/blockers",
            &p.reporter,
            json!({ "blocker": "SB-2", "until": "released" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, blocked) = app
        .post(
            "/items/SB-1/blockers",
            &p.staff,
            json!({ "blocker": "SB-2", "until": "released" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{blocked}");
    assert_eq!(blocked["blocked"], true);
    assert!(
        stations_queued(&blocked).is_empty(),
        "the build no one took is cancelled"
    );
    let (status, _) = app
        .post("/items/SB-1/claim", &p.staff, json!({ "station": "build" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    for (key, blocker) in [("SB-2", "SB-1"), ("SB-1", "SB-1"), ("SB-1", "SB-99")] {
        let (status, _) = app
            .post(
                &format!("/items/{key}/blockers"),
                &p.staff,
                json!({ "blocker": blocker, "until": "merged" }),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{key} by {blocker}"
        );
    }
    // Other stations run as usual on a blocked item.
    let (_, waiting) = app.get("/items/SB-2", &p.staff).await;
    assert_eq!(waiting["blocked"], false);

    let (status, free) = app
        .post(
            "/items/SB-1/unblock",
            &p.staff,
            json!({ "blocker": "SB-2", "reason": "Shipped another way." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{free}");
    assert_eq!(stations_queued(&free), ["build"]);
}

// ---------------------------------------------------------------------------------------
// parts as rows, stacks, behind, the sync as a webhook

/// The standard workflow with a ceiling on each station that thinks: plan sonnet/medium,
/// spec opus/high, build sonnet/high.
async fn ceilings(app: &TestApp, p: &Org) {
    let mut w = serde_json::to_value(thrum_lifecycle::Workflow::standard()).unwrap();
    w["stations"]["plan"][1]["model"] = json!("sonnet");
    w["stations"]["plan"][1]["effort"] = json!("medium");
    w["stations"]["spec"][0]["model"] = json!("opus");
    w["stations"]["spec"][0]["effort"] = json!("high");
    w["stations"]["build"][0]["model"] = json!("sonnet");
    w["stations"]["build"][0]["effort"] = json!("high");
    let (status, body) = app
        .put(&format!("/orgs/{}/workflow", p.key), &p.staff, w)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn v3_part(title: &str, repository: &str, after: &[After], thinking: Option<Thinking>) -> PartPlan {
    PartPlan {
        title: title.to_owned(),
        repository: repository.to_owned(),
        tasks: format!("- [ ] {title}"),
        after: after.to_vec(),
        thinking,
    }
}

fn think(model: &str, effort: Effort) -> Thinking {
    Thinking {
        model: Some(model.to_owned()),
        effort: Some(effort),
    }
}

fn keys_of(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap().to_owned())
        .collect()
}

fn base_of(job: &Job, repository: &str) -> Option<String> {
    job.item
        .repositories
        .iter()
        .find(|r| r.name == repository)
        .and_then(|r| r.base.clone())
}

const API_PR_2: &str = "https://github.com/example/api/pull/7";

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn parts_are_rows_keyed_by_their_item_and_stack_in_one_repository(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    ceilings(&app, &p).await;
    let builder = pusher(&app, &p).await;
    file(&app, &p, &p.reporter, "Profit in the client's currency").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    app.post("/items/SB-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;

    // A v3 spec: two api parts stacked, a web part stacked across repositories (it starts
    // at once), and a web part that waits for the api part to be merged.
    let spec = lease(&app, &p.runner).await.expect("the spec");
    assert_eq!(spec.job.schema, JobSchema::V3);
    let mut written = artifact(&spec.job, Verdict::Pass, SPEC_PASS);
    written.schema = ArtifactSchema::V3;
    written.parts = vec![
        v3_part(
            "calc-core profit",
            "api",
            &[],
            Some(think("haiku", Effort::Low)),
        ),
        v3_part("profit endpoint", "api", &[After::stack(1)], None),
        v3_part("invoice table", "web", &[After::stack(1)], None),
        v3_part("release note", "web", &[After::merged(1)], None),
    ];
    written.next = Some(think("opus", Effort::Max));
    let (status, body) = submit(&app, &spec, &written).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, item) = app
        .post("/items/SB-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");

    // The parts are rows of SB-1, keyed by it; the org's counter is not used.
    let rows = item["parts"].as_array().unwrap();
    assert_eq!(
        keys_of(&item["parts"]),
        ["SB-1.1", "SB-1.2", "SB-1.3", "SB-1.4"]
    );
    let row = |n: usize, field: &str| rows[n][field].clone();
    assert_eq!(row(0, "branch"), "thrum/sb-1.1");
    assert_eq!(
        (
            row(0, "stack"),
            row(1, "stack"),
            row(2, "stack"),
            row(3, "stack")
        ),
        (
            json!({ "index": 1, "size": 2 }),
            json!({ "index": 2, "size": 2 }),
            json!({ "index": 1, "size": 2 }),
            json!({ "index": 2, "size": 2 })
        )
    );
    assert_eq!(
        row(1, "waits"),
        json!([{ "key": "SB-1.1", "until": "stack", "reached": false }])
    );
    assert_eq!(
        row(2, "waits"),
        json!([{ "key": "SB-1.1", "until": "stack", "reached": true }]),
        "a stack across repositories holds nothing"
    );
    assert_eq!(row(3, "waits")[0]["until"], "merged");
    let working: Vec<(bool, bool)> = rows
        .iter()
        .map(|r| {
            (
                r["blocked"].as_bool().unwrap(),
                r["working"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        working,
        [(false, true), (true, false), (false, true), (true, false)]
    );
    let (_, insights) = app.get("/orgs/SB/insights?days=30", &p.staff).await;
    let open: i64 = insights["open"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["items"].as_i64().unwrap())
        .sum();
    assert_eq!(open, 1, "parts are not cards: {insights}");
    assert_eq!(insights["working"], 1, "SB-1 works through its parts");

    // Each part's build runs with what the spec asked for it, under the build's ceiling.
    let first = build(&app, &builder, "SB-1.1", API_PR).await;
    assert_eq!(first.schema, JobSchema::V3);
    assert_eq!(first.item.branch.as_deref(), Some("thrum/sb-1.1"));
    assert_eq!(base_of(&first, "api"), None);
    let share = first.item.part_of.as_ref().unwrap();
    assert_eq!(share.stack, Some(StackPlace { index: 1, size: 2 }));
    assert_eq!(
        (
            first.station.model.as_deref(),
            first.station.effort,
            first.station.chosen_by,
            first.station.capped
        ),
        (
            Some("haiku"),
            Some(Effort::Low),
            Some(ChosenBy::Artifact),
            false
        )
    );
    let web = build(&app, &builder, "SB-1.3", WEB_PR).await;
    assert_eq!(base_of(&web, "web"), None, "another repository: no base");
    assert_eq!(
        (
            web.station.model.as_deref(),
            web.station.effort,
            web.station.capped
        ),
        (Some("sonnet"), Some(Effort::High), true),
        "the spec's next, capped by the build step"
    );
    // SB-1.1's build passed: SB-1.2 builds on its branch.
    let upper = build(&app, &builder, "SB-1.2", API_PR_2).await;
    assert_eq!(base_of(&upper, "api"), Some("thrum/sb-1.1".to_owned()));
    assert_eq!(base_of(&upper, "web"), None);
    assert_eq!(
        upper.item.blocked_by[0].until,
        thrum_protocol::WaitFor::Stack
    );
    assert_eq!(
        upper.item.part_of.as_ref().unwrap().stack,
        Some(StackPlace { index: 2, size: 2 })
    );
    let part = app.item("SB-1.2", &p.staff).await;
    assert_eq!(part["part_of"]["base"], "thrum/sb-1.1");
    assert_eq!(part["branch"], "thrum/sb-1.2");
    let build_thinking: Vec<&Value> = part["thinking"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["station"] == "build")
        .collect();
    assert_eq!(
        (
            build_thinking[0]["chosen_by"].clone(),
            build_thinking[0]["capped"].clone(),
            build_thinking[0]["ask"].clone()
        ),
        (
            json!("artifact"),
            json!(true),
            json!({ "model": "opus", "effort": "max" })
        )
    );
    // `merged` still waits, though SB-1.1's build passed.
    let note = app.item("SB-1.4", &p.staff).await;
    assert_eq!(note["blocked"], true);
    assert!(stations_queued(&note).is_empty());
    let (status, _) = app
        .put(
            "/items/SB-1.2/thinking",
            &p.staff,
            json!({ "station": "verify", "effort": "low" }),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "verify runs on the item"
    );

    // New commits on SB-1.1's pull request: SB-1.2 is behind until its next build passes.
    let (status, body) = webhook(
        &app,
        &p,
        "pull_request",
        pull_request(
            "synchronize",
            API_PR,
            "thrum/sb-1.1",
            "fix(profit): x",
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parent = app.item("SB-1", &p.staff).await;
    let behind: Vec<bool> = parent["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["behind"].as_bool().unwrap())
        .collect();
    assert_eq!(behind, [false, true, false, false]);
    assert!(kinds(&app.item("SB-1.2", &p.staff).await).contains(&"behind".to_owned()));
    let (status, body) = app
        .post(
            "/items/SB-1.2/rerun",
            &p.staff,
            json!({ "station": "build", "feedback": "Take SB-1.1's fix." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let again = build(&app, &builder, "SB-1.2", API_PR_2).await;
    assert!(again.item.part_of.as_ref().unwrap().behind);
    assert_eq!(
        (
            again.station.model,
            again.station.effort,
            again.station.capped
        ),
        (upper.station.model, upper.station.effort, true),
        "a send back keeps the choice"
    );
    let part = app.item("SB-1.2", &p.staff).await;
    assert_eq!(part["part_of"]["behind"], false);
    assert!(kinds(&part).contains(&"caught_up".to_owned()));

    // SB-1.1 gets another commit before it merges: SB-1.2 is behind again.
    let (status, body) = webhook(
        &app,
        &p,
        "pull_request",
        pull_request(
            "synchronize",
            API_PR,
            "thrum/sb-1.1",
            "fix(profit): x",
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        app.item("SB-1.2", &p.staff).await["part_of"]["behind"],
        true
    );

    // SB-1.1 is merged: the merged wait is met, SB-1.2 now targets the default branch, and
    // without a GitHub token its pull request is left for staff to retarget.
    merged(&app, &p, API_PR, "thrum/sb-1.1").await;
    assert_eq!(app.item("SB-1.1", &p.staff).await["state"], "test");
    let note = app.item("SB-1.4", &p.staff).await;
    assert_eq!(note["blocked"], false);
    assert_eq!(stations_queued(&note), ["build"]);
    let part = app.item("SB-1.2", &p.staff).await;
    assert_eq!(part["part_of"]["base"], Value::Null);
    let skipped: Vec<&Value> = part["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "retarget_skipped")
        .collect();
    assert_eq!(skipped.len(), 1, "{part}");
    assert_eq!(skipped[0]["data"]["url"], API_PR_2);

    // SB-1.2 is merged in turn: a merged part is behind nothing.
    merged(&app, &p, API_PR_2, "thrum/sb-1.2").await;
    let part = app.item("SB-1.2", &p.staff).await;
    assert_eq!(part["state"], "test");
    assert_eq!(
        part["part_of"]["behind"], false,
        "a merged part is not behind"
    );

    // The next item is SB-2: parts never took a number from the counter.
    file(&app, &p, &p.reporter, "Release notes").await;
    let (_, staff_list) = app.get("/orgs/SB/items", &p.staff).await;
    assert_eq!(
        keys_of(&staff_list),
        ["SB-2", "SB-1"],
        "lists show items only, for staff too"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_change_a_wait_to_a_stack(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    let builder = pusher(&app, &p).await;
    accepted(&app, &p).await;
    app.post("/items/SB-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let parts = json!({ "parts": [
        { "title": "a", "repository": "api", "tasks": "- [ ] a" },
        { "title": "b", "repository": "api", "tasks": "- [ ] b", "after": [1] },
        { "title": "c", "repository": "api", "tasks": "- [ ] c", "after": [{ "part": 2, "wait": "stack" }] },
    ] });
    let (status, item) = app.post("/items/SB-1/parts", &p.staff, parts).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(keys_of(&item["parts"]), ["SB-1.1", "SB-1.2", "SB-1.3"]);
    assert_eq!(item["parts"][1]["waits"][0]["until"], "merged");
    build(&app, &builder, "SB-1.1", API_PR).await;
    assert_eq!(app.item("SB-1.2", &p.staff).await["blocked"], true);

    // A stack is between parts of one item, on one branch per repository.
    let (status, refused) = app
        .post(
            "/items/SB-1.3/blockers",
            &p.staff,
            json!({ "blocker": "SB-1.1", "until": "stack" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("already stacks on SB-1.2")
    );
    let (status, _) = app
        .post(
            "/items/SB-1/blockers",
            &p.staff,
            json!({ "blocker": "SB-1.1", "until": "stack" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // The merged wait becomes a stack: SB-1.1's build passed, so SB-1.2's starts.
    let (status, part) = app
        .post(
            "/items/SB-1.2/blockers",
            &p.staff,
            json!({ "blocker": "SB-1.1", "until": "stack" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{part}");
    assert_eq!(part["blocked_by"][0]["until"], "stack");
    assert_eq!(stations_queued(&part), ["build"]);
    let job = build(&app, &builder, "SB-1.2", API_PR_2).await;
    assert_eq!(base_of(&job, "api"), Some("thrum/sb-1.1".to_owned()));
}

/// GitHub as the history sync reads it: `pulls` answers the list, `merged` the pull
/// requests merged by then.
async fn github_api(github: &wiremock::MockServer, pulls: Value, times: Option<u64>) {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};
    let mock = Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pulls));
    match times {
        Some(n) => mock.up_to_n_times(n).mount(github).await,
        None => mock.mount(github).await,
    }
}

fn pull(number: u32, state: &str, merged: bool, head: &str) -> Value {
    let now = chrono::Utc::now().to_rfc3339();
    json!({
        "number": number, "html_url": format!("https://github.com/example/api/pull/{number}"),
        "title": "fix(profit): x", "user": { "login": "thrum" }, "state": state,
        "draft": false, "created_at": now, "updated_at": now,
        "merged_at": if merged { json!(now) } else { Value::Null },
        "closed_at": if state == "closed" { json!(now) } else { Value::Null },
        "head": { "sha": head },
    })
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_history_sync_moves_parts_and_retargets_the_stack_without_a_webhook(pool: PgPool) {
    use wiremock::matchers::{body_json, method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let github = MockServer::start().await;
    for number in [5, 7] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/example/api/pulls/{number}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "open", "commits": 1, "additions": 2, "deletions": 0,
                "base": { "ref": if number == 7 { "thrum/sb-1.1" } else { "main" },
                          "repo": { "default_branch": "main" } },
            })))
            .mount(&github)
            .await;
    }
    Mock::given(method("PATCH"))
        .and(path("/repos/example/api/pulls/7"))
        .and(body_json(json!({ "base": "main" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path_regex("^/repos/example/(api|web)/commits$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/web/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&github)
        .await;
    let uri = github.uri();
    let app = common::spawn_with(pool, move |c| {
        c.github_api = uri;
        c.vars
            .insert("THRUM_GITHUB_TOKEN".to_owned(), "gh-token".to_owned());
    })
    .await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    let builder = pusher(&app, &p).await;
    accepted(&app, &p).await;
    app.post("/items/SB-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let parts = json!({ "parts": [
        { "title": "a", "repository": "api", "tasks": "- [ ] a" },
        { "title": "b", "repository": "api", "tasks": "- [ ] b", "after": [{ "part": 1, "wait": "stack" }] },
    ] });
    let (status, item) = app.post("/items/SB-1/parts", &p.staff, parts).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    build(&app, &builder, "SB-1.1", API_PR).await;
    build(&app, &builder, "SB-1.2", API_PR_2).await;

    // The first read: SB-1.1's pull request is merged, SB-1.2's open for review.
    github_api(
        &github,
        json!([pull(7, "open", false, "b1"), pull(5, "closed", true, "a1")]),
        Some(1),
    )
    .await;
    let (status, synced) = app.post("/orgs/SB/history/sync", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{synced}");
    let lower = app.item("SB-1.1", &p.staff).await;
    assert_eq!(lower["state"], "test");
    let from_sync: Vec<&Value> = lower["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "forge")
        .collect();
    assert_eq!(from_sync.len(), 1, "{lower}");
    assert_eq!(from_sync[0]["data"]["via"], "sync");
    assert_eq!(from_sync[0]["data"]["event"], "pull_request.merged");
    let upper = app.item("SB-1.2", &p.staff).await;
    assert_eq!(upper["state"], "review");
    let retargeted: Vec<&Value> = upper["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "retargeted")
        .collect();
    assert_eq!(
        retargeted[0]["data"],
        json!({ "url": API_PR_2, "by": "SB-1.1", "from": "thrum/sb-1.1", "to": "main" })
    );
    assert_eq!(app.item("SB-1", &p.staff).await["state"], "build");

    // The next read: SB-1.2's is merged too, and the item follows its parts to Test. Reading
    // SB-1.1's merge again changes nothing.
    github_api(
        &github,
        json!([pull(7, "closed", true, "b1"), pull(5, "closed", true, "a1")]),
        None,
    )
    .await;
    app.post("/orgs/SB/history/sync", &p.staff, json!({})).await;
    assert_eq!(app.item("SB-1.2", &p.staff).await["state"], "test");
    let parent = app.item("SB-1", &p.staff).await;
    assert_eq!(parent["state"], "test", "every part is merged");
    assert_eq!(stations_queued(&parent), ["verify"]);
    app.post("/orgs/SB/history/sync", &p.staff, json!({})).await;
    let lower = app.item("SB-1.1", &p.staff).await;
    let forge_events = lower["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "forge")
        .count();
    assert_eq!(forge_events, 1, "the sync is idempotent");
    github.verify().await;
}
