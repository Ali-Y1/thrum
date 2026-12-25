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
        { "key": "AC-2", "title": "Print does nothing", "state": "plan", "outcome": null,
          "similarity": 0.834 },
        { "key": "AC-3", "title": "Login is slow", "state": "close", "outcome": "done",
          "similarity": null },
    ]);
    assert_eq!(
        related_text("AC-1", &list),
        "- AC-2 Print does nothing [plan] · 83% alike\n\
             - AC-3 Login is slow [close]\n"
    );
    assert_eq!(related_text("AC-1", &json!([])), "Nothing like AC-1.\n");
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
        chat_limits_text("AC", "ana@acme.example", &v),
        "ana@acme.example's chat limits in AC:\n\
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
        super::sort_text("AC", &none),
        "AC has no sort file: its items are not sorted (the board holds no \
             THRUM_OPENROUTER_KEY: every sort ends in an error).\n"
    );
    let saved = json!({ "version": 2, "file": { "threshold": 0.85 }, "created_by": "Kim",
                            "key": true });
    assert_eq!(
        super::sort_text("AC", &saved),
        "AC sort file, version 2 by Kim (the board holds THRUM_OPENROUTER_KEY):\n\n\
             {\n  \"threshold\": 0.85\n}\n"
    );
    let run = json!({ "artifact": { "verdict": "pass", "summary": "Sorted: type error.",
                                        "body": "## Answers\n\n| type | error |\n" } });
    assert_eq!(
        super::sort_run_text("AC-1", &run),
        "AC-1: sort pass — Sorted: type error.\n\n## Answers\n\n| type | error |\n"
    );
    assert!(super::sort_run_text("AC-1", &json!({ "artifact": null })).contains("nothing to ask"));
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
          "regressions": [ { "item": "AC-9", "question": "label:type",
                             "source": "confirmed", "truth": "error",
                             "draft": "feature" } ],
          "reasons": [ { "change": "type instructions", "reason": "Requests read as errors." } ],
          "base": { "threshold": 0.85 }, "draft": { "threshold": 0.9 } },
        { "id": "11111111-0000-0000-0000-000000000000", "status": "rejected",
          "base_version": 2, "examples": 12, "cost_usd_micros": 50000, "decided_by": "Kim" }
    ]);
    let text = super::sort_proposals_text("AC", &list);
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
        text.contains("  - AC-9 label:type (confirmed): error → feature"),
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
                           examples, $0.0500, decided by Kim\n"
        ),
        "{text}"
    );
    assert_eq!(super::proposal_id(&list, "7D0C").unwrap(), list[0]["id"]);
    assert!(super::proposal_id(&list, "9").is_err());
    assert_eq!(
        super::sort_proposals_text("AC", &json!([])),
        "AC has no sort proposals.\n"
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
    assert_eq!(Find::default().items_path("AC"), "/orgs/AC/items");
    let find = Find {
        q: Some("refund tax & 100%".to_owned()),
        priority: Some("urgent,high".to_owned()),
        label: Some(" ".to_owned()),
        kind: None,
        sort: Some("updated".to_owned()),
        // Filtered here: `epic=` is staff only, and so is what is finished.
        epic: EpicFilter::parse("AC-25"),
        closed: true,
    };
    assert_eq!(
        find.items_path("AC"),
        "/orgs/AC/items?q=refund+tax+%26+100%25&priority=urgent%2Chigh&sort=updated"
    );
}

#[test]
fn a_card_shows_a_priority_other_than_normal_and_its_labels() {
    let card = serde_json::json!({
        "key": "AC-1", "title": "Refund tax", "kind": "bug",
        "project": { "slug": "main" }, "priority": "urgent", "labels": ["money"],
        "jobs": [], "parts": [], "needs_you": false,
    });
    assert_eq!(
        super::card_line(&card, super::Place::Column),
        "- AC-1 Refund tax [bug · main · urgent] #money"
    );
    let plain = serde_json::json!({
        "key": "AC-2", "title": "Title", "kind": "task", "project": { "slug": "main" },
        "priority": "normal", "labels": [], "jobs": [], "parts": [], "needs_you": false,
    });
    assert_eq!(
        super::card_line(&plain, super::Place::Column),
        "- AC-2 Title [task · main]"
    );
}

/// AC-4 an epic with AC-1 (Build) and AC-2 (Plan), AC-3 loose in Plan, AC-6 an epic
/// with AC-5 (Review); `in_columns` is each epic's choice, `None` a board that sends none.
fn epic_items(ac4: Option<bool>, ac6: Option<bool>) -> Vec<serde_json::Value> {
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
        epic("AC-4", "ERP integration", 2, ac4),
        card("AC-1", "Paginate lists", "build", Some("AC-4")),
        card("AC-2", "Filter by date", "plan", Some("AC-4")),
        card("AC-3", "Loose one", "plan", None),
        epic("AC-6", "Reports", 1, ac6),
        card("AC-5", "Totals", "review", Some("AC-6")),
    ]
}

#[test]
fn members_of_an_epic_in_the_columns_stand_in_them_tagged() {
    // No choice sent (an older board) reads as in the columns.
    for (ac4, ac6) in [(None, None), (Some(true), Some(true))] {
        assert_eq!(
            super::board_text(
                epic_items(ac4, ac6),
                false,
                &EpicFilter::All,
                &super::View::default()
            ),
            "## Epics (2)\n\
                 - AC-4 ERP integration [epic · main] · Open · 0 of 2 closed\n\
                 \x20 2 cards in the columns\n\
                 - AC-6 Reports [epic · main] · Open · 0 of 1 closed\n\
                 \x20 1 card in the columns\n\
                 \n\
                 ## Plan (2)\n\
                 - AC-2 [AC-4] Filter by date [task · main]\n\
                 - AC-3 Loose one [task · main]\n\
                 \n\
                 ## Build (1)\n\
                 - AC-1 [AC-4] Paginate lists [task · main]\n\
                 \n\
                 ## Review (1)\n\
                 - AC-5 [AC-6] Totals [task · main]\n\n"
        );
    }
}

#[test]
fn members_of_a_grouped_epic_are_its_rows_and_absent_from_the_columns() {
    assert_eq!(
        super::board_text(
            epic_items(Some(false), None),
            false,
            &EpicFilter::All,
            &super::View::default()
        ),
        "## Epics (2)\n\
             - AC-4 ERP integration [epic · main] · Open · 0 of 2 closed\n\
             \x20 - AC-2 Filter by date [task · main] · Plan\n\
             \x20 - AC-1 Paginate lists [task · main] · Build\n\
             - AC-6 Reports [epic · main] · Open · 0 of 1 closed\n\
             \x20 1 card in the columns\n\
             \n\
             ## Plan (1)\n\
             - AC-3 Loose one [task · main]\n\
             \n\
             ## Review (1)\n\
             - AC-5 [AC-6] Totals [task · main]\n\n"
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
                &EpicFilter::parse("ac4"),
                &super::View::default()
            ),
            "## Epics (1)\n\
                 - AC-4 ERP integration [epic · main] · Open · 0 of 2 closed\n\
                 \x20 2 cards in the columns\n\
                 \n\
                 ## Plan (1)\n\
                 - AC-2 Filter by date [task · main]\n\
                 \n\
                 ## Build (1)\n\
                 - AC-1 Paginate lists [task · main]\n\n"
        );
    }
    // A key that is not an epic is not an epic's board.
    assert_eq!(
        super::board_text(
            epic_items(None, None),
            false,
            &EpicFilter::parse("AC-3"),
            &super::View::default()
        ),
        "No items in AC-3.\n\n"
    );
}

#[test]
fn no_epic_shows_the_items_in_none_and_no_epic_cards() {
    assert_eq!(EpicFilter::parse(" None "), EpicFilter::None);
    assert_eq!(
        super::board_text(
            epic_items(Some(false), None),
            false,
            &EpicFilter::None,
            &super::View::default()
        ),
        "## Plan (1)\n- AC-3 Loose one [task · main]\n\n"
    );
}

#[test]
fn finished_epics_and_old_closed_items_are_left_out_unless_asked() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-11-09T12:00:00Z")
        .unwrap()
        .to_utc();
    let shown_hiding = super::View {
        hide: Some(super::Window { days: 14, now }),
        flat: false,
    };
    let mut items = epic_items(Some(false), None);
    // AC-4 is done; its members closed 3 and 20 days ago. AC-3 closed at a time unknown.
    items[0]["state"] = json!("done");
    for (n, at) in [(1, "2026-11-06T12:00:00Z"), (2, "2026-10-20T12:00:00Z")] {
        items[n]["state"] = json!("close");
        items[n]["outcome"] = json!("done");
        items[n]["closed_at"] = json!(at);
    }
    items[3]["state"] = json!("close");
    let shown = super::board_text(items.clone(), false, &EpicFilter::All, &shown_hiding);
    assert_eq!(
        shown,
        "## Epics (1)\n\
         - AC-6 Reports [epic · main] · Open · 0 of 1 closed\n\
         \x20 1 card in the columns\n\
         \n\
         ## Review (1)\n\
         - AC-5 [AC-6] Totals [task · main]\n\
         \n\
         ## Close (1)\n\
         - AC-1 [AC-4] Paginate lists [task · main]\n\
         \n\
         Not shown: 1 finished epic and 2 items closed over 14 days ago; --closed shows \
         them.\n\n"
    );
    // The epic chosen stays, with what of it is recent.
    let one = super::board_text(
        items.clone(),
        false,
        &EpicFilter::parse("AC-4"),
        &shown_hiding,
    );
    assert!(
        one.starts_with("## Epics (1)\n- AC-4 ERP integration"),
        "{one}"
    );
    assert!(one.contains("## Close (1)\n- AC-1 Paginate lists"), "{one}");
    assert!(one.ends_with("Not shown: 1 item closed over 14 days ago; --closed shows them.\n\n"));
    // Without a window, everything, as before.
    assert!(
        !super::board_text(items, false, &EpicFilter::All, &super::View::default())
            .contains("Not shown")
    );
}

#[test]
fn a_flat_board_has_no_epic_cards_and_every_member_in_its_column() {
    let flat = super::View {
        hide: None,
        flat: true,
    };
    // Whatever the reader chose per epic.
    assert_eq!(
        super::board_text(
            epic_items(Some(false), None),
            false,
            &EpicFilter::All,
            &flat
        ),
        "## Plan (2)\n\
         - AC-2 [AC-4] Filter by date [task · main]\n\
         - AC-3 Loose one [task · main]\n\
         \n\
         ## Build (1)\n\
         - AC-1 [AC-4] Paginate lists [task · main]\n\
         \n\
         ## Review (1)\n\
         - AC-5 [AC-6] Totals [task · main]\n\n"
    );
    // One epic chosen still shows its card.
    let one = super::board_text(
        epic_items(None, None),
        false,
        &EpicFilter::parse("AC-4"),
        &flat,
    );
    assert!(
        one.starts_with("## Epics (1)\n- AC-4 ERP integration"),
        "{one}"
    );
    assert_eq!(
        super::board_view_text(true),
        "Flat: every member stands in its column; reach an epic with --epic.\n"
    );
}

#[test]
fn needs_you_keeps_the_epic_of_a_member_that_waits_and_its_place() {
    let mut items = epic_items(None, Some(false));
    items[1]["needs_you"] = json!(true);
    items[5]["needs_you"] = json!(true);
    assert_eq!(
        super::board_text(items, true, &EpicFilter::All, &super::View::default()),
        "## Epics (2)\n\
             - AC-4 ERP integration [epic · main] · Open · 0 of 2 closed\n\
             \x20 1 card in the columns\n\
             - AC-6 Reports [epic · main] · Open · 0 of 1 closed\n\
             \x20 - ▶ AC-5 Totals [task · main] · Review\n\
             \n\
             ## Build (1)\n\
             - ▶ AC-1 [AC-4] Paginate lists [task · main]\n\n"
    );
}

#[test]
fn the_epic_board_body_holds_each_key_once_with_the_same_choice() {
    let keys = ["ac25".to_owned(), "AC-60".to_owned(), "AC-25".to_owned()];
    assert_eq!(
        super::epic_board_body(&keys, false),
        json!({ "in_columns": { "AC-25": false, "AC-60": false } })
    );
    assert_eq!(
        super::epic_board_text(&[("AC-25".to_owned(), true), ("AC-60".to_owned(), false)]),
        "AC-25: its members stand in the columns\n\
             AC-60: its members are grouped on its card\n"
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
            get(|| async { Json(json!([{ "key": "AC", "name": "S", "role": "staff" }])) }),
        )
        .route(
            "/api/v1/orgs/AC/items",
            get(
                |State(seen): State<Seen>, RawQuery(q): RawQuery| async move {
                    seen.lock()
                        .unwrap()
                        .push(format!("GET items?{}", q.unwrap_or_default()));
                    Json(json!([
                        { "key": "AC-4", "kind": "epic", "in_columns": true },
                        { "key": "AC-6", "kind": "epic", "in_columns": false },
                        { "key": "AC-7", "kind": "task", "in_columns": null }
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
    assert_eq!(keys, ["AC-4", "AC-6"]);
    let stored = super::set_epic_board(&api, &keys, false).await.unwrap();
    assert_eq!(
        stored,
        [("AC-4".to_owned(), false), ("AC-6".to_owned(), false)]
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "GET items?kind=epic",
            r#"PUT {"in_columns":{"AC-4":false,"AC-6":false}}"#
        ]
    );
}

use super::*;

#[test]
fn the_sign_in_is_read_from_the_chosen_file_else_the_thrum_one() {
    let home = std::env::temp_dir().join(format!("thrumctl-home-{}", Uuid::new_v4()));
    let own = home.join(".config/thrum/cli.json");
    assert_eq!(Config::path_from(None, &home), own);
    // Not signed in: it says how to.
    let err = Config::load_from(None, &home, None).unwrap_err();
    assert!(err.to_string().contains("run `thrumctl login`"), "{err}");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::fs::write(
        &own,
        r#"{"server": "https://board.example", "token": "t", "email": "a@b.example"}"#,
    )
    .unwrap();
    assert_eq!(
        Config::load_from(None, &home, None).unwrap().server,
        "https://board.example"
    );
    // A chosen file is the only place looked at.
    let chosen = home.join("elsewhere.json").display().to_string();
    let err = Config::load_from(Some(chosen), &home, None).unwrap_err();
    assert!(err.to_string().contains("run `thrumctl login`"), "{err}");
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
    assert_eq!(org_of("AC-12"), "AC");
    assert_eq!(normalize_key("ac1"), "AC-1");
    assert_eq!(normalize_key(" ac-12 "), "AC-12");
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
    // What needs staff outside the items, first on the board.
    let attention = json!({
        "runners": [{ "name": "ec2", "health": {
            "cause": "agent_sign_in", "since": "2026-11-18T13:00:00Z",
            "fix": "Sign Claude Code in again on runner ec2: `claude auth login` as the \
                    runner's user; it resumes by itself." } }],
        "waiting": [
            { "item": { "key": "AC-195", "title": "t" }, "station": "triage", "why": "unhealthy" },
            { "item": { "key": "AC-17.3", "title": "t" }, "station": "build", "why": "unhealthy" },
            { "item": { "key": "AC-9", "title": "t" }, "station": "verify", "why": "no_runner" },
        ],
    });
    assert_eq!(
        attention_text(&attention),
        "▶ runner ec2 cannot work since 2026-11-18 13:00 UTC: Claude Code could not sign in. \
         Sign Claude Code in again on runner ec2: `claude auth login` as the runner's user; it \
         resumes by itself.\n\
         ▶ 2 jobs wait with no runner that may take them (their runners cannot work): AC-195 \
         triage, AC-17.3 build\n\
         ▶ 1 job waits with no runner that may take it (no runner carries their labels): AC-9 \
         verify\n"
    );
    assert_eq!(attention_text(&json!({ "runners": [], "waiting": [] })), "");
    // A decision the board settles says when; one it settled says so.
    let mut d = json!({ "id": "0123456789", "station": "sort", "key": "module",
        "question": "Which module label fits AC-1?", "status": "open", "blocking": false,
        "other": true, "settles_at": "2026-11-21T09:00:00Z",
        "options": [{ "label": "mod-billing", "recommended": true }, { "label": "mod-payments" }] });
    assert!(
        decision_line(&d).ends_with(
            "open (the board takes the recommended option at 2026-11-21 09:00 UTC unless you \
             answer)"
        ),
        "{}",
        decision_line(&d)
    );
    d["status"] = json!("answered");
    d["settles_at"] = Value::Null;
    d["answer"] = json!({ "choice": 0, "by": { "name": null }, "settled": true });
    assert!(
        decision_line(&d).ends_with("answered: mod-billing, settled by the board"),
        "{}",
        decision_line(&d)
    );
    // The jobs that failed again after the board's rerun.
    let merge = json!({ "kind": "merge", "ci_failed": ["test (ubuntu)", "lint"], "on": "staff" });
    assert_eq!(
        waiting_text(&merge, true),
        Some("waits for you to merge; CI failed again: test (ubuntu), lint".to_owned())
    );
    assert_eq!(
        waiting_text(&json!({ "kind": "merge", "on": "staff" }), false),
        Some("waits for staff to merge".to_owned())
    );
    // The board's merge, or why it is staff's.
    let board = json!({ "kind": "merge", "on": "staff",
                        "board": { "merges": true, "because": "GitHub says it can be merged" } });
    assert_eq!(
        waiting_text(&board, true),
        Some("the board merges this when GitHub says it can be merged".to_owned())
    );
    let staff = json!({ "kind": "merge", "on": "staff",
                        "board": { "merges": false, "because": "touches 2 contract files",
                                   "contract_files": 2 } });
    assert_eq!(
        waiting_text(&staff, true),
        Some("waits for you to merge: touches 2 contract files".to_owned())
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
    let merge = json!({ "kind": "merge", "on": "staff" });
    assert_eq!(
        waiting_text(&merge, true),
        Some("waits for you to merge".to_owned())
    );
    assert_eq!(
        waiting_text(&merge, false),
        Some("waits for staff to merge".to_owned())
    );
    assert_eq!(
        waiting_text(&json!({ "kind": "blocked", "on": null }), true),
        None
    );
    assert_eq!(waiting_text(&Value::Null, false), None);
    assert_eq!(needs_you_mark(&json!({ "needs_you": true })), "▶ ");
    assert_eq!(needs_you_mark(&json!({ "needs_you": false })), "");
}

#[test]
fn a_budget_reads_as_dollars_time_and_tokens() {
    let budget = |tokens: u64, seconds: u64, usd_micros: u64| {
        budget_text(&json!({ "tokens": tokens, "seconds": seconds, "usd_micros": usd_micros }))
    };
    assert_eq!(
        budget(4_000_000, 1_800, 3_000_000),
        "$3.00 · 30 min · 4 000 000 tokens"
    );
    assert_eq!(budget(100_000, 20, 10_000), "$0.01 · 20 s · 100 000 tokens");
    assert_eq!(
        budget(999, 90, 0),
        "no dollar ceiling · 1 min 30 s · 999 tokens"
    );
    assert_eq!(
        budget(30_000_000, 7_200, 20_500_000),
        "$20.50 · 120 min · 30 000 000 tokens"
    );
}

#[test]
fn budget_amounts_parse_or_say_why_not() {
    assert_eq!(parse_budget_usd("10"), Ok(10_000_000));
    assert_eq!(parse_budget_usd("$2.50"), Ok(2_500_000));
    assert_eq!(parse_budget_usd("0"), Ok(0));
    assert!(parse_budget_usd("default").is_err());
    assert!(parse_budget_usd("-1").is_err());
    assert_eq!(parse_budget_minutes("30"), Ok(30));
    assert!(parse_budget_minutes("0").is_err());
    assert!(parse_budget_minutes("1.5").is_err());
    assert!(parse_budget_minutes(&u64::MAX.to_string()).is_err());
    assert_eq!(parse_budget_tokens("4000000"), Ok(4_000_000));
    assert_eq!(parse_budget_tokens("4_000_000"), Ok(4_000_000));
    assert_eq!(parse_budget_tokens("4,000,000"), Ok(4_000_000));
    assert!(parse_budget_tokens("0").is_err());
    assert!(parse_budget_tokens("many").is_err());
}

#[test]
fn budgets_list_every_step_and_a_change_reads_before_and_after() {
    let step = |station: &str, usd: u64| {
        json!({ "station": station,
                "budget": { "tokens": 4_000_000, "seconds": 1_800, "usd_micros": usd } })
    };
    let workflow = json!({ "stations": {
        "test": [step("verify", 3_000_000)],
        "plan": [step("triage", 4_000_000), step("plan", 3_000_000)],
    } });
    assert_eq!(
        budgets_text("AC", &workflow),
        "AC's budgets, for one run of each station:\n\
         - triage (in plan): $4.00 · 30 min · 4 000 000 tokens\n\
         - plan (in plan): $3.00 · 30 min · 4 000 000 tokens\n\
         - verify (in test): $3.00 · 30 min · 4 000 000 tokens\n"
    );
    assert_eq!(step_of("AC", &workflow, "verify").unwrap(), ("test", 0));
    assert_eq!(step_of("AC", &workflow, "plan").unwrap(), ("plan", 1));
    assert_eq!(
        step_of("AC", &workflow, "sort").unwrap_err().to_string(),
        "no column of AC's workflow runs a \"sort\" station: its stations are triage, plan, \
         verify"
    );

    let before = step("verify", 3_000_000)["budget"].clone();
    let after = step("verify", 10_000_000)["budget"].clone();
    let changed = BudgetChanged {
        column: "test".to_owned(),
        before: before.clone(),
        after,
    };
    assert_eq!(
        budget_changed_text("AC", " Verify ", &changed),
        "AC's verify (in test), for one run:\n\
         - before: $3.00 · 30 min · 4 000 000 tokens\n\
         - after: $10.00 · 30 min · 4 000 000 tokens\n"
    );
    let same = BudgetChanged {
        column: "test".to_owned(),
        before: before.clone(),
        after: before,
    };
    assert_eq!(
        budget_changed_text("AC", "verify", &same),
        "AC's verify (in test) already has that budget; nothing changed.\n\
         - $3.00 · 30 min · 4 000 000 tokens\n"
    );
}

fn asked(id: &str, question: &str, status: &str, options: serde_json::Value) -> Value {
    json!({ "id": id, "key": id, "station": "triage", "question": question,
            "options": options, "other": true, "blocking": true, "status": status })
}

#[test]
fn the_recommended_option_of_each_open_decision_is_found() {
    let item = json!({ "decisions": [
        asked("d-1", " Is it a bug? ", "open", json!([
            { "label": "A bug", "effect": " Goes to Plan as a bug. ", "recommended": true },
            { "label": "A feature", "effect": null, "recommended": false },
        ])),
        asked("d-2", "Which space?", "open", json!([
            { "label": "Skyla" }, { "label": "Internal", "recommended": false },
        ])),
        asked("d-3", "Which module?", "open", json!([
            { "label": "Invoices" }, { "label": "Reports", "effect": "", "recommended": true },
        ])),
        asked("d-4", "Already settled?", "answered", json!([
            { "label": "Yes", "recommended": true },
        ])),
        asked("d-5", "Dropped?", "dropped", json!([{ "label": "Yes", "recommended": true }])),
    ] });
    let (with, without) = recommended_of(&item);
    assert_eq!(
        with,
        vec![
            RecommendedAnswer {
                id: "d-1".to_owned(),
                question: "Is it a bug?".to_owned(),
                choice: 0,
                label: "A bug".to_owned(),
                effect: Some("Goes to Plan as a bug.".to_owned()),
            },
            RecommendedAnswer {
                id: "d-3".to_owned(),
                question: "Which module?".to_owned(),
                choice: 1,
                label: "Reports".to_owned(),
                effect: None,
            },
        ]
    );
    assert_eq!(without.len(), 1);
    assert_eq!(without[0]["id"], "d-2");
    assert_eq!(recommended_of(&json!({})), (vec![], vec![]));
}

#[test]
fn taking_the_recommended_reads_as_each_question_and_its_option() {
    let taken = vec![
        RecommendedAnswer {
            id: "d-1".to_owned(),
            question: "Is it a bug?".to_owned(),
            choice: 0,
            label: "A bug".to_owned(),
            effect: Some("Goes to Plan as a bug.".to_owned()),
        },
        RecommendedAnswer {
            id: "d-3".to_owned(),
            question: "Which module?".to_owned(),
            choice: 1,
            label: "Reports".to_owned(),
            effect: None,
        },
    ];
    let left = vec![asked(
        "d-2",
        "Which space?",
        "open",
        json!([{ "label": "Skyla" }, { "label": "Internal" }]),
    )];
    let dry = Recommended {
        taken: taken.clone(),
        left: left.clone(),
        gone: Vec::new(),
        item: json!({}),
    };
    assert_eq!(
        recommended_text("AC-7", &dry, true),
        "AC-7: would take the recommended option of 2 decisions (a dry run: nothing \
         answered):\n\
         - Is it a bug? → A bug\n  Goes to Plan as a bug.\n\
         - Which module? → Reports\n\
         Left open, no option is recommended:\n\
         - triage [d-2 · d-2] Which space? — 1. Skyla · 2. Internal · or your own · open \
         (holds the item)\n"
    );
    let done = Recommended {
        taken: taken[..1].to_vec(),
        left,
        gone: taken[1..].to_vec(),
        item: json!({ "decisions_open": 1, "jobs": [{ "station": "triage" }] }),
    };
    assert_eq!(
        recommended_text("AC-7", &done, false),
        "AC-7: took the recommended option of 1 decision:\n\
         - Is it a bug? → A bug\n  Goes to Plan as a bug.\n\
         No longer open when their turn came, not answered:\n\
         - Which module?\n\
         Left open, no option is recommended:\n\
         - triage [d-2 · d-2] Which space? — 1. Skyla · 2. Internal · or your own · open \
         (holds the item)\n\
         AC-7 has 1 open decision(s) left.\n\
         Queued: triage.\n"
    );
    let none = Recommended::default();
    assert_eq!(
        recommended_text("AC-7", &none, false),
        "AC-7 has no open decision with a recommended option; nothing answered.\n"
    );
    assert_eq!(
        recommended_text("AC-7", &none, true),
        "AC-7 has no open decision with a recommended option; nothing to answer.\n"
    );
}
