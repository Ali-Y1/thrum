use super::*;

fn sb() -> ChatFile {
    serde_json::from_str(include_str!("../../../../docs/examples/chat-example.json")).unwrap()
}

#[test]
fn the_sb_example_is_valid() {
    let f = sb();
    assert_eq!(f.validate(), Ok(()));
    assert_eq!(f.default.model, "claude-sonnet-5-5");
    assert_eq!(f.default.effort, "medium");
    assert_eq!(f.tiers.len(), 3);
    assert_eq!(f.allowed(Role::Reporter), ["file_item", "say", "follow_up"]);
    assert_eq!(f.allowed(Role::Staff).len(), 6);
}

#[test]
fn a_minimal_file_takes_the_defaults() {
    let f: ChatFile = serde_json::from_value(json!({
        "models": { "m": { "input_per_mtok": "1", "output_per_mtok": "2" } },
        "max_price_per_mtok": { "input": "1", "output": "2" },
        "default": { "model": "m", "effort": "low" },
        "tiers": [{ "complexity": "simple", "criteria": "c", "model": "m", "effort": "low" }]
    }))
    .unwrap();
    assert_eq!(f.validate(), Ok(()));
    assert_eq!(f.roles, all_roles());
    assert_eq!(f.limits, Limits::default());
    assert_eq!(
        f.limits.max_usd_micros_per_turn, 0,
        "a turn has no ceiling of its own"
    );
    assert_eq!(f.jev.model, sort::DEFAULT_MODEL);
    assert_eq!(
        f.tools,
        [
            "mcp__thrum__search_items",
            "mcp__thrum__read_item",
            "Bash(thrumctl:*)"
        ]
    );
    assert_eq!(f.allowed(Role::Tester), ["file_item", "say", "follow_up"]);
    assert!(serde_json::from_value::<ChatFile>(json!({ "modelz": {} })).is_err());
}

#[test]
fn every_problem_of_a_file_is_named() {
    let f: ChatFile = serde_json::from_value(json!({
        "roles": ["staff", "staff"],
        "models": {
            "cheap": { "input_per_mtok": "1.00", "output_per_mtok": "five" },
            "dear": { "input_per_mtok": "15.00", "output_per_mtok": "75.00" }
        },
        "max_price_per_mtok": { "input": "3.00", "output": "x" },
        "default": { "model": "opus", "effort": "xhigh" },
        "jev": { "model": " ", "timeout_seconds": 0 },
        "tiers": [
            { "complexity": "Simple", "criteria": "", "model": "cheap", "effort": "low" },
            { "complexity": "hard", "criteria": "h", "model": "dear", "effort": "high" },
            { "complexity": "hard", "criteria": "h", "model": "cheap", "effort": "turbo" }
        ],
        "actions": {
            "reporter": ["file_item", "move", "fly"],
            "staff": ["say", "say"]
        },
        "limits": { "max_usd_micros_per_turn": 0, "max_steps_per_turn": 101,
                    "max_messages_per_chat": 10_001, "timezone": "" },
        "history_messages": 0, "idle_seconds": 1, "queue_seconds": 5, "proposal_seconds": 10,
        "runner_labels": [" "], "tools": [""]
    }))
    .unwrap();
    assert_eq!(
        f.validate(),
        Err(vec![
            "roles: staff is listed twice".to_owned(),
            "models.cheap: output_per_mtok \"five\" is not a decimal of US dollars".to_owned(),
            "models.dear: input_per_mtok 15.00 is above max_price_per_mtok.input 3.00".to_owned(),
            "max_price_per_mtok.output \"x\" is not a decimal of US dollars".to_owned(),
            "default: the model \"opus\" is not in models".to_owned(),
            "default: effort \"xhigh\" is not low, medium, high or max".to_owned(),
            "jev.model is blank".to_owned(),
            "jev.timeout_seconds 0 is not between 1 and 60".to_owned(),
            "tiers[0]: complexity \"Simple\" is not kebab-case".to_owned(),
            "tiers[0]: criteria are blank".to_owned(),
            "tiers[2]: the complexity \"hard\" is listed twice".to_owned(),
            "tiers[2]: effort \"turbo\" is not low, medium, high or max".to_owned(),
            "actions.reporter: move is staff's only: a reporter could not do it by hand".to_owned(),
            "actions.reporter: \"fly\" is no action; one of file_item, say, move, priority, \
                 labels, follow_up"
                .to_owned(),
            "actions.staff: \"say\" is listed twice".to_owned(),
            "limits.max_steps_per_turn 101 is not between 1 and 100".to_owned(),
            "limits.max_messages_per_chat 10001 is not between 0 and 10000".to_owned(),
            "limits.timezone \"\" is not an IANA time zone".to_owned(),
            "history_messages 0 is not between 1 and 200".to_owned(),
            "idle_seconds 1 is not between 60 and 86400".to_owned(),
            "queue_seconds 5 is not between 10 and 3600".to_owned(),
            "proposal_seconds 10 is not between 60 and 604800".to_owned(),
            "runner_labels: a label is blank".to_owned(),
            "tools: a tool is blank".to_owned(),
        ])
    );
    // A reporter's chat never proposes what a reporter could not do, whatever the file says.
    assert_eq!(f.allowed(Role::Reporter), ["file_item"]);
    assert_eq!(
        sb().validate_zone(false),
        Err(vec![
            "limits.timezone \"Asia/Beirut\" is not an IANA time zone".to_owned()
        ])
    );
}

#[test]
fn actions_are_read_strictly() {
    let a: ChatAction = serde_json::from_value(json!({
        "kind": "file_item", "project": "acme", "item_kind": "bug",
        "title": "t", "body": "b"
    }))
    .unwrap();
    assert_eq!(a.kind(), "file_item");
    assert_eq!(a.item(), None);
    let p: ChatAction =
        serde_json::from_value(json!({ "kind": "priority", "item": "SB-1", "priority": "high" }))
            .unwrap();
    assert_eq!(p.item(), Some("SB-1"));
    for bad in [
        json!({ "kind": "say", "item": "SB-1", "body": "b", "extra": 1 }),
        json!({ "kind": "delete", "item": "SB-1" }),
        json!({ "kind": "priority", "item": "SB-1", "priority": "asap" }),
        json!({ "item": "SB-1" }),
    ] {
        assert!(
            serde_json::from_value::<ChatAction>(bad.clone()).is_err(),
            "{bad}"
        );
    }
    let blank = ChatAction::Say {
        item: "SB-1".to_owned(),
        body: " ".to_owned(),
    };
    assert_eq!(blank.shape(), ["the message is blank"]);
}

#[test]
fn a_turns_ceiling_is_the_least_positive_limit() {
    let mut f = sb();
    let own = OwnLimits::default();
    let limits = own.over(&f);
    assert_eq!(
        limits,
        MemberLimits {
            max_messages_per_chat: 30,
            max_usd_micros_per_chat: 2_000_000,
            daily_usd_micros: 5_000_000,
            overridden: false,
        }
    );
    let used = Usage {
        person_messages: 3,
        spent_usd_micros: 1_250_000,
    };
    let today = |spent: i64, cap: i64| Today {
        spent_usd_micros: spent,
        cap_usd_micros: cap,
        resets_at: Utc::now(),
        resets_local: String::new(),
        timezone: "UTC".to_owned(),
    };
    // The file's per-turn value is 0: the chat's remainder, below the day's.
    assert_eq!(
        turn_ceiling(&f, &limits, &used, &today(0, 5_000_000)),
        750_000
    );
    assert_eq!(
        turn_ceiling(&f, &limits, &used, &today(4_900_000, 5_000_000)),
        100_000
    );
    f.limits.max_usd_micros_per_turn = 50_000;
    assert_eq!(
        turn_ceiling(&f, &limits, &used, &today(0, 5_000_000)),
        50_000
    );
    f.limits.max_usd_micros_per_turn = 0;
    let none = OwnLimits {
        max_messages_per_chat: Some(0),
        max_usd_micros_per_chat: Some(0),
        daily_usd_micros: Some(0),
        ..OwnLimits::default()
    }
    .over(&f);
    assert!(none.overridden);
    assert_eq!(turn_ceiling(&f, &none, &used, &today(0, 0)), 0);
    assert_eq!(chat_full(&none, &used), None);
    let full = Usage {
        person_messages: 30,
        spent_usd_micros: 0,
    };
    assert_eq!(
        chat_full(&limits, &full).as_deref(),
        Some("This chat reached its 30 messages; start a new chat.")
    );
    let spent = Usage {
        person_messages: 1,
        spent_usd_micros: 2_000_000,
    };
    assert_eq!(
        chat_full(&limits, &spent).as_deref(),
        Some("This chat spent $2.00 of its $2.00; start a new chat.")
    );
}

#[test]
fn dollars_read_as_cents() {
    assert_eq!(dollars(2_000_000), "2.00");
    assert_eq!(dollars(1_234_567), "1.23");
    assert_eq!(dollars(50_000), "0.05");
    assert_eq!(dollars(1_500), "0.0015");
    assert_eq!(dollars(26_425), "0.02");
    assert_eq!(dollars(9_999), "0.009999");
    assert_eq!(dollars(0), "0.00");
}
