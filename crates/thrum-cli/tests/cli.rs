//! thrumctl against a real board: an item goes from Plan to Build with every station answered
//! from "a session", and no runner at all.

use std::path::PathBuf;

use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_cli::{Answer, Api, Config};
use thrum_protocol::{LinkKind, Verdict};
use thrum_server::{AppState, Config as BoardConfig, router};
use uuid::Uuid;

async fn board(pool: PgPool) -> (String, PathBuf) {
    board_with(pool, |_| {}).await
}

async fn board_with(pool: PgPool, tune: impl FnOnce(&mut BoardConfig)) -> (String, PathBuf) {
    let dir = std::env::temp_dir().join(format!("thrum-cli-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = BoardConfig::for_tests(dir.join("files"));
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
        "kim@example.com",
        "Kim",
        Some("admin-password"),
        true,
    )
    .await
    .unwrap();
    // The test pools of one binary share twenty connections: give this one back.
    drop(conn);
    (url, dir)
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_plans_specifies_and_builds_without_a_runner(pool: PgPool) {
    let (url, dir) = board(pool).await;
    assert!(
        thrum_cli::login(&url, "kim@example.com", "wrong")
            .await
            .is_err()
    );
    let config: Config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    let space = api
        .post("/orgs/AC/spaces", json!({ "name": "Acme" }))
        .await
        .unwrap();
    api.post(
        "/orgs/AC/items",
        json!({ "title": "Totals overflow", "body": "On the statement.", "kind": "bug",
                "space_id": space["id"] }),
    )
    .await
    .unwrap();

    // Talk on it, with a screenshot.
    let shot = dir.join("totals.png");
    std::fs::write(&shot, b"\x89PNG").unwrap();
    thrum_cli::say(&api, "AC-1", "Here is how it looks.", &[shot])
        .await
        .unwrap();

    let answer = |verdict, body: &str, links: Vec<thrum_protocol::Link>| Answer {
        verdict,
        summary: "Done in a session.".to_owned(),
        body: body.to_owned(),
        links,
        parts: Vec::new(),
        model: Some("opus".to_owned()),
        next: None,
        decisions: Vec::new(),
        findings: Vec::new(),
        duplicate_of: None,
    };

    // The plan, in this session.
    let plan_dir = dir.join("plan");
    let prompt = thrum_cli::claim(&config, "AC-1", "plan", &plan_dir)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(&prompt).unwrap();
    assert!(brief.contains("You are the plan station of thrum, working on item AC-1"));
    assert!(brief.contains("Here is how it looks."));
    assert!(brief.contains("thrumctl submit"));
    assert!(plan_dir.join("attachments").read_dir().unwrap().count() == 1);
    let shown = thrum_cli::board(&api, Some("ac"), false, &Default::default())
        .await
        .unwrap();
    assert!(
        shown.contains("plan running in Kim's Claude Code"),
        "{shown}"
    );
    // A malformed answer never leaves.
    let err = thrum_cli::submit(
        &plan_dir,
        &config,
        answer(Verdict::Pass, "## Approach\nonly", vec![]),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("lacks the sections"), "{err}");
    thrum_cli::submit(
        &plan_dir,
        &config,
        answer(
            Verdict::Pass,
            "## Approach\nGrow it.\n## Files\na\n## Risks\nnone\n## Size\nS",
            vec![],
        ),
    )
    .await
    .unwrap();
    assert!(thrum_cli::approve(&api, "AC-1").await.unwrap()["state"] == "spec");

    // The spec the board queued on approval, then the build.
    let spec_dir = dir.join("spec");
    thrum_cli::claim(&config, "AC-1", "spec", &spec_dir)
        .await
        .unwrap();
    thrum_cli::submit(
        &spec_dir,
        &config,
        answer(
            Verdict::Pass,
            "## Why\nW\n## Requirements\n- Given a, when b, then c\n## Design\nD\n## Tasks\n- [ ] t\n## Verification\nV",
            vec![],
        ),
    )
    .await
    .unwrap();
    assert!(thrum_cli::approve(&api, "AC-1").await.unwrap()["state"] == "build");
    let build_dir = dir.join("build");
    thrum_cli::claim(&config, "AC-1", "build", &build_dir)
        .await
        .unwrap();
    assert!(
        std::fs::read_to_string(build_dir.join("spec.md"))
            .unwrap()
            .contains("## Requirements")
    );
    thrum_cli::heartbeat(&build_dir, &config).await.unwrap();
    let pr = thrum_cli::parse_link("pull_request=https://github.com/acme/app/pull/4").unwrap();
    assert_eq!(pr.kind, LinkKind::PullRequest);
    let flags = thrum_cli::submit(
        &build_dir,
        &config,
        answer(
            Verdict::Pass,
            "## Changes\nThe box.\n## Tests\ncargo test: 3 passed",
            vec![pr],
        ),
    )
    .await
    .unwrap();
    assert!(flags.is_empty(), "{flags:?}");
    assert!(
        !build_dir.join("claim.json").exists(),
        "the token goes with the answer"
    );

    let item: Value = api.get("/items/AC-1").await.unwrap();
    assert_eq!(item["state"], "build");
    assert_eq!(
        item["links"][0]["url"],
        "https://github.com/acme/app/pull/4"
    );
    let text = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(text.contains("- State: Build"), "{text}");
    assert!(text.contains("attached totals.png (image/png)"), "{text}");
    let build = item["stations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["station"] == "build")
        .unwrap();
    let artifact = api
        .get(&format!(
            "/artifacts/{}",
            build["artifact_id"].as_str().unwrap()
        ))
        .await
        .unwrap();
    assert_eq!(artifact["runner"]["kind"], "session");
    assert_eq!(artifact["runner"]["id"], "kim@example.com");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_spec_splits_the_item_and_the_parts_wait_their_turn(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config: Config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    for name in ["api", "web"] {
        api.post(
            "/orgs/AC/projects/main/repositories",
            json!({ "name": name, "url": format!("https://github.com/acme/{name}") }),
        )
        .await
        .unwrap();
    }
    let space = api
        .post("/orgs/AC/spaces", json!({ "name": "Acme" }))
        .await
        .unwrap();
    api.post(
        "/orgs/AC/items",
        json!({ "title": "Profit in XOF", "body": "Both sides are XOF.", "kind": "bug",
                "space_id": space["id"] }),
    )
    .await
    .unwrap();
    let answer = |body: &str, parts: Vec<thrum_protocol::PartPlan>| Answer {
        verdict: Verdict::Pass,
        summary: "Done in a session.".to_owned(),
        body: body.to_owned(),
        links: Vec::new(),
        parts,
        model: None,
        next: None,
        decisions: Vec::new(),
        findings: Vec::new(),
        duplicate_of: None,
    };
    let plan_dir = dir.join("plan");
    thrum_cli::claim(&config, "AC-1", "plan", &plan_dir)
        .await
        .unwrap();
    thrum_cli::submit(
        &plan_dir,
        &config,
        answer(
            "## Approach\nA\n## Files\nF\n## Risks\nR\n## Size\nM",
            vec![],
        ),
    )
    .await
    .unwrap();
    thrum_cli::approve(&api, "AC-1").await.unwrap();

    // The spec's brief offers the parts file; the parts come from one.
    let spec_dir = dir.join("spec");
    let prompt = thrum_cli::claim(&config, "AC-1", "spec", &spec_dir)
        .await
        .unwrap();
    assert!(
        std::fs::read_to_string(prompt)
            .unwrap()
            .contains("--parts-file")
    );
    let parts_file = dir.join("parts.json");
    std::fs::write(
        &parts_file,
        r#"[{"title": "calc-core profit", "repository": "api", "tasks": "- [ ] function"},
            {"title": "invoice table", "repository": "web", "tasks": "- [ ] table", "after": [1]}]"#,
    )
    .unwrap();
    // A bare number in `after` waits for a merge, as it did in v2.
    let parts = thrum_cli::plan_parts(thrum_cli::read_parts(&parts_file).unwrap()).unwrap();
    thrum_cli::submit(
        &spec_dir,
        &config,
        answer(
            "## Why\nW\n## Requirements\n- Given a, when b, then c\n## Design\nD\n## Tasks\n- [ ] t\n## Verification\nV",
            parts,
        ),
    )
    .await
    .unwrap();
    thrum_cli::approve(&api, "AC-1").await.unwrap();

    let parent = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(parent.contains("## Parts"), "{parent}");
    assert!(
        parent.contains("- AC-1.2 [web 1/1] invoice table · Build · waits for AC-1.1 (merged)"),
        "{parent}"
    );
    let shown = thrum_cli::board(&api, Some("AC"), false, &Default::default())
        .await
        .unwrap();
    assert!(
        shown.contains("- AC-1 Profit in XOF [bug · main]\n"),
        "{shown}"
    );
    // Parts are rows of their item, not cards of the board.
    assert!(
        shown
            .contains("\n  - AC-1.2 [web 1/1] invoice table · Build · waits for AC-1.1 (merged)\n"),
        "{shown}"
    );
    assert!(!shown.contains("\n- AC-1.2"), "{shown}");
    let web = thrum_cli::show(&api, "AC-1.2").await.unwrap();
    assert!(
        web.contains("- Part 2 of AC-1 (Profit in XOF), in web"),
        "{web}"
    );
    assert!(
        web.contains("- Waits for AC-1.1 to be merged: it is Build"),
        "{web}"
    );

    // Its build waits; once staff drop the link, the session takes it.
    let build_dir = dir.join("build");
    let err = thrum_cli::claim(&config, "AC-1.2", "build", &build_dir)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("waits for AC-1.1 to be merged"),
        "{err}"
    );
    let item = thrum_cli::unblock(&api, "AC-1.2", "AC-1.1", "api#5 is merged")
        .await
        .unwrap();
    assert_eq!(item["blocked"], false);
    let prompt = thrum_cli::claim(&config, "AC-1.2", "build", &build_dir)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(prompt).unwrap();
    assert!(brief.contains("This item is part 2 of AC-1"), "{brief}");
    assert!(brief.contains("in the repository web only"), "{brief}");
    assert!(
        std::fs::read_to_string(build_dir.join("spec.md"))
            .unwrap()
            .contains("## Requirements"),
        "the parent's approved spec"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn lessons_and_station_definitions_from_the_terminal(pool: PgPool) {
    let (url, _dir) = board(pool).await;
    let config: Config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();

    assert_eq!(
        thrum_cli::lessons(&api, "AC", None, None).await.unwrap(),
        "No lessons.\n"
    );
    let written = thrum_cli::add_lesson(&api, "AC", "spec", "Check ADR numbers on open PRs.")
        .await
        .unwrap();
    let id = written["id"].as_str().unwrap();
    let listed = thrum_cli::lessons(&api, "AC", Some("spec"), Some("active"))
        .await
        .unwrap();
    assert!(
        listed.contains(&format!(
            "- {} [spec · active] Check ADR numbers on open PRs.",
            &id[..8]
        )),
        "{listed}"
    );
    let retired = thrum_cli::decide_lesson(&api, "AC", &id[..8], "retired", None)
        .await
        .unwrap();
    assert_eq!(retired["status"], "retired");
    let err = thrum_cli::decide_lesson(&api, "AC", "zzz", "retired", None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no lesson of AC"), "{err}");

    let shown = thrum_cli::station(&api, "AC", "plan").await.unwrap();
    assert!(shown.starts_with("# plan (version 1, built in)"), "{shown}");
    let set = thrum_cli::set_station(&api, "AC", "plan", Some("You plan carefully."))
        .await
        .unwrap();
    assert_eq!(set["definition"]["version"], "custom-1");
    assert!(
        thrum_cli::station(&api, "AC", "plan")
            .await
            .unwrap()
            .contains("You plan carefully.")
    );
    thrum_cli::set_station(&api, "AC", "plan", None)
        .await
        .unwrap();
    assert!(
        thrum_cli::station(&api, "AC", "plan")
            .await
            .unwrap()
            .contains("(version 1, built in)")
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_stacks_parts_sets_their_thinking_and_staff_override_it(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config: Config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    for name in ["api", "web"] {
        api.post(
            "/orgs/AC/projects/main/repositories",
            json!({ "name": name, "url": format!("https://github.com/acme/{name}") }),
        )
        .await
        .unwrap();
    }
    api.post(
        "/orgs/AC/items",
        json!({ "title": "Journal import", "body": "Import the vouchers.", "kind": "feature" }),
    )
    .await
    .unwrap();
    let answer = |body: &str, parts, next| Answer {
        verdict: Verdict::Pass,
        summary: "Done in a session.".to_owned(),
        body: body.to_owned(),
        links: Vec::new(),
        parts,
        model: None,
        next,
        decisions: Vec::new(),
        findings: Vec::new(),
        duplicate_of: None,
    };
    let plan_dir = dir.join("plan");
    thrum_cli::claim(&config, "AC-1", "plan", &plan_dir)
        .await
        .unwrap();
    thrum_cli::submit(
        &plan_dir,
        &config,
        answer(
            "## Approach\nA\n## Files\nF\n## Risks\nR\n## Size\nM",
            vec![],
            None,
        ),
    )
    .await
    .unwrap();
    thrum_cli::approve(&api, "AC-1").await.unwrap();

    // A v3 spec's brief asks for the v3 parts and the next station's thinking.
    let spec_dir = dir.join("spec");
    let prompt = thrum_cli::claim(&config, "AC-1", "spec", &spec_dir)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(prompt).unwrap();
    assert!(brief.contains("--next-effort"), "{brief}");
    assert!(brief.contains(r#""wait": "stack" | "merged""#), "{brief}");
    let parts_file = dir.join("parts.json");
    std::fs::write(
        &parts_file,
        r#"[{"title": "import function", "repository": "api", "tasks": "- [ ] function"},
            {"title": "import route", "repository": "api", "tasks": "- [ ] route",
             "after": [{"part": 1}], "thinking": {"model": "opus", "effort": "high"}},
            {"title": "import page", "repository": "web", "tasks": "- [ ] page",
             "after": [{"part": 1, "wait": "merged"}]}]"#,
    )
    .unwrap();
    let parts = thrum_cli::plan_parts(thrum_cli::read_parts(&parts_file).unwrap()).unwrap();
    let next = thrum_protocol::Thinking {
        model: None,
        effort: Some(thrum_protocol::Effort::Low),
    };
    thrum_cli::submit(
        &spec_dir,
        &config,
        answer(
            "## Why\nW\n## Requirements\n- Given a, when b, then c\n## Design\nD\n## Tasks\n- [ ] t\n## Verification\nV",
            parts,
            Some(next),
        ),
    )
    .await
    .unwrap();
    thrum_cli::approve(&api, "AC-1").await.unwrap();

    // The parts are rows under their item, each with its stack place and what it waits for.
    let shown = thrum_cli::board(&api, Some("AC"), false, &Default::default())
        .await
        .unwrap();
    for row in [
        "  - AC-1.1 [api 1/2] import function · Build · build waiting for a runner\n",
        "  - AC-1.2 [api 2/2] import route · Build · waits for AC-1.1 (stack)\n",
        "  - AC-1.3 [web 1/1] import page · Build · waits for AC-1.1 (merged)\n",
    ] {
        assert!(shown.contains(row), "{row}\n{shown}");
    }
    let parent = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(
        parent.contains("- AC-1.2 [api 2/2] import route · Build · waits for AC-1.1 (stack)"),
        "{parent}"
    );
    let route = thrum_cli::show(&api, "AC-1.2").await.unwrap();
    assert!(
        route.contains("- Part 2 of AC-1 (Journal import), in api, [api 2/2]"),
        "{route}"
    );
    assert!(
        route.contains("- Waits for AC-1.1 to pass its build (it stacks on it): it is Build"),
        "{route}"
    );
    // The spec chose each part's build: its own thinking, else the spec's next.
    assert!(
        route.contains("- build: opus · high (chosen by artifact)"),
        "{route}"
    );
    let function = thrum_cli::show(&api, "AC-1.1").await.unwrap();
    assert!(
        function.contains("- build: the step's model · low (chosen by artifact)"),
        "{function}"
    );

    // Staff override one half; the other is the step's. Clearing gives the spec's back.
    let item = thrum_cli::think(
        &api,
        "AC-1.2",
        "build",
        thrum_cli::half(Some("sonnet".to_owned()), false),
        thrum_cli::half(None, false),
    )
    .await
    .unwrap();
    assert_eq!(
        thrum_cli::thinking_of(&item, "build").unwrap(),
        "- build: sonnet · the step's effort (chosen by staff)"
    );
    let item = thrum_cli::think(
        &api,
        "AC-1.2",
        "build",
        thrum_cli::half(None, true),
        thrum_cli::half(None, true),
    )
    .await
    .unwrap();
    assert_eq!(
        thrum_cli::thinking_of(&item, "build").unwrap(),
        "- build: opus · high (chosen by artifact)"
    );

    // The web part need not wait for the merge after all: it stacks, across repositories,
    // so it starts at once.
    let item = thrum_cli::block(&api, "AC-1.3", "AC-1.1", "stack")
        .await
        .unwrap();
    assert_eq!(item["blocked"], false, "{item}");
    let shown = thrum_cli::board(&api, Some("AC"), false, &Default::default())
        .await
        .unwrap();
    assert!(
        shown.contains("  - AC-1.3 [web 1/1] import page · Build · build waiting for a runner\n"),
        "{shown}"
    );

    // Staff add a part by hand, with its build's thinking: theirs, so uncapped.
    let extra = dir.join("extra.json");
    std::fs::write(
        &extra,
        r#"[{"title": "import docs", "repository": "web", "tasks": "- [ ] docs",
             "after": [{"part": 3}], "thinking": {"effort": "max"}}]"#,
    )
    .unwrap();
    let parent = thrum_cli::split(&api, "AC-1", thrum_cli::read_parts(&extra).unwrap())
        .await
        .unwrap();
    assert_eq!(parent["parts"].as_array().unwrap().len(), 4);
    let docs = thrum_cli::show(&api, "AC-1.4").await.unwrap();
    assert!(
        docs.contains("- build: the step's model · max (chosen by staff)"),
        "{docs}"
    );
    assert!(
        docs.contains("- Waits for AC-1.3 to pass its build (it stacks on it): it is Build"),
        "{docs}"
    );

    // A session builds the lower part, then the upper one on its branch.
    let lower_dir = dir.join("build-1");
    let prompt = thrum_cli::claim(&config, "AC-1.1", "build", &lower_dir)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(prompt).unwrap();
    assert!(brief.contains("Commit on `thrum/ac-1.1`"), "{brief}");
    assert!(
        brief.contains("- api: build on the up-to-date default branch"),
        "{brief}"
    );
    assert!(
        brief.contains("Title the pull request `[api 1/2] <title"),
        "{brief}"
    );
    thrum_cli::submit(
        &lower_dir,
        &config,
        Answer {
            links: vec![
                thrum_cli::parse_link("pull_request=https://github.com/acme/api/pull/7").unwrap(),
            ],
            ..answer(
                "## Changes\nThe function.\n## Tests\ncargo test: 2 passed",
                vec![],
                None,
            )
        },
    )
    .await
    .unwrap();
    let upper_dir = dir.join("build-2");
    let prompt = thrum_cli::claim(&config, "AC-1.2", "build", &upper_dir)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(prompt).unwrap();
    assert!(
        brief.contains("- api: build on `thrum/ac-1.1`, the branch of the part below this one"),
        "{brief}"
    );
    assert!(
        brief.contains("It builds on `thrum/ac-1.1`, the branch of the part below it in api"),
        "{brief}"
    );
    assert!(brief.contains("Never rebase"), "{brief}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_asks_decisions_and_staff_decide_from_the_terminal(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    api.post(
        "/orgs/AC/items",
        json!({ "title": "Totals overflow", "body": "On the statement.", "kind": "bug" }),
    )
    .await
    .unwrap();

    // The plan, in a session, stops for staff with two decisions from a file.
    let plan_dir = dir.join("plan");
    let prompt = thrum_cli::claim(&config, "AC-1", "plan", &plan_dir)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(&prompt).unwrap();
    assert!(
        brief.contains("[--decisions-file decisions.json]"),
        "{brief}"
    );
    assert!(brief.contains("ask it as a decision with its options and your recommendation"));
    let file = dir.join("decisions.json");
    std::fs::write(
        &file,
        json!([
            { "id": "header-scope", "question": "Fix the PDF header too?",
              "options": [{ "label": "Screen and PDF", "recommended": true },
                          { "label": "Screen only" }] },
            { "id": "width", "question": "Which width rule?", "other": false,
              "options": [{ "label": "Widest total" }, { "label": "Fixed 12 ch" }] },
        ])
        .to_string(),
    )
    .unwrap();
    let decisions = thrum_cli::read_decisions(&file).unwrap();
    assert_eq!(decisions.len(), 2);
    assert!(decisions[0].other, "other defaults to true");
    std::fs::write(dir.join("bad.json"), r#"[{ "id": "x" }]"#).unwrap();
    assert!(thrum_cli::read_decisions(&dir.join("bad.json")).is_err());
    let answer = |verdict, body: &str, decisions| Answer {
        verdict,
        summary: "Two choices for staff.".to_owned(),
        body: body.to_owned(),
        links: Vec::new(),
        parts: Vec::new(),
        model: None,
        next: None,
        decisions,
        findings: Vec::new(),
        duplicate_of: None,
    };
    // Decisions only stand with needs_human or a passing plan or spec: refused before it leaves.
    let err = thrum_cli::submit(
        &plan_dir,
        &config,
        answer(Verdict::Fail, "## Reason\nNo.", decisions.clone()),
    )
    .await
    .unwrap_err();
    assert!(
        err.to_string().contains("decisions are asked with"),
        "{err}"
    );
    thrum_cli::submit(
        &plan_dir,
        &config,
        answer(Verdict::NeedsHuman, "## Handover\nTwo choices.", decisions),
    )
    .await
    .unwrap();

    // Staff list them, see them on the item, and answer by key and by id.
    let listed = thrum_cli::decisions(&api, None, "open").await.unwrap();
    let lines: Vec<&str> = listed.lines().collect();
    assert_eq!(lines.len(), 2, "{listed}");
    assert!(
        lines[1].starts_with("- AC-1 plan [header-scope · "),
        "{listed}"
    );
    assert!(
        lines[1].ends_with(
            "Fix the PDF header too? — 1. Screen and PDF (recommended) · 2. Screen only · \
             or your own · open (holds the item)"
        ),
        "{listed}"
    );
    assert!(
        lines[0].ends_with(
            "Which width rule? — 1. Widest total · 2. Fixed 12 ch · open (holds the item)"
        ),
        "{listed}"
    );
    let shown = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(shown.contains("## Decisions"), "{shown}");
    assert!(shown.contains("- plan [width · "), "{shown}");

    let err = thrum_cli::decide(
        &api,
        "AC-1",
        "width",
        thrum_cli::Decide {
            other: Some("Mine".to_owned()),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("422"), "{err}");
    let item = thrum_cli::decide(
        &api,
        "AC-1",
        "width",
        thrum_cli::Decide {
            choice: Some(1),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(item["decisions_open"], 1);
    assert!(
        !item["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|j| j["station"] == "plan"),
        "{item}"
    );
    let id = item["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["key"] == "header-scope")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let item = thrum_cli::decide(
        &api,
        "AC-1",
        &id[..8],
        thrum_cli::Decide {
            choice: Some(2),
            note: Some("The PDF is AC-2.".to_owned()),
            lesson: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    // The last one runs the plan again, and a lesson waits for staff.
    assert_eq!(item["decisions_open"], 0);
    assert_eq!(item["jobs"][0]["station"], "plan");
    let proposed = thrum_cli::lessons(&api, "AC", None, Some("proposed"))
        .await
        .unwrap();
    assert!(
        proposed.contains(
            "When asked \"Fix the PDF header too?\", choose: Screen only. The PDF is AC-2."
        ),
        "{proposed}"
    );
    let history = thrum_cli::decisions(&api, Some("ac"), "answered")
        .await
        .unwrap();
    assert!(
        history.contains("· answered: Screen only (The PDF is AC-2.), by Kim"),
        "{history}"
    );
    assert_eq!(
        thrum_cli::decisions(&api, Some("AC"), "open")
            .await
            .unwrap(),
        "No open decisions.\n"
    );

    // The next plan's brief lists what was decided.
    let again = thrum_cli::claim(&config, "AC-1", "plan", &dir.join("again"))
        .await
        .unwrap();
    let brief = std::fs::read_to_string(&again).unwrap();
    assert!(
        brief.contains("- (plan) Fix the PDF header too? → Screen only (The PDF is AC-2.)"),
        "{brief}"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn epics_from_the_terminal_and_their_cards_on_the_board(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    for title in ["Paginate lists", "Filter by date", "Loose one"] {
        api.post(
            "/orgs/AC/items",
            json!({ "title": title, "body": "b", "kind": "task" }),
        )
        .await
        .unwrap();
    }
    // The only org you belong to is the one it is filed in.
    let epic = thrum_cli::new_epic(
        &api,
        None,
        "ERP integration",
        "The API is fit for outside clients.",
        None,
        None,
    )
    .await
    .unwrap();
    assert_eq!(epic["key"], "AC-4");
    let added = thrum_cli::epic_add(&api, "AC-4", &["ac1".to_owned(), "AC-2".to_owned()], None)
        .await
        .unwrap();
    assert_eq!(added, ["AC-1", "AC-2"]);
    let refused = thrum_cli::epic_add(&api, "AC-4", &["AC-4".to_owned(), "AC-3".to_owned()], None)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        refused.starts_with("added AC-3; refused:\nAC-4: "),
        "{refused}"
    );
    assert!(
        refused.contains("AC-4 is an epic: an epic does not belong to another"),
        "{refused}"
    );
    thrum_cli::epic_remove(&api, "AC-4", "AC-3", "Not this goal's")
        .await
        .unwrap();

    // The board: by default an epic's members stand in their columns, tagged with
    // it, and its card counts them.
    let text = thrum_cli::board(&api, Some("AC"), false, &Default::default())
        .await
        .unwrap();
    for line in [
        "## Epics (1)\n- AC-4 ERP integration [epic · main] · Open · 0 of 2 closed, 2 in Plan, \
         2 working\n  2 cards in the columns\n\n## Plan (3)\n",
        "- AC-1 [AC-4] Paginate lists [task · main] · triage waiting for a runner\n",
        "- AC-2 [AC-4] Filter by date [task · main] · triage waiting for a runner\n",
        "- AC-3 Loose one [task · main] · triage waiting for a runner\n",
    ] {
        assert!(text.contains(line), "{line:?} in\n{text}");
    }
    // One epic: its card and its members, untagged; none: the items in no epic.
    let one = thrum_cli::Find {
        epic: thrum_cli::EpicFilter::parse("ac4"),
        ..Default::default()
    };
    let text = thrum_cli::board(&api, None, false, &one).await.unwrap();
    assert!(
        text.contains("- AC-1 Paginate lists [task · main] · triage waiting for a runner\n"),
        "{text}"
    );
    assert!(!text.contains("AC-3"), "{text}");
    let none = thrum_cli::Find {
        epic: thrum_cli::EpicFilter::None,
        ..Default::default()
    };
    assert_eq!(
        thrum_cli::board(&api, Some("AC"), false, &none)
            .await
            .unwrap(),
        "# AC Sample (staff)\n\n## Plan (1)\n- AC-3 Loose one [task · main] · triage waiting for \
         a runner\n\n"
    );
    // A key that names no epic the reader reads refuses the whole request, every key named.
    let err = thrum_cli::set_epic_board(
        &api,
        &["AC-4".to_owned(), "ac3".to_owned(), "AC-99".to_owned()],
        false,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        err.starts_with("422 ")
            && err.ends_with("\n- AC-3: no epic you can read\n- AC-99: no epic you can read"),
        "{err}"
    );
    // Grouped: an epic card with its members as rows, and the members not listed again.
    let stored = thrum_cli::set_epic_board(&api, &["ac4".to_owned()], false)
        .await
        .unwrap();
    assert_eq!(stored, [("AC-4".to_owned(), false)]);
    let text = thrum_cli::board(&api, Some("AC"), false, &Default::default())
        .await
        .unwrap();
    assert!(
        text.contains(
            "## Epics (1)\n- AC-4 ERP integration [epic · main] · Open · 0 of 2 closed, 2 in Plan, \
             2 working\n  - AC-2 Filter by date [task · main] · Plan · triage waiting for a runner\n  \
             - AC-1 Paginate lists [task · main] · Plan · triage waiting for a runner\n"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "## Plan (1)\n- AC-3 Loose one [task · main] · triage waiting for a runner\n"
        ),
        "{text}"
    );
    assert_eq!(text.matches("AC-1 ").count(), 1, "{text}");
    // The one epic's board shows its members in the columns whatever the choice.
    let text = thrum_cli::board(&api, None, false, &one).await.unwrap();
    assert!(text.contains("  2 cards in the columns\n"), "{text}");
    // --all: every epic of the only org, back in the columns.
    let all = thrum_cli::org_epics(&api, None).await.unwrap();
    assert_eq!(all, ["AC-4"]);
    let stored = thrum_cli::set_epic_board(&api, &all, true).await.unwrap();
    assert_eq!(stored, [("AC-4".to_owned(), true)]);
    // Nothing waits for staff while the chats are queued.
    assert_eq!(
        thrum_cli::board(&api, Some("AC"), true, &Default::default())
            .await
            .unwrap(),
        "# AC Sample (staff)\n\nNothing waits for you.\n\n"
    );
    // The chat asks about AC-3, which Kim filed: Kim is its reporter, so it waits for Kim.
    let triage = dir.join("triage");
    thrum_cli::claim(&config, "AC-3", "triage", &triage)
        .await
        .unwrap();
    thrum_cli::submit(
        &triage,
        &config,
        Answer {
            verdict: Verdict::NeedsHuman,
            summary: "Asks which list.".to_owned(),
            body: "## Questions\n1. Which list?".to_owned(),
            links: Vec::new(),
            parts: Vec::new(),
            model: None,
            next: None,
            decisions: Vec::new(),
            findings: Vec::new(),
            duplicate_of: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        thrum_cli::board(&api, Some("AC"), true, &Default::default())
            .await
            .unwrap(),
        "# AC Sample (staff)\n\n## Plan (1)\n- ▶ AC-3 Loose one [task · main] · waits for your answer\n\n"
    );
    assert!(
        thrum_cli::board(&api, Some("AC"), false, &Default::default())
            .await
            .unwrap()
            .contains("- ▶ AC-3 Loose one [task · main] · waits for your answer\n")
    );

    // show EPIC: the goal, the progress, the members with their waits.
    api.post(
        "/items/AC-1/blockers",
        json!({ "blocker": "AC-2", "until": "merged" }),
    )
    .await
    .unwrap();
    let shown = thrum_cli::show(&api, "AC-4").await.unwrap();
    for line in [
        "# AC-4 ERP integration\n",
        "- State: Open · epic · project: Sample · space: internal\n- Progress: 0 of 2 closed, 2 in Plan, \
         2 working\n",
        "- Moves you may make: close (with a reason)\n",
        "## Goal\n\nThe API is fit for outside clients.\n",
        "- AC-1 Paginate lists [task] · Plan · waits for AC-2 to be merged · triage waiting for a runner\n",
        "- AC-2 Filter by date [task] · Plan · triage waiting for a runner\n",
        "AC-1 added by Kim",
        "AC-3 removed by Kim: Not this goal's",
    ] {
        assert!(shown.contains(line), "{line:?} in\n{shown}");
    }
    let member = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(
        member.contains("- Epic: AC-4 ERP integration\n"),
        "{member}"
    );

    // Close as won't do, and reopen.
    thrum_cli::move_to(&api, "AC-4", "close", Some("Client paused"))
        .await
        .unwrap();
    let shown = thrum_cli::show(&api, "AC-4").await.unwrap();
    assert!(shown.contains("- State: Wont do · epic"), "{shown}");
    assert!(
        shown.contains("closed as won't do by Kim: Client paused"),
        "{shown}"
    );
    assert!(shown.contains("- Moves you may make: open\n"), "{shown}");
    let reopened = thrum_cli::move_to(&api, "AC-4", "open", None)
        .await
        .unwrap();
    assert_eq!(reopened["state"], "open");
    // Removing checks the epic it names.
    let err = thrum_cli::epic_remove(&api, "AC-9", "AC-1", "x")
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(err, "AC-1 is not in AC-9: it is in AC-4");

    // Spaces by name: an epic filed for one, an item moved to it and back.
    api.post("/orgs/AC/spaces", json!({ "name": "Acme" }))
        .await
        .unwrap();
    let acme = thrum_cli::new_epic(&api, Some("ac"), "Acme's goal", "g", None, Some("acme"))
        .await
        .unwrap();
    assert_eq!(acme["space"]["name"], "Acme");
    let shown = thrum_cli::show(&api, acme["key"].as_str().unwrap())
        .await
        .unwrap();
    assert!(shown.contains("· space: Acme\n"), "{shown}");
    let moved = thrum_cli::set_space(&api, "AC-3", "ACME", Some("Acme asked"))
        .await
        .unwrap();
    assert_eq!(moved["space"]["name"], "Acme");
    let back = thrum_cli::set_space(&api, "AC-3", "internal", None)
        .await
        .unwrap();
    assert_eq!(back["space"], Value::Null);
    let err = thrum_cli::set_space(&api, "AC-3", "Globex", None)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(err, "AC has no space \"Globex\"; its spaces: Acme");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_claim_keeps_its_session_secrets_in_a_private_file_and_never_reports_them(pool: PgPool) {
    let (url, dir) = board_with(pool, |c| {
        c.secrets_key = Some(
            thrum_server::vault::SecretsKey::parse(
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            )
            .unwrap(),
        );
    })
    .await;
    const VALUE: &str = "it's-a-session-token";
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    thrum_cli::set_secret(
        &api,
        "AC",
        "SESSION_TOKEN",
        None,
        &["triage".to_owned()],
        true,
        false,
        Some(VALUE),
    )
    .await
    .unwrap();
    thrum_cli::set_secret(
        &api,
        "AC",
        "RUNNER_TOKEN",
        None,
        &["triage".to_owned()],
        false,
        false,
        Some("for-runners-only"),
    )
    .await
    .unwrap();
    let listed = thrum_cli::secrets(&api, "AC").await.unwrap();
    assert!(
        listed.contains("SESSION_TOKEN") && listed.contains("+sessions"),
        "{listed}"
    );
    assert!(!listed.contains(VALUE));
    api.post(
        "/orgs/AC/items",
        json!({ "title": "Totals overflow", "body": "On the statement.", "kind": "bug" }),
    )
    .await
    .unwrap();

    let triage_dir = dir.join("triage");
    let prompt = thrum_cli::claim(&config, "AC-1", "triage", &triage_dir)
        .await
        .unwrap();
    let secrets_file = triage_dir.join(thrum_cli::SECRETS_FILE);
    let saved = std::fs::read_to_string(&secrets_file).unwrap();
    assert_eq!(
        thrum_cli::read_secrets_env(&saved),
        std::collections::BTreeMap::from([("SESSION_TOKEN".to_owned(), VALUE.to_owned())])
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&secrets_file)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let sourced = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            ". {}; printf %s \"$SESSION_TOKEN\"",
            secrets_file.display()
        ))
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(sourced.stdout).unwrap(), VALUE);
    let brief = std::fs::read_to_string(&prompt).unwrap();
    assert!(
        brief.contains("Staff gave this station SESSION_TOKEN."),
        "{brief}"
    );
    assert!(!brief.contains(VALUE));
    assert!(
        !std::fs::read_to_string(triage_dir.join("claim.json"))
            .unwrap()
            .contains(VALUE)
    );

    thrum_cli::submit(
        &triage_dir,
        &config,
        Answer {
            verdict: Verdict::Pass,
            summary: format!("Checked on stage with {VALUE}."),
            body: "## Directive\nTotals fit.\n\n## Context\nHeader.\n\n## Verification\nOpen it.\n\n## Severity\nLow.\n".to_owned(),
            links: Vec::new(),
            parts: Vec::new(),
            model: Some("opus".to_owned()),
            next: None,
            decisions: Vec::new(),
            findings: Vec::new(),
            duplicate_of: None,
        },
    )
    .await
    .unwrap();
    assert!(
        !secrets_file.exists(),
        "the answer takes the secrets file with it"
    );
    let item = api.get("/items/AC-1").await.unwrap();
    let text = item.to_string();
    assert!(!text.contains(VALUE), "{text}");
    assert!(
        text.contains("Checked on stage with [secret SESSION_TOKEN]."),
        "{text}"
    );
    let log = thrum_cli::org_events(&api, "AC", Some("secrets_delivered"))
        .await
        .unwrap();
    assert!(
        log.contains("SESSION_TOKEN") && !log.contains("RUNNER_TOKEN"),
        "{log}"
    );
    // Rekey with one key: nothing to seal again. Rotate the handoff secret; it is shown
    // this once, and never again by `reveal`.
    let rekeyed = thrum_cli::rekey(&api, "AC").await.unwrap();
    assert_eq!(
        rekeyed,
        "AC: 0 sealed again under the current key, 2 already under it.\n"
    );
    let handoff = thrum_cli::org_hmac(&api, "AC", "handoff", true)
        .await
        .unwrap();
    assert_eq!(handoff.len(), 64);
    let err = thrum_cli::org_hmac(&api, "AC", "handoff", false)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("shown already"), "{err}");
}

/// `thrumctl followup` files a bug that follows up a released item, with a screenshot, and
/// `show` names both ends.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_follow_up_from_the_terminal(pool: PgPool) {
    let (url, dir) = board(pool.clone()).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    api.post(
        "/orgs/AC/items",
        json!({ "title": "Totals overflow", "body": "On the statement.", "kind": "bug" }),
    )
    .await
    .unwrap();
    let shown = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(!shown.contains("thrumctl followup"), "{shown}");
    // A refusal says why.
    let err = thrum_cli::follow_up(&api, "AC-1", "Again", "Still.", &[])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("AC-1 is in plan"), "{err}");
    for sql in [
        "UPDATE jobs SET status = 'cancelled'",
        "UPDATE items SET state = 'close', outcome = 'done', released_version = 'v1.5.0'",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    let shown = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(
        shown.contains(
            "- A problem with it since it shipped: thrumctl followup AC-1 \"TITLE\" --body-file F"
        ),
        "{shown}"
    );
    let shot = dir.join("cut-off.png");
    std::fs::write(&shot, b"\x89PNG").unwrap();
    let item = thrum_cli::follow_up(
        &api,
        "AC-1",
        "Problem after release: Totals overflow",
        "The closing total is cut off.",
        &[shot],
    )
    .await
    .unwrap();
    assert_eq!(item["key"], "AC-2");
    let shown = thrum_cli::show(&api, "AC-2").await.unwrap();
    assert!(
        shown.contains("- Follows up: AC-1 Totals overflow (Close, Done, released in v1.5.0)"),
        "{shown}"
    );
    assert!(
        shown.contains("Follow-up of AC-1: Totals overflow (released in v1.5.0)"),
        "{shown}"
    );
    assert!(shown.contains("cut-off.png"), "{shown}");
    let shown = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(shown.contains("- Follow-ups: AC-2 (Plan)"), "{shown}");

    // A duplicate and what it duplicates.
    sqlx::query(
        "UPDATE items SET duplicate_of_id = (SELECT id FROM items WHERE key = 'AC-1') \
         WHERE key = 'AC-2'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shown = thrum_cli::show(&api, "AC-2").await.unwrap();
    assert!(
        shown.contains("- Duplicate of: AC-1 Totals overflow (Close, Done, released in v1.5.0)"),
        "{shown}"
    );
    let shown = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(shown.contains("- Also reported by 1: AC-2 ("), "{shown}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn items_are_filed_and_edited_from_the_terminal(pool: PgPool) {
    let (url, dir) = board(pool.clone()).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    api.post("/orgs/AC/spaces", json!({ "name": "Acme" }))
        .await
        .unwrap();

    // An epic has its own command, and a kind is one of three.
    let mut item = thrum_cli::NewItem {
        kind: "epic".to_owned(),
        title: "Totals overflow".to_owned(),
        body: "On the statement.".to_owned(),
        ..Default::default()
    };
    let err = thrum_cli::new_item(&api, &item).await.unwrap_err();
    assert!(err.to_string().contains("thrumctl epic new"), "{err}");
    item.kind = "chore".to_owned();
    let err = thrum_cli::new_item(&api, &item).await.unwrap_err();
    assert!(err.to_string().contains("bug, feature or task"), "{err}");

    // A bug, in the org's only project, with staff's marks and a screenshot.
    let shot = dir.join("totals.png");
    std::fs::write(&shot, b"\x89PNG").unwrap();
    item.kind = "Bug".to_owned();
    item.org = Some("ac".to_owned());
    item.priority = Some("High".to_owned());
    item.labels = vec!["money".to_owned()];
    item.context = [("page".to_owned(), "/statement".to_owned())].into();
    item.files = vec![shot];
    let filed = thrum_cli::new_item(&api, &item).await.unwrap();
    assert_eq!(filed["key"], "AC-1");
    assert_eq!(filed["kind"], "bug");
    assert_eq!(filed["priority"], "high");
    assert_eq!(filed["labels"], json!(["money"]));
    assert!(filed["space"].is_null(), "{filed}");
    let shown = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(shown.contains("totals.png"), "{shown}");

    // A task for a space; with two projects, it names one.
    api.post("/orgs/AC/projects", json!({ "slug": "api", "name": "API" }))
        .await
        .unwrap();
    let task = thrum_cli::NewItem {
        kind: "task".to_owned(),
        title: "Export the statement".to_owned(),
        body: "As CSV.".to_owned(),
        project: Some("api".to_owned()),
        space: Some("acme".to_owned()),
        ..Default::default()
    };
    let filed = thrum_cli::new_item(&api, &task).await.unwrap();
    assert_eq!(filed["key"], "AC-2");
    assert_eq!(filed["project"]["slug"], "api");
    assert_eq!(filed["space"]["name"], "Acme");

    // Editing: something to change, and a first contract whole.
    let err = thrum_cli::edit_item(&api, "AC-1", &Default::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("nothing to change"), "{err}");
    let mut edit = thrum_cli::ItemEdit {
        directive: Some("The total fits.".to_owned()),
        ..Default::default()
    };
    let err = thrum_cli::edit_item(&api, "AC-1", &edit).await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "AC-1 has no contract yet: give --context-file and --verification-file too"
    );
    edit.context = Some("statement.rs".to_owned());
    edit.verification = Some("Print a long statement.".to_owned());
    let edited = thrum_cli::edit_item(&api, "AC-1", &edit).await.unwrap();
    assert_eq!(
        edited["contract"],
        json!({ "directive": "The total fits.", "context": "statement.rs",
                "verification": "Print a long statement." })
    );
    // A field not given keeps its text.
    let edit = thrum_cli::ItemEdit {
        verification: Some("Print a statement of 40 lines.".to_owned()),
        ..Default::default()
    };
    let edited = thrum_cli::edit_item(&api, "AC-1", &edit).await.unwrap();
    assert_eq!(edited["contract"]["directive"], "The total fits.");
    assert_eq!(
        edited["contract"]["verification"],
        "Print a statement of 40 lines."
    );

    // Another project, once no station runs on it.
    let edit = thrum_cli::ItemEdit {
        project: Some("api".to_owned()),
        ..Default::default()
    };
    let err = thrum_cli::edit_item(&api, "AC-1", &edit).await.unwrap_err();
    assert!(err.to_string().contains("a station is queued"), "{err}");
    sqlx::query("UPDATE jobs SET status = 'cancelled'")
        .execute(&pool)
        .await
        .unwrap();
    let edited = thrum_cli::edit_item(&api, "AC-1", &edit).await.unwrap();
    assert_eq!(edited["project"]["slug"], "api");
}

/// thrumctl as a chat turn's agent runs it: the board and the chat token in its
/// environment win over any sign-in, every read answers as the chat's owner, a proposal is
/// printed or refused with the board's reason, and any other write is refused.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_chat_token_in_the_environment_reads_as_its_owner_and_only_proposes(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let staff = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&staff);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    let space = api
        .post("/orgs/AC/spaces", json!({ "name": "Acme" }))
        .await
        .unwrap();
    api.post(
        "/orgs/AC/members",
        json!({ "email": "ana@acme.example", "name": "Ana", "password": "long-enough-password-123",
                "role": "reporter", "space_id": space["id"] }),
    )
    .await
    .unwrap();
    let runner = api
        .post(
            "/orgs/AC/runners",
            json!({ "name": "laptop", "kind": "device", "labels": [] }),
        )
        .await
        .unwrap();
    let ana = Api::from(
        &thrum_cli::login(&url, "ana@acme.example", "long-enough-password-123")
            .await
            .unwrap(),
    );
    ana.post(
        "/orgs/AC/items",
        json!({ "title": "Refund totals", "body": "They do not add up.", "kind": "bug" }),
    )
    .await
    .unwrap();
    api.post(
        "/orgs/AC/items",
        json!({ "title": "Internal clean-up", "body": "Staff only.", "kind": "task" }),
    )
    .await
    .unwrap();

    // The chat file, staff's.
    assert!(thrum_cli::chat_show(&api, "AC").await.unwrap().is_none());
    assert_eq!(
        thrum_cli::chat_text("AC", None),
        "AC has no chat file: its members have no chat.\n"
    );
    let file: Value =
        serde_json::from_str(include_str!("../../../docs/examples/chat-example.json")).unwrap();
    let saved = thrum_cli::chat_set(&api, "AC", file).await.unwrap();
    assert_eq!(saved["version"], 1);
    let shown = thrum_cli::chat_show(&api, "AC").await.unwrap();
    let text = thrum_cli::chat_text("AC", shown.as_ref());
    assert!(
        text.starts_with("AC chat file, version 1 by Kim (the board holds no THRUM_OPENROUTER_KEY"),
        "{text}"
    );
    assert!(text.contains("\"claude-sonnet-5-5\""));
    let err = thrum_cli::chat_show(&ana, "AC").await.unwrap_err();
    assert!(err.to_string().starts_with("403"), "{err}");

    // A member's chat limits: what is not given keeps its value.
    use thrum_cli::{LimitValue, LimitsChange};
    let shown = thrum_cli::chat_limits(&api, "AC", "ANA@acme.example", LimitsChange::default())
        .await
        .unwrap();
    assert_eq!(shown["effective"]["max_messages_per_chat"], 30);
    assert_eq!(shown["max_messages_per_chat"], Value::Null);
    let set = |messages, daily_usd| LimitsChange {
        messages,
        daily_usd,
        ..LimitsChange::default()
    };
    thrum_cli::chat_limits(
        &api,
        "AC",
        "ana@acme.example",
        set(Some(LimitValue::Set(200)), Some(LimitValue::Set(0))),
    )
    .await
    .unwrap();
    let kept = thrum_cli::chat_limits(&api, "AC", "ana@acme.example", set(None, None))
        .await
        .unwrap();
    assert_eq!(kept["max_messages_per_chat"], 200);
    assert_eq!(kept["daily_usd_micros"], 0);
    let changed = thrum_cli::chat_limits(
        &api,
        "AC",
        "ana@acme.example",
        set(Some(LimitValue::Default), None),
    )
    .await
    .unwrap();
    assert_eq!(changed["max_messages_per_chat"], Value::Null);
    assert_eq!(changed["daily_usd_micros"], 0, "kept");
    let reset = LimitsChange {
        reset: true,
        ..LimitsChange::default()
    };
    let back = thrum_cli::chat_limits(&api, "AC", "ana@acme.example", reset)
        .await
        .unwrap();
    assert_eq!(back["daily_usd_micros"], Value::Null);
    assert_eq!(back["effective"]["daily_usd_micros"], 5_000_000);
    let err = thrum_cli::chat_limits(&api, "AC", "nobody@x.example", LimitsChange::default())
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "nobody@x.example is not a member of AC");

    // Ana writes; the runner leases her turn.
    let chat = ana.post("/orgs/AC/chats", json!({})).await.unwrap();
    let chat_id = chat["id"].as_str().unwrap().to_owned();
    ana.post(
        &format!("/chats/{chat_id}/messages"),
        json!({ "body": "Tell them I am waiting." }),
    )
    .await
    .unwrap();
    let leased: Value = reqwest::Client::new()
        .post(format!("{url}/api/v1/runner/lease"))
        .bearer_auth(runner["token"].as_str().unwrap())
        .json(&json!({ "chat": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let turn = leased["chat"]["id"].as_str().unwrap().to_owned();
    let token = leased["chat_token"].as_str().unwrap().to_owned();

    // No sign-in file at all: the environment is the sign-in.
    let home = dir.join("agent-home");
    std::fs::create_dir_all(&home).unwrap();
    let thrumctl = |args: &[&str], token: &str| {
        // Not a blocking wait: the board answers on this test's runtime.
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_thrumctl"));
        cmd.args(args)
            .env("HOME", &home)
            .env("THRUM_CONFIG", home.join("none.json"))
            .env("THRUM_URL", &url)
            .env("THRUM_TOKEN", token);
        async move {
            let out = cmd.output().await.unwrap();
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            )
        }
    };
    let (ok, shown, err) = thrumctl(&["show", "AC-1"], &token).await;
    assert!(ok, "{err}");
    assert!(shown.starts_with("# AC-1 Refund totals"), "{shown}");
    let (ok, _, err) = thrumctl(&["show", "AC-2"], &token).await;
    assert!(
        !ok && err.contains("404"),
        "an internal item is not there: {err}"
    );
    let (ok, listed, err) = thrumctl(&["board", "AC"], &token).await;
    assert!(ok, "{err}");
    assert!(
        listed.contains("AC-1 Refund totals") && !listed.contains("AC-2"),
        "{listed}"
    );
    let (ok, found, _) = thrumctl(&["board", "AC", "-q", "refund"], &token).await;
    assert!(ok && found.contains("AC-1"), "{found}");
    let (ok, projects, err) = thrumctl(&["projects", "AC"], &token).await;
    assert!(ok, "{err}");
    assert!(projects.starts_with("- "), "{projects}");

    let say =
        json!({ "kind": "say", "item": "AC-1", "body": format!("Ana is waiting ({token}).") });
    let (ok, proposed, err) = thrumctl(&["chat", "propose", &turn, &say.to_string()], &token).await;
    assert!(ok, "{err}");
    assert!(
        proposed.starts_with("Proposed say on AC-1 (proposal ")
            && proposed.contains("only once the person confirms it"),
        "{proposed}"
    );
    let moved = json!({ "kind": "move", "item": "AC-1", "to": "build" }).to_string();
    let (ok, _, err) = thrumctl(&["chat", "propose", &turn, &moved], &token).await;
    assert!(!ok);
    assert!(
        err.contains("the board refused the proposal: 422")
            && err.contains("a reporter's chat may not propose move"),
        "{err}"
    );
    let (ok, _, err) = thrumctl(&["chat", "propose", &turn, "not json"], &token).await;
    assert!(!ok && err.contains("the action is not JSON"), "{err}");
    let (ok, _, err) = thrumctl(&["say", "AC-1", "hi"], &token).await;
    assert!(!ok && err.contains("the chat may only propose"), "{err}");

    // The turn ends; its token with it.
    let reply: Value = reqwest::Client::new()
        .post(format!("{url}/api/v1/runner/chat-turns/{turn}/reply"))
        .bearer_auth(&token)
        .json(&json!({ "body": "I proposed a message on AC-1; confirm it below." }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        reply["proposals"][0]["action"]["body"], "Ana is waiting ([secret THRUM_TOKEN]).",
        "the token never reaches the person"
    );
    let (ok, _, err) = thrumctl(&["show", "AC-1"], &token).await;
    assert!(!ok);
    assert!(
        err.contains("the board refused the token in THRUM_TOKEN"),
        "{err}"
    );
    assert!(!err.contains("thrumctl login"), "{err}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn signing_in_with_a_second_factor_asks_for_a_code(pool: PgPool) {
    let db = pool.clone();
    let (url, dir) = board_with(pool, |c| {
        c.secrets_key = Some(thrum_server::vault::SecretsKey::parse(&"ab".repeat(32)).unwrap());
    })
    .await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let http = reqwest::Client::new();
    let begun: Value = http
        .post(format!("{url}/api/v1/me/mfa/totp"))
        .bearer_auth(&config.token)
        .json(&json!({ "password": "admin-password" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let seed = data_encoding::BASE32_NOPAD
        .decode(begun["secret"].as_str().unwrap().as_bytes())
        .unwrap();
    // A step about to end is waited out: should it end before the board checks, the code
    // would be two steps old and refused.
    let left = 30 - chrono::Utc::now().timestamp() % 30;
    if left <= 3 {
        tokio::time::sleep(std::time::Duration::from_secs(left as u64)).await;
    }
    let step = chrono::Utc::now().timestamp() / 30;
    let done: Value = http
        .post(format!("{url}/api/v1/me/mfa/totp/confirm"))
        .bearer_auth(&config.token)
        .json(&json!({ "code": thrum_server::identity::mfa::totp_code(&seed, step - 1) }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(done["recovery_codes"].is_array(), "{done}");

    // Without a way to ask, it says what to do rather than failing on a missing token.
    let refused = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("second factor"), "{refused}");

    let wrong = thrum_cli::login_with_factor(&url, "kim@example.com", "admin-password", |_| {
        Ok("000000".to_owned())
    })
    .await
    .unwrap_err();
    assert_eq!(wrong.to_string(), "that code is not right");

    let signed_in =
        thrum_cli::login_with_factor(&url, "kim@example.com", "admin-password", |ways| {
            assert_eq!(ways, ["totp", "recovery_code"]);
            Ok(format!(
                " {} ",
                thrum_server::identity::mfa::totp_code(&seed, chrono::Utc::now().timestamp() / 30)
            ))
        })
        .await
        .unwrap();
    assert!(!signed_in.token.is_empty());
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sessions WHERE factor_at IS NOT NULL")
            .fetch_one(&db)
            .await
            .unwrap();
    // The session that enrolled, and this one.
    assert_eq!(stored, 2);
    std::fs::remove_dir_all(&dir).ok();
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_terminal_signs_in_once_approved_in_the_app_and_out_again(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let app = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let (shown, mut prompt) = tokio::sync::mpsc::unbounded_channel();
    let waiting = tokio::spawn({
        let url = url.clone();
        async move {
            thrum_cli::device_login(&url, "thrumctl on test", |p| {
                shown.send(p.clone()).unwrap();
            })
            .await
        }
    });
    let prompt = prompt.recv().await.unwrap();
    // A board without THRUM_PUBLIC_URL: the page is made from the address thrumctl was given.
    let code = prompt.user_code.replace('-', "");
    assert_eq!(prompt.url, format!("{url}/#/device?code={code}"));

    let http = reqwest::Client::new();
    let approved = http
        .post(format!("{url}/api/v1/auth/device/{code}/approve"))
        .bearer_auth(&app.token)
        .json(&json!({ "password": "admin-password" }))
        .send()
        .await
        .unwrap();
    assert_eq!(approved.status(), reqwest::StatusCode::NO_CONTENT);

    let device = waiting.await.unwrap().unwrap();
    assert_eq!(device.email, "kim@example.com");
    let api = Api::from(&device);
    let me = api.get("/me").await.unwrap();
    assert_eq!(me["user"]["email"], "kim@example.com");
    // What guards the account is the app's business, and thrumctl says where to go.
    let refused = api.get("/me/sessions").await.unwrap_err().to_string();
    assert!(refused.contains("thrumctl login --password"), "{refused}");

    thrum_cli::logout(&device).await.unwrap();
    let after = api.get("/me").await.unwrap_err().to_string();
    assert!(after.contains("run `thrumctl login`"), "{after}");
    // Signing out twice is no error.
    thrum_cli::logout(&device).await.unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn routines_are_set_run_paused_and_listed(pool: PgPool) {
    let (url, _dir) = board_with(pool, |c| {
        c.secrets_key = Some(
            thrum_server::vault::SecretsKey::parse(
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            )
            .unwrap(),
        );
    })
    .await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    assert_eq!(
        thrum_cli::routines(&api, "AC").await.unwrap(),
        "AC has no routines: `thrumctl routine set AC NAME FILE` adds one.\n"
    );
    let body = json!({
        "title": "Production errors", "project": "main",
        "instructions": "Read the error logs.", "schedule": "30 6 * * *",
        "max_usd_micros": 1_000_000,
        "connections": [{ "connection": "grafana" }]
    });
    let refused = thrum_cli::routine_set(&api, "AC", "prod-errors", body.clone())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("connection grafana is none of the org's connections"),
        "{refused}"
    );
    let grafana = json!({ "title": "Grafana", "server": { "type": "http",
        "url": "https://grafana.example/mcp",
        "headers": { "Authorization": "Bearer ${GRAFANA_TOKEN}" } },
        "grants": { "stations": [{ "station": "triage" }] } });
    let refused = thrum_cli::connection_set(&api, "AC", "grafana", grafana.clone())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("secret GRAFANA_TOKEN is not set for connections"),
        "{refused}"
    );
    thrum_cli::set_secret(
        &api,
        "AC",
        "GRAFANA_TOKEN",
        None,
        &[],
        false,
        true,
        Some("glsa-1234"),
    )
    .await
    .unwrap();
    assert!(
        thrum_cli::secrets(&api, "AC")
            .await
            .unwrap()
            .contains("+connections")
    );
    thrum_cli::connection_set(&api, "AC", "grafana", grafana)
        .await
        .unwrap();
    let listed = thrum_cli::connections(&api, "AC").await.unwrap();
    assert!(
        listed.starts_with("grafana") && listed.contains("used by triage"),
        "{listed}"
    );
    let saved = thrum_cli::routine_set(&api, "AC", "prod-errors", body)
        .await
        .unwrap();
    assert!(saved["next_run_at"].is_string());
    let listed = thrum_cli::routines(&api, "AC").await.unwrap();
    assert!(listed.starts_with("prod-errors"), "{listed}");
    assert!(
        listed.contains("At 06:30.") && listed.contains("last none"),
        "{listed}"
    );

    let run = thrum_cli::routine_run(&api, "AC", "prod-errors")
        .await
        .unwrap();
    let report = thrum_cli::routine_report(&api, run["id"].as_str().unwrap())
        .await
        .unwrap();
    assert!(
        report.starts_with("manual run of prod-errors (Production errors), queued on"),
        "{report}"
    );
    let shown = thrum_cli::routine_show(&api, "AC", "prod-errors")
        .await
        .unwrap();
    assert!(
        shown.contains("prod-errors — Production errors (project main, on)"),
        "{shown}"
    );
    assert!(shown.contains("queued   manual"), "{shown}");

    let paused = thrum_cli::routine_enable(&api, "AC", "prod-errors", false)
        .await
        .unwrap();
    assert_eq!(paused["next_run_at"], Value::Null);
    assert!(
        thrum_cli::routines(&api, "AC")
            .await
            .unwrap()
            .contains("paused")
    );
    assert_eq!(
        thrum_cli::routine_findings(&api, "AC", Some("proposed"))
            .await
            .unwrap(),
        "AC has no proposed findings.\n"
    );
    thrum_cli::routine_delete(&api, "AC", "prod-errors")
        .await
        .unwrap();
}
