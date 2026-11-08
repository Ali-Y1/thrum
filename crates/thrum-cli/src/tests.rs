use serde_json::json;

#[test]
fn a_context_reads_as_text() {
    let doc = json!({ "version": 2, "body": "Accounting.\n" });
    assert_eq!(
        context_text(&doc, 1),
        "Version 2:\n\nAccounting.\n\n1 proposal(s) wait for staff.\n"
    );
    assert_eq!(
        context_text(&json!({ "version": null }), 0),
        "No context yet.\n"
    );
    assert_eq!(
        context_text(&json!({ "version": 3, "body": null }), 0),
        "Version 3: cleared.\n"
    );
}

#[test]
fn an_eval_reads_as_a_table() {
    let e = json!({ "judged_items": 40, "related_pairs": 47, "not_related_pairs": 273,
            "scores": [
                { "search": "words", "floor": null, "given": 200, "right_among_given": 0.1,
                  "found_share": 0.4, "left_empty": 0, "none_related": 13 },
                { "search": "meaning", "floor": 0.7, "given": 46, "right_among_given": 0.46,
                  "found_share": 0.45, "left_empty": 10, "none_related": 13 },
            ] });
    assert_eq!(
        eval_text(&e),
        "40 items judged: 47 related pairs, 273 not related.\n\
             search            right    found  given   left empty\n\
             words              0.10     0.40    200         0/13\n\
             meaning 0.70       0.46     0.45     46        10/13\n"
    );
}

#[test]
fn similar_items_read_as_text() {
    let list = json!([
        { "key": "SB-2", "title": "Print does nothing", "state": "plan", "outcome": null,
          "similarity": 0.834 },
        { "key": "SB-3", "title": "Login is slow", "state": "close", "outcome": "done",
          "similarity": null },
    ]);
    assert_eq!(
        related_text("SB-1", &list),
        "- SB-2 Print does nothing [plan] · 83% alike\n\
             - SB-3 Login is slow [close]\n"
    );
    assert_eq!(related_text("SB-1", &json!([])), "Nothing like SB-1.\n");
}

#[test]
fn chat_limits_read_and_parse_as_text() {
    let v = json!({
        "max_messages_per_chat": 10, "max_usd_micros_per_chat": null, "daily_usd_micros": 0,
        "effective": { "max_messages_per_chat": 10, "max_usd_micros_per_chat": 2_500_000,
                       "daily_usd_micros": 0 },
        "updated_by": "Sam", "updated_at": "2026-10-30T09:15:42.123Z"
    });
    assert_eq!(
        chat_limits_text("SB", "ana@acme.example", &v),
        "ana@acme.example's chat limits in SB:\n\
             - messages per chat: 10 (set for them)\n\
             - cost per chat: $2.50 (the org's default)\n\
             - cost per day: no limit (set for them)\n\
             Last set by Sam at 2026-10-30T09:15.\n"
    );
    assert_eq!(usd_text(5_000), "$0.005");
    assert_eq!(usd_text(2_000_000), "$2.00");
    assert_eq!(parse_usd("2.5"), Ok(LimitValue::Set(2_500_000)));
    assert_eq!(parse_usd("$0.005"), Ok(LimitValue::Set(5_000)));
    assert_eq!(parse_usd(".75"), Ok(LimitValue::Set(750_000)));
    assert_eq!(parse_usd("0"), Ok(LimitValue::Set(0)));
    assert_eq!(parse_usd("Default"), Ok(LimitValue::Default));
    for bad in ["", ".", "1.2345678", "-1", "1,5", "two"] {
        assert!(parse_usd(bad).is_err(), "{bad}");
    }
    assert_eq!(parse_count("30"), Ok(LimitValue::Set(30)));
    assert_eq!(parse_count("default"), Ok(LimitValue::Default));
    assert!(parse_count("-3").is_err());
}

#[test]
fn a_tuning_reads_as_text() {
    let v = json!({ "embeddings": true,
            "setting": { "min_similarity": 0.7, "identifiers_first": true, "tuned": false },
            "tunings": [
                { "id": "t-2", "started_at": "2026-10-29T10:00:00Z", "status": "running",
                  "judged": 3, "to_judge": 40, "min_similarity": null, "cause": null },
                { "id": "t-1", "started_at": "2026-10-22T10:00:00Z", "status": "proposed",
                  "judged": 40, "to_judge": 40, "min_similarity": 0.6,
                  "identifiers_first": false, "cause": null,
                  "scores": { "base": { "right_among_given": 0.5, "found_share": 0.5 },
                              "best": { "right_among_given": 0.6, "found_share": 0.8 } } },
            ] });
    assert_eq!(
        tune_text(&v),
        "Floor 0.70, identifiers first (the board's)\n\
             - t-2 2026-10-29T10:00 running · judged 3/40\n\
             - t-1 2026-10-22T10:00 proposed · floor 0.60, identifiers not first · F1 0.50 → 0.69\n"
    );
}

#[test]
fn a_sort_reads_as_text() {
    let none = json!({ "version": null, "file": null, "key": false });
    assert_eq!(
        super::sort_text("SB", &none),
        "SB has no sort file: its items are not sorted (the board holds no \
             THRUM_OPENROUTER_KEY: every sort ends in an error).\n"
    );
    let saved = json!({ "version": 2, "file": { "threshold": 0.85 }, "created_by": "Ali",
                            "key": true });
    assert_eq!(
        super::sort_text("SB", &saved),
        "SB sort file, version 2 by Ali (the board holds THRUM_OPENROUTER_KEY):\n\n\
             {\n  \"threshold\": 0.85\n}\n"
    );
    let run = json!({ "artifact": { "verdict": "pass", "summary": "Sorted: type error.",
                                        "body": "## Answers\n\n| type | error |\n" } });
    assert_eq!(
        super::sort_run_text("SB-1", &run),
        "SB-1: sort pass — Sorted: type error.\n\n## Answers\n\n| type | error |\n"
    );
    assert!(super::sort_run_text("SB-1", &json!({ "artifact": null })).contains("nothing to ask"));
}

#[test]
fn a_proposal_reads_as_scores_regressions_reasons_and_changes() {
    let list = json!([
        { "id": "7d0c1a2b-0000-0000-0000-000000000000", "status": "proposed",
          "base_version": 3, "examples": 40, "cost_usd_micros": 81000, "decided_by": null,
          "scores": [
            { "question": "label:type", "examples": 40,
              "current": { "agree": 30, "auto_set": 36, "auto_set_agree": 29 },
              "draft": { "agree": 35, "auto_set": 32, "auto_set_agree": 31 } } ],
          "regressions": [ { "item": "SB-9", "question": "label:type",
                             "source": "confirmed", "truth": "error",
                             "draft": "feature" } ],
          "reasons": [ { "change": "type instructions", "reason": "Requests read as errors." } ],
          "base": { "threshold": 0.85 }, "draft": { "threshold": 0.9 } },
        { "id": "11111111-0000-0000-0000-000000000000", "status": "rejected",
          "base_version": 2, "examples": 12, "cost_usd_micros": 50000, "decided_by": "Ali" }
    ]);
    let text = super::sort_proposals_text("SB", &list);
    assert!(
        text.starts_with(
            "7d0c1a2b-0000-0000-0000-000000000000 proposed — from version 3, 40 examples, \
                 $0.0810\n"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "  label:type             40  30/40 75%     35/40 87%     36/40 90%     32/40 80%"
        ),
        "{text}"
    );
    assert!(
        text.contains("  - SB-9 label:type (confirmed): error → feature"),
        "{text}"
    );
    assert!(
        text.contains("  - type instructions: Requests read as errors."),
        "{text}"
    );
    assert!(
        text.contains("  -   \"threshold\": 0.85\n  +   \"threshold\": 0.9\n"),
        "{text}"
    );
    assert!(
        text.contains(
            "11111111-0000-0000-0000-000000000000 rejected — from version 2, 12 \
                           examples, $0.0500, decided by Ali\n"
        ),
        "{text}"
    );
    assert_eq!(super::proposal_id(&list, "7D0C").unwrap(), list[0]["id"]);
    assert!(super::proposal_id(&list, "9").is_err());
    assert_eq!(
        super::sort_proposals_text("SB", &json!([])),
        "SB has no sort proposals.\n"
    );
}

#[test]
fn a_line_diff_names_what_changed() {
    assert_eq!(
        super::line_diff("a\nb\nc", "a\nB\nc\nd"),
        ["- b", "+ B", "+ d"]
    );
}

#[test]
fn label_changes_split_plus_minus_and_bare() {
    let (add, remove) = super::label_changes(&[
        "+money".to_owned(),
        "-refunds".to_owned(),
        "gdpr".to_owned(),
    ]);
    assert_eq!(add, ["money", "gdpr"]);
    assert_eq!(remove, ["refunds"]);
}

#[test]
fn the_board_query_carries_only_the_filters_given_encoded() {
    assert_eq!(Find::default().items_path("SB"), "/orgs/SB/items");
    let find = Find {
        q: Some("refund tax & 100%".to_owned()),
        priority: Some("urgent,high".to_owned()),
        label: Some(" ".to_owned()),
        kind: None,
        sort: Some("updated".to_owned()),
        // Filtered here: `epic=` is staff only.
        epic: EpicFilter::parse("SB-25"),
    };
    assert_eq!(
        find.items_path("SB"),
        "/orgs/SB/items?q=refund+tax+%26+100%25&priority=urgent%2Chigh&sort=updated"
    );
}

#[test]
fn a_card_shows_a_priority_other_than_normal_and_its_labels() {
    let card = serde_json::json!({
        "key": "SB-1", "title": "Refund tax", "kind": "bug",
        "project": { "slug": "main" }, "priority": "urgent", "labels": ["money"],
        "jobs": [], "parts": [], "needs_you": false,
    });
    assert_eq!(
        super::card_line(&card, super::Place::Column),
        "- SB-1 Refund tax [bug · main · urgent] #money"
    );
    let plain = serde_json::json!({
        "key": "SB-2", "title": "Title", "kind": "task", "project": { "slug": "main" },
        "priority": "normal", "labels": [], "jobs": [], "parts": [], "needs_you": false,
    });
    assert_eq!(
        super::card_line(&plain, super::Place::Column),
        "- SB-2 Title [task · main]"
    );
}

/// SB-4 an epic with SB-1 (Build) and SB-2 (Plan), SB-3 loose in Plan, SB-6 an epic
/// with SB-5 (Review); `in_columns` is each epic's choice, `None` a board that sends none.
fn epic_items(sb4: Option<bool>, sb6: Option<bool>) -> Vec<serde_json::Value> {
    let card = |key: &str, title: &str, state: &str, epic: Option<&str>| {
        json!({ "key": key, "title": title, "kind": "task", "state": state,
                    "project": { "slug": "main" }, "priority": "normal", "labels": [],
                    "jobs": [], "parts": [], "needs_you": false,
                    "epic": epic.map(|k| json!({ "key": k, "title": "x" })),
                    "in_columns": null })
    };
    let epic = |key: &str, title: &str, total: u64, choice: Option<bool>| {
        let mut e = json!({ "key": key, "title": title, "kind": "epic", "state": "open",
                    "project": { "slug": "main" }, "epic": null,
                    "progress": { "total": total, "by_state": {} } });
        if let Some(c) = choice {
            e["in_columns"] = json!(c);
        }
        e
    };
    vec![
        epic("SB-4", "ERP integration", 2, sb4),
        card("SB-1", "Paginate lists", "build", Some("SB-4")),
        card("SB-2", "Filter by date", "plan", Some("SB-4")),
        card("SB-3", "Loose one", "plan", None),
        epic("SB-6", "Reports", 1, sb6),
        card("SB-5", "Totals", "review", Some("SB-6")),
    ]
}

#[test]
fn members_of_an_epic_in_the_columns_stand_in_them_tagged() {
    // No choice sent (a board from before ADR-0041) reads as in the columns.
    for (sb4, sb6) in [(None, None), (Some(true), Some(true))] {
        assert_eq!(
            super::board_text(epic_items(sb4, sb6), false, &EpicFilter::All),
            "## Epics (2)\n\
                 - SB-4 ERP integration [epic · main] · Open · 0 of 2 closed\n\
                 \x20 2 cards in the columns\n\
                 - SB-6 Reports [epic · main] · Open · 0 of 1 closed\n\
                 \x20 1 card in the columns\n\
                 \n\
                 ## Plan (2)\n\
                 - SB-2 [SB-4] Filter by date [task · main]\n\
                 - SB-3 Loose one [task · main]\n\
                 \n\
                 ## Build (1)\n\
                 - SB-1 [SB-4] Paginate lists [task · main]\n\
                 \n\
                 ## Review (1)\n\
                 - SB-5 [SB-6] Totals [task · main]\n\n"
        );
    }
}

#[test]
fn members_of_a_grouped_epic_are_its_rows_and_absent_from_the_columns() {
    assert_eq!(
        super::board_text(epic_items(Some(false), None), false, &EpicFilter::All),
        "## Epics (2)\n\
             - SB-4 ERP integration [epic · main] · Open · 0 of 2 closed\n\
             \x20 - SB-2 Filter by date [task · main] · Plan\n\
             \x20 - SB-1 Paginate lists [task · main] · Build\n\
             - SB-6 Reports [epic · main] · Open · 0 of 1 closed\n\
             \x20 1 card in the columns\n\
             \n\
             ## Plan (1)\n\
             - SB-3 Loose one [task · main]\n\
             \n\
             ## Review (1)\n\
             - SB-5 [SB-6] Totals [task · main]\n\n"
    );
}

#[test]
fn one_epic_shows_its_card_and_its_members_in_their_columns_untagged() {
    // Whatever the reader chose for it.
    for choice in [Some(false), Some(true), None] {
        assert_eq!(
            super::board_text(
                epic_items(choice, Some(false)),
                false,
                &EpicFilter::parse("sb4")
            ),
            "## Epics (1)\n\
                 - SB-4 ERP integration [epic · main] · Open · 0 of 2 closed\n\
                 \x20 2 cards in the columns\n\
                 \n\
                 ## Plan (1)\n\
                 - SB-2 Filter by date [task · main]\n\
                 \n\
                 ## Build (1)\n\
                 - SB-1 Paginate lists [task · main]\n\n"
        );
    }
    // A key that is not an epic is not an epic's board.
    assert_eq!(
        super::board_text(epic_items(None, None), false, &EpicFilter::parse("SB-3")),
        "No items in SB-3.\n\n"
    );
}

#[test]
fn no_epic_shows_the_items_in_none_and_no_epic_cards() {
    assert_eq!(EpicFilter::parse(" None "), EpicFilter::None);
    assert_eq!(
        super::board_text(epic_items(Some(false), None), false, &EpicFilter::None),
        "## Plan (1)\n- SB-3 Loose one [task · main]\n\n"
    );
}

#[test]
fn needs_you_keeps_the_epic_of_a_member_that_waits_and_its_place() {
    let mut items = epic_items(None, Some(false));
    items[1]["needs_you"] = json!(true);
    items[5]["needs_you"] = json!(true);
    assert_eq!(
        super::board_text(items, true, &EpicFilter::All),
        "## Epics (2)\n\
             - SB-4 ERP integration [epic · main] · Open · 0 of 2 closed\n\
             \x20 1 card in the columns\n\
             - SB-6 Reports [epic · main] · Open · 0 of 1 closed\n\
             \x20 - ▶ SB-5 Totals [task · main] · Review\n\
             \n\
             ## Build (1)\n\
             - ▶ SB-1 [SB-4] Paginate lists [task · main]\n\n"
    );
}

#[test]
fn the_epic_board_body_holds_each_key_once_with_the_same_choice() {
    let keys = ["sb25".to_owned(), "SB-60".to_owned(), "SB-25".to_owned()];
    assert_eq!(
        super::epic_board_body(&keys, false),
        json!({ "in_columns": { "SB-25": false, "SB-60": false } })
    );
    assert_eq!(
        super::epic_board_text(&[("SB-25".to_owned(), true), ("SB-60".to_owned(), false)]),
        "SB-25: its members stand in the columns\n\
             SB-60: its members are grouped on its card\n"
    );
}

/// `epic columns --all`: the org's epics from its list, then one `PUT /me/epic-board`
/// with every one of them, never `epic=` on the list (staff only).
#[tokio::test]
async fn all_puts_every_epic_of_the_org_in_one_request() {
    use axum::extract::{Json, RawQuery, State};
    use axum::routing::{get, put};
    use std::sync::{Arc, Mutex};
    type Seen = Arc<Mutex<Vec<String>>>;
    let seen: Seen = Arc::default();
    let app = axum::Router::new()
        .route(
            "/api/v1/orgs",
            get(|| async { Json(json!([{ "key": "SB", "name": "S", "role": "staff" }])) }),
        )
        .route(
            "/api/v1/orgs/SB/items",
            get(
                |State(seen): State<Seen>, RawQuery(q): RawQuery| async move {
                    seen.lock()
                        .unwrap()
                        .push(format!("GET items?{}", q.unwrap_or_default()));
                    Json(json!([
                        { "key": "SB-4", "kind": "epic", "in_columns": true },
                        { "key": "SB-6", "kind": "epic", "in_columns": false },
                        { "key": "SB-7", "kind": "task", "in_columns": null }
                    ]))
                },
            ),
        )
        .route(
            "/api/v1/me/epic-board",
            put(
                |State(seen): State<Seen>, Json(body): Json<Value>| async move {
                    seen.lock().unwrap().push(format!("PUT {body}"));
                    Json(body)
                },
            ),
        )
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let api = Api::new(&url, "token");

    let keys = super::org_epics(&api, None).await.unwrap();
    assert_eq!(keys, ["SB-4", "SB-6"]);
    let stored = super::set_epic_board(&api, &keys, false).await.unwrap();
    assert_eq!(
        stored,
        [("SB-4".to_owned(), false), ("SB-6".to_owned(), false)]
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "GET items?kind=epic",
            r#"PUT {"in_columns":{"SB-4":false,"SB-6":false}}"#
        ]
    );
}

use super::*;

#[test]
fn a_sign_in_from_before_the_rename_is_copied_to_the_new_place() {
    let home = std::env::temp_dir().join(format!("thrumctl-home-{}", Uuid::new_v4()));
    let legacy = home.join(".config/cairn/cli.json");
    std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    std::fs::write(
        &legacy,
        r#"{"server": "https://board.example", "token": "t", "email": "a@b.example"}"#,
    )
    .unwrap();

    // A chosen file is the only place looked at.
    let chosen = home.join("elsewhere.json").display().to_string();
    let err = Config::load_from(Some(chosen), &home, None).unwrap_err();
    assert!(err.to_string().contains("run `thrumctl login`"), "{err}");

    let config = Config::load_from(None, &home, None).unwrap();
    assert_eq!(config.server, "https://board.example");
    let copied = home.join(".config/thrum/cli.json");
    assert_eq!(Config::path_from(None, &home), copied);
    assert!(copied.exists() && legacy.exists(), "copied, not moved");
    // The new file wins from now on.
    std::fs::write(
        &copied,
        r#"{"server": "https://new.example", "token": "t", "email": "a@b.example"}"#,
    )
    .unwrap();
    assert_eq!(
        Config::load_from(None, &home, None).unwrap().server,
        "https://new.example"
    );
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_token_in_the_environment_wins_and_needs_its_board() {
    assert!(
        Config::from_env(Some("https://b.example".into()), None)
            .unwrap()
            .is_none()
    );
    assert!(
        Config::from_env(Some("https://b.example".into()), Some("  ".into()))
            .unwrap()
            .is_none()
    );
    let c = Config::from_env(Some("https://b.example/".into()), Some("tok".into()))
        .unwrap()
        .unwrap();
    assert_eq!(
        (c.server.as_str(), c.token.as_str(), c.from_env),
        ("https://b.example", "tok", true)
    );
    let err = Config::from_env(None, Some("tok".into())).unwrap_err();
    assert!(err.to_string().contains("THRUM_URL is not"), "{err}");
}

#[test]
fn links_and_media_types() {
    let l = parse_link("pull_request=https://github.com/o/r/pull/3").unwrap();
    assert_eq!(l.kind, LinkKind::PullRequest);
    assert!(parse_link("nope").is_err());
    assert!(parse_link("banana=https://x.example").is_err());
    assert_eq!(media_type_of("Shot.PNG"), Some("image/png"));
    assert_eq!(media_type_of("page.html"), None);
    assert_eq!(org_of("SB-12"), "SB");
    assert_eq!(normalize_key("sb1"), "SB-1");
    assert_eq!(normalize_key(" sb-12 "), "SB-12");
    assert_eq!(normalize_key("OPS702"), "OPS-702");
    assert_eq!(label("wont_do"), "Wont do");
    let held = json!({ "kind": "held", "station": "check", "verdict": "fail", "on": "staff" });
    assert_eq!(
        waiting_text(&held, true),
        Some("held by the check (fail)".to_owned())
    );
    assert_eq!(
        waiting_text(&held, false),
        Some("held by the check (fail), waits for staff".to_owned())
    );
    let approval = json!({ "kind": "approval", "station": "plan", "on": "staff" });
    assert_eq!(
        waiting_text(&approval, true),
        Some("the plan waits for your approval".to_owned())
    );
    assert_eq!(
        waiting_text(&approval, false),
        Some("the plan waits for staff's approval".to_owned())
    );
    let reporter = json!({ "kind": "reporter", "on": "reporter" });
    assert_eq!(
        waiting_text(&reporter, true),
        Some("waits for your answer".to_owned())
    );
    assert_eq!(
        waiting_text(&reporter, false),
        Some("waits for the reporter".to_owned())
    );
    let tester = json!({ "kind": "tester", "on": "tester" });
    assert_eq!(
        waiting_text(&tester, true),
        Some("waits for your test".to_owned())
    );
    assert_eq!(
        waiting_text(&tester, false),
        Some("waits for a tester".to_owned())
    );
    assert_eq!(
        waiting_text(&json!({ "kind": "blocked", "on": null }), true),
        None
    );
    assert_eq!(waiting_text(&Value::Null, false), None);
    assert_eq!(needs_you_mark(&json!({ "needs_you": true })), "▶ ");
    assert_eq!(needs_you_mark(&json!({ "needs_you": false })), "");
}
