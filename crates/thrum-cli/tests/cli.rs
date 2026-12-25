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

/// The real `thrumctl`, signed in as `config` through the environment: whether it succeeded,
/// what it printed, what it said went wrong.
async fn thrumctl(
    config: &Config,
    home: &std::path::Path,
    args: &[&str],
) -> (bool, String, String) {
    std::fs::create_dir_all(home).unwrap();
    // Not a blocking wait: the board answers on this test's runtime.
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_thrumctl"))
        .args(args)
        .env("HOME", home)
        .env("THRUM_CONFIG", home.join("none.json"))
        .env("THRUM_URL", &config.server)
        .env("THRUM_TOKEN", &config.token)
        .output()
        .await
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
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
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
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
    assert!(
        text.contains("attached totals.png (image/png): thrumctl download AC-1 "),
        "{text}"
    );
    assert!(
        text.contains("(in full: thrumctl artifact AC-1 plan)"),
        "{text}"
    );

    // The plan in full, by the item and its station, and the screenshot saved back.
    let plan = thrum_cli::artifact(&api, "ac-1", Some("Plan"))
        .await
        .unwrap();
    let full = thrum_cli::artifact_text(&plan);
    assert!(full.starts_with("AC-1 plan · pass · "), "{full}");
    assert!(full.contains("Done in a session."), "{full}");
    assert!(full.contains("## Approach"), "{full}");
    let missing = thrum_cli::artifact(&api, "AC-1", Some("review"))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        missing.starts_with("AC-1 has no review artifact; stations that ran: "),
        "{missing}"
    );
    let said = api.get("/items/AC-1/messages").await.unwrap();
    let message = said["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["files"][0]["name"] == "totals.png")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let back = dir.join("back");
    std::fs::create_dir_all(&back).unwrap();
    let saved = thrum_cli::download(
        &api,
        &thrum_cli::Download::Message {
            key: "AC-1".to_owned(),
            message,
            n: 0,
        },
        Some(&back),
    )
    .await
    .unwrap();
    assert_eq!(saved, back.join("totals.png"));
    assert_eq!(std::fs::read(&saved).unwrap(), b"\x89PNG");
    let found = thrum_cli::search(&api, "ac", "AC-1", None).await.unwrap();
    assert!(
        thrum_cli::search_text(&found).starts_with("- AC-1 Totals overflow [build]"),
        "{found}"
    );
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
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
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
    assert!(shown.starts_with("# plan (version 5, built in)"), "{shown}");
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
            .contains("(version 5, built in)")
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
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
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

/// A plan answered from a session says what its item's build waits for, from a
/// file; `show` prints the link with who set it and why, and staff drop it as any other.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_says_what_its_item_waits_for_and_show_names_who_set_it(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    for title in ["The hotel list", "Filters on the hotel list"] {
        api.post(
            "/orgs/AC/items",
            json!({ "title": title, "body": "For the agents.", "kind": "feature" }),
        )
        .await
        .unwrap();
    }
    let plan_dir = dir.join("plan");
    let prompt = thrum_cli::claim(&config, "AC-2", "plan", &plan_dir)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(&prompt).unwrap();
    assert!(
        brief.contains("add `--waits-file <file>` on a pass"),
        "{brief}"
    );
    let file = dir.join("waits.json");
    std::fs::write(
        &file,
        json!([{ "key": "AC-1", "reason": "It extends the list endpoint AC-1 adds." }]).to_string(),
    )
    .unwrap();
    let waits = thrum_cli::read_waits(&file).unwrap();
    assert_eq!(waits.len(), 1);
    assert_eq!(waits[0].until, thrum_protocol::Until::Merged, "the default");
    for bad in [
        r#"[{ "key": "AC-1" }]"#,
        r#"[{ "key": "AC-1", "until": "stack", "reason": "x" }]"#,
    ] {
        std::fs::write(dir.join("bad.json"), bad).unwrap();
        assert!(
            thrum_cli::read_waits(&dir.join("bad.json")).is_err(),
            "{bad}"
        );
    }
    let answer = |waits_for| Answer {
        verdict: Verdict::Pass,
        summary: "Extend the list endpoint.".to_owned(),
        body: "## Approach\nExtend it.\n\n## Files\napi\n\n## Risks\nNone.\n\n## Size\nS"
            .to_owned(),
        links: Vec::new(),
        parts: Vec::new(),
        model: None,
        next: None,
        decisions: Vec::new(),
        findings: Vec::new(),
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for,
        features: Vec::new(),
    };
    // A wait on the item itself is refused before it leaves.
    let itself = vec![thrum_protocol::WaitAsk {
        key: "AC-2".parse().unwrap(),
        until: thrum_protocol::Until::Merged,
        reason: "Itself.".to_owned(),
    }];
    let err = thrum_cli::submit(&plan_dir, &config, answer(itself))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("wait 1: AC-2 is the item itself"),
        "{err}"
    );
    thrum_cli::submit(&plan_dir, &config, answer(waits))
        .await
        .unwrap();
    let shown = thrum_cli::show(&api, "AC-2").await.unwrap();
    assert!(
        shown.contains(
            "- Waits for AC-1 to be merged: it is Plan · set by the plan station: It extends \
             the list endpoint AC-1 adds."
        ),
        "{shown}"
    );
    // Staff drop it as any link.
    api.post(
        "/items/AC-2/unblock",
        json!({ "blocker": "AC-1", "reason": "It is on main already." }),
    )
    .await
    .unwrap();
    let shown = thrum_cli::show(&api, "AC-2").await.unwrap();
    assert!(!shown.contains("- Waits for AC-1"), "{shown}");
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
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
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
    // The chat asks about AC-3, which Kim filed: they are its reporter, so it waits for them.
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
            previous_findings: Vec::new(),
            duplicate_of: None,
            waits_for: Vec::new(),
            features: Vec::new(),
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
            previous_findings: Vec::new(),
            duplicate_of: None,
            waits_for: Vec::new(),
            features: Vec::new(),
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
async fn duplicates_context_proposals_and_dispatch_from_the_terminal(pool: PgPool) {
    let (url, _dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    for title in ["Totals overflow", "Totals spill over the box"] {
        api.post(
            "/orgs/AC/items",
            json!({ "title": title, "body": "On the statement.", "kind": "bug" }),
        )
        .await
        .unwrap();
    }

    let item = thrum_cli::duplicate(&api, "AC-2", "AC-1").await.unwrap();
    assert_eq!(item["state"], "close");
    assert_eq!(item["duplicate_of"]["key"], "AC-1");

    assert_eq!(
        thrum_cli::context_proposals(&api, "ac").await.unwrap(),
        "No proposals.\n"
    );
    let none =
        thrum_cli::decide_context(&api, "AC", "abc", thrum_cli::ProposalDecision::Reject, None)
            .await
            .unwrap_err()
            .to_string();
    assert_eq!(
        none,
        "AC has no context proposal \"abc\" (thrumctl context AC --proposals)"
    );

    assert_eq!(
        thrum_cli::dispatch(&api, "ac", None).await.unwrap(),
        "AC starts no workflow: jobs labelled github wait for a runner that has the label.\n"
    );
    let set = thrum_cli::dispatch(
        &api,
        "AC",
        Some(Some(thrum_cli::DispatchSet {
            repo: "example/app".to_owned(),
            workflow: "thrum-station.yml".to_owned(),
            git_ref: "main".to_owned(),
            token_env: "THRUM_GITHUB_TOKEN".to_owned(),
        })),
    )
    .await
    .unwrap();
    assert_eq!(
        set,
        "AC's jobs labelled github start thrum-station.yml on example/app at main, with the \
         token THRUM_GITHUB_TOKEN.\n"
    );
    assert_eq!(thrum_cli::dispatch(&api, "AC", None).await.unwrap(), set);
    let refused = thrum_cli::dispatch(
        &api,
        "AC",
        Some(Some(thrum_cli::DispatchSet {
            repo: "app".to_owned(),
            workflow: "thrum-station.yml".to_owned(),
            git_ref: "main".to_owned(),
            token_env: "THRUM_GITHUB_TOKEN".to_owned(),
        })),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        refused.ends_with("the dispatch is refused\n- repo \"app\" is not owner/name"),
        "{refused}"
    );
    assert!(
        thrum_cli::dispatch(&api, "AC", Some(None))
            .await
            .unwrap()
            .starts_with("AC starts no workflow")
    );
}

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

/// `thrumctl project show|set`: a project's settings, changed one at a time.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_projects_settings_are_shown_and_set_from_the_terminal(pool: PgPool) {
    let (url, _dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();

    let shown = thrum_cli::project_show(&api, "AC", "main").await.unwrap();
    assert_eq!(
        thrum_cli::project_text("AC", &shown),
        "AC/main: Sample\n\
         - approve plans: on (staff approve each plan; off, a plan that passes with no open \
         decision moves on to Spec by itself)\n\
         - ready after build: off (the board marks a passing build's draft pull requests ready \
         for review)\n\
         - auto fix: off (a failing review sends the item back to Build, at most 3 rounds)\n\
         - ship on verify: off (a passing verification moves the item to Ship)\n\
         - agent resolves conflicts: off (the build's agent resolves a merge conflict that \
         touches no contract file; off, a person resolves every one)\n\
         - merge after review: off (the board merges a pull request whose check and review \
         passed on its head and that touches no contract file; off, a person merges every one)\n\
         - repositories: none\n"
    );
    let err = thrum_cli::project_show(&api, "AC", "nope")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("thrumctl projects AC"), "{err}");

    let err = thrum_cli::project_set(&api, "AC", "main", &Default::default())
        .await
        .unwrap_err();
    assert!(err.to_string().starts_with("nothing to change"), "{err}");
    let set = thrum_cli::ProjectSettings {
        approve_plans: Some(false),
        ready_after_build: Some(true),
        ..Default::default()
    };
    let project = thrum_cli::project_set(&api, "AC", "main", &set)
        .await
        .unwrap();
    assert_eq!(project["approve_plans"], false);
    assert_eq!(project["ready_after_build"], true);
    // What is not given keeps its value.
    let set = thrum_cli::ProjectSettings {
        auto_fix: Some(true),
        ship_on_verify: Some(true),
        ..Default::default()
    };
    let project = thrum_cli::project_set(&api, "AC", "main", &set)
        .await
        .unwrap();
    assert_eq!(
        (
            &project["approve_plans"],
            &project["ready_after_build"],
            &project["auto_fix"],
            &project["ship_on_verify"]
        ),
        (&json!(false), &json!(true), &json!(true), &json!(true))
    );
    let text = thrum_cli::project_text("AC", &project);
    assert!(text.contains("- approve plans: off ("), "{text}");
    assert!(text.contains("- ready after build: on ("), "{text}");
    let set = thrum_cli::ProjectSettings {
        agent_resolves_conflicts: Some(true),
        ..Default::default()
    };
    let project = thrum_cli::project_set(&api, "AC", "main", &set)
        .await
        .unwrap();
    assert_eq!(
        (&project["agent_resolves_conflicts"], &project["auto_fix"]),
        (&json!(true), &json!(true))
    );
    let text = thrum_cli::project_text("AC", &project);
    assert!(text.contains("- agent resolves conflicts: on ("), "{text}");
    assert!(text.contains("- merge after review: off ("), "{text}");
    let set = thrum_cli::ProjectSettings {
        merge_after_review: Some(true),
        ..Default::default()
    };
    let project = thrum_cli::project_set(&api, "AC", "main", &set)
        .await
        .unwrap();
    assert_eq!(project["merge_after_review"], true);
    let text = thrum_cli::project_text("AC", &project);
    assert!(text.contains("- merge after review: on ("), "{text}");
}

/// `thrumctl workflow add-standard-moves`: an org's stored workflow gets the moves of
/// the standard one it lacks, and keeps everything of its own; a second run changes nothing.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn add_standard_moves_adds_only_what_the_workflow_lacks(pool: PgPool) {
    let (url, _dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();

    // A new org starts from the standard workflow: nothing is missing, nothing is sent.
    let added = thrum_cli::workflow_add_standard_moves(&api, "AC")
        .await
        .unwrap();
    assert_eq!(
        thrum_cli::added_moves_text("AC", &added),
        "AC's workflow has every move of the standard workflow; nothing changed.\n"
    );

    // A workflow stored by an older board, with a model, a budget and a move of its
    // own.
    let mut stored = thrum_cli::workflow_show(&api, "AC").await.unwrap();
    let moves = stored["moves"].as_array_mut().unwrap();
    moves.retain(|m| {
        let elsewhere = (m["to"] == "ship" && m["from"] != "test")
            || (m["to"] == "review" && m["from"] != "build");
        !elsewhere
    });
    moves.push(json!({ "from": "review", "to": "spec", "moved_by": ["staff"], "reason": true }));
    stored["stations"]["build"][0]["model"] = json!("opus");
    stored["stations"]["build"][0]["budget"]["seconds"] = json!(7200);
    api.put("/orgs/AC/workflow", stored.clone()).await.unwrap();
    let before = stored["moves"].as_array().unwrap().len();

    let added = thrum_cli::workflow_add_standard_moves(&api, "AC")
        .await
        .unwrap();
    assert_eq!(
        thrum_cli::added_moves_text("AC", &added),
        "Added 6 moves to AC's workflow:\n\
         - plan → review: staff, with a reason\n\
         - spec → review: staff, with a reason\n\
         - plan → ship: staff, with a reason\n\
         - spec → ship: staff, with a reason\n\
         - build → ship: staff, with a reason\n\
         - review → ship: staff, with a reason\n"
    );
    let now = thrum_cli::workflow_show(&api, "AC").await.unwrap();
    assert_eq!(now["stations"], stored["stations"], "its stations are kept");
    let moves = now["moves"].as_array().unwrap();
    assert_eq!(moves.len(), before + 6);
    assert_eq!(&moves[..before], &stored["moves"].as_array().unwrap()[..]);
    assert!(
        moves
            .iter()
            .any(|m| m["from"] == "review" && m["to"] == "spec")
    );

    // Again: nothing is missing.
    let again = thrum_cli::workflow_add_standard_moves(&api, "AC")
        .await
        .unwrap();
    assert!(again.is_empty(), "{again:?}");
    assert_eq!(thrum_cli::workflow_show(&api, "AC").await.unwrap(), now);

    let text = thrum_cli::workflow_text("AC", &now);
    assert!(
        text.starts_with("AC's workflow (workflow/v2)\nFiled by: "),
        "{text}"
    );
    assert!(text.contains("- plan: triage, plan\n"), "{text}");
    assert!(text.contains("- build: build (opus)\n"), "{text}");
    assert!(
        text.contains("- plan → spec: staff, once the plan passed\n"),
        "{text}"
    );
    assert!(
        text.contains("- plan → review: staff, with a reason\n"),
        "{text}"
    );
}

/// `thrumctl workflow budget`: a station's budget for one run is read and changed without
/// SQL, through the workflow's own endpoint; only what was named changes, on that step alone.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_stations_budget_is_shown_and_set_from_the_terminal(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let home = dir.join("home");
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();

    // With no option: every step, in life-cycle order.
    let standard = thrum_cli::workflow_show(&api, "AC").await.unwrap();
    let (ok, listed, err) = thrumctl(&config, &home, &["workflow", "budget", "ac"]).await;
    assert!(ok, "{err}");
    assert_eq!(
        listed,
        "AC's budgets, for one run of each station:\n\
         - triage (in plan): $4.00 · 60 min · 4 000 000 tokens\n\
         - plan (in plan): $3.00 · 20 min · 4 000 000 tokens\n\
         - spec (in spec): $4.00 · 20 min · 5 000 000 tokens\n\
         - build (in build): $20.00 · 60 min · 30 000 000 tokens\n\
         - check (in review): $4.00 · 30 min · 5 000 000 tokens\n\
         - review (in review): $4.00 · 20 min · 5 000 000 tokens\n\
         - verify (in test): $3.00 · 30 min · 4 000 000 tokens\n\
         - release (in ship): $0.50 · 5 min · 1 000 000 tokens\n\
         - close (in close): $0.50 · 5 min · 1 000 000 tokens\n"
    );

    // The dollars alone: the minutes and the tokens keep their value.
    let dollars = thrum_cli::BudgetChange {
        usd_micros: Some(10_000_000),
        ..Default::default()
    };
    let (ok, said, err) = thrumctl(
        &config,
        &home,
        &["workflow", "budget", "AC", "Verify", "--usd", "10"],
    )
    .await;
    assert!(ok, "{err}");
    assert_eq!(
        said,
        "AC's verify (in test), for one run:\n\
         - before: $3.00 · 30 min · 4 000 000 tokens\n\
         - after: $10.00 · 30 min · 4 000 000 tokens\n"
    );
    // Nothing else of the workflow moved: its other steps, its moves, who files.
    let now = thrum_cli::workflow_show(&api, "AC").await.unwrap();
    let mut expected = standard.clone();
    expected["stations"]["test"][0]["budget"]["usd_micros"] = json!(10_000_000);
    assert_eq!(now, expected);

    // The same again changes nothing; the minutes and the tokens together do.
    let again = thrum_cli::workflow_budget(&api, "AC", "verify", &dollars)
        .await
        .unwrap();
    assert_eq!(again.before, again.after);
    assert!(
        thrum_cli::budget_changed_text("AC", "verify", &again)
            .starts_with("AC's verify (in test) already has that budget; nothing changed.\n"),
    );
    let rest = thrum_cli::BudgetChange {
        usd_micros: None,
        seconds: Some(45 * 60),
        tokens: Some(6_000_000),
    };
    let changed = thrum_cli::workflow_budget(&api, "AC", "verify", &rest)
        .await
        .unwrap();
    assert_eq!(
        changed.after,
        json!({ "tokens": 6_000_000, "seconds": 2_700, "usd_micros": 10_000_000 })
    );
    let now = thrum_cli::workflow_show(&api, "AC").await.unwrap();
    // A station named with nothing to change: still every step.
    let (ok, listed, err) = thrumctl(&config, &home, &["workflow", "budget", "AC", "verify"]).await;
    assert!(ok, "{err}");
    assert_eq!(listed, thrum_cli::budgets_text("AC", &now));
    assert!(
        listed.contains("- verify (in test): $10.00 · 45 min · 6 000 000 tokens\n"),
        "{listed}"
    );
    assert_eq!(listed.lines().count(), 10, "{listed}");
    // The board's own view of the station says the same: a job is cut from this step.
    let verify = api.get("/orgs/AC/stations/verify").await.unwrap();
    assert_eq!(verify["budget"], changed.after);

    // A station no column runs is refused with the ones that do; nothing is read as a change.
    for unknown in ["sort", "verfy"] {
        let err = thrum_cli::workflow_budget(&api, "AC", unknown, &dollars)
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "no column of AC's workflow runs a {unknown:?} station: its stations are triage, \
                 plan, spec, build, check, review, verify, release, close"
            )
        );
    }
    let (ok, said, err) = thrumctl(
        &config,
        &home,
        &["workflow", "budget", "AC", "verfy", "--minutes", "5"],
    )
    .await;
    assert!(!ok && said.is_empty(), "{said}");
    assert!(
        err.contains("its stations are triage, plan, spec, build, check, review, verify"),
        "{err}"
    );
    let (ok, _, err) = thrumctl(&config, &home, &["workflow", "budget", "AC", "verfy"]).await;
    assert!(!ok && err.contains("its stations are triage"), "{err}");
    // What the board refuses is said as it says it, and nothing is kept.
    let none = thrum_cli::BudgetChange {
        tokens: Some(0),
        ..Default::default()
    };
    let err = thrum_cli::workflow_budget(&api, "AC", "verify", &none)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("422"), "{err}");
    assert!(
        err.to_string()
            .contains("the budget must allow some tokens and some seconds"),
        "{err}"
    );
    assert_eq!(thrum_cli::workflow_show(&api, "AC").await.unwrap(), now);
}

/// `thrumctl decide KEY --recommended`: every open decision of the item that has a recommended
/// option is answered with it, each an ordinary answer by the person signed in; one without a
/// recommended option stays for them. A dry run answers nothing.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_take_the_recommended_option_of_every_open_decision_at_once(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    // Two items whose plans stop for staff: the first asks one thing nobody recommends.
    let asks = |open_ended: bool| {
        let mut list = vec![
            json!({ "id": "header-scope", "question": "Fix the PDF header too?",
                    "options": [{ "label": "Screen only" },
                                { "label": "Screen and PDF", "recommended": true,
                                  "effect": "One pull request changes both." }] }),
            json!({ "id": "kind", "question": "A bug or a change?",
                    "options": [{ "label": "A bug", "recommended": true },
                                { "label": "A change" }] }),
        ];
        if open_ended {
            list.push(json!({ "id": "width", "question": "Which width rule?",
                              "options": [{ "label": "Widest total" },
                                          { "label": "Fixed 12 ch" }] }));
        }
        json!(list)
    };
    for (n, open_ended) in [(1, true), (2, false)] {
        let key = format!("AC-{n}");
        api.post(
            "/orgs/AC/items",
            json!({ "title": "Totals overflow", "body": "On the statement.", "kind": "bug" }),
        )
        .await
        .unwrap();
        let plan_dir = dir.join(format!("plan-{n}"));
        thrum_cli::claim(&config, &key, "plan", &plan_dir)
            .await
            .unwrap();
        let file = dir.join(format!("decisions-{n}.json"));
        std::fs::write(&file, asks(open_ended).to_string()).unwrap();
        thrum_cli::submit(
            &plan_dir,
            &config,
            Answer {
                verdict: Verdict::NeedsHuman,
                summary: "Choices for staff.".to_owned(),
                body: "## Handover\nChoices.".to_owned(),
                links: Vec::new(),
                parts: Vec::new(),
                model: None,
                next: None,
                decisions: thrum_cli::read_decisions(&file).unwrap(),
                findings: Vec::new(),
                previous_findings: Vec::new(),
                duplicate_of: None,
                waits_for: Vec::new(),
                features: Vec::new(),
            },
        )
        .await
        .unwrap();
    }
    let answered = |item: &Value| -> Vec<(String, String, String)> {
        item["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "decision_answered")
            .map(|e| {
                let text = |v: &Value| v.as_str().unwrap_or("?").to_owned();
                (
                    text(&e["data"]["question"]),
                    text(&e["data"]["answer"]),
                    text(&e["data"]["by"]["name"]),
                )
            })
            .collect()
    };

    // A dry run says what it would take and leaves all three open.
    let home = dir.join("home");
    let (ok, text, err) = thrumctl(
        &config,
        &home,
        &["decide", "ac-1", "--recommended", "--dry-run"],
    )
    .await;
    assert!(ok, "{err}");
    assert!(
        text.starts_with(
            "AC-1: would take the recommended option of 2 decisions (a dry run: nothing \
             answered):\n"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "- Fix the PDF header too? → Screen and PDF\n  One pull request changes both.\n"
        ),
        "{text}"
    );
    assert!(text.contains("- A bug or a change? → A bug\n"), "{text}");
    assert!(
        text.contains("Left open, no option is recommended:\n- plan [width · "),
        "{text}"
    );
    let item = api.get("/items/AC-1").await.unwrap();
    assert_eq!(item["decisions_open"], 3);
    assert!(answered(&item).is_empty());

    // For real: two ordinary answers by Kim; the third holds the plan, so nothing runs yet.
    let done = thrum_cli::decide_recommended(&api, "AC-1", false)
        .await
        .unwrap();
    assert_eq!(done.taken.len(), 2);
    assert_eq!(done.left.len(), 1);
    assert!(done.gone.is_empty());
    let text = thrum_cli::recommended_text("AC-1", &done, false);
    assert!(
        text.starts_with("AC-1: took the recommended option of 2 decisions:\n"),
        "{text}"
    );
    assert!(
        text.contains("\nAC-1 has 1 open decision(s) left.\n"),
        "{text}"
    );
    let item = api.get("/items/AC-1").await.unwrap();
    assert_eq!(item["decisions_open"], 1);
    let mut by_ali = answered(&item);
    by_ali.sort();
    assert_eq!(
        by_ali,
        [
            ("A bug or a change?", "A bug", "Kim"),
            ("Fix the PDF header too?", "Screen and PDF", "Kim"),
        ]
        .map(|(q, a, by)| (q.to_owned(), a.to_owned(), by.to_owned()))
    );
    for d in item["decisions"].as_array().unwrap() {
        match d["key"].as_str().unwrap() {
            "width" => assert_eq!(d["status"], "open"),
            _ => {
                assert_eq!(d["status"], "answered");
                assert_eq!(d["answer"]["by"]["name"], "Kim");
                assert_eq!(d["answer"]["settled"], false);
                assert!(d["answer"]["note"].is_null());
            }
        }
    }
    assert!(
        !item["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|j| j["station"] == "plan"),
        "{item}"
    );
    // Again: only the one nobody recommends is left, and it is not answered.
    let again = thrum_cli::decide_recommended(&api, "AC-1", false)
        .await
        .unwrap();
    assert!(again.taken.is_empty());
    assert!(
        thrum_cli::recommended_text("AC-1", &again, false).starts_with(
            "AC-1 has no open decision with a recommended option; nothing answered.\n\
             Left open, no option is recommended:\n- plan [width · "
        ),
    );
    assert_eq!(api.get("/items/AC-1").await.unwrap()["decisions_open"], 1);

    // An item whose every decision has a recommended option: the last answer runs its plan
    // again, as answering them one by one does.
    let (ok, text, err) = thrumctl(&config, &home, &["decide", "AC-2", "--recommended"]).await;
    assert!(ok, "{err}");
    assert!(
        text.starts_with("AC-2: took the recommended option of 2 decisions:\n"),
        "{text}"
    );
    assert!(!text.contains("Left open"), "{text}");
    let queued = text.lines().last().unwrap();
    assert!(
        queued.starts_with("Queued: ") && queued.contains("plan"),
        "{text}"
    );
    let item = api.get("/items/AC-2").await.unwrap();
    assert_eq!(item["decisions_open"], 0);
    assert_eq!(item["jobs"][0]["station"], "plan");
    assert_eq!(answered(&item).len(), 2);
    assert_eq!(
        thrum_cli::decisions(&api, Some("AC"), "open")
            .await
            .unwrap()
            .lines()
            .count(),
        1,
        "only AC-1's width is still open"
    );
}

/// Work built in a session reaches Review by one move, and its verification is answered from a
/// session too: the brief says the item has no Verification rather than
/// inventing steps, and staff pass the test.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn work_built_in_a_session_is_reviewed_then_verified_locally(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    api.post(
        "/orgs/AC/projects/main/repositories",
        json!({ "name": "api", "url": "https://github.com/example/api" }),
    )
    .await
    .unwrap();
    let item = thrum_cli::new_item(
        &api,
        &thrum_cli::NewItem {
            kind: "task".to_owned(),
            title: "Export the statement".to_owned(),
            body: "Built in a session.".to_owned(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(item["key"], "AC-1");

    let moved = thrum_cli::move_to(&api, "AC-1", "review", Some("api#12"))
        .await
        .unwrap();
    assert_eq!(moved["state"], "review");
    assert_eq!(
        moved["links"][0]["url"],
        "https://github.com/example/api/pull/12"
    );
    // Merged (by hand here: the board's forge would do it), so in Test.
    thrum_cli::move_to(&api, "AC-1", "test", None)
        .await
        .unwrap();

    let verify_dir = dir.join("verify");
    let prompt = thrum_cli::claim(&config, "AC-1", "verify", &verify_dir)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(&prompt).unwrap();
    assert!(brief.contains("## No Verification"), "{brief}");
    assert!(
        brief.contains(
            "`thrumctl edit AC-1 --directive-file D --context-file C --verification-file F`"
        ),
        "{brief}"
    );
    thrum_cli::submit(
        &verify_dir,
        &config,
        Answer {
            verdict: Verdict::NeedsHuman,
            summary: "AC-1 has no Verification.".to_owned(),
            body: "## Steps\nNone to run.\n## Evidence\nNothing.\n## Handover\nWrite one."
                .to_owned(),
            links: Vec::new(),
            parts: Vec::new(),
            model: None,
            next: None,
            decisions: Vec::new(),
            findings: Vec::new(),
            previous_findings: Vec::new(),
            duplicate_of: None,
            waits_for: Vec::new(),
            features: Vec::new(),
        },
    )
    .await
    .unwrap();

    // Staff write the Verification; the next brief carries it instead.
    let file = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::read_to_string(&path).unwrap()
    };
    let edit = thrum_cli::ItemEdit {
        directive: Some(file("d.md", "The statement exports.")),
        context: Some(file("c.md", "Statements page.")),
        verification: Some(file("v.md", "1. Export a statement on stage.")),
        ..Default::default()
    };
    thrum_cli::edit_item(&api, "AC-1", &edit).await.unwrap();
    let again = dir.join("verify-again");
    let prompt = thrum_cli::claim(&config, "AC-1", "verify", &again)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(&prompt).unwrap();
    assert!(!brief.contains("## No Verification"), "{brief}");
    assert!(brief.contains("1. Export a statement on stage."), "{brief}");

    // Tested by hand: staff pass it.
    let shipped = thrum_cli::move_to(&api, "AC-1", "ship", None)
        .await
        .unwrap();
    assert_eq!(shipped["state"], "ship");
}

/// Staff keep a project's feature map from the terminal, and a verify answered in a
/// session reads it and attaches what it saw.
/// A job claimed into a session has an `out/` directory as a runner's job has, and
/// its answer carries the files saved there.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_answer_attaches_the_files_of_its_out_directory(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    api.post(
        "/orgs/AC/projects/main/repositories",
        json!({ "name": "api", "url": "https://github.com/example/api" }),
    )
    .await
    .unwrap();
    for (key, title) in [
        ("AC-1", "Export the invoices"),
        ("AC-2", "Print the invoices"),
    ] {
        thrum_cli::new_item(
            &api,
            &thrum_cli::NewItem {
                kind: "task".to_owned(),
                title: title.to_owned(),
                body: "From the invoices list.".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        thrum_cli::move_to(&api, key, "review", Some("api#12"))
            .await
            .unwrap();
        thrum_cli::move_to(&api, key, "test", None).await.unwrap();
    }
    let answer = || Answer {
        verdict: Verdict::Pass,
        summary: "The invoices export.".to_owned(),
        body: "## Steps\n1. Exported the invoices.\n## Evidence\n1. `01-list.png`.".to_owned(),
        links: Vec::new(),
        parts: Vec::new(),
        model: None,
        next: None,
        decisions: Vec::new(),
        findings: Vec::new(),
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
    };
    let claim_dir = dir.join("verify");
    let out = claim_dir.join(thrum_cli::OUT_DIR);

    // A claim nobody answered leaves its files behind: the next job's claim of the folder
    // starts empty.
    thrum_cli::claim(&config, "AC-2", "verify", &claim_dir)
        .await
        .unwrap();
    std::fs::write(out.join("09-another-item.png"), b"\x89PNG another").unwrap();
    let prompt = thrum_cli::claim(&config, "AC-1", "verify", &claim_dir)
        .await
        .unwrap();
    assert!(out.is_dir());
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
    let brief = std::fs::read_to_string(&prompt).unwrap();
    assert!(brief.contains("# Files to attach"), "{brief}");
    assert!(
        brief.contains(&format!("THRUM_OUT_DIR is {}", out.display())),
        "{brief}"
    );
    std::fs::write(out.join("02-exported.png"), b"\x89PNG exported").unwrap();
    std::fs::write(out.join("01-list.png"), b"\x89PNG list").unwrap();
    std::fs::write(out.join("requests.log"), "GET /invoices 200\n").unwrap();

    // What the board checks before it merges it goes through its own flag, never `out/`.
    std::fs::write(out.join("feature-map.json"), "[]").unwrap();
    let refused = thrum_cli::submit(&claim_dir, &config, answer())
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("--feature-map-file"), "{refused}");
    std::fs::remove_file(out.join("feature-map.json")).unwrap();

    thrum_cli::submit(&claim_dir, &config, answer())
        .await
        .unwrap();
    let item = api.get("/items/AC-1").await.unwrap();
    let run = item["stations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["station"] == "verify")
        .unwrap_or_else(|| panic!("no verify run: {item}"));
    let artifact = api
        .get(&format!(
            "/artifacts/{}",
            run["artifact_id"].as_str().unwrap()
        ))
        .await
        .unwrap();
    let files: Vec<(&str, &str)> = artifact["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["name"].as_str().unwrap(),
                f["media_type"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        files,
        [
            ("01-list.png", "image/png"),
            ("02-exported.png", "image/png"),
            ("requests.log", "text/plain"),
        ]
    );
    // Its files are the artifact's now.
    assert!(!out.exists());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_feature_map_is_kept_from_the_terminal_and_a_session_verify_feeds_it(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    let empty = thrum_cli::map_show(&api, "ac", "main", None).await.unwrap();
    assert!(empty.contains("main's feature map, version 0"), "{empty}");
    assert!(empty.contains("Nothing is mapped yet"), "{empty}");
    assert!(
        empty.contains("No connection is granted to verify"),
        "{empty}"
    );

    let saved = thrum_cli::map_edit(
        &api,
        "AC",
        "main",
        "invoices",
        json!({ "title": "Invoices", "url": "/accounting/invoices", "menu": ["Accounting", "Invoices"] }),
    )
    .await
    .unwrap();
    let text = thrum_cli::entry_text(&saved);
    assert!(
        text.starts_with("invoices — Invoices (staff's) [seen]"),
        "{text}"
    );
    assert!(
        text.contains("Menu (staff's): Accounting › Invoices"),
        "{text}"
    );
    let shown = thrum_cli::map_show(&api, "AC", "main", None).await.unwrap();
    assert!(
        shown.contains("invoices                     seen  Invoices — /accounting/invoices · Accounting › Invoices  (never seen by a run)"),
        "{shown}"
    );
    assert!(
        thrum_cli::map_show(&api, "AC", "main", Some("nothing"))
            .await
            .is_err()
    );
    // A schedule more often than daily is refused; a weekly one keeps the other settings.
    let hourly = thrum_cli::ScheduleChange {
        cron: Some(Some("0 * * * *".to_owned())),
        ..Default::default()
    };
    assert!(
        thrum_cli::map_schedule(&api, "AC", "main", &hourly)
            .await
            .is_err()
    );
    // Labels never set stay unset through a change that does not name them: a survey takes
    // verify's.
    let zone = thrum_cli::ScheduleChange {
        timezone: Some("Europe/Berlin".to_owned()),
        ..Default::default()
    };
    let survey = thrum_cli::map_schedule(&api, "AC", "main", &zone)
        .await
        .unwrap();
    assert!(survey["settings"]["runner_labels"].is_null(), "{survey}");
    let weekly = thrum_cli::ScheduleChange {
        cron: Some(Some("0 6 * * 1".to_owned())),
        timezone: Some("Europe/Berlin".to_owned()),
        max_usd_micros: Some(2_500_000),
        max_turns: Some(200),
        runner_labels: Some(vec!["stage-access".to_owned()]),
    };
    let survey = thrum_cli::map_schedule(&api, "AC", "main", &weekly)
        .await
        .unwrap();
    assert_eq!(survey["settings"]["max_usd_micros"], 2_500_000);
    assert_eq!(survey["settings"]["max_turns"], 200);
    assert_eq!(survey["settings"]["runner_labels"], json!(["stage-access"]));
    assert!(survey["next_at"].is_string());
    // No browser granted to verify: no survey.
    assert!(thrum_cli::map_survey(&api, "AC", "main").await.is_err());
    let none = thrum_cli::map_surveys(&api, "AC", "main").await.unwrap();
    assert!(none.starts_with("No survey of main yet"), "{none}");

    // A verify in a session reads the map and attaches what it saw.
    thrum_cli::new_item(
        &api,
        &thrum_cli::NewItem {
            kind: "task".to_owned(),
            title: "Export the invoices".to_owned(),
            body: "From the invoices list.".to_owned(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    api.post(
        "/orgs/AC/projects/main/repositories",
        json!({ "name": "api", "url": "https://github.com/example/api" }),
    )
    .await
    .unwrap();
    thrum_cli::move_to(&api, "AC-1", "review", Some("api#12"))
        .await
        .unwrap();
    thrum_cli::move_to(&api, "AC-1", "test", None)
        .await
        .unwrap();
    let verify_dir = dir.join("verify");
    let prompt = thrum_cli::claim(&config, "AC-1", "verify", &verify_dir)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(&prompt).unwrap();
    assert!(brief.contains("# The app's feature map"), "{brief}");
    assert!(brief.contains("## Invoices (`invoices`)"), "{brief}");
    assert!(
        thrum_cli::feature_map_file(r#"[{"slug": "Bad", "reached": true}]"#)
            .unwrap_err()
            .to_string()
            .contains("slug \"Bad\""),
    );
    let map = thrum_cli::feature_map_file(
        r#"[{"slug": "invoices", "reached": true, "actions": ["Export"]},
            {"slug": "invoices-export", "reached": true, "title": "Export invoices", "url": "/accounting/invoices/export"}]"#,
    )
    .unwrap();
    thrum_cli::submit_with_map(
        &verify_dir,
        &config,
        Answer {
            verdict: Verdict::Pass,
            summary: "The invoices export.".to_owned(),
            body: "## Steps\n1. Exported the invoices.\n## Evidence\n1. A file came.".to_owned(),
            links: Vec::new(),
            parts: Vec::new(),
            model: None,
            next: None,
            decisions: Vec::new(),
            findings: Vec::new(),
            previous_findings: Vec::new(),
            duplicate_of: None,
            waits_for: Vec::new(),
            features: Vec::new(),
        },
        Some(map),
    )
    .await
    .unwrap();
    let shown = thrum_cli::map_show(&api, "AC", "main", Some("invoices"))
        .await
        .unwrap();
    assert!(shown.contains("\n  - Export  (seen "), "{shown}");
    assert!(shown.contains("by AC-1's verify"), "{shown}");
    let history = thrum_cli::map_history(&api, "AC", "main", None)
        .await
        .unwrap();
    let lines: Vec<&str> = history.lines().collect();
    assert_eq!(lines.len(), 3, "{history}");
    assert!(
        lines[0].contains("invoices-export          created   by AC-1's verify"),
        "{history}"
    );
    assert!(
        lines[2].contains("invoices                 created   by Kim: menu, title, url"),
        "{history}"
    );

    // A screen inside another stands under it; its actions say where they lead; a
    // flow is written from its steps, shown with them, and has its own history.
    let action =
        thrum_cli::parse_action_line("Export [link] ! -> invoices-export: exported").unwrap();
    let saved = thrum_cli::map_edit(
        &api,
        "AC",
        "main",
        "invoices-export",
        json!({ "kind": "dialog", "parent": "invoices", "step": "click Export",
                "actions": [{ "label": "Close", "to": "invoices" }] }),
    )
    .await
    .unwrap();
    let text = thrum_cli::entry_text(&saved);
    assert!(
        text.contains("Kind (staff's): dialog\nInside (staff's): invoices\n"),
        "{text}"
    );
    assert!(
        text.contains("  - Close → invoices  (no run has seen it yet)"),
        "{text}"
    );
    thrum_cli::map_edit(
        &api,
        "AC",
        "main",
        "invoices",
        json!({ "actions": [action] }),
    )
    .await
    .unwrap();
    let shown = thrum_cli::map_show(&api, "AC", "main", None).await.unwrap();
    assert!(
        shown.contains(
            "\n  invoices-export            seen  dialog: Export invoices — click Export"
        ),
        "{shown}"
    );
    let invoices = thrum_cli::map_show(&api, "AC", "main", Some("invoices"))
        .await
        .unwrap();
    assert!(
        invoices.contains("  - Export [link] ! → invoices-export: exported  ("),
        "{invoices}"
    );
    assert!(
        thrum_cli::map_flows(&api, "AC", "main")
            .await
            .unwrap()
            .starts_with("No flow in main's feature map yet")
    );
    let steps: Vec<Value> = ["invoices: Export", "invoices-export: | Pick a period"]
        .iter()
        .map(|l| thrum_cli::parse_step_line(l).unwrap())
        .collect();
    let flow = thrum_cli::map_flow_edit(
        &api,
        "AC",
        "main",
        "export-invoices",
        json!({ "title": "Export invoices", "steps": steps }),
    )
    .await
    .unwrap();
    let text = thrum_cli::flow_text(&flow);
    assert!(
        text.starts_with("export-invoices — Export invoices (staff's) [seen]\n"),
        "{text}"
    );
    assert!(
        text.contains("  1. invoices: Export ! changes data → invoices-export: exported\n"),
        "{text}"
    );
    assert!(
        text.contains("  2. invoices-export: | Pick a period\n"),
        "{text}"
    );
    let flows = thrum_cli::map_flows(&api, "AC", "main").await.unwrap();
    assert!(
        flows.contains(
            "export-invoices              seen  Export invoices — 2 steps  (never walked by a run)"
        ),
        "{flows}"
    );
    assert!(
        thrum_cli::map_flow_show(&api, "AC", "main", "nothing")
            .await
            .is_err()
    );
    let history = thrum_cli::map_flow_history(&api, "AC", "main", "export-invoices")
        .await
        .unwrap();
    assert!(
        history.contains("flow export-invoices     created   by Kim: steps, title"),
        "{history}"
    );
    thrum_cli::map_flow_delete(&api, "AC", "main", "export-invoices")
        .await
        .unwrap();
    assert!(
        thrum_cli::map_flow_delete(&api, "AC", "main", "export-invoices")
            .await
            .is_err()
    );
}

/// An action and a step are written on one line, the same as in both apps.
#[test]
fn an_action_and_a_step_read_back_from_their_line() {
    for line in [
        "Export",
        "+ Travel Invoice → invoices-new",
        "Ticket [tile] → invoices-new-ticket | Customer is disabled until a Branch is chosen",
        "Save as Draft ! → invoice: saved as a draft",
        "Filter [link] → : the filter panel is open",
    ] {
        let action = thrum_cli::parse_action_line(line).unwrap();
        assert_eq!(thrum_cli::action_line(&action), line);
    }
    assert_eq!(
        thrum_cli::parse_action_line("Save as Draft ! -> invoice").unwrap(),
        json!({ "label": "Save as Draft", "kind": "button", "to": "invoice", "state": null,
                "changes_data": true, "condition": null })
    );
    assert_eq!(
        thrum_cli::parse_action_line("Save!").unwrap()["label"],
        "Save!"
    );
    assert!(thrum_cli::parse_action_line("  ").is_none());
    for line in [
        "invoices: + Travel Invoice",
        "invoices-new: | Choose a Branch",
        "invoice: Refund | only once posted",
    ] {
        let step = thrum_cli::parse_step_line(line).unwrap();
        assert_eq!(thrum_cli::step_line(&step), line);
    }
    assert!(thrum_cli::parse_step_line("no screen").is_none());
    assert!(thrum_cli::parse_step_line("invoices:").is_none());
    // A verify's answer as it gives it: screens and flows, made a feature-map/v2 file.
    let file = thrum_cli::feature_map_file(
        r#"{"screens": [{"slug": "invoices", "reached": true}],
            "flows": [{"slug": "open", "title": "Open", "steps": [{"entry": "invoices", "note": "look"}]}]}"#,
    )
    .unwrap();
    let read: Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(read["schema"], "feature-map/v2");
    assert_eq!(read["flows"][0]["slug"], "open");
}

/// What needs staff outside the items comes first on `thrumctl board`: a runner that
/// cannot work, with what fixes it, and the jobs no runner may take.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_board_shows_a_runner_that_cannot_work_first(pool: PgPool) {
    let (url, _dir) = board(pool).await;
    let config: Config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    let shown = thrum_cli::board(&api, Some("AC"), false, &Default::default())
        .await
        .unwrap();
    assert!(!shown.contains("cannot work"), "{shown}");
    let runner = api
        .post(
            "/orgs/AC/runners",
            json!({ "name": "ec2", "kind": "device", "labels": [] }),
        )
        .await
        .unwrap();
    let as_runner = Api::new(&url, runner["token"].as_str().unwrap());
    as_runner
        .put(
            "/runner/health",
            json!({ "cause": "agent_sign_in", "detail": "OAuth session expired" }),
        )
        .await
        .unwrap();
    api.post(
        "/orgs/AC/items",
        json!({ "title": "Totals overflow", "body": "On the statement.", "kind": "bug" }),
    )
    .await
    .unwrap();
    let shown = thrum_cli::board(&api, Some("AC"), false, &Default::default())
        .await
        .unwrap();
    assert!(
        shown.contains("▶ runner ec2 cannot work since")
            && shown.contains(
                ": Claude Code could not sign in. Sign Claude Code in again on runner ec2"
            ),
        "{shown}"
    );
    assert!(
        shown.contains(
            "▶ 1 job waits with no runner that may take it (their runners cannot work): AC-1 triage"
        ),
        "{shown}"
    );
}

/// A feature file the stand-in GitHub serves.
const CLI_FEATURE: &str = "---
id: export-invoices
title: Export the invoices
area: Sales
---

# Export the invoices

A user exports the invoices of a period.

## Sub-features

- `export-csv` exports them as a CSV file.

## How to get to it (user POV)

- Invoices › `Export`.

## Driving it

Preconditions:

- Signed in with invoices this month.

- **Export.** Choose Invoices › `Export`. Handle: button `Export`. Expect: a CSV file.

## Proof

- End state: the file holds the month's invoices.
- Side effects: None.

## Gotchas

- None known.
";

/// A stand-in for GitHub's API serving `example/api` with one feature file.
async fn github_with_a_feature() -> String {
    use axum::routing::get;
    let content = data_encoding::BASE64.encode(CLI_FEATURE.as_bytes());
    let app = axum::Router::new()
        .route(
            "/repos/example/api",
            get(|| async { axum::Json(json!({ "default_branch": "main" })) }),
        )
        .route(
            "/repos/example/api/commits/main",
            get(|| async { axum::Json(json!({ "sha": "f00dfeed1234" })) }),
        )
        .route(
            "/repos/example/api/contents/.thrum/features",
            get(|| async {
                axum::Json(
                    json!([{ "name": "export-invoices.md", "type": "file", "size": 600,
                                    "path": ".thrum/features/export-invoices.md" }]),
                )
            }),
        )
        .route(
            "/repos/example/api/contents/.thrum/features/export-invoices.md",
            get(move || {
                let content = content.clone();
                async move { axum::Json(json!({ "encoding": "base64", "content": content })) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// Staff read the features and set a doctor from the terminal; a session's
/// spec names the features it touches and a session's verify reports what it proved of them.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn features_from_the_terminal_and_a_session_verify_proves_them(pool: PgPool) {
    let github = github_with_a_feature().await;
    let (url, dir) = board_with(pool, move |c| {
        c.github_api = github;
        c.vars
            .insert("THRUM_GITHUB_TOKEN".to_owned(), "gh-token".to_owned());
    })
    .await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    api.post(
        "/orgs/AC/projects/main/repositories",
        json!({ "name": "api", "url": "https://github.com/example/api" }),
    )
    .await
    .unwrap();

    // The doctor: set, shown, removed.
    assert!(thrum_cli::parse_doctor("api").is_err());
    assert!(thrum_cli::parse_doctor("api=ftp://x").is_err());
    let set = thrum_cli::ProjectSettings {
        doctor: vec![
            thrum_cli::parse_doctor("api=https://api.stage.example.com/version#/git_sha").unwrap(),
        ],
        ..Default::default()
    };
    let project = thrum_cli::project_set(&api, "AC", "main", &set)
        .await
        .unwrap();
    let text = thrum_cli::project_text("AC", &project);
    assert!(
        text.contains(
            "- doctor of api: https://api.stage.example.com/version#/git_sha (stage runs it"
        ),
        "{text}"
    );
    let set = thrum_cli::ProjectSettings {
        doctor: vec![thrum_cli::parse_doctor("api=").unwrap()],
        ..Default::default()
    };
    let project = thrum_cli::project_set(&api, "AC", "main", &set)
        .await
        .unwrap();
    assert!(!thrum_cli::project_text("AC", &project).contains("doctor of"));

    // The features, read now.
    let refreshed = thrum_cli::features_refresh(&api, "AC", "main")
        .await
        .unwrap();
    assert_eq!(
        thrum_cli::refreshed_text(&refreshed),
        "- api: read at f00dfee\n"
    );
    let listed =
        thrum_cli::features_text(&thrum_cli::features_list(&api, "ac", "main").await.unwrap());
    assert!(listed.contains("- api: main at f00dfee\n"), "{listed}");
    assert!(
        listed.contains("\nSales\n  export-invoices Export the invoices (api) [·]\n"),
        "{listed}"
    );

    // A session's spec names the feature; its verify proves the sub-feature.
    thrum_cli::new_item(
        &api,
        &thrum_cli::NewItem {
            kind: "task".to_owned(),
            title: "Export the invoices as CSV".to_owned(),
            body: "From the invoices list.".to_owned(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let plan_dir = dir.join("plan");
    thrum_cli::claim(&config, "AC-1", "plan", &plan_dir)
        .await
        .unwrap();
    thrum_cli::submit(
        &plan_dir,
        &config,
        Answer {
            verdict: Verdict::Pass,
            summary: "A CSV export.".to_owned(),
            body: "## Approach\nA button.\n\n## Files\napi\n\n## Risks\nNone.\n\n## Size\nS"
                .to_owned(),
            links: Vec::new(),
            parts: Vec::new(),
            model: None,
            next: None,
            decisions: Vec::new(),
            findings: Vec::new(),
            previous_findings: Vec::new(),
            duplicate_of: None,
            waits_for: Vec::new(),
            features: Vec::new(),
        },
    )
    .await
    .unwrap();
    thrum_cli::move_to(&api, "AC-1", "spec", None)
        .await
        .unwrap();
    let spec_dir = dir.join("spec");
    let prompt = thrum_cli::claim(&config, "AC-1", "spec", &spec_dir)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(&prompt).unwrap();
    assert!(brief.contains("# The product's features"), "{brief}");
    assert!(brief.contains("--features-file <file>"), "{brief}");
    let features_file = dir.join("features.json");
    std::fs::write(
        &features_file,
        r#"[{"id": "export-invoices", "change": "change", "sub_features": ["export-csv"]}]"#,
    )
    .unwrap();
    let features = thrum_cli::read_feature_changes(&features_file).unwrap();
    thrum_cli::submit(
        &spec_dir,
        &config,
        Answer {
            verdict: Verdict::Pass,
            summary: "Export as CSV.".to_owned(),
            body: "## Why\nA CSV.\n\n## Requirements\nIt exports.\n\n## Design\nA button.\n\n\
                   ## Tasks\n- [ ] export\n\n## Verification\n1. Export it."
                .to_owned(),
            links: Vec::new(),
            parts: Vec::new(),
            model: None,
            next: None,
            decisions: Vec::new(),
            findings: Vec::new(),
            previous_findings: Vec::new(),
            duplicate_of: None,
            waits_for: Vec::new(),
            features,
        },
    )
    .await
    .unwrap();
    thrum_cli::move_to(&api, "AC-1", "build", None)
        .await
        .unwrap();
    thrum_cli::move_to(&api, "AC-1", "review", Some("api#12"))
        .await
        .unwrap();
    thrum_cli::move_to(&api, "AC-1", "test", None)
        .await
        .unwrap();
    let verify_dir = dir.join("verify");
    let prompt = thrum_cli::claim(&config, "AC-1", "verify", &verify_dir)
        .await
        .unwrap();
    let brief = std::fs::read_to_string(&prompt).unwrap();
    assert!(brief.contains("- Prove: `export-csv`"), "{brief}");
    assert!(brief.contains("--feature-results-file <file>"), "{brief}");
    assert!(
        thrum_cli::feature_results_file(r#"[{"id": "export-invoices", "sub_features": [{"id": "export-csv", "status": "proved"}]}]"#)
            .unwrap_err()
            .to_string()
            .contains("proved without evidence"),
    );
    let results = thrum_cli::feature_results_file(
        r#"{"features": [{"id": "export-invoices", "repository": "api", "sub_features": [
            {"id": "export-csv", "status": "proved", "requests": ["req-1"],
             "entry_points": ["Invoices › `Export`."]}]}]}"#,
    )
    .unwrap();
    thrum_cli::submit_with_files(
        &verify_dir,
        &config,
        Answer {
            verdict: Verdict::Pass,
            summary: "It exports.".to_owned(),
            body: "## Steps\n1. Exported.\n\n## Evidence\n1. req-1.".to_owned(),
            links: Vec::new(),
            parts: Vec::new(),
            model: None,
            next: None,
            decisions: Vec::new(),
            findings: Vec::new(),
            previous_findings: Vec::new(),
            duplicate_of: None,
            waits_for: Vec::new(),
            features: Vec::new(),
        },
        None,
        Some(results),
    )
    .await
    .unwrap();
    let listed =
        thrum_cli::features_text(&thrum_cli::features_list(&api, "AC", "main").await.unwrap());
    assert!(
        listed.contains("(api) [✓]\n    last proved: export-csv "),
        "{listed}"
    );
    assert!(listed.contains(" by AC-1\n"), "{listed}");
    let shown = thrum_cli::feature_text(
        &thrum_cli::feature_show(&api, "AC", "main", "export-invoices", None)
            .await
            .unwrap(),
    );
    assert!(
        shown.contains("\n✓ export-csv: exports them as a CSV file.\n"),
        "{shown}"
    );
    assert!(shown.contains(" proved by AC-1"), "{shown}");
    assert!(thrum_cli::upkeeps_text(&json!([])).starts_with("No upkeep yet."));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_drives_an_item_and_posts_its_stations_without_racing_a_runner(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    // Signed in as in a person's terminal: the answer names them (`runner.id`).
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let signed_in = home.join("config.json");
    std::fs::write(&signed_in, serde_json::to_string(&config).unwrap()).unwrap();
    let thrumctl = async |_: &Config, home: &std::path::Path, args: &[&str]| {
        let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_thrumctl"))
            .args(args)
            .env("HOME", home)
            .env("THRUM_CONFIG", &signed_in)
            .env_remove("THRUM_URL")
            .env_remove("THRUM_TOKEN")
            .output()
            .await
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let write = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    };
    let body = write("body.md", "Totals overflow on the statement.");

    // Filed driven: its triage waits for this session, never for a runner.
    let (ok, out, err) = thrumctl(
        &config,
        &home,
        &[
            "new",
            "bug",
            "Totals overflow",
            "--body-file",
            &body,
            "--drive",
        ],
    )
    .await;
    assert!(ok, "{out}{err}");
    let shown = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(
        shown.contains("- Driven from Kim's session until"),
        "{shown}"
    );
    assert!(
        shown.contains("triage waiting for Kim's session"),
        "{shown}"
    );

    let triage = write(
        "triage.md",
        "## Directive\nTotals fit.\n\n## Context\nThe header.\n\n## Verification\nOpen it at 390 px.\n\n## Severity\nLow.\n",
    );
    let (ok, out, err) = thrumctl(
        &config,
        &home,
        &[
            "post",
            "ac1",
            "triage",
            "--verdict",
            "pass",
            "--summary",
            "Clear.",
            "--body-file",
            &triage,
        ],
    )
    .await;
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("AC-1: the triage answer is accepted."),
        "{out}"
    );

    // The session takes the plan as it starts planning: the board shows it at work.
    let (ok, out, err) = thrumctl(&config, &home, &["claim", "AC-1", "plan"]).await;
    assert!(ok, "{out}{err}");
    let shown = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(
        shown.contains("plan running in Kim's Claude Code"),
        "{shown}"
    );

    // The plan carries the question asked and answered here, and is approved in the same call:
    // `post` answers the job the session claimed, no second claim.
    let plan = write(
        "plan.md",
        "## Approach\nGrow the box.\n\n## Files\nstatement.dart\n\n## Risks\nNone.\n\n## Size\nS\n",
    );
    let decisions = write(
        "decisions.json",
        r#"[{"id": "gates", "question": "What does accepting the plan approve?",
             "options": [{"label": "Plan and spec", "recommended": true}, {"label": "The plan alone"}],
             "other": false, "answered": {"answer": "Plan and spec"}}]"#,
    );
    let (ok, out, err) = thrumctl(
        &config,
        &home,
        &[
            "post",
            "AC-1",
            "plan",
            "--verdict",
            "pass",
            "--summary",
            "Grow it.",
            "--body-file",
            &plan,
            "--decisions-file",
            &decisions,
            "--approve",
        ],
    )
    .await;
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("AC-1: answering the plan job this session claimed."),
        "{out}"
    );
    assert!(out.contains("Approved: AC-1 is in spec."), "{out}");
    let item = api.get("/items/AC-1").await.unwrap();
    assert_eq!(item["decisions_open"], 0, "{item}");
    let shown = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(shown.contains("spec waiting for Kim's session"), "{shown}");

    // --approve approves a passing plan or spec only.
    let (ok, _, err) = thrumctl(
        &config,
        &home,
        &[
            "post",
            "AC-1",
            "spec",
            "--verdict",
            "fail",
            "--summary",
            "No.",
            "--body-file",
            &write("fail.md", "## Reason\nNot yet.\n"),
            "--approve",
        ],
    )
    .await;
    assert!(!ok);
    assert!(
        err.contains("--approve approves a passing plan or spec"),
        "{err}"
    );

    // Released: the runners' again.
    let (ok, out, err) = thrumctl(&config, &home, &["drive", "AC-1", "--release"]).await;
    assert!(ok, "{out}{err}");
    assert!(out.contains("AC-1 is the runners' again."), "{out}");
    let shown = thrum_cli::show(&api, "AC-1").await.unwrap();
    assert!(!shown.contains("Driven from"), "{shown}");
    let (ok, out, err) = thrumctl(&config, &home, &["drive", "AC-1"]).await;
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("Driving AC-1 from this session until"),
        "{out}"
    );

    // A claim the board took back (here by a release) answers nothing: `post` claims the job
    // that waits now.
    let (ok, out, err) = thrumctl(
        &config,
        &home,
        &["new", "bug", "Dates drift", "--body-file", &body, "--drive"],
    )
    .await;
    assert!(ok, "{out}{err}");
    let (ok, out, err) = thrumctl(&config, &home, &["claim", "AC-2", "triage"]).await;
    assert!(ok, "{out}{err}");
    let (ok, out, err) = thrumctl(&config, &home, &["drive", "AC-2", "--release"]).await;
    assert!(ok, "{out}{err}");
    let shown = thrum_cli::show(&api, "AC-2").await.unwrap();
    assert!(
        shown.contains("triage waiting for a runner"),
        "given back: {shown}"
    );
    let (ok, out, err) = thrumctl(&config, &home, &["drive", "AC-2"]).await;
    assert!(ok, "{out}{err}");
    let (ok, out, err) = thrumctl(
        &config,
        &home,
        &[
            "post",
            "AC-2",
            "triage",
            "--verdict",
            "pass",
            "--summary",
            "Clear.",
            "--body-file",
            &triage,
        ],
    )
    .await;
    assert!(ok, "{out}{err}");
    assert!(!out.contains("this session claimed"), "{out}");
    assert!(
        out.contains("AC-2: the triage answer is accepted."),
        "{out}"
    );
}

/// Staff read an item's review findings and mark one wrong, then restore it, from the
/// terminal.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn review_findings_are_listed_marked_wrong_and_restored_from_the_terminal(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    api.post(
        "/orgs/AC/projects/main/repositories",
        json!({ "name": "api", "url": "https://github.com/example/api" }),
    )
    .await
    .unwrap();
    thrum_cli::new_item(
        &api,
        &thrum_cli::NewItem {
            kind: "task".to_owned(),
            title: "Export the statement".to_owned(),
            body: "Built in a session.".to_owned(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    thrum_cli::move_to(&api, "AC-1", "review", Some("api#12"))
        .await
        .unwrap();
    assert_eq!(
        thrum_cli::review_findings(&api, "AC-1").await.unwrap(),
        "AC-1 has no review findings.\n"
    );
    let answer = |verdict, body: &str, findings| Answer {
        verdict,
        summary: "Answered in a session.".to_owned(),
        body: body.to_owned(),
        links: Vec::new(),
        parts: Vec::new(),
        model: None,
        next: None,
        decisions: Vec::new(),
        findings,
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
    };
    let check = dir.join("check");
    thrum_cli::claim(&config, "AC-1", "check", &check)
        .await
        .unwrap();
    let mut checked = answer(
        Verdict::Pass,
        "## Gates\ncargo test: ok\n\n## Diff summary\nOne file.",
        Vec::new(),
    );
    checked.links.push(thrum_protocol::Link {
        kind: LinkKind::PullRequest,
        url: "https://github.com/example/api/pull/12".parse().unwrap(),
        title: None,
    });
    thrum_cli::submit(&check, &config, checked).await.unwrap();
    let review = dir.join("review");
    thrum_cli::claim(&config, "AC-1", "review", &review)
        .await
        .unwrap();
    let finding = |severity, line| thrum_protocol::Finding {
        severity,
        repository: None,
        file: "src/export.rs".to_owned(),
        line,
        locations: Vec::new(),
        problem: "It drops the last row.".to_owned(),
        fix: "Take every row.".to_owned(),
        verification: None,
    };
    thrum_cli::submit(
        &review,
        &config,
        answer(
            Verdict::Fail,
            "## Findings\nListed.\n\n## Contracts\nUnchanged.",
            vec![
                finding(thrum_protocol::Severity::Major, Some(12)),
                finding(thrum_protocol::Severity::Nit, None),
            ],
        ),
    )
    .await
    .unwrap();

    let list = api.get("/items/AC-1/review-findings").await.unwrap();
    let id = list[0]["id"].as_str().unwrap().to_owned();
    let other = list[1]["id"].as_str().unwrap().to_owned();
    let shown = thrum_cli::review_findings(&api, "AC-1").await.unwrap();
    assert_eq!(
        shown,
        format!(
            "{id}  round 1  major     src/export.rs:12  open\n\
             {other}  round 1  nit       src/export.rs  open\n"
        )
    );

    let home = dir.join("home");
    let (ok, out, err) = thrumctl(
        &config,
        &home,
        &["finding", "wrong", &id, "--reason", "The export pads it."],
    )
    .await;
    assert!(ok, "{err}");
    assert!(out.starts_with(&format!("{id}  round 1  major")), "{out}");
    assert!(out.contains("  wrong  by Kim at "), "{out}");
    assert!(out.ends_with(": The export pads it.\n"), "{out}");
    let (ok, _, err) = thrumctl(&config, &home, &["finding", "wrong", &id]).await;
    assert!(!ok);
    assert!(err.contains("marked wrong already"), "{err}");

    let (ok, out, err) = thrumctl(&config, &home, &["findings", "ac-1"]).await;
    assert!(ok, "{err}");
    assert!(
        out.contains(&format!(
            "{id}  round 1  major     src/export.rs:12  wrong  by Kim"
        )),
        "{out}"
    );
    let (ok, out, err) = thrumctl(&config, &home, &["finding", "restore", &id]).await;
    assert!(ok, "{err}");
    assert_eq!(
        out,
        format!("{id}  round 1  major     src/export.rs:12  open\n")
    );
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `run KEY check --here` runs the claimed check with the runner's code and forgets
/// the claim; the stations worked with the person, and `post` of a check or a review, are
/// refused with what to run instead.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_check_runs_here_in_a_session_of_its_own(pool: PgPool) {
    let (url, dir) = board(pool).await;
    let config = thrum_cli::login(&url, "kim@example.com", "admin-password")
        .await
        .unwrap();
    let api = Api::from(&config);
    api.post("/orgs", json!({ "key": "AC", "name": "Sample" }))
        .await
        .unwrap();
    let (bare, seed) = (dir.join("api.git"), dir.join("seed"));
    git(
        &dir,
        &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
    );
    git(&dir, &["init", "-q", "-b", "main", seed.to_str().unwrap()]);
    std::fs::write(seed.join("README.md"), "the api\n").unwrap();
    git(&seed, &["add", "README.md"]);
    git(&seed, &["commit", "-q", "-m", "one"]);
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
    std::fs::write(seed.join("README.md"), "the api\nexports\n").unwrap();
    git(&seed, &["commit", "-q", "-am", "two"]);
    git(
        &seed,
        &[
            "push",
            "-q",
            bare.to_str().unwrap(),
            "HEAD:refs/pull/12/head",
        ],
    );
    api.post(
        "/orgs/AC/projects/main/repositories",
        json!({ "name": "api", "url": format!("file://{}", bare.display()),
                "github_full_name": "example/api" }),
    )
    .await
    .unwrap();
    thrum_cli::new_item(
        &api,
        &thrum_cli::NewItem {
            kind: "task".to_owned(),
            title: "Export the statement".to_owned(),
            body: "Built in a session.".to_owned(),
            drive: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    thrum_cli::move_to(&api, "AC-1", "review", Some("api#12"))
        .await
        .unwrap();

    let script = dir.join("agent.sh");
    std::fs::write(
        &script,
        r###"cat > /dev/null
grep -qx exports README.md
printf '%s' '{"verdict":"pass","summary":"Gates pass.","body":"## Gates\nnone: 0 run\n\n## Diff summary\nREADME.md","links":[{"kind":"pull_request","url":"https://github.com/example/api/pull/12"}]}'
"###,
    )
    .unwrap();
    let here = || thrum_cli::Here {
        agent: thrum_runner::agent::AgentSpec {
            argv: vec![
                "sh".to_owned(),
                "-e".to_owned(),
                script.display().to_string(),
            ],
            format: thrum_runner::agent::Format::Plain,
            model: None,
        },
        github_api: "http://127.0.0.1:9".to_owned(),
        ..Default::default()
    };
    let claim = dir.join("claims/AC-1-check");
    let done = thrum_cli::run_here(&config, "AC-1", "check", &claim, here())
        .await
        .unwrap();
    let a = thrum_cli::artifact(&api, "AC-1", Some("check"))
        .await
        .unwrap();
    assert!(
        matches!(
            done,
            thrum_runner::Outcome::Done {
                verdict: Verdict::Pass,
                ..
            }
        ),
        "{done:?}: {a}"
    );
    assert_eq!(
        a["runner"],
        json!({ "kind": "session", "id": "kim@example.com", "fresh": true })
    );
    assert_eq!(a["pull_requests"][0]["base"], "main", "{a}");
    assert!(!claim.join("claim.json").exists());
    assert!(!claim.join(thrum_cli::CONNECTIONS_FILE).exists());

    // The review, through thrumctl itself inside a Claude Code session, after a run that was
    // stopped: what that run left is neither in the way nor attached.
    let home = dir.join("home");
    let claim = home.join(".cache/thrum/claims/AC-1-review");
    thrum_cli::claim(&config, "AC-1", "review", &claim)
        .await
        .unwrap();
    let job = thrum_cli::read_claim(&claim).unwrap().job.id;
    let left = claim.join(format!("run/job-{job}/out"));
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("old.log"), "the stopped run").unwrap();
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(
        &claude,
        r###"#!/bin/sh
cat > /dev/null
env | cut -d= -f1 > "$HOME/agent-env"
printf '%s\n' "$@" > "$HOME/agent-args"
printf '%s' '{"type":"result","is_error":false,"result":"{\"verdict\":\"pass\",\"summary\":\"Fine.\",\"body\":\"## Findings\\nNone.\\n\\n## Contracts\\nNone.\\n\\n## Gates\\nnone\\n\\n## Diff summary\\nNone.\"}","total_cost_usd":0,"usage":{"input_tokens":1,"output_tokens":1}}'
"###,
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let run = async |station: &str| {
        let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_thrumctl"))
            .args(["run", "AC-1", station, "--here"])
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
            )
            .env("HOME", &home)
            .env("THRUM_CONFIG", home.join("none.json"))
            .env("THRUM_URL", &config.server)
            .env("THRUM_TOKEN", &config.token)
            .env("THRUM_GITHUB_API", "http://127.0.0.1:9")
            .env("CLAUDECODE", "1")
            .env("CLAUDE_CODE_SESSION_ID", "the-parent")
            .env("CLAUDE_CODE_OAUTH_TOKEN", "a-sign-in")
            .output()
            .await
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let saved = claim.join("out/mine.png");
    std::fs::write(&saved, b"\x89PNG").unwrap();
    let (ok, _, err) = run("review").await;
    assert!(!ok);
    assert!(err.contains("holds files this session saved"), "{err}");
    std::fs::remove_file(&saved).unwrap();

    let lock = std::fs::File::create(claim.join("run.lock")).unwrap();
    lock.lock().unwrap();
    let (ok, _, err) = run("review").await;
    assert!(!ok);
    assert!(err.contains("already running here"), "{err}");
    drop(lock);

    let (ok, out, err) = run("review").await;
    assert!(ok, "{out}{err}");
    assert!(out.contains("AC-1 review · pass"), "{out}{err}");
    let a = thrum_cli::artifact(&api, "AC-1", Some("review"))
        .await
        .unwrap();
    assert_eq!(a["runner"]["fresh"], true);
    assert!(!a.to_string().contains("old.log"), "{a}");
    let env = std::fs::read_to_string(home.join("agent-env")).unwrap();
    let has = |name: &str| env.lines().any(|l| l == name);
    assert!(has("CLAUDE_CODE_OAUTH_TOKEN"), "its own sign-in stays");
    for name in ["CLAUDECODE", "CLAUDE_CODE_SESSION_ID", "THRUM_TOKEN"] {
        assert!(!has(name), "{name} reached the agent");
    }

    assert!(!claim.join("run").exists());

    // Its agent may run what the person's own rules say, else a runner's defaults.
    let args = || std::fs::read_to_string(home.join("agent-args")).unwrap();
    let claim_check = async || {
        let dir = home.join(".cache/thrum/claims/AC-1-check");
        thrum_cli::claim(&config, "AC-1", "check", &dir)
            .await
            .unwrap();
    };
    claim_check().await;
    let (ok, out, err) = run("check").await;
    assert!(ok, "{out}{err}");
    assert!(args().contains("Bash(cargo test:*)"), "{}", args());
    let file = home.join("allow");
    assert!(
        err.contains(&format!(
            "a runner's defaults, as there is no {}",
            file.display()
        )),
        "{err}"
    );
    std::fs::write(home.join("allow"), "# mine\n\nBash(gh pr view:*)\n").unwrap();
    claim_check().await;
    let (ok, out, err) = run("check").await;
    assert!(ok, "{out}{err}");
    assert!(args().contains("Bash(gh pr view:*)"), "{}", args());
    assert!(!args().contains("Bash(cargo test:*)"), "{}", args());
    assert!(!args().contains("# mine"), "{}", args());
    assert!(
        err.contains(&format!(
            "Allow rules for its commands: 1, from {}.",
            file.display()
        )),
        "{err}"
    );
    let empty = home.join("empty-allow");
    std::fs::write(&empty, "# none yet\n").unwrap();
    let none = thrum_cli::allowed_here(Vec::new(), &empty).unwrap();
    assert!(none.rules.contains(&"Bash(cargo test:*)".to_owned()));
    assert!(none.from.ends_with("empty-allow names none"), "{none:?}");
    let given = thrum_cli::allowed_here(vec!["Bash(ls)".to_owned()], &file).unwrap();
    assert_eq!(given.rules, ["Bash(ls)"]);
    assert_eq!(given.from, "given with --allow");

    // Answered by hand after a stopped run: a connection's secret leaves neither in the answer
    // nor on the disk.
    thrum_cli::claim(&config, "AC-1", "review", &claim)
        .await
        .unwrap();
    std::fs::write(
        claim.join(thrum_cli::CONNECTIONS_FILE),
        json!({ "env": { "GRAFANA_TOKEN": "glsa_secret_value" } }).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(claim.join("run/job-stopped/private")).unwrap();
    let by_hand = Answer {
        verdict: Verdict::Pass,
        summary: "Read by hand.".to_owned(),
        body: "## Findings\nNone; glsa_secret_value.\n\n## Contracts\nNone.".to_owned(),
        links: Vec::new(),
        parts: Vec::new(),
        model: None,
        next: None,
        decisions: Vec::new(),
        findings: Vec::new(),
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
    };
    thrum_cli::submit(&claim, &config, by_hand).await.unwrap();
    let a = thrum_cli::artifact(&api, "AC-1", Some("review"))
        .await
        .unwrap();
    assert!(
        a["body"]
            .as_str()
            .unwrap()
            .contains("[secret GRAFANA_TOKEN]"),
        "{a}"
    );
    assert!(!claim.join("run").exists());
    assert!(!claim.join(thrum_cli::CONNECTIONS_FILE).exists());

    let (ok, _, err) = thrumctl(&config, &home, &["run", "AC-1", "plan", "--here"]).await;
    assert!(!ok);
    assert!(err.contains("thrumctl claim AC-1 plan"), "{err}");
    let body = dir.join("review.md");
    std::fs::write(&body, "## Findings\nNone.\n\n## Contracts\nNone.\n").unwrap();
    let (ok, _, err) = thrumctl(
        &config,
        &home,
        &[
            "post",
            "AC-1",
            "review",
            "--verdict",
            "pass",
            "--summary",
            "Fine.",
            "--body-file",
            body.to_str().unwrap(),
        ],
    )
    .await;
    assert!(!ok);
    assert!(err.contains("thrumctl run AC-1 review --here"), "{err}");
}

/// A session's review is not verified: a findings file with `verification` is
/// refused, one without reads as before.
#[test]
fn a_sessions_findings_file_may_not_carry_a_verification() {
    let dir = std::env::temp_dir().join(format!("thrum-cli-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("findings.json");
    let finding = json!({ "severity": "major", "file": "src/a.rs", "line": 3,
                          "problem": "It panics on an empty list.", "fix": "Return None." });
    std::fs::write(&file, json!([finding.clone()]).to_string()).unwrap();
    let read = thrum_cli::read_findings(&file).unwrap();
    assert_eq!(read.len(), 1);
    assert!(read[0].counts());
    let mut verified = finding;
    verified["verification"] = json!({ "result": "rejected", "reason": "It cannot." });
    std::fs::write(&file, json!([verified]).to_string()).unwrap();
    let refused = thrum_cli::read_findings(&file).unwrap_err().to_string();
    assert_eq!(
        refused,
        format!(
            "{}: finding 1: only the runner's verifier sets `verification`; leave it \
             out",
            file.display()
        )
    );
    std::fs::remove_dir_all(dir).ok();
}

/// A fix round's review from a session: the statuses file is read, statuses that miss
/// a previous finding are refused before anything is sent, and the artifact's reading shows a
/// finding's other places and the statuses.
#[tokio::test]
async fn a_sessions_fix_round_gives_each_previous_finding_a_status() {
    let dir = std::env::temp_dir().join(format!("thrum-cli-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("previous.json");
    std::fs::write(
        &file,
        json!([{ "finding": 1, "status": "fixed" }]).to_string(),
    )
    .unwrap();
    let statuses = thrum_cli::read_previous_findings(&file).unwrap();
    assert_eq!(statuses[0].status, thrum_protocol::PreviousStatus::Fixed);
    std::fs::write(
        &file,
        json!([{ "finding": 1, "status": "done" }]).to_string(),
    )
    .unwrap();
    let unread = format!(
        "{:#}",
        thrum_cli::read_previous_findings(&file).unwrap_err()
    );
    assert!(
        unread.starts_with(&format!(
            "{} is not a JSON array of statuses {{finding, status: \
             fixed|not_fixed|not_applicable, reason?}}",
            file.display()
        )),
        "{unread}"
    );

    // A claim of the round-2 example job; the board is never reached.
    let job: thrum_protocol::Job = serde_json::from_str(include_str!(
        "../../../schemas/examples/job.v3.review-round.json"
    ))
    .unwrap();
    let claim = dir.join("claim");
    std::fs::create_dir_all(&claim).unwrap();
    let claimed = thrum_cli::Claimed {
        job,
        job_token: "job-token".to_owned(),
        lease_seconds: 600,
        server: "http://board.invalid".to_owned(),
        email: "kim@example.com".to_owned(),
    };
    std::fs::write(
        claim.join("claim.json"),
        serde_json::to_string(&claimed).unwrap(),
    )
    .unwrap();
    let config = Config {
        server: "http://board.invalid".to_owned(),
        token: "staff".to_owned(),
        email: "kim@example.com".to_owned(),
        in_keyring: false,
        from_env: false,
    };
    let answer = Answer {
        verdict: Verdict::Pass,
        summary: "Fixed.".to_owned(),
        body: "## Findings\nNone.\n\n## Contracts\nUnchanged.".to_owned(),
        links: Vec::new(),
        parts: Vec::new(),
        model: None,
        next: None,
        decisions: Vec::new(),
        findings: Vec::new(),
        previous_findings: statuses,
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
    };
    let refused = thrum_cli::submit(&claim, &config, answer)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        refused,
        "the artifact is malformed:\n- a review of a fix round has a `## Previous findings` \
         section\n- previous finding 2 has no status"
    );

    let mut round: Value = serde_json::from_str(include_str!(
        "../../../schemas/examples/artifact.v3.review-round.json"
    ))
    .unwrap();
    // A fixed status may carry a blank reason; it reads as none.
    round["previous_findings"][0]["reason"] = json!(" ");
    let text = thrum_cli::artifact_text(&round);
    assert!(
        text.contains(
            "  Fix: Format with `NumberFormat.decimalPattern(locale)`.\n  Also at: \
             lib/statement/footer.dart:20, lib/statement/summary.dart\n"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "## Previous finding statuses\n\n- 1. fixed\n- 2. not_applicable: The width cache \
             was removed; widths are measured on each build.\n"
        ),
        "{text}"
    );
    std::fs::remove_dir_all(dir).ok();
}
