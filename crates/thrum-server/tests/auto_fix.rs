//! The review's fix loop: a failing review sends the item back to Build with its
//! blocking and major findings, the build's pass brings it back to Review, and after the
//! project's rounds the review holds it in Review for staff.

mod common;

use common::{Leased, Org, TestApp, accepted, artifact, lease, org, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{
    ArtifactSchema, AutoFix, Finding, LastReview, Link, LinkKind, PreviousFinding, PreviousStatus,
    PullRead, ReviewedHead, Severity, StationKind, Verdict, Verification, VerifyResult,
};
use uuid::Uuid;

const PR: &str = "https://github.com/example/api/pull/5";

async fn pusher(app: &TestApp, p: &Org) -> String {
    let (status, r) = app
        .post(
            &format!("/orgs/{}/runners", p.key),
            &p.staff,
            json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    r["token"].as_str().unwrap().to_owned()
}

async fn auto_fix(app: &TestApp, p: &Org, body: Value) -> Value {
    let (status, project) = app
        .call(
            reqwest::Method::PATCH,
            &format!("/orgs/{}/projects/main", p.key),
            &p.staff,
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{project}");
    project
}

fn timeline_of<'a>(item: &'a Value, kind: &str) -> Vec<&'a Value> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .collect()
}

fn pr() -> Link {
    Link {
        kind: LinkKind::PullRequest,
        url: PR.parse().unwrap(),
        title: None,
    }
}

/// Lease the next job `runner` may take, which must be `station`'s on AC-1.
async fn next(app: &TestApp, runner: &str, station: StationKind) -> Leased {
    let leased = lease(app, runner)
        .await
        .unwrap_or_else(|| panic!("a {station} job"));
    assert_eq!(leased.job.station.kind, station);
    assert_eq!(leased.job.item.key.to_string(), "AC-1");
    leased
}

async fn pass_build(app: &TestApp, runner: &str) -> Leased {
    let leased = next(app, runner, StationKind::Build).await;
    let mut built = artifact(
        &leased.job,
        Verdict::Pass,
        "## Changes\nDone.\n\n## Tests\n3 passed",
    );
    built.links.push(pr());
    let (status, body) = submit(app, &leased, &built).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    leased
}

async fn pass_check(app: &TestApp, runner: &str) {
    let leased = next(app, runner, StationKind::Check).await;
    let mut checked = artifact(
        &leased.job,
        Verdict::Pass,
        "## Gates\ncargo test: 3 passed\n\n## Diff summary\nOne file.",
    );
    checked.links.push(pr());
    let (status, body) = submit(app, &leased, &checked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn finding(severity: Severity, line: u32) -> Finding {
    Finding {
        severity,
        repository: None,
        file: "src/profit.rs".to_owned(),
        line: Some(line),
        locations: Vec::new(),
        problem: format!("A {severity} problem at line {line}."),
        fix: "Do the right thing.".to_owned(),
        verification: None,
    }
}

/// `finding` as the runner's verifier left it.
fn verified(severity: Severity, line: u32, result: VerifyResult) -> Finding {
    Finding {
        verification: Some(Verification {
            result,
            reason: format!("src/profit.rs:{line} shows it."),
        }),
        ..finding(severity, line)
    }
}

/// Answer the review job with `verdict` and `findings`, linking the review it posted.
async fn review(app: &TestApp, runner: &str, verdict: Verdict, findings: Vec<Finding>) -> Leased {
    review_reading(app, runner, verdict, findings, Vec::new()).await
}

/// `review`, recording the heads it read; in a fix round each previous finding is not fixed.
async fn review_reading(
    app: &TestApp,
    runner: &str,
    verdict: Verdict,
    findings: Vec<Finding>,
    pull_requests: Vec<PullRead>,
) -> Leased {
    let leased = next(app, runner, StationKind::Review).await;
    let mut body = match verdict {
        Verdict::NeedsHuman => "## Findings\nStill open.\n\n## Handover\nThe loop is spent.",
        _ => "## Findings\nListed.\n\n## Contracts\nUnchanged.",
    }
    .to_owned();
    let previous = leased
        .job
        .last_review
        .as_ref()
        .map_or(0, |l| l.findings.len() as u32);
    if previous > 0 {
        body.push_str("\n\n## Previous findings\nNone fixed yet.");
    }
    let mut a = artifact(&leased.job, verdict, &body);
    a.schema = ArtifactSchema::V3;
    a.findings = findings;
    a.pull_requests = pull_requests;
    a.previous_findings = (1..=previous)
        .map(|finding| PreviousFinding {
            finding,
            status: PreviousStatus::NotFixed,
            reason: Some("The line is as it was.".to_owned()),
        })
        .collect();
    a.links.push(Link {
        kind: LinkKind::Other,
        url: format!(
            "{PR}#pullrequestreview-{}",
            leased.job.id.as_u128() % 10_000
        )
        .parse()
        .unwrap(),
        title: Some("GitHub review of example/api#5".to_owned()),
    });
    let (status, body) = submit(app, &leased, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    leased
}

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn read_of_pr() -> PullRead {
    PullRead {
        url: PR.parse().unwrap(),
        repository: "api".to_owned(),
        head_sha: HEAD.to_owned(),
        base: "main".to_owned(),
        contract_files: None,
    }
}

/// The review artifact the item's latest auto-fix round names.
async fn round_artifact(app: &TestApp, p: &Org) -> Uuid {
    let item = app.item("AC-1", &p.staff).await;
    let moved = timeline_of(&item, "moved");
    let round = moved
        .iter()
        .rev()
        .find(|e| e["data"]["to"] == "build" && e["data"]["auto_fix"].is_object())
        .expect("a round");
    round["data"]["auto_fix"]["artifact_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

/// AC-1 in Review with its check passed and its review queued: built with a pull request,
/// moved to Review by staff (as the forge does on `ready_for_review`).
async fn in_review(app: &TestApp, p: &Org, builder: &str) {
    accepted(app, p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    pass_build(app, builder).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "review" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    pass_check(app, builder).await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_blocking_finding_sends_the_item_back_to_build_with_it(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    let project = auto_fix(&app, &p, json!({ "auto_fix": true })).await;
    assert_eq!(project["auto_fix"], true);
    assert_eq!(project["auto_fix_max_rounds"], 3);
    in_review(&app, &p, &builder).await;

    let leased = review(
        &app,
        &p.runner,
        Verdict::Fail,
        vec![finding(Severity::Major, 12), finding(Severity::Nit, 3)],
    )
    .await;
    assert_eq!(
        leased.job.auto_fix,
        Some(AutoFix {
            rounds: 0,
            max_rounds: 3
        })
    );
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "build");
    let moved = timeline_of(&item, "moved");
    let last = moved.last().unwrap();
    assert_eq!(last["actor"]["kind"], "system");
    assert_eq!(last["data"]["from"], "review");
    assert_eq!(last["data"]["to"], "build");
    assert_eq!(last["data"]["auto_fix"]["round"], 1);
    assert_eq!(last["data"]["auto_fix"]["max_rounds"], 3);
    assert_eq!(last["data"]["auto_fix"]["findings"], 1);
    // The review on GitHub is a link of the item.
    let reviews: Vec<&str> = item["links"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["kind"] == "other")
        .map(|l| l["url"].as_str().unwrap())
        .collect();
    assert_eq!(reviews.len(), 1);
    assert!(reviews[0].starts_with(&format!("{PR}#pullrequestreview-")));

    // The build runs again with the blocking and major findings as its feedback.
    let build = next(&app, &builder, StationKind::Build).await;
    let feedback = build.job.feedback.clone().unwrap();
    assert!(feedback.contains("fix round 1 of 3"), "{feedback}");
    assert!(
        feedback.contains(
            "- [major] src/profit.rs:12: A major problem at line 12. Fix: Do the right thing."
        ),
        "{feedback}"
    );
    assert!(!feedback.contains("[nit]"), "advice stays on GitHub");
    assert!(feedback.contains(reviews[0]), "{feedback}");
    assert_eq!(build.job.auto_fix, None, "only a review carries it");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_passing_build_on_a_ready_pull_request_returns_to_review(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    auto_fix(&app, &p, json!({ "auto_fix": true })).await;
    in_review(&app, &p, &builder).await;
    review(
        &app,
        &p.runner,
        Verdict::Fail,
        vec![finding(Severity::Blocking, 7)],
    )
    .await;
    pass_build(&app, &builder).await;

    // No ready_for_review comes: the pull request already is. The board moves it itself.
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    let moved = timeline_of(&item, "moved");
    let last = moved.last().unwrap();
    assert_eq!(last["actor"]["kind"], "system");
    assert_eq!(
        last["data"],
        json!({ "from": "build", "to": "review", "auto_fix": { "round": 1 } })
    );
    // The check runs first again, then the review, which knows a round is used.
    pass_check(&app, &builder).await;
    let again = review(&app, &p.runner, Verdict::Pass, vec![]).await;
    assert_eq!(
        again.job.auto_fix,
        Some(AutoFix {
            rounds: 1,
            max_rounds: 3
        })
    );
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "review");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn minor_and_nit_findings_pass_and_move_nothing(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    auto_fix(&app, &p, json!({ "auto_fix": true })).await;
    in_review(&app, &p, &builder).await;
    review(
        &app,
        &p.runner,
        Verdict::Pass,
        vec![finding(Severity::Minor, 4), finding(Severity::Nit, 9)],
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review", "it waits for the merge");
    assert_eq!(item["waiting"], json!({ "kind": "merge", "on": "staff" }));
    assert_eq!(item["needs_you"], true, "staff merge it");
    assert!(lease(&app, &builder).await.is_none(), "no build runs");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn after_the_last_round_the_review_holds_the_item_for_staff(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    auto_fix(
        &app,
        &p,
        json!({ "auto_fix": true, "auto_fix_max_rounds": 3 }),
    )
    .await;
    in_review(&app, &p, &builder).await;
    for round in 0..3 {
        let leased = review(
            &app,
            &p.runner,
            Verdict::Fail,
            vec![finding(Severity::Major, 12)],
        )
        .await;
        assert_eq!(leased.job.auto_fix.unwrap().rounds, round);
        assert_eq!(leased.job.last_review.is_some(), round > 0);
        assert_eq!(app.item("AC-1", &p.staff).await["state"], "build");
        pass_build(&app, &builder).await;
        assert_eq!(app.item("AC-1", &p.staff).await["state"], "review");
        pass_check(&app, &builder).await;
    }

    // The fourth review: the loop is spent, so the runner answers needs_human.
    let last = review(
        &app,
        &p.runner,
        Verdict::NeedsHuman,
        vec![finding(Severity::Major, 12), finding(Severity::Minor, 2)],
    )
    .await;
    assert_eq!(
        last.job.auto_fix,
        Some(AutoFix {
            rounds: 3,
            max_rounds: 3
        })
    );
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(
        item["waiting"],
        json!({ "kind": "held", "station": "review", "verdict": "needs_human", "on": "staff" })
    );
    let spent = timeline_of(&item, "auto_fix_exhausted");
    assert_eq!(spent.len(), 1);
    assert_eq!(spent[0]["data"]["rounds"], 3);
    assert_eq!(
        spent[0]["data"]["findings"],
        json!([{ "severity": "major", "file": "src/profit.rs", "line": 12,
                 "problem": "A major problem at line 12.", "fix": "Do the right thing." }])
    );
    // Plan → Spec → Build → Review by people, then three rounds there and back.
    assert_eq!(
        timeline_of(&item, "moved").len(),
        3 + 3 * 2,
        "no fourth round"
    );
    assert!(lease(&app, &builder).await.is_none(), "no build runs");

    let (status, body) = app
        .post(
            "/items/AC-1/rerun",
            &p.staff,
            json!({ "station": "review", "feedback": "Look again at line 12." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Staff sending the review back starts the count again.
    let fresh = review(
        &app,
        &p.runner,
        Verdict::Fail,
        vec![finding(Severity::Major, 12)],
    )
    .await;
    assert_eq!(
        fresh.job.auto_fix,
        Some(AutoFix {
            rounds: 0,
            max_rounds: 3
        })
    );
    assert_eq!(fresh.job.last_review, None, "nor the last round's review");
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "build");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_auto_fix_a_failing_review_holds_the_item_as_before(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    let (_, projects) = app.get("/orgs/AC/projects", &p.staff).await;
    assert_eq!(projects[0]["auto_fix"], false, "off by default");
    in_review(&app, &p, &builder).await;
    let leased = review(
        &app,
        &p.runner,
        Verdict::Fail,
        vec![finding(Severity::Blocking, 1)],
    )
    .await;
    assert_eq!(leased.job.auto_fix, None);
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(
        item["waiting"],
        json!({ "kind": "held", "station": "review", "verdict": "fail", "on": "staff" })
    );
    assert!(lease(&app, &builder).await.is_none(), "no build runs");
    assert!(timeline_of(&item, "auto_fix_exhausted").is_empty());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_build_staff_moved_back_waits_for_the_forge_as_before(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    auto_fix(&app, &p, json!({ "auto_fix": true })).await;
    in_review(&app, &p, &builder).await;
    review(&app, &p.runner, Verdict::Pass, vec![]).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    pass_build(&app, &builder).await;
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "build");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_rounds_are_one_to_ten(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    for bad in [0, 11] {
        let (status, body) = app
            .call(
                reqwest::Method::PATCH,
                "/orgs/AC/projects/main",
                &p.staff,
                Some(json!({ "auto_fix_max_rounds": bad })),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(
            body["details"],
            json!([format!("auto_fix_max_rounds is {bad}; between 1 and 10")])
        );
    }
    let project = auto_fix(&app, &p, json!({ "auto_fix_max_rounds": 5 })).await;
    assert_eq!(project["auto_fix"], false);
    assert_eq!(project["auto_fix_max_rounds"], 5);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn each_part_loops_on_its_own_pull_request(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    auto_fix(&app, &p, json!({ "auto_fix": true })).await;
    for name in ["api", "web"] {
        let (status, body) = app
            .post(
                "/orgs/AC/projects/main/repositories",
                &p.staff,
                json!({ "name": name, "url": format!("https://github.com/example/{name}") }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    accepted(&app, &p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let parts = json!({ "parts": [
        { "title": "api", "repository": "api", "tasks": "- [ ] api" },
        { "title": "web", "repository": "web", "tasks": "- [ ] web" },
    ] });
    let (status, item) = app.post("/items/AC-1/parts", &p.staff, parts).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    for (key, url) in [
        ("AC-1.1", PR),
        ("AC-1.2", "https://github.com/example/web/pull/6"),
    ] {
        let leased = lease(&app, &builder).await.expect("a build");
        assert_eq!(leased.job.item.key.to_string(), key);
        let mut built = artifact(
            &leased.job,
            Verdict::Pass,
            "## Changes\nx\n\n## Tests\n1 passed",
        );
        built.links.push(Link {
            kind: LinkKind::PullRequest,
            url: url.parse().unwrap(),
            title: None,
        });
        let (status, body) = submit(&app, &leased, &built).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = app
            .post(
                &format!("/items/{key}/moves"),
                &p.staff,
                json!({ "to": "review" }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    // Both checks pass, then AC-1.1's review fails and AC-1.2's passes.
    for _ in 0..2 {
        let leased = lease(&app, &builder).await.expect("a check");
        assert_eq!(leased.job.station.kind, StationKind::Check);
        let mut checked = artifact(
            &leased.job,
            Verdict::Pass,
            "## Gates\nok\n\n## Diff summary\nx",
        );
        checked.links = leased.job.item.links.clone();
        let (status, body) = submit(&app, &leased, &checked).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    for _ in 0..2 {
        let leased = lease(&app, &p.runner).await.expect("a review");
        assert_eq!(leased.job.station.kind, StationKind::Review);
        let api = leased.job.item.key.to_string() == "AC-1.1";
        let (verdict, findings) = if api {
            (Verdict::Fail, vec![finding(Severity::Major, 2)])
        } else {
            (Verdict::Pass, vec![finding(Severity::Nit, 2)])
        };
        let body = "## Findings\nx\n\n## Contracts\ny";
        let mut a = artifact(&leased.job, verdict, body);
        a.findings = findings;
        let (status, body) = submit(&app, &leased, &a).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    assert_eq!(app.item("AC-1.1", &p.staff).await["state"], "build");
    assert_eq!(app.item("AC-1.2", &p.staff).await["state"], "review");
    let build = lease(&app, &builder).await.expect("the part's build");
    assert_eq!(build.job.item.key.to_string(), "AC-1.1");
    assert!(
        build
            .job
            .feedback
            .unwrap()
            .contains("[major] src/profit.rs:2")
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn only_a_confirmed_finding_goes_back_to_build(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    auto_fix(&app, &p, json!({ "auto_fix": true })).await;
    in_review(&app, &p, &builder).await;
    review(
        &app,
        &p.runner,
        Verdict::Fail,
        vec![
            verified(Severity::Major, 12, VerifyResult::Confirmed),
            verified(Severity::Blocking, 20, VerifyResult::Rejected),
            verified(Severity::Major, 30, VerifyResult::Plausible),
        ],
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "build");
    let moved = timeline_of(&item, "moved");
    assert_eq!(moved.last().unwrap()["data"]["auto_fix"]["findings"], 1);
    let build = next(&app, &builder, StationKind::Build).await;
    let feedback = build.job.feedback.clone().unwrap();
    assert!(
        feedback.contains("- [major] src/profit.rs:12: A major problem at line 12."),
        "{feedback}"
    );
    assert!(
        !feedback.contains("line 20"),
        "a rejected one is not sent: {feedback}"
    );
    assert!(
        !feedback.contains("line 30"),
        "nor a plausible one: {feedback}"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_pass_over_unconfirmed_findings_moves_nothing(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    auto_fix(&app, &p, json!({ "auto_fix": true })).await;
    in_review(&app, &p, &builder).await;
    review(
        &app,
        &p.runner,
        Verdict::Pass,
        vec![
            verified(Severity::Blocking, 20, VerifyResult::Rejected),
            verified(Severity::Major, 30, VerifyResult::Plausible),
        ],
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review", "it waits for the merge");
    assert_eq!(item["waiting"], json!({ "kind": "merge", "on": "staff" }));
    assert!(lease(&app, &builder).await.is_none(), "no build runs");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_spent_loop_records_only_the_findings_that_count(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    auto_fix(
        &app,
        &p,
        json!({ "auto_fix": true, "auto_fix_max_rounds": 1 }),
    )
    .await;
    in_review(&app, &p, &builder).await;
    review(
        &app,
        &p.runner,
        Verdict::Fail,
        vec![finding(Severity::Major, 12)],
    )
    .await;
    pass_build(&app, &builder).await;
    pass_check(&app, &builder).await;
    review(
        &app,
        &p.runner,
        Verdict::NeedsHuman,
        vec![
            verified(Severity::Major, 12, VerifyResult::Confirmed),
            verified(Severity::Blocking, 20, VerifyResult::Rejected),
        ],
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    let spent = timeline_of(&item, "auto_fix_exhausted");
    assert_eq!(spent.len(), 1);
    assert_eq!(
        spent[0]["data"]["findings"],
        json!([{ "severity": "major", "file": "src/profit.rs", "line": 12,
                 "problem": "A major problem at line 12.", "fix": "Do the right thing.",
                 "verification": { "result": "confirmed",
                                   "reason": "src/profit.rs:12 shows it." } }])
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_may_not_verify_its_own_findings(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    in_review(&app, &p, &builder).await;
    let leased = next(&app, &p.runner, StationKind::Review).await;
    let mut a = artifact(
        &leased.job,
        Verdict::Pass,
        "## Findings\nListed.\n\n## Contracts\nUnchanged.",
    );
    a.schema = ArtifactSchema::V3;
    a.runner.kind = thrum_protocol::RunnerKind::Session;
    a.findings = vec![verified(Severity::Major, 12, VerifyResult::Rejected)];
    let (status, body) = submit(&app, &leased, &a).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.to_string()
            .contains("only the runner's verifier sets a finding's verification"),
        "{body}"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_claimed_job_may_not_verify_its_findings_whatever_runner_it_names(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    in_review(&app, &p, &builder).await;
    let (status, claimed) = app
        .post(
            "/items/AC-1/claim",
            &p.staff,
            json!({ "station": "review" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{claimed}");
    let leased = Leased {
        job: serde_json::from_value(claimed["job"].clone()).unwrap(),
        token: claimed["job_token"].as_str().unwrap().to_owned(),
    };
    let mut a = artifact(
        &leased.job,
        Verdict::Pass,
        "## Findings\nListed.\n\n## Contracts\nUnchanged.",
    );
    a.schema = ArtifactSchema::V3;
    a.findings = vec![verified(Severity::Major, 12, VerifyResult::Rejected)];
    let (status, body) = submit(&app, &leased, &a).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.to_string()
            .contains("this job is a person's session's"),
        "{body}"
    );
    // Without the verification the same answer counts its finding and fails.
    a.findings[0].verification = None;
    a.verdict = Verdict::Fail;
    let (status, body) = submit(&app, &leased, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_fix_rounds_review_carries_the_last_reviews_findings_and_heads(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    auto_fix(&app, &p, json!({ "auto_fix": true })).await;
    in_review(&app, &p, &builder).await;
    let confirmed = verified(Severity::Major, 12, VerifyResult::Confirmed);
    let rejected = verified(Severity::Blocking, 20, VerifyResult::Rejected);
    let plausible = verified(Severity::Major, 30, VerifyResult::Plausible);
    let nit = finding(Severity::Nit, 3);
    let first = review_reading(
        &app,
        &p.runner,
        Verdict::Fail,
        vec![confirmed.clone(), rejected, plausible.clone(), nit.clone()],
        vec![read_of_pr()],
    )
    .await;
    assert_eq!(first.job.last_review, None, "round 1 has none");
    let round_one = round_artifact(&app, &p).await;
    pass_build(&app, &builder).await;
    pass_check(&app, &builder).await;

    let second = review(&app, &p.runner, Verdict::Pass, vec![]).await;
    assert_eq!(second.job.auto_fix.unwrap().rounds, 1);
    assert_eq!(
        second.job.last_review,
        Some(LastReview {
            artifact_id: round_one,
            findings: vec![confirmed, plausible, nit],
            heads: vec![ReviewedHead {
                url: PR.parse().unwrap(),
                repository: "api".to_owned(),
                head_sha: HEAD.to_owned(),
            }],
        }),
        "every severity, the rejected one left out, the plausible one with its verification"
    );
    assert_eq!(second.job.validate(), Ok(()));
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "review");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_round_one_without_heads_gives_its_findings_alone(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    auto_fix(&app, &p, json!({ "auto_fix": true })).await;
    in_review(&app, &p, &builder).await;
    review(
        &app,
        &p.runner,
        Verdict::Fail,
        vec![finding(Severity::Blocking, 7)],
    )
    .await;
    let round_one = round_artifact(&app, &p).await;
    pass_build(&app, &builder).await;
    pass_check(&app, &builder).await;
    let second = review(&app, &p.runner, Verdict::Pass, vec![]).await;
    assert_eq!(
        second.job.last_review,
        Some(LastReview {
            artifact_id: round_one,
            findings: vec![finding(Severity::Blocking, 7)],
            heads: Vec::new(),
        })
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_round_after_auto_fix_is_turned_off_carries_no_last_review(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    auto_fix(&app, &p, json!({ "auto_fix": true })).await;
    in_review(&app, &p, &builder).await;
    review_reading(
        &app,
        &p.runner,
        Verdict::Fail,
        vec![finding(Severity::Major, 12)],
        vec![read_of_pr()],
    )
    .await;
    auto_fix(&app, &p, json!({ "auto_fix": false })).await;
    pass_build(&app, &builder).await;
    pass_check(&app, &builder).await;
    let second = review(&app, &p.runner, Verdict::Pass, vec![]).await;
    assert_eq!(second.job.auto_fix, None);
    assert_eq!(second.job.last_review, None);
}
