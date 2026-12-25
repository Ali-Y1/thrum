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
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;

    // The spec splits AC-1: the web part waits for the api part to be merged.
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
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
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
    assert_eq!(parts[0]["key"], "AC-1.1");
    assert_eq!(parts[0]["repository"], "api");
    assert_eq!(
        (parts[0]["blocked"].clone(), parts[0]["working"].clone()),
        (json!(false), json!(true))
    );
    assert_eq!(parts[1]["key"], "AC-1.2");
    assert_eq!(
        (parts[1]["blocked"].clone(), parts[1]["working"].clone()),
        (json!(true), json!(false))
    );
    let web = app.item("AC-1.2", &p.staff).await;
    assert_eq!(web["state"], "build");
    assert_eq!(web["part_of"]["key"], "AC-1");
    assert_eq!(web["waiting"], json!({ "kind": "blocked", "on": null }));
    assert_eq!(
        web["needs_you"], false,
        "a link waits for another item, not a person"
    );
    assert_eq!(web["blocked_by"][0]["key"], "AC-1.1");
    assert_eq!(web["blocked_by"][0]["until"], "merged");
    assert!(!web["reruns"].as_array().unwrap().contains(&json!("build")));
    let (status, refused) = app
        .post(
            "/items/AC-1.2/claim",
            &p.staff,
            json!({ "station": "build" }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("AC-1.1 to be merged")
    );

    // Reporters see the item they filed, not the parts staff split it into.
    let (status, _) = app.get("/items/AC-1.1", &p.reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, list) = app.get("/orgs/AC/items", &p.reporter).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    // A part's conversation is its parent's.
    app.post(
        "/items/AC-1/messages",
        &p.reporter,
        json!({ "body": "XOF on both sides." }),
    )
    .await;
    let (_, said) = app.get("/items/AC-1.1/messages", &p.staff).await;
    assert_eq!(said["messages"][0]["body"], "XOF on both sides.");

    // The api part's build reads its share, the parent's plan and spec, and the conversation.
    let job = build(&app, &builder, "AC-1.1", API_PR).await;
    let share = job.item.part_of.as_ref().expect("a part");
    assert_eq!(share.parent.to_string(), "AC-1");
    assert_eq!(share.repository, "api");
    assert_eq!(share.siblings[0].key.to_string(), "AC-1.2");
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
    let parent = app.item("AC-1", &p.staff).await;
    assert_eq!(
        parent["state"], "build",
        "it stays in Build while its parts are built"
    );
    assert_eq!(
        parent["parts"][1]["after"],
        json!(["AC-1.1"]),
        "the graph's edge"
    );
    let (status, _) = app
        .post(
            "/items/AC-1/moves",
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
    reviewed(&app, &p, &builder, API_PR, "thrum/ac-1.1").await;
    let api = app.item("AC-1.1", &p.staff).await;
    assert_eq!(api["state"], "review");
    assert_eq!(
        api["waiting"],
        json!({ "kind": "merge", "on": "staff" }),
        "its check and review passed"
    );
    assert_eq!(api["needs_you"], true);
    // The parent follows its parts: its row waits for the merge, and the card needs staff.
    let parent = app.item("AC-1", &p.staff).await;
    assert_eq!(parent["state"], "build");
    assert_eq!(parent["waiting"], Value::Null);
    assert_eq!(parent["parts"][0]["waiting"]["kind"], "merge");
    assert_eq!(parent["parts"][0]["needs_you"], true);
    assert_eq!(
        parent["parts"][1]["waiting"],
        json!({ "kind": "blocked", "on": null })
    );
    assert_eq!(parent["parts"][1]["needs_you"], false);
    assert_eq!(parent["needs_you"], true);
    assert_eq!(app.item("AC-1", &p.reporter).await["needs_you"], false);
    merged(&app, &p, API_PR, "thrum/ac-1.1").await;
    let api = app.item("AC-1.1", &p.staff).await;
    assert_eq!(api["state"], "test");
    assert_eq!(
        stations_queued(&api),
        Vec::<String>::new(),
        "a part is tested with its parent"
    );
    let web = app.item("AC-1.2", &p.staff).await;
    assert_eq!(web["blocked"], false);
    assert_eq!(stations_queued(&web), ["build"]);
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "build");

    // A pull request naming the parent does not move it or link to it.
    build(&app, &builder, "AC-1.2", WEB_PR).await;
    let (_, forge) = webhook(
        &app,
        &p,
        "pull_request",
        pull_request(
            "opened",
            WEB_PR,
            "thrum/ac-1.2",
            "fix(invoice): AC-1 profit",
            false,
        ),
    )
    .await;
    let ignored: Vec<&Value> = forge["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["key"] == "AC-1")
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
    merged(&app, &p, WEB_PR, "thrum/ac-1.2").await;
    let parent = app.item("AC-1", &p.staff).await;
    assert_eq!(parent["state"], "test", "every part is merged");
    assert_eq!(stations_queued(&parent), ["verify"]);
    assert!(parent["links"].as_array().unwrap().is_empty());

    // The tester passes the parent; its parts ship with it. Staff close what shipped (a
    // release does it by its commits, tests/releases.rs), and the parent follows.
    let (status, shipped) = app
        .post("/items/AC-1/moves", &p.tester, json!({ "to": "ship" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{shipped}");
    assert_eq!(app.item("AC-1.1", &p.staff).await["state"], "ship");
    assert_eq!(app.item("AC-1.2", &p.staff).await["state"], "ship");
    for part in ["AC-1.1", "AC-1.2"] {
        let (status, body) = app
            .post(
                &format!("/items/{part}/moves"),
                &p.staff,
                json!({ "to": "close" }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let parent = app.item("AC-1", &p.staff).await;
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

/// A merge is never held up by a sibling's work, so a part that waits for its merge
/// makes its parent need staff while another part works; anything else of a part (a held
/// station) waits until nothing works on the parent or its parts, as an epic's row always said.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_part_waiting_for_its_merge_needs_staff_while_a_sibling_works(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    let builder = pusher(&app, &p).await;
    accepted(&app, &p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let (status, item) = app
        .post(
            "/items/AC-1/parts",
            &p.staff,
            json!({ "parts": [
                { "title": "calc-core profit", "repository": "api", "tasks": "- [ ] a" },
                { "title": "invoice table", "repository": "web", "tasks": "- [ ] b" },
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    build(&app, &builder, "AC-1.1", API_PR).await;
    // The web part's build runs, and keeps running.
    let web_build = lease(&app, &builder).await.expect("the web build");
    assert_eq!(web_build.job.item.key.to_string(), "AC-1.2");
    reviewed(&app, &p, &builder, API_PR, "thrum/ac-1.1").await;
    let (status, epic) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Profit", "body": "The goal.", "kind": "epic" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{epic}");
    let epic_key = epic["key"].as_str().unwrap().to_owned();
    let (status, body) = app
        .put("/items/AC-1/epic", &p.staff, json!({ "epic": epic_key }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let parent = app.item("AC-1", &p.staff).await;
    assert_eq!(parent["parts"][0]["waiting"]["kind"], "merge");
    assert_eq!(parent["parts"][0]["needs_you"], true);
    assert_eq!(parent["parts"][1]["working"], true);
    assert_eq!(
        parent["needs_you"], true,
        "the merge does not wait for the web part"
    );
    let epic = app.item(&epic_key, &p.staff).await;
    assert_eq!(
        epic["members"][0]["needs_you"], true,
        "the epic's row says the same"
    );
    assert_eq!(epic["progress"]["needs_you"], 1);
    let (_, list) = app.get("/orgs/AC/items", &p.staff).await;
    let card = list
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["key"] == "AC-1")
        .unwrap();
    assert_eq!(card["needs_you"], true);

    // Held instead, the api part waits until nothing works on the item: the parts rule.
    let (status, body) = app
        .post(
            "/items/AC-1.1/rerun",
            &p.staff,
            json!({ "station": "review" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    answer(
        &app,
        &p.runner,
        StationKind::Review,
        Verdict::Fail,
        "## Findings\nA major one.\n\n## Contracts\nBroken.",
    )
    .await;
    let parent = app.item("AC-1", &p.staff).await;
    assert_eq!(parent["parts"][0]["waiting"]["kind"], "held");
    assert_eq!(parent["parts"][0]["needs_you"], true);
    assert_eq!(parent["needs_you"], false, "the web part still works");
    let epic = app.item(&epic_key, &p.staff).await;
    assert_eq!(epic["members"][0]["needs_you"], false);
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
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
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
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");

    // Staff hold the api part in Spec: its queued build is cancelled.
    let (status, part1) = app
        .post(
            "/items/AC-1.1/moves",
            &p.staff,
            json!({ "to": "spec", "reason": "hold it" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{part1}");
    assert_eq!(part1["state"], "spec");
    assert_eq!(stations_queued(&part1), Vec::<String>::new());

    // The part has no spec of its own; its parent's approved spec lets it back into Build.
    let (status, part1) = app
        .post("/items/AC-1.1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{part1}");
    assert_eq!(part1["state"], "build");
    assert_eq!(stations_queued(&part1), vec!["build".to_owned()]);
    assert_eq!(
        app.item("AC-1", &p.staff).await["parts"]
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
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    // AC-1's case: the build did the api half and left the rest under Remaining.
    build(&app, &builder, "AC-1", API_PR).await;
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "build");

    let api = json!({ "title": "calc-core profit", "repository": "api", "tasks": "- [ ] item_profit",
                      "pull_request": API_PR });
    let web = json!({ "title": "invoice table", "repository": "web", "tasks": "- [ ] the column",
                      "after": [1] });
    let (status, _) = app
        .post(
            "/items/AC-1/parts",
            &p.reporter,
            json!({ "parts": [api, web] }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = app
        .post("/items/AC-1/parts", &p.staff, json!({ "parts": [web] }))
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
            "/items/AC-1/parts",
            &p.staff,
            json!({ "parts": [stranger, web] }),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a pull request AC-1 does not have"
    );

    let (status, item) = app
        .post(
            "/items/AC-1/parts",
            &p.staff,
            json!({ "parts": [api, web] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert!(
        item["links"].as_array().unwrap().is_empty(),
        "the part took the pull request"
    );
    let api = app.item("AC-1.1", &p.staff).await;
    assert_eq!(api["state"], "build");
    assert!(
        stations_queued(&api).is_empty(),
        "its build already ran on the item"
    );
    assert_eq!(api["links"][0]["url"], API_PR);
    let web = app.item("AC-1.2", &p.staff).await;
    assert_eq!(web["state"], "build");
    assert_eq!(web["blocked"], true);
    assert!(stations_queued(&web).is_empty());

    // A part is not split again, and waits for a sibling to be merged only.
    let (status, _) = app
        .post(
            "/items/AC-1.1/parts",
            &p.staff,
            json!({ "parts": [
            { "title": "a", "repository": "api", "tasks": "x" },
            { "title": "b", "repository": "api", "tasks": "y" } ] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, refused) = app
        .post(
            "/items/AC-1.2/blockers",
            &p.staff,
            json!({ "blocker": "AC-1.1", "until": "verified" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, _) = app
        .post(
            "/items/AC-1.1/blockers",
            &p.staff,
            json!({ "blocker": "AC-1", "until": "merged" }),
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
            "/items/AC-1.2/unblock",
            &p.staff,
            json!({ "blocker": "AC-1.1", "reason": " " }),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a reason is needed"
    );
    let (status, web) = app
        .post(
            "/items/AC-1.2/unblock",
            &p.staff,
            json!({ "blocker": "AC-1.1", "reason": "api#5 is merged" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{web}");
    assert_eq!(web["blocked"], false);
    assert_eq!(stations_queued(&web), ["build"]);
    assert!(kinds(&web).contains(&"unblocked".to_owned()));

    // Closing the parent closes its open parts with it.
    let (status, closed) = app
        .post(
            "/items/AC-1/moves",
            &p.staff,
            json!({ "to": "close", "reason": "Replaced by AC-9." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    for key in ["AC-1.1", "AC-1.2"] {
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
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(stations_queued(&item), ["build"]);
    file(&app, &p, &p.reporter, "Release notes").await;

    let (status, _) = app
        .post(
            "/items/AC-1/blockers",
            &p.reporter,
            json!({ "blocker": "AC-2", "until": "released" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, blocked) = app
        .post(
            "/items/AC-1/blockers",
            &p.staff,
            json!({ "blocker": "AC-2", "until": "released" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{blocked}");
    assert_eq!(blocked["blocked"], true);
    assert!(
        stations_queued(&blocked).is_empty(),
        "the build no one took is cancelled"
    );
    let (status, _) = app
        .post("/items/AC-1/claim", &p.staff, json!({ "station": "build" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    for (key, blocker) in [("AC-2", "AC-1"), ("AC-1", "AC-1"), ("AC-1", "AC-99")] {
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
    let (_, waiting) = app.get("/items/AC-2", &p.staff).await;
    assert_eq!(waiting["blocked"], false);

    let (status, free) = app
        .post(
            "/items/AC-1/unblock",
            &p.staff,
            json!({ "blocker": "AC-2", "reason": "Shipped another way." }),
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
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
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
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");

    // The parts are rows of AC-1, keyed by it; the org's counter is not used.
    let rows = item["parts"].as_array().unwrap();
    assert_eq!(
        keys_of(&item["parts"]),
        ["AC-1.1", "AC-1.2", "AC-1.3", "AC-1.4"]
    );
    let row = |n: usize, field: &str| rows[n][field].clone();
    assert_eq!(row(0, "branch"), "thrum/ac-1.1");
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
        json!([{ "key": "AC-1.1", "until": "stack", "reached": false }])
    );
    assert_eq!(
        row(2, "waits"),
        json!([{ "key": "AC-1.1", "until": "stack", "reached": true }]),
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
    let (_, insights) = app.get("/orgs/AC/insights?days=30", &p.staff).await;
    let open: i64 = insights["open"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["items"].as_i64().unwrap())
        .sum();
    assert_eq!(open, 1, "parts are not cards: {insights}");
    assert_eq!(insights["working"], 1, "AC-1 works through its parts");

    // Each part's build runs with what the spec asked for it, under the build's ceiling.
    let first = build(&app, &builder, "AC-1.1", API_PR).await;
    assert_eq!(first.schema, JobSchema::V3);
    assert_eq!(first.item.branch.as_deref(), Some("thrum/ac-1.1"));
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
    let web = build(&app, &builder, "AC-1.3", WEB_PR).await;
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
    // AC-1.1's build passed: AC-1.2 builds on its branch.
    let upper = build(&app, &builder, "AC-1.2", API_PR_2).await;
    assert_eq!(base_of(&upper, "api"), Some("thrum/ac-1.1".to_owned()));
    assert_eq!(base_of(&upper, "web"), None);
    assert_eq!(
        upper.item.blocked_by[0].until,
        thrum_protocol::WaitFor::Stack
    );
    assert_eq!(
        upper.item.part_of.as_ref().unwrap().stack,
        Some(StackPlace { index: 2, size: 2 })
    );
    let part = app.item("AC-1.2", &p.staff).await;
    assert_eq!(part["part_of"]["base"], "thrum/ac-1.1");
    assert_eq!(part["branch"], "thrum/ac-1.2");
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
    // `merged` still waits, though AC-1.1's build passed.
    let note = app.item("AC-1.4", &p.staff).await;
    assert_eq!(note["blocked"], true);
    assert!(stations_queued(&note).is_empty());
    let (status, _) = app
        .put(
            "/items/AC-1.2/thinking",
            &p.staff,
            json!({ "station": "verify", "effort": "low" }),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "verify runs on the item"
    );

    // New commits on AC-1.1's pull request: AC-1.2 is behind until its next build passes.
    let (status, body) = webhook(
        &app,
        &p,
        "pull_request",
        pull_request(
            "synchronize",
            API_PR,
            "thrum/ac-1.1",
            "fix(profit): x",
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parent = app.item("AC-1", &p.staff).await;
    let behind: Vec<bool> = parent["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["behind"].as_bool().unwrap())
        .collect();
    assert_eq!(behind, [false, true, false, false]);
    assert!(kinds(&app.item("AC-1.2", &p.staff).await).contains(&"behind".to_owned()));
    let (status, body) = app
        .post(
            "/items/AC-1.2/rerun",
            &p.staff,
            json!({ "station": "build", "feedback": "Take AC-1.1's fix." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let again = build(&app, &builder, "AC-1.2", API_PR_2).await;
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
    let part = app.item("AC-1.2", &p.staff).await;
    assert_eq!(part["part_of"]["behind"], false);
    assert!(kinds(&part).contains(&"caught_up".to_owned()));

    // AC-1.1 gets another commit before it merges: AC-1.2 is behind again.
    let (status, body) = webhook(
        &app,
        &p,
        "pull_request",
        pull_request(
            "synchronize",
            API_PR,
            "thrum/ac-1.1",
            "fix(profit): x",
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        app.item("AC-1.2", &p.staff).await["part_of"]["behind"],
        true
    );

    // AC-1.1 is merged: the merged wait is met, AC-1.2 now targets the default branch, and
    // without a GitHub token its pull request is left for staff to retarget.
    merged(&app, &p, API_PR, "thrum/ac-1.1").await;
    assert_eq!(app.item("AC-1.1", &p.staff).await["state"], "test");
    let note = app.item("AC-1.4", &p.staff).await;
    assert_eq!(note["blocked"], false);
    assert_eq!(stations_queued(&note), ["build"]);
    let part = app.item("AC-1.2", &p.staff).await;
    assert_eq!(part["part_of"]["base"], Value::Null);
    let skipped: Vec<&Value> = part["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "retarget_skipped")
        .collect();
    assert_eq!(skipped.len(), 1, "{part}");
    assert_eq!(skipped[0]["data"]["url"], API_PR_2);

    // AC-1.2 is merged in turn: a merged part is behind nothing.
    merged(&app, &p, API_PR_2, "thrum/ac-1.2").await;
    let part = app.item("AC-1.2", &p.staff).await;
    assert_eq!(part["state"], "test");
    assert_eq!(
        part["part_of"]["behind"], false,
        "a merged part is not behind"
    );

    // The next item is AC-2: parts never took a number from the counter.
    file(&app, &p, &p.reporter, "Release notes").await;
    let (_, staff_list) = app.get("/orgs/AC/items", &p.staff).await;
    assert_eq!(
        keys_of(&staff_list),
        ["AC-2", "AC-1"],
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
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let parts = json!({ "parts": [
        { "title": "a", "repository": "api", "tasks": "- [ ] a" },
        { "title": "b", "repository": "api", "tasks": "- [ ] b", "after": [1] },
        { "title": "c", "repository": "api", "tasks": "- [ ] c", "after": [{ "part": 2, "wait": "stack" }] },
    ] });
    let (status, item) = app.post("/items/AC-1/parts", &p.staff, parts).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(keys_of(&item["parts"]), ["AC-1.1", "AC-1.2", "AC-1.3"]);
    assert_eq!(item["parts"][1]["waits"][0]["until"], "merged");
    build(&app, &builder, "AC-1.1", API_PR).await;
    assert_eq!(app.item("AC-1.2", &p.staff).await["blocked"], true);

    // A stack is between parts of one item, on one branch per repository.
    let (status, refused) = app
        .post(
            "/items/AC-1.3/blockers",
            &p.staff,
            json!({ "blocker": "AC-1.1", "until": "stack" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("already stacks on AC-1.2")
    );
    let (status, _) = app
        .post(
            "/items/AC-1/blockers",
            &p.staff,
            json!({ "blocker": "AC-1.1", "until": "stack" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // The merged wait becomes a stack: AC-1.1's build passed, so AC-1.2's starts.
    let (status, part) = app
        .post(
            "/items/AC-1.2/blockers",
            &p.staff,
            json!({ "blocker": "AC-1.1", "until": "stack" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{part}");
    assert_eq!(part["blocked_by"][0]["until"], "stack");
    assert_eq!(stations_queued(&part), ["build"]);
    let job = build(&app, &builder, "AC-1.2", API_PR_2).await;
    assert_eq!(base_of(&job, "api"), Some("thrum/ac-1.1".to_owned()));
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
                "base": { "ref": if number == 7 { "thrum/ac-1.1" } else { "main" },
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
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let parts = json!({ "parts": [
        { "title": "a", "repository": "api", "tasks": "- [ ] a" },
        { "title": "b", "repository": "api", "tasks": "- [ ] b", "after": [{ "part": 1, "wait": "stack" }] },
    ] });
    let (status, item) = app.post("/items/AC-1/parts", &p.staff, parts).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    build(&app, &builder, "AC-1.1", API_PR).await;
    build(&app, &builder, "AC-1.2", API_PR_2).await;

    // The first read: AC-1.1's pull request is merged, AC-1.2's open for review.
    github_api(
        &github,
        json!([pull(7, "open", false, "b1"), pull(5, "closed", true, "a1")]),
        Some(1),
    )
    .await;
    let (status, synced) = app.post("/orgs/AC/history/sync", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{synced}");
    let lower = app.item("AC-1.1", &p.staff).await;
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
    let upper = app.item("AC-1.2", &p.staff).await;
    assert_eq!(upper["state"], "review");
    let retargeted: Vec<&Value> = upper["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "retargeted")
        .collect();
    assert_eq!(
        retargeted[0]["data"],
        json!({ "url": API_PR_2, "by": "AC-1.1", "from": "thrum/ac-1.1", "to": "main" })
    );
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "build");

    // The next read: AC-1.2's is merged too, and the item follows its parts to Test. Reading
    // AC-1.1's merge again changes nothing.
    github_api(
        &github,
        json!([pull(7, "closed", true, "b1"), pull(5, "closed", true, "a1")]),
        None,
    )
    .await;
    app.post("/orgs/AC/history/sync", &p.staff, json!({})).await;
    assert_eq!(app.item("AC-1.2", &p.staff).await["state"], "test");
    let parent = app.item("AC-1", &p.staff).await;
    assert_eq!(parent["state"], "test", "every part is merged");
    assert_eq!(stations_queued(&parent), ["verify"]);
    app.post("/orgs/AC/history/sync", &p.staff, json!({})).await;
    let lower = app.item("AC-1.1", &p.staff).await;
    let forge_events = lower["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "forge")
        .count();
    assert_eq!(forge_events, 1, "the sync is idempotent");
    github.verify().await;
}

// A plan or a spec says what its item's build waits for.

/// The queued or leased jobs of `key`, by station.
async fn open_jobs(app: &TestApp, key: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT j.station FROM jobs j JOIN items i ON i.id = j.item_id \
         WHERE i.key = $1 AND j.status IN ('queued', 'leased') ORDER BY j.created_at",
    )
    .bind(key)
    .fetch_all(&app.state.db)
    .await
    .unwrap()
}

fn wait(key: &str, until: thrum_protocol::Until, reason: &str) -> thrum_protocol::WaitAsk {
    thrum_protocol::WaitAsk {
        key: key.parse().unwrap(),
        until,
        reason: reason.to_owned(),
    }
}

/// Lease the `station` job of `key` on the plain runner and pass it, saying what the build
/// waits for.
async fn pass_with_waits(
    app: &TestApp,
    p: &Org,
    station: StationKind,
    key: &str,
    parts: Vec<PartPlan>,
    waits: Vec<thrum_protocol::WaitAsk>,
) {
    let leased = lease(app, &p.runner)
        .await
        .unwrap_or_else(|| panic!("a {station} job"));
    assert_eq!(leased.job.station.kind, station);
    assert_eq!(leased.job.item.key.to_string(), key);
    let body = match station {
        StationKind::Plan => PLAN_PASS,
        _ => SPEC_PASS,
    };
    let mut a = artifact(&leased.job, Verdict::Pass, body);
    a.schema = ArtifactSchema::V3;
    a.parts = parts;
    a.waits_for = waits;
    let (status, body) = submit(app, &leased, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn entries<'a>(item: &'a Value, kind: &str) -> Vec<&'a Value> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .collect()
}

/// AC-56's parts were built while AC-40, whose endpoint they extend, was not merged. Here
/// AC-2's plan says it waits for AC-1: the board makes the link for the agent and shows staff
/// who set it and why; approving the spec files the parts and builds none; merging AC-1 starts
/// the part that waits for nothing else.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_plan_says_what_the_build_waits_for_and_the_parts_wait_with_their_item(pool: PgPool) {
    use thrum_protocol::Until;
    let app = spawn(pool).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    let pusher = pusher(&app, &p).await;
    // AC-1 adds the hotel list. It stands in Build, its build queued: not merged.
    accepted(&app, &p).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");

    // AC-2 extends it, and its plan says so; a wait the board cannot apply is said, not fatal.
    file(&app, &p, &p.reporter, "Hotel list filters").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    let reason = "It extends the hotel list endpoint AC-1 adds.";
    pass_with_waits(
        &app,
        &p,
        StationKind::Plan,
        "AC-2",
        Vec::new(),
        vec![
            wait("AC-1", Until::Merged, reason),
            wait("AC-99", Until::Verified, "Its page."),
        ],
    )
    .await;
    let item = app.item("AC-2", &p.staff).await;
    assert_eq!(
        item["blocked_by"],
        json!([{
            "key": "AC-1", "title": "Totals outside the box", "state": "build",
            "until": "merged", "reached": false,
            "set_by": { "kind": "agent", "station": "plan" }, "reason": reason,
        }])
    );
    assert_eq!(item["blocked"], true);
    let blocked = entries(&item, "blocked");
    assert_eq!(blocked.len(), 1, "{item}");
    assert_eq!(blocked[0]["actor"]["kind"], "agent");
    let plan_id = entries(&item, "artifact")
        .iter()
        .find(|e| e["data"]["station"] == "plan")
        .unwrap()["data"]["artifact_id"]
        .clone();
    assert_eq!(
        blocked[0]["data"],
        json!({ "by": "AC-1", "until": "merged", "station": "plan",
                "artifact_id": plan_id, "reason": reason })
    );
    let refused = entries(&item, "wait_refused");
    assert_eq!(refused.len(), 1, "{item}");
    assert_eq!(
        refused[0]["data"],
        json!({ "by": "AC-99", "until": "verified", "station": "plan",
                "artifact_id": plan_id, "reason": "Its page.",
                "why": "no item AC-99 in this org" })
    );
    // Its reporter reads the bare link: who set it and why are staff's, and so are the entries.
    let theirs = app.item("AC-2", &p.reporter).await;
    assert_eq!(theirs["blocked_by"][0]["key"], "AC-1");
    assert!(theirs["blocked_by"][0].get("set_by").is_none(), "{theirs}");
    assert!(theirs["blocked_by"][0].get("reason").is_none(), "{theirs}");
    assert!(entries(&theirs, "blocked").is_empty(), "{theirs}");
    assert!(entries(&theirs, "wait_refused").is_empty(), "{theirs}");

    // Plan and spec go on. The spec splits the item and names no wait of its own: the plan's
    // stands. Approving it files the parts, and no build is queued.
    let (status, item) = app
        .post("/items/AC-2/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    pass_with_waits(
        &app,
        &p,
        StationKind::Spec,
        "AC-2",
        vec![part("API", "api", &[]), part("Web", "web", &[1])],
        Vec::new(),
    )
    .await;
    let (status, item) = app
        .post("/items/AC-2/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["blocked_by"][0]["set_by"]["station"], "plan");
    let parts: Vec<(&str, bool)> = item["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["key"].as_str().unwrap(), p["blocked"].as_bool().unwrap()))
        .collect();
    assert_eq!(parts, [("AC-2.1", true), ("AC-2.2", true)]);
    for key in ["AC-2", "AC-2.1", "AC-2.2"] {
        assert!(open_jobs(&app, key).await.is_empty(), "{key}");
    }
    // The part's page says what holds it, through its item; it is dropped there.
    let part = app.item("AC-2.1", &p.staff).await;
    assert_eq!(part["blocked"], true);
    assert_eq!(part["waiting"]["kind"], "blocked");
    assert_eq!(
        part["blocked_by"],
        json!([{
            "key": "AC-1", "title": "Totals outside the box", "state": "build",
            "until": "merged", "reached": false, "via": "AC-2",
            "set_by": { "kind": "agent", "station": "plan" }, "reason": reason,
        }])
    );
    // Taking its build into a session is refused with the reason.
    let (status, body) = app
        .post(
            "/items/AC-2.1/claim",
            &p.staff,
            json!({ "station": "build" }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["message"],
        "AC-2.1's build waits: it waits for AC-1 to be merged (it is build), as its item AC-2 \
         does. Drop the link once it is met (thrumctl unblock)."
    );

    // AC-1 is built, reviewed and merged: AC-2.1 starts; AC-2.2 waits for it, as its spec says.
    let api = "https://github.com/example/api/pull/5";
    build(&app, &pusher, "AC-1", api).await;
    reviewed(&app, &p, &pusher, api, "thrum/ac-1").await;
    assert!(open_jobs(&app, "AC-2.1").await.is_empty());
    merged(&app, &p, api, "thrum/ac-1").await;
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "test");
    assert_eq!(open_jobs(&app, "AC-2.1").await, ["build"]);
    assert!(open_jobs(&app, "AC-2.2").await.is_empty());
    let item = app.item("AC-2", &p.staff).await;
    assert_eq!(item["blocked_by"][0]["reached"], true);
    assert_eq!(item["blocked"], false);
    assert_eq!(item["parts"][0]["blocked"], false);
    assert_eq!(item["parts"][1]["blocked"], true, "it waits for AC-2.1");
}

/// A station's waits are its own: a later run of it replaces what its earlier runs declared,
/// never a link staff made or changed; and staff drop a station's link as any other, which
/// starts the builds it held.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_stations_waits_are_its_own_and_staff_drop_them_as_any_link(pool: PgPool) {
    use thrum_protocol::Until;
    let app = spawn(pool).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    // AC-1 and AC-2 wait in Plan and Spec; AC-3 says it builds on both.
    accepted(&app, &p).await;
    file(&app, &p, &p.reporter, "Hotel rates").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    file(&app, &p, &p.reporter, "Hotel list filters").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    pass_with_waits(
        &app,
        &p,
        StationKind::Plan,
        "AC-3",
        Vec::new(),
        vec![
            wait("AC-1", Until::Merged, "Its endpoint."),
            wait("AC-2", Until::Verified, "Its rates, on stage."),
        ],
    )
    .await;
    let waits = |item: &Value| -> Vec<(String, String, String)> {
        item["blocked_by"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| {
                (
                    w["key"].as_str().unwrap().to_owned(),
                    w["until"].as_str().unwrap().to_owned(),
                    w["set_by"]["kind"].as_str().unwrap_or("").to_owned(),
                )
            })
            .collect()
    };
    let agent = |key: &str, until: &str| (key.to_owned(), until.to_owned(), "agent".to_owned());
    let item = app.item("AC-3", &p.staff).await;
    assert_eq!(
        waits(&item),
        [agent("AC-1", "merged"), agent("AC-2", "verified")]
    );

    // Staff make AC-2's link their own (released, not verified), then send the plan back: it
    // no longer names AC-1, and names AC-2 as before.
    let (status, item) = app
        .post(
            "/items/AC-3/blockers",
            &p.staff,
            json!({ "blocker": "AC-2", "until": "released" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(
        item["blocked_by"][1]["set_by"],
        json!({ "kind": "staff", "name": "sam@board.example" })
    );
    assert!(item["blocked_by"][1].get("reason").is_none(), "{item}");
    let (status, body) = app
        .post(
            "/items/AC-3/rerun",
            &p.staff,
            json!({ "station": "plan", "feedback": "It does not need AC-1." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    pass_with_waits(&app, &p, StationKind::Plan, "AC-3", Vec::new(), Vec::new()).await;
    let item = app.item("AC-3", &p.staff).await;
    assert_eq!(
        waits(&item),
        [("AC-2".to_owned(), "released".to_owned(), "staff".to_owned())],
        "the plan's own wait is gone, staff's stands"
    );
    let dropped = entries(&item, "unblocked");
    assert_eq!(dropped.len(), 1, "{item}");
    assert_eq!(dropped[0]["actor"]["kind"], "agent");
    assert_eq!(dropped[0]["data"]["by"], "AC-1");
    assert_eq!(dropped[0]["data"]["station"], "plan");
    assert_eq!(dropped[0]["data"]["reason"], "the plan no longer names it");

    // The spec declares AC-1 again; the plan's later runs leave the spec's alone. Approved,
    // the build waits for both links.
    let (status, item) = app
        .post("/items/AC-3/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    pass_with_waits(
        &app,
        &p,
        StationKind::Spec,
        "AC-3",
        Vec::new(),
        vec![wait("AC-1", Until::Merged, "Its endpoint, after all.")],
    )
    .await;
    let (status, item) = app
        .post("/items/AC-3/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["waiting"]["kind"], "blocked");
    assert_eq!(item["blocked_by"][1]["set_by"]["station"], "spec");
    assert!(open_jobs(&app, "AC-3").await.is_empty());

    // Staff drop both, each with its reason: the build starts with the last.
    for (blocker, starts) in [("AC-2", false), ("AC-1", true)] {
        let (status, item) = app
            .post(
                "/items/AC-3/unblock",
                &p.staff,
                json!({ "blocker": blocker, "reason": "It is on main already." }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{item}");
        assert_eq!(open_jobs(&app, "AC-3").await.len(), usize::from(starts));
    }
    assert_eq!(open_jobs(&app, "AC-3").await, ["build"]);
    assert_eq!(app.item("AC-3", &p.staff).await["blocked_by"], json!([]));
}
