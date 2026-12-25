//! the board chat. The chat file is staff's and validated whole; a chat is its
//! owner's alone; a message queues a turn whose tier Jev picks (a local stand-in here); a runner
//! that asks for chat turns leases it with a chat token that reads as the owner in the chat's
//! org only and writes nothing but its own turn; proposals run as the owner when confirmed;
//! caps refuse with a board line; lost and unclaimed turns end with one.

mod common;

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode as AxumStatus;
use axum::routing::post;
use common::{Org, TestApp, file, org, org_with, spawn, spawn_with};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;

/// sqlx::test gives every test of a binary one shared pool of 20 connections (5 each): this
/// binary's fifteen tests at once, each with a board and its background work, can starve one
/// another's logins under load. Four at a time is enough to keep it quick.
static AT_ONCE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

fn ac_file() -> Value {
    serde_json::from_str(include_str!("../../../docs/examples/chat-example.json")).unwrap()
}

async fn with_chat(app: &TestApp, p: &Org, file: Value) {
    let (status, body) = app
        .put(&format!("/orgs/{}/chat", p.key), &p.staff, file)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn new_chat(app: &TestApp, token: &str) -> String {
    let (status, chat) = app.post("/orgs/AC/chats", token, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{chat}");
    chat["id"].as_str().unwrap().to_owned()
}

async fn say(app: &TestApp, token: &str, chat: &str, body: &str) -> (StatusCode, Value) {
    app.post(
        &format!("/chats/{chat}/messages"),
        token,
        json!({ "body": body }),
    )
    .await
}

/// What a runner that runs chat turns leases: `(turn, chat_token)`, or `None` for a job or
/// nothing.
async fn lease_chat(app: &TestApp, runner: &str) -> Option<(Value, String)> {
    let (status, body) = app
        .post("/runner/lease", runner, json!({ "chat": true }))
        .await;
    match status {
        StatusCode::NO_CONTENT => None,
        StatusCode::OK if body.get("chat").is_some() => Some((
            body["chat"].clone(),
            body["chat_token"].as_str().unwrap().to_owned(),
        )),
        StatusCode::OK => None,
        other => panic!("lease answered {other}: {body}"),
    }
}

async fn reply(app: &TestApp, turn: &Value, token: &str, body: Value) -> (StatusCode, Value) {
    app.post(
        &format!("/runner/chat-turns/{}/reply", turn["id"].as_str().unwrap()),
        token,
        body,
    )
    .await
}

async fn propose(app: &TestApp, turn: &Value, token: &str, action: Value) -> (StatusCode, Value) {
    app.post(
        &format!(
            "/runner/chat-turns/{}/proposals",
            turn["id"].as_str().unwrap()
        ),
        token,
        action,
    )
    .await
}

async fn messages(app: &TestApp, token: &str, chat: &str) -> Value {
    let (status, body) = app.get(&format!("/chats/{chat}/messages"), token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn bodies(page: &Value) -> Vec<(String, String)> {
    page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["author"].as_str().unwrap().to_owned(),
                m["body"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[sqlx::test]
async fn the_chat_file_is_staffs_and_refused_whole(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, _) = app.get("/orgs/AC/chat", &p.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let mut bad = ac_file();
    bad["models"]["claude-opus-5-5"] =
        json!({ "input_per_mtok": "15.00", "output_per_mtok": "75.00" });
    bad["tiers"][2]["model"] = json!("claude-opus-5-5");
    bad["actions"]["reporter"] = json!(["file_item", "priority"]);
    bad["limits"]["timezone"] = json!("Mars/Olympus");
    let (status, body) = app.put("/orgs/AC/chat", &p.staff, bad).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["details"],
        json!([
            "models.claude-opus-5-5: input_per_mtok 15.00 is above max_price_per_mtok.input 3.00",
            "models.claude-opus-5-5: output_per_mtok 75.00 is above max_price_per_mtok.output 15.00",
            "actions.reporter: priority is staff's only: a reporter could not do it by hand",
            "limits.timezone \"Mars/Olympus\" is not an IANA time zone",
        ])
    );

    let (status, _) = app.put("/orgs/AC/chat", &p.reporter, ac_file()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    with_chat(&app, &p, ac_file()).await;
    let (status, view) = app.get("/orgs/AC/chat", &p.staff).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["version"], 1);
    assert_eq!(
        view["file"]["default"],
        json!({ "model": "claude-sonnet-5-5", "effort": "medium" })
    );
    assert_eq!(view["key"], false);
    assert_eq!(view["created_by"], "sam@board.example");
    let (status, _) = app.get("/orgs/AC/chat", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Removed: 204, and the org has no chat.
    let (status, _) = app.put("/orgs/AC/chat", &p.staff, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app.get("/orgs/AC/chat", &p.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = app.get("/orgs/AC/chats", &p.reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn a_chat_is_its_owners_alone(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, _) = app.post("/orgs/AC/chats", &p.reporter, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no chat file, no chat");
    let mut staff_only = ac_file();
    staff_only["roles"] = json!(["staff"]);
    with_chat(&app, &p, staff_only).await;
    let (status, _) = app.get("/orgs/AC/chats", &p.reporter).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a role the file does not list"
    );
    with_chat(&app, &p, ac_file()).await;

    let chat = new_chat(&app, &p.reporter).await;
    let (status, list) = app.get("/orgs/AC/chats", &p.reporter).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["chats"].as_array().unwrap().len(), 1);
    assert_eq!(list["allowed"], true);
    assert_eq!(list["today"]["spent_usd_micros"], 0);
    assert_eq!(list["today"]["cap_usd_micros"], 5_000_000);
    assert_eq!(
        list["limits"],
        json!({ "max_messages_per_chat": 30, "max_usd_micros_per_chat": 2_000_000 })
    );
    for other in [&p.other_reporter, &p.tester, &p.staff, &app.admin] {
        let (status, _) = app.get(&format!("/chats/{chat}"), other).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = say(&app, other, &chat, "hello").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, list) = app.get("/orgs/AC/chats", other).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list["chats"], json!([]));
    }
    let (status, renamed) = app
        .call(
            Method::PATCH,
            &format!("/chats/{chat}"),
            &p.reporter,
            Some(json!({ "title": "My invoices" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["title"], "My invoices");
    let (status, _) = app
        .call(Method::DELETE, &format!("/chats/{chat}"), &p.reporter, None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app.get(&format!("/chats/{chat}"), &p.reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// A runner that said it cannot work is leased no chat turn; once it says it can, the
/// turn is its.
#[sqlx::test]
async fn a_runner_that_cannot_work_takes_no_chat_turn(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    let chat = new_chat(&app, &p.reporter).await;
    let (status, mine) = say(&app, &p.reporter, &chat, "Anything new on my invoices?").await;
    assert_eq!(status, StatusCode::OK, "{mine}");
    let (status, sick) = app
        .call(
            Method::PUT,
            "/runner/health",
            &p.runner,
            Some(json!({ "cause": "agent_sign_in", "detail": "OAuth session expired" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sick}");
    assert!(
        lease_chat(&app, &p.runner).await.is_none(),
        "a runner that cannot work takes no turn"
    );
    let (status, well) = app
        .call(
            Method::PUT,
            "/runner/health",
            &p.runner,
            Some(json!({ "cause": null })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{well}");
    let (turn, _) = lease_chat(&app, &p.runner)
        .await
        .expect("the turn, once the runner works");
    assert_eq!(turn["org"], "AC");
}

#[sqlx::test]
async fn a_turn_is_leased_answered_and_shown(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    let chat = new_chat(&app, &p.reporter).await;
    let (status, mine) = say(
        &app,
        &p.reporter,
        &chat,
        "What is the state of my invoice bug?",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{mine}");
    assert_eq!(mine["author"], "person");
    let (status, busy) = say(&app, &p.reporter, &chat, "Hello?").await;
    assert_eq!(status, StatusCode::CONFLICT, "{busy}");
    assert_eq!(busy["message"], "a turn is already running");
    let page = messages(&app, &p.reporter, &chat).await;
    assert_eq!(page["assistant"]["state"], "queued");
    let (_, view) = app.get(&format!("/chats/{chat}"), &p.reporter).await;
    assert_eq!(
        view["title"],
        Value::Null,
        "untitled until the assistant names it"
    );

    // A runner that does not run chat turns never gets one.
    let (status, _) = app.post("/runner/lease", &p.runner, json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (turn, token) = lease_chat(&app, &p.runner).await.expect("a chat turn");
    // No key: the file's default, at once.
    assert_eq!(turn["model"], "claude-sonnet-5-5");
    assert_eq!(turn["effort"], "medium");
    assert_eq!(turn["org"], "AC");
    assert_eq!(turn["owner"]["role"], "reporter");
    assert_eq!(turn["owner"]["space"]["name"], "Acme");
    assert_eq!(
        turn["message"]["body"],
        "What is the state of my invoice bug?"
    );
    assert_eq!(turn["history"], json!([]));
    assert_eq!(turn["session"], Value::Null);
    // No ceiling of its own: what the chat has left, below what the day has.
    assert_eq!(turn["max_usd_micros"], 2_000_000);
    assert_eq!(turn["max_steps"], 12);
    assert_eq!(
        turn["tools"],
        json!([
            "mcp__thrum__search_items",
            "mcp__thrum__read_item",
            "Bash(thrumctl:*)"
        ])
    );
    assert_eq!(turn["actions"], json!(["file_item", "say", "follow_up"]));
    assert!(turn["instructions"].as_str().unwrap().contains("acme"));
    let page = messages(&app, &p.reporter, &chat).await;
    assert_eq!(page["assistant"]["state"], "working");
    assert_eq!(
        page["assistant"]["detail"],
        Value::Null,
        "a reporter is not told the model the turn runs on"
    );

    let id = turn["id"].as_str().unwrap();
    let (status, beat) = app
        .post(
            &format!("/runner/chat-turns/{id}/heartbeat"),
            &token,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{beat}");
    assert_eq!(beat["lease_seconds"], 120);
    let (status, answered) = reply(
        &app,
        &turn,
        &token,
        json!({ "body": "Nothing is filed about invoices yet.", "cost_usd_micros": 1200,
                "session": "sess-1" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["author"], "assistant");
    // The runner reads what it ran on; the reporter does not (see
    // `model_effort_and_cost_are_staffs_only`).
    assert_eq!(answered["model"], "claude-sonnet-5-5");
    assert_eq!(answered["effort"], "medium");
    assert_eq!(answered["cost_usd_micros"], 1200);
    // The token died with the turn.
    let (status, _) = reply(&app, &turn, &token, json!({ "body": "again" })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = app.get("/me", &token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let page = messages(&app, &p.reporter, &chat).await;
    assert_eq!(page["assistant"]["state"], "idle");
    assert_eq!(
        bodies(&page),
        [
            (
                "person".to_owned(),
                "What is the state of my invoice bug?".to_owned()
            ),
            (
                "assistant".to_owned(),
                "Nothing is filed about invoices yet.".to_owned()
            ),
        ]
    );
    let first = page["messages"][0]["id"].as_i64().unwrap();
    let (_, after) = app
        .get(
            &format!("/chats/{chat}/messages?after={first}"),
            &p.reporter,
        )
        .await;
    assert_eq!(bodies(&after).len(), 1);
    assert_eq!(after["changed"], false);
    let (_, list) = app.get("/orgs/AC/chats", &p.reporter).await;
    assert_eq!(list["today"]["spent_usd_micros"], 1200);
    let (_, ac) = app.get("/orgs/AC", &p.staff).await;
    assert_eq!(
        ac["spent_this_month_usd_micros"], 1200,
        "chat spend counts in the month"
    );

    // The same runner resumes its session on the next turn, with the history.
    let (status, _) = say(&app, &p.reporter, &chat, "And refunds?").await;
    assert_eq!(status, StatusCode::OK);
    let (turn, token) = lease_chat(&app, &p.runner).await.expect("the next turn");
    assert_eq!(turn["session"], "sess-1");
    assert_eq!(turn["history"].as_array().unwrap().len(), 2);
    let (status, _) = reply(
        &app,
        &turn,
        &token,
        json!({ "body": "The run broke: no network.", "error": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page = messages(&app, &p.reporter, &chat).await;
    assert_eq!(page["assistant"]["state"], "failed");
}

#[sqlx::test]
async fn the_long_poll_wakes_on_a_reply_and_on_a_decided_proposal(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    file(&app, &p, &p.reporter, "Invoice totals wrong").await;
    let chat = new_chat(&app, &p.reporter).await;
    say(&app, &p.reporter, &chat, "Add a note to AC-1").await;
    let last = messages(&app, &p.reporter, &chat).await["messages"][0]["id"]
        .as_i64()
        .unwrap();
    let (turn, token) = lease_chat(&app, &p.runner).await.unwrap();
    let waiting = {
        let app_url = app.url.clone();
        let token = p.reporter.clone();
        let chat = chat.clone();
        tokio::spawn(async move {
            reqwest::Client::new()
                .get(format!(
                    "{app_url}/api/v1/chats/{chat}/messages?after={last}&wait=10"
                ))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let (status, proposal) = propose(
        &app,
        &turn,
        &token,
        json!({ "kind": "say", "item": "AC-1", "body": "It is the VAT column." }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{proposal}");
    reply(&app, &turn, &token, json!({ "body": "Shall I write it?" })).await;
    let woke = waiting.await.unwrap();
    assert_eq!(woke["changed"], true);
    let newest = woke["messages"].as_array().unwrap().last().unwrap().clone();
    let last = newest["id"].as_i64().unwrap();

    let waiting = {
        let app_url = app.url.clone();
        let token = p.reporter.clone();
        let chat = chat.clone();
        tokio::spawn(async move {
            reqwest::Client::new()
                .get(format!(
                    "{app_url}/api/v1/chats/{chat}/messages?after={last}&wait=10"
                ))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let pid = proposal["id"].as_str().unwrap();
    let (status, _) = app
        .post(
            &format!("/chats/{chat}/proposals/{pid}/reject"),
            &p.reporter,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let woke = waiting.await.unwrap();
    assert_eq!(
        woke["changed"], true,
        "a rejected proposal wakes and says changed"
    );
}

#[sqlx::test]
async fn a_reporters_chat_token_reads_as_the_reporter_and_writes_nothing(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    let own = file(&app, &p, &p.reporter, "Acme's invoice").await;
    let globex = file(&app, &p, &p.other_reporter, "Globex's refund").await;
    let internal = file(&app, &p, &p.staff, "Internal clean-up").await;
    let own = own["key"].as_str().unwrap().to_owned();
    let globex = globex["key"].as_str().unwrap().to_owned();
    let internal = internal["key"].as_str().unwrap().to_owned();
    // A second org the reporter also belongs to (the same people join it).
    let other = org_with(&app, json!({ "key": "XY", "name": "Other books" })).await;
    let xy_item = file(&app, &other, &other.reporter, "XY item").await;

    let chat = new_chat(&app, &p.reporter).await;
    say(&app, &p.reporter, &chat, "What is mine?").await;
    // The runner's jobs (the triages) are older but normal: the turn goes first.
    let (_, token) = lease_chat(&app, &p.runner)
        .await
        .expect("the turn before the triages");

    let (status, item) = app.get(&format!("/items/{own}"), &token).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    for hidden in [&globex, &internal] {
        let (status, _) = app.get(&format!("/items/{hidden}"), &token).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{hidden}");
    }
    let (status, list) = app.get("/orgs/AC/items", &token).await;
    assert_eq!(status, StatusCode::OK);
    let keys: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, [own.as_str()]);
    let (status, _) = app.get("/orgs/AC/chat", &token).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "staff's file, as for the reporter"
    );
    let (status, _) = app.get(&format!("/chats/{chat}/messages"), &token).await;
    assert_eq!(status, StatusCode::OK, "the owner's own chat reads");

    // Another org: not there, though the owner is a member.
    let (status, _) = app.get("/orgs/XY", &token).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = app
        .get(
            &format!("/items/{}", xy_item["key"].as_str().unwrap()),
            &token,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, me) = app.get("/me", &token).await;
    assert_eq!(status, StatusCode::OK);
    let orgs: Vec<&str> = me["memberships"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["org"].as_str().unwrap())
        .collect();
    assert_eq!(orgs, ["AC"]);
    let (_, orgs) = app.get("/orgs", &token).await;
    assert_eq!(orgs.as_array().unwrap().len(), 1);
    let (_, me) = app.get("/me", &p.reporter).await;
    assert_eq!(
        me["memberships"].as_array().unwrap().len(),
        2,
        "a session sees both"
    );

    // Every write but its own turn's is refused.
    for (method, path, body) in [
        (
            Method::POST,
            "/orgs/AC/items".to_owned(),
            json!({ "title": "t", "kind": "bug" }),
        ),
        (
            Method::POST,
            format!("/items/{own}/messages"),
            json!({ "body": "hi" }),
        ),
        (
            Method::POST,
            format!("/chats/{chat}/messages"),
            json!({ "body": "hi" }),
        ),
        (Method::POST, "/orgs/AC/chats".to_owned(), json!({})),
        (
            Method::PATCH,
            format!("/chats/{chat}"),
            json!({ "title": "x" }),
        ),
        (Method::DELETE, format!("/chats/{chat}"), Value::Null),
        (Method::PUT, "/orgs/AC/chat".to_owned(), ac_file()),
    ] {
        let (status, body) = app.call(method.clone(), &path, &token, Some(body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {body}");
        assert_eq!(body["message"], "the chat may only propose");
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_chat_token_cannot_read_or_change_its_owners_account_security(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    let chat = new_chat(&app, &p.reporter).await;
    say(&app, &p.reporter, &chat, "What is mine?").await;
    let (_, token) = lease_chat(&app, &p.runner).await.expect("a leased turn");
    // It reads what its owner reads...
    assert_eq!(app.get("/me", &token).await.0, StatusCode::OK);
    // ...but never where they signed in, what happened to the account, or its factors.
    for path in ["/me/sessions", "/me/auth-events", "/me/mfa"] {
        let (status, body) = app.get(path, &token).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
    }
}

#[sqlx::test]
async fn an_admins_chat_token_reaches_its_chats_org_only(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    org_with(&app, json!({ "key": "XY", "name": "Other books" })).await;
    with_chat(&app, &p, ac_file()).await;
    let chat = new_chat(&app, &app.admin).await;
    say(&app, &app.admin, &chat, "Anything urgent?").await;
    let (turn, token) = lease_chat(&app, &p.runner).await.unwrap();
    assert_eq!(turn["owner"]["role"], "staff");
    let (status, _) = app.get("/orgs/AC/runners", &token).await;
    assert_eq!(status, StatusCode::OK, "staff's reads, as for the admin");
    for path in ["/orgs/XY", "/orgs/XY/items", "/orgs/XY/runners"] {
        let (status, _) = app.get(path, &token).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    let (_, orgs) = app.get("/orgs", &token).await;
    assert_eq!(orgs.as_array().unwrap().len(), 1);
    let (status, _) = app
        .post("/orgs", &token, json!({ "key": "ZZ", "name": "Z" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn proposals_run_as_their_owner_once_confirmed(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    let own = file(&app, &p, &p.reporter, "Acme's invoice").await["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let internal = file(&app, &p, &p.staff, "Internal clean-up").await["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let chat = new_chat(&app, &p.reporter).await;
    say(&app, &p.reporter, &chat, "File a refund bug and note AC-1").await;
    let (turn, token) = lease_chat(&app, &p.runner).await.unwrap();

    let (status, refused) = propose(
        &app,
        &turn,
        &token,
        json!({ "kind": "move", "item": own, "to": "close" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        refused["message"],
        "a reporter's chat may not propose move; it may propose file_item, say, follow_up"
    );
    let (status, refused) = propose(
        &app,
        &turn,
        &token,
        json!({ "kind": "say", "item": internal, "body": "hi" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        refused["message"],
        format!("there is no item {internal} the owner of this chat can see")
    );
    let (status, refused) =
        propose(&app, &turn, &token, json!({ "kind": "say", "item": own })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused["message"], "the action is malformed");

    let (status, note) = propose(
        &app,
        &turn,
        &token,
        json!({ "kind": "say", "item": own, "body": "The VAT column is off." }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{note}");
    assert_eq!(note["status"], "proposed");
    let (status, filing) = propose(
        &app,
        &turn,
        &token,
        json!({ "kind": "file_item", "project": "main", "item_kind": "bug",
                "title": "Refund totals wrong", "body": "The refund note's total is off." }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{filing}");
    // Not before the turn answers.
    let pid = note["id"].as_str().unwrap();
    let (status, _) = app
        .post(
            &format!("/chats/{chat}/proposals/{pid}/confirm"),
            &p.reporter,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // The chat token never confirms.
    let (status, _) = app
        .post(
            &format!("/chats/{chat}/proposals/{pid}/confirm"),
            &token,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, answered) = reply(&app, &turn, &token, json!({ "body": "Confirm below." })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answered["proposals"].as_array().unwrap().len(), 2);

    // Someone else cannot decide it.
    let (status, _) = app
        .post(
            &format!("/chats/{chat}/proposals/{pid}/confirm"),
            &p.other_reporter,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, done) = app
        .post(
            &format!("/chats/{chat}/proposals/{pid}/confirm"),
            &p.reporter,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["status"], "confirmed");
    assert_eq!(done["item"], own.as_str());
    let (_, said) = app
        .get(&format!("/items/{own}/messages"), &p.reporter)
        .await;
    let last = said["messages"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["body"], "The VAT column is off.");
    assert_eq!(last["from"], "reporter");
    let (status, _) = app
        .post(
            &format!("/chats/{chat}/proposals/{pid}/confirm"),
            &p.reporter,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "decided once");

    let fid = filing["id"].as_str().unwrap();
    let (status, filed) = app
        .post(
            &format!("/chats/{chat}/proposals/{fid}/confirm"),
            &p.reporter,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{filed}");
    assert_eq!(filed["status"], "confirmed");
    let key = filed["item"].as_str().unwrap();
    let item = app.item(key, &p.reporter).await;
    assert_eq!(item["title"], "Refund totals wrong");
    assert_eq!(
        item["space"]["name"], "Acme",
        "filed in the reporter's space"
    );

    let page = messages(&app, &p.reporter, &chat).await;
    let lines = bodies(&page);
    assert_eq!(
        &lines[lines.len() - 2..],
        [
            (
                "board".to_owned(),
                format!("Wrote in {own}'s conversation.")
            ),
            (
                "board".to_owned(),
                format!("Filed {key}: Refund totals wrong")
            ),
        ]
    );
}

#[sqlx::test]
async fn a_confirmation_uses_the_owners_access_now(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    let item = file(&app, &p, &p.reporter, "Acme's invoice").await["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let chat = new_chat(&app, &p.staff).await;
    say(&app, &p.staff, &chat, "Make it urgent").await;
    let (turn, token) = lease_chat(&app, &p.runner).await.unwrap();
    let (_, urgent) = propose(
        &app,
        &turn,
        &token,
        json!({ "kind": "priority", "item": item, "priority": "urgent" }),
    )
    .await;
    let (_, labels) = propose(
        &app,
        &turn,
        &token,
        json!({ "kind": "labels", "item": item, "add": ["mod-billing"] }),
    )
    .await;
    reply(&app, &turn, &token, json!({ "body": "Two changes." })).await;
    let pid = urgent["id"].as_str().unwrap();
    let (status, done) = app
        .post(
            &format!("/chats/{chat}/proposals/{pid}/confirm"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["status"], "confirmed");
    assert_eq!(app.item(&item, &p.staff).await["priority"], "urgent");

    // Staff lost their role since: the action is refused, recorded and said.
    app.sql("UPDATE memberships SET role = 'tester', space_id = (SELECT id FROM spaces WHERE name = 'Acme') \
             WHERE user_id = (SELECT id FROM users WHERE email = 'sam@board.example')")
        .await;
    let lid = labels["id"].as_str().unwrap();
    let (status, failed) = app
        .post(
            &format!("/chats/{chat}/proposals/{lid}/confirm"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{failed}");
    assert_eq!(failed["status"], "failed");
    assert_eq!(
        failed["result"],
        "a tester's chat may no longer propose labels"
    );
    let lines = bodies(&messages(&app, &p.staff, &chat).await);
    assert_eq!(
        lines.last().unwrap().1,
        "Not done: a tester's chat may no longer propose labels"
    );
    assert!(
        app.item(&item, &p.staff).await["labels"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test]
async fn caps_refuse_a_message_with_a_board_line(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    let mut f = ac_file();
    f["limits"]["daily_usd_micros_per_user"] = json!(1000);
    with_chat(&app, &p, f).await;
    let chat = new_chat(&app, &p.reporter).await;
    say(&app, &p.reporter, &chat, "First").await;
    let (turn, token) = lease_chat(&app, &p.runner).await.unwrap();
    reply(
        &app,
        &turn,
        &token,
        json!({ "body": "Answer", "cost_usd_micros": 1500 }),
    )
    .await;
    let (status, refused) = say(&app, &p.reporter, &chat, "Second").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let why = refused["message"].as_str().unwrap();
    assert!(
        why.starts_with("You reached today's chat limit ($0.0015 of $0.001); it resets at "),
        "{why}"
    );
    let zone = ac_file()["limits"]["timezone"].as_str().unwrap().to_owned();
    assert!(why.ends_with(&format!(" 00:00 {zone}.")), "{why}");
    let page = messages(&app, &p.reporter, &chat).await;
    assert_eq!(
        bodies(&page).last().unwrap(),
        &("board".to_owned(), why.to_owned())
    );
    let (_, list) = app.get("/orgs/AC/chats", &p.reporter).await;
    assert_eq!(list["allowed"], false);
    // Another person's day is their own.
    let theirs = new_chat(&app, &p.tester).await;
    let (status, _) = say(&app, &p.tester, &theirs, "Mine").await;
    assert_eq!(status, StatusCode::OK);

    // The org's monthly cap counts chat spend.
    app.sql("UPDATE orgs SET monthly_cap_usd_micros = 1000 WHERE key = 'AC'")
        .await;
    let staffs = new_chat(&app, &p.staff).await;
    let (status, refused) = say(&app, &p.staff, &staffs, "Hi").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        refused["message"],
        "The org reached its monthly spending cap: the chat is stopped until next month."
    );
}

#[sqlx::test]
async fn lost_and_unclaimed_turns_end_with_a_board_line(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    let chat = new_chat(&app, &p.reporter).await;
    say(&app, &p.reporter, &chat, "Hello").await;
    let (turn, token) = lease_chat(&app, &p.runner).await.unwrap();
    let (_, proposal) = propose(
        &app,
        &turn,
        &token,
        json!({ "kind": "file_item", "project": "main", "item_kind": "task", "title": "t" }),
    )
    .await;
    assert_eq!(proposal["status"], "proposed", "{proposal}");
    let expire = "UPDATE chat_turns SET lease_expires_at = now() - interval '1 second' WHERE status = 'leased'";
    app.sql(expire).await;
    // The expired lease's token is dead at once.
    let (status, _) = app.get("/orgs/AC/items", &token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    thrum_server::tick(&app.state).await.unwrap();
    let (turn2, _) = lease_chat(&app, &p.builder).await.expect("retried once");
    assert_eq!(turn2["id"], turn["id"]);
    app.sql(expire).await;
    thrum_server::tick(&app.state).await.unwrap();
    assert!(lease_chat(&app, &p.runner).await.is_none());
    let page = messages(&app, &p.reporter, &chat).await;
    assert_eq!(
        bodies(&page).last().unwrap(),
        &(
            "board".to_owned(),
            "The assistant did not answer.".to_owned()
        )
    );
    assert_eq!(page["assistant"]["state"], "idle");
    let status: String = sqlx::query_scalar("SELECT status FROM chat_proposals")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(status, "expired");

    // Nobody takes the next one: offline after half the queue time, then a line.
    say(&app, &p.reporter, &chat, "Anyone?").await;
    app.sql("UPDATE runners SET chat_seen_at = NULL").await;
    app.sql(
        "UPDATE chat_turns SET queued_at = now() - interval '70 seconds' WHERE status = 'queued'",
    )
    .await;
    let page = messages(&app, &p.reporter, &chat).await;
    assert_eq!(page["assistant"]["state"], "offline");
    app.sql(
        "UPDATE chat_turns SET queued_at = now() - interval '121 seconds' WHERE status = 'queued'",
    )
    .await;
    thrum_server::tick(&app.state).await.unwrap();
    let page = messages(&app, &p.reporter, &chat).await;
    assert_eq!(
        bodies(&page).last().unwrap().1,
        "No runner took the turn within 120 seconds: the assistant is offline. Send the message again later."
    );
    let (status, _) = say(&app, &p.reporter, &chat, "Again").await;
    assert_eq!(status, StatusCode::OK, "the chat takes a message again");
}

#[sqlx::test]
async fn an_urgent_job_queued_first_goes_before_a_turn(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    file(&app, &p, &p.staff, "Prod is down").await;
    app.sql("UPDATE items SET priority = 'urgent'").await;
    let chat = new_chat(&app, &p.staff).await;
    say(&app, &p.staff, &chat, "Hi").await;
    let (status, leased) = app
        .post("/runner/lease", &p.runner, json!({ "chat": true }))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        leased.get("job").is_some(),
        "the urgent triage first: {leased}"
    );
    assert!(lease_chat(&app, &p.runner).await.is_some(), "then the turn");
}

// ---------------------------------------------------------------------------------------
// Jev picks the tier

#[derive(Clone, Default)]
struct Jev {
    answer: Arc<Mutex<(u16, Value)>>,
    asked: Arc<Mutex<Vec<Value>>>,
}

async fn decide(State(jev): State<Jev>, Json(body): Json<Value>) -> (AxumStatus, Json<Value>) {
    jev.asked.lock().unwrap().push(body);
    let (status, answer) = jev.answer.lock().unwrap().clone();
    (AxumStatus::from_u16(status).unwrap(), Json(answer))
}

async fn spawn_jev(pool: PgPool) -> (TestApp, Jev) {
    let jev = Jev::default();
    let stand_in = axum::Router::new()
        .route("/decisions", post(decide))
        .with_state(jev.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/decisions", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, stand_in).await.unwrap() });
    let app = spawn_with(pool, |c| {
        c.openrouter_api = url;
        c.vars
            .insert("THRUM_OPENROUTER_KEY".to_owned(), "sk-or-test".to_owned());
    })
    .await;
    (app, jev)
}

/// The turn once Jev answered (the lease waits for it).
async fn lease_after_jev(app: &TestApp, runner: &str) -> (Value, String) {
    for _ in 0..100 {
        if let Some(leased) = lease_chat(app, runner).await {
            return leased;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no turn after Jev");
}

#[sqlx::test]
async fn jev_picks_the_tier_and_its_cost_counts(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let (app, jev) = spawn_jev(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    *jev.answer.lock().unwrap() = (
        200,
        json!({ "answers": { "complexity": { "type": "score", "confidence": 0.8,
                  "probabilities": { "0": 0.1, "1": 0.1, "2": 0.8 } } },
                "usage": { "input_tokens": 300, "output_tokens": 10, "cost": 0.0002 } }),
    );
    let chat = new_chat(&app, &p.staff).await;
    say(
        &app,
        &p.staff,
        &chat,
        "Is anything filed twice about refunds?",
    )
    .await;
    let (turn, token) = lease_after_jev(&app, &p.runner).await;
    assert_eq!(turn["model"], "claude-sonnet-5-5");
    assert_eq!(turn["effort"], "high");
    let asked = jev.asked.lock().unwrap()[0].clone();
    assert_eq!(asked["model"], "typesafe/jev-1.13");
    assert_eq!(
        asked["state"]["message"],
        "Is anything filed twice about refunds?"
    );
    assert_eq!(asked["questions"]["complexity"]["type"], "score");
    assert_eq!(
        asked["questions"]["complexity"]["criteria"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let (_, answered) = reply(
        &app,
        &turn,
        &token,
        json!({ "body": "No.", "cost_usd_micros": 1000 }),
    )
    .await;
    assert_eq!(
        answered["cost_usd_micros"], 1200,
        "the turn's cost includes Jev's"
    );

    // Jev fails: the default.
    *jev.answer.lock().unwrap() = (500, json!({}));
    say(&app, &p.staff, &chat, "Thanks").await;
    let (turn, _) = lease_after_jev(&app, &p.runner).await;
    assert_eq!(turn["model"], "claude-sonnet-5-5");
    assert_eq!(turn["effort"], "medium");
    let (_, view) = app.get("/orgs/AC/chat", &p.staff).await;
    assert_eq!(view["key"], true);
}

#[sqlx::test]
async fn the_first_answer_names_the_chat_and_a_rename_is_kept(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    let (status, created) = app
        .post("/orgs/AC/chats", &p.reporter, json!({ "title": "  " }))
        .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["title"], Value::Null, "a blank title is no title");
    let chat = created["id"].as_str().unwrap().to_owned();
    say(
        &app,
        &p.reporter,
        &chat,
        "What is the state of my invoice bug?",
    )
    .await;
    let (_, list) = app.get("/orgs/AC/chats", &p.reporter).await;
    assert_eq!(list["chats"][0]["title"], Value::Null);

    let (turn, token) = lease_chat(&app, &p.runner).await.unwrap();
    assert_eq!(
        turn["titled"], false,
        "an untitled chat's turn asks for a title"
    );
    let long = "x".repeat(81);
    for bad in ["", "   ", long.as_str()] {
        let (status, refused) = reply(
            &app,
            &turn,
            &token,
            json!({ "body": "Nothing yet.", "title": bad }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad:?}: {refused}"
        );
        assert_eq!(refused["message"], "a chat's title is 1 to 80 characters");
    }
    let (status, answered) = reply(
        &app,
        &turn,
        &token,
        json!({ "body": "Nothing yet.", "title": "  Invoice bug state  " }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    let (_, view) = app.get(&format!("/chats/{chat}"), &p.reporter).await;
    assert_eq!(view["title"], "Invoice bug state", "trimmed");
    let (_, list) = app.get("/orgs/AC/chats", &p.reporter).await;
    assert_eq!(list["chats"][0]["title"], "Invoice bug state");

    // Named once: a later answer's title does not replace it.
    say(&app, &p.reporter, &chat, "And refunds?").await;
    let (turn, token) = lease_chat(&app, &p.runner).await.unwrap();
    assert_eq!(turn["titled"], true);
    let (status, _) = reply(
        &app,
        &turn,
        &token,
        json!({ "body": "None either.", "title": "Refunds" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, view) = app.get(&format!("/chats/{chat}"), &p.reporter).await;
    assert_eq!(view["title"], "Invoice bug state");

    // An owner who names a chat before its first answer keeps the name.
    let renamed = new_chat(&app, &p.reporter).await;
    let (status, view) = app
        .call(
            Method::PATCH,
            &format!("/chats/{renamed}"),
            &p.reporter,
            Some(json!({ "title": "My refunds" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    say(&app, &p.reporter, &renamed, "Any refund bugs?").await;
    let (turn, token) = lease_chat(&app, &p.runner).await.unwrap();
    let (status, _) = reply(
        &app,
        &turn,
        &token,
        json!({ "body": "One.", "title": "Refund bugs" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, view) = app.get(&format!("/chats/{renamed}"), &p.reporter).await;
    assert_eq!(view["title"], "My refunds");
    // And a rename after the assistant named it replaces that name.
    let (status, view) = app
        .call(
            Method::PATCH,
            &format!("/chats/{chat}"),
            &p.reporter,
            Some(json!({ "title": "Invoices" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["title"], "Invoices");
}

#[sqlx::test]
async fn a_proposal_records_its_items_title_and_value_before(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    let item = file(&app, &p, &p.reporter, "Acme's invoice").await;
    let key = item["key"].as_str().unwrap().to_owned();
    let state = item["state"].as_str().unwrap().to_owned();
    let (status, _) = app
        .put(
            &format!("/items/{key}/priority"),
            &p.staff,
            json!({ "priority": "normal" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = app
        .post(
            &format!("/items/{key}/labels"),
            &p.staff,
            json!({ "add": ["error", "mod-billing"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let chat = new_chat(&app, &p.staff).await;
    say(&app, &p.staff, &chat, "Tidy up the invoice bug").await;
    let (turn, token) = lease_chat(&app, &p.runner).await.unwrap();
    let cases = [
        (
            json!({ "kind": "move", "item": key, "to": "close" }),
            json!({ "state": state }),
        ),
        (
            json!({ "kind": "priority", "item": key, "priority": "high" }),
            json!({ "priority": "normal" }),
        ),
        (
            json!({ "kind": "labels", "item": key, "add": ["mod-payments"], "remove": ["error"] }),
            json!({ "labels": ["error", "mod-billing"] }),
        ),
        (
            json!({ "kind": "say", "item": key, "body": "Looking at it." }),
            Value::Null,
        ),
        (
            json!({ "kind": "follow_up", "item": key, "title": "Again", "body": "b" }),
            Value::Null,
        ),
    ];
    let mut ids = Vec::new();
    for (action, before) in &cases {
        let (status, proposed) = propose(&app, &turn, &token, action.clone()).await;
        assert_eq!(status, StatusCode::OK, "{proposed}");
        assert_eq!(proposed["item_title"], "Acme's invoice", "{action}");
        assert_eq!(&proposed["before"], before, "{action}");
        ids.push(proposed["id"].as_str().unwrap().to_owned());
    }
    let (status, filing) = propose(
        &app,
        &turn,
        &token,
        json!({ "kind": "file_item", "project": "main", "item_kind": "task", "title": "t" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{filing}");
    assert_eq!(filing["item_title"], Value::Null);
    assert_eq!(filing["before"], Value::Null);
    let (status, _) = reply(&app, &turn, &token, json!({ "body": "Proposed." })).await;
    assert_eq!(status, StatusCode::OK);

    // Stored with the proposal: the item's value as it was when proposed, also once it changed.
    let (status, _) = app
        .put(
            &format!("/items/{key}/priority"),
            &p.staff,
            json!({ "priority": "urgent" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let page = messages(&app, &p.staff, &chat).await;
    let shown = page["messages"].as_array().unwrap().last().unwrap()["proposals"].clone();
    assert_eq!(shown.as_array().unwrap().len(), 6);
    for (i, (_, before)) in cases.iter().enumerate() {
        assert_eq!(shown[i]["id"], ids[i].as_str());
        assert_eq!(shown[i]["item_title"], "Acme's invoice");
        assert_eq!(&shown[i]["before"], before);
    }
}

#[sqlx::test]
async fn model_effort_and_cost_are_staffs_only(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    for (owner, staff) in [(&p.reporter, false), (&p.tester, false), (&p.staff, true)] {
        let chat = new_chat(&app, owner).await;
        say(&app, owner, &chat, "Anything about refunds?").await;
        let (turn, token) = lease_chat(&app, &p.runner).await.unwrap();
        let (status, _) = reply(
            &app,
            &turn,
            &token,
            json!({ "body": "No.", "cost_usd_micros": 700 }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let page = messages(&app, owner, &chat).await;
        let (_, view) = app.get(&format!("/chats/{chat}"), owner).await;
        let (_, list) = app.get("/orgs/AC/chats", owner).await;
        let shown = [
            page["messages"][1].clone(),
            view["last_message"].clone(),
            list["chats"][0]["last_message"].clone(),
        ];
        for m in shown {
            assert_eq!(m["author"], "assistant");
            if staff {
                assert_eq!(m["model"], "claude-sonnet-5-5");
                assert_eq!(m["effort"], "medium");
                assert_eq!(m["cost_usd_micros"], 700);
            } else {
                assert_eq!(m["model"], Value::Null, "{m}");
                assert_eq!(m["effort"], Value::Null, "{m}");
                assert_eq!(m["cost_usd_micros"], Value::Null, "{m}");
            }
        }
        assert_eq!(
            list["today"]["spent_usd_micros"], 700,
            "everyone reads their day's spend"
        );
    }
}

// ---------------------------------------------------------------------------------------
// the limits of one chat, and a member's own over the file's

/// A member's user id, from staff's list of members.
async fn member_id(app: &TestApp, p: &Org, email: &str) -> String {
    let (status, members) = app.get(&format!("/orgs/{}/members", p.key), &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{members}");
    members
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["user"]["email"] == email)
        .unwrap_or_else(|| panic!("{email} in {members}"))["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// One message answered: said, leased and replied to at `cost`. Returns the turn.
async fn answered(app: &TestApp, p: &Org, owner: &str, chat: &str, cost: u64) -> Value {
    let (status, body) = say(app, owner, chat, "A question").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (turn, token) = lease_chat(app, &p.runner).await.expect("a chat turn");
    let (status, body) = reply(
        app,
        &turn,
        &token,
        json!({ "body": "An answer", "cost_usd_micros": cost }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    turn
}

fn limited(messages: u64, chat_usd: u64) -> Value {
    let mut f = ac_file();
    f["limits"]["max_messages_per_chat"] = json!(messages);
    f["limits"]["max_usd_micros_per_chat"] = json!(chat_usd);
    f
}

#[sqlx::test]
async fn a_chat_takes_as_many_messages_as_its_limit(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, limited(2, 0)).await;
    let chat = new_chat(&app, &p.reporter).await;
    answered(&app, &p, &p.reporter, &chat, 100).await;
    answered(&app, &p, &p.reporter, &chat, 100).await;
    let (status, refused) = say(&app, &p.reporter, &chat, "A third").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let why = "This chat reached its 2 messages; start a new chat.";
    assert_eq!(refused["message"], why);
    let page = messages(&app, &p.reporter, &chat).await;
    assert_eq!(
        bodies(&page).last().unwrap(),
        &("board".to_owned(), why.to_owned())
    );
    assert_eq!(
        bodies(&page)
            .iter()
            .filter(|(author, _)| author == "person")
            .count(),
        2,
        "the refused message is not stored"
    );
    let (_, view) = app.get(&format!("/chats/{chat}"), &p.reporter).await;
    assert_eq!(view["person_messages"], 2);
    assert_eq!(view["spent_usd_micros"], 200);
    let (_, list) = app.get("/orgs/AC/chats", &p.reporter).await;
    assert_eq!(list["limits"]["max_messages_per_chat"], 2);
    assert_eq!(
        list["allowed"], true,
        "the person may still start a new chat"
    );
    let fresh = new_chat(&app, &p.reporter).await;
    let (status, _) = say(&app, &p.reporter, &fresh, "Again").await;
    assert_eq!(status, StatusCode::OK);
}

#[sqlx::test]
async fn a_chat_stops_once_it_spent_its_cap(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, limited(0, 10_000)).await;
    let chat = new_chat(&app, &p.reporter).await;
    let first = answered(&app, &p, &p.reporter, &chat, 4_000).await;
    assert_eq!(first["max_usd_micros"], 10_000, "all the chat has");
    let second = answered(&app, &p, &p.reporter, &chat, 1_000).await;
    assert_eq!(second["max_usd_micros"], 6_000, "what the chat has left");
    // Jev's calls count in the chat's spend.
    app.sql("UPDATE chat_turns SET jev_cost_usd_micros = 5000 WHERE max_usd_micros = 6000")
        .await;
    let (status, refused) = say(&app, &p.reporter, &chat, "More").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let why = "This chat spent $0.01 of its $0.01; start a new chat.";
    assert_eq!(refused["message"], why);
    let page = messages(&app, &p.reporter, &chat).await;
    assert_eq!(
        bodies(&page).last().unwrap(),
        &("board".to_owned(), why.to_owned())
    );
    let (_, view) = app.get(&format!("/chats/{chat}"), &p.reporter).await;
    assert_eq!(view["spent_usd_micros"], 10_000);
}

#[sqlx::test]
async fn a_turns_ceiling_is_the_least_its_limits_leave(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    // The day has less left than the chat.
    let mut f = ac_file();
    f["limits"]["daily_usd_micros_per_user"] = json!(1_500_000);
    with_chat(&app, &p, f.clone()).await;
    let chat = new_chat(&app, &p.reporter).await;
    let first = answered(&app, &p, &p.reporter, &chat, 1_000_000).await;
    assert_eq!(first["max_usd_micros"], 1_500_000);
    let second = answered(&app, &p, &p.reporter, &chat, 0).await;
    assert_eq!(second["max_usd_micros"], 500_000, "what the day has left");
    // A per-turn value below both still applies.
    f["limits"]["max_usd_micros_per_turn"] = json!(50_000);
    with_chat(&app, &p, f.clone()).await;
    let third = answered(&app, &p, &p.reporter, &chat, 0).await;
    assert_eq!(third["max_usd_micros"], 50_000);
    // Every limit 0: no ceiling at all.
    f["limits"]["max_usd_micros_per_turn"] = json!(0);
    f["limits"]["max_messages_per_chat"] = json!(0);
    f["limits"]["max_usd_micros_per_chat"] = json!(0);
    f["limits"]["daily_usd_micros_per_user"] = json!(0);
    with_chat(&app, &p, f).await;
    let fourth = answered(&app, &p, &p.reporter, &chat, 0).await;
    assert_eq!(fourth["max_usd_micros"], 0);
}

#[sqlx::test]
async fn staff_set_a_members_limits_over_the_files(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    with_chat(&app, &p, ac_file()).await;
    let ana = member_id(&app, &p, "ana@acme.example").await;
    let path = format!("/orgs/AC/members/{ana}/chat-limits");
    let (status, view) = app.get(&path, &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(
        view,
        json!({
            "max_messages_per_chat": null, "max_usd_micros_per_chat": null,
            "daily_usd_micros": null,
            "effective": { "max_messages_per_chat": 30, "max_usd_micros_per_chat": 2_000_000,
                           "daily_usd_micros": 5_000_000 },
            "updated_by": null, "updated_at": null
        })
    );

    let (status, view) = app
        .put(
            &path,
            &p.staff,
            json!({ "max_messages_per_chat": 1, "daily_usd_micros": 0 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["max_messages_per_chat"], 1);
    assert_eq!(view["max_usd_micros_per_chat"], Value::Null);
    assert_eq!(view["daily_usd_micros"], 0);
    assert_eq!(
        view["effective"],
        json!({ "max_messages_per_chat": 1, "max_usd_micros_per_chat": 2_000_000,
                "daily_usd_micros": 0 })
    );
    assert_eq!(view["updated_by"], "sam@board.example");
    assert!(view["updated_at"].is_string());

    // Hers apply to her chats; the tester keeps the file's.
    let (_, list) = app.get("/orgs/AC/chats", &p.reporter).await;
    assert_eq!(list["limits"]["max_messages_per_chat"], 1);
    assert_eq!(list["today"]["cap_usd_micros"], 0, "0 is no daily cap");
    let (_, theirs) = app.get("/orgs/AC/chats", &p.tester).await;
    assert_eq!(theirs["limits"]["max_messages_per_chat"], 30);
    let chat = new_chat(&app, &p.reporter).await;
    answered(&app, &p, &p.reporter, &chat, 100).await;
    let (status, refused) = say(&app, &p.reporter, &chat, "Another").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        refused["message"],
        "This chat reached its 1 message; start a new chat."
    );

    // Null falls back to the file's default.
    let (status, view) = app.put(&path, &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["max_messages_per_chat"], Value::Null);
    assert_eq!(view["effective"]["max_messages_per_chat"], 30);
    assert_eq!(view["effective"]["daily_usd_micros"], 5_000_000);
    let (status, _) = say(&app, &p.reporter, &chat, "Another").await;
    assert_eq!(status, StatusCode::OK);

    // Refused whole.
    let (status, body) = app
        .put(
            &path,
            &p.staff,
            json!({ "max_messages_per_chat": 10_001, "max_usd_micros_per_chat": -1,
                    "daily_usd_micros": -5 }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["details"],
        json!([
            "max_usd_micros_per_chat is negative: 0 is no limit, null the org's default",
            "daily_usd_micros is negative: 0 is no limit, null the org's default",
            "max_messages_per_chat is above 10000",
        ])
    );
    let (status, _) = app.put(&path, &p.staff, json!({ "max_messages": 3 })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test]
async fn a_members_limits_are_staffs_and_this_orgs(pool: PgPool) {
    let _turn = AT_ONCE.acquire().await.unwrap();
    let app = spawn(pool).await;
    let p = org(&app).await;
    let ana = member_id(&app, &p, "ana@acme.example").await;
    let path = format!("/orgs/AC/members/{ana}/chat-limits");
    let (status, _) = app.get(&path, &p.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no chat file, no limits");
    with_chat(&app, &p, ac_file()).await;
    for token in [&p.reporter, &p.tester] {
        let (status, _) = app.get(&path, token).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = app
            .put(&path, token, json!({ "max_messages_per_chat": 100 }))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    // Another org's member, and nobody at all, are not AC's.
    let (status, created) = app
        .post("/orgs", &app.admin, json!({ "key": "OT", "name": "Other" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let (status, zed) = app
        .post(
            "/orgs/OT/members",
            &app.admin,
            json!({ "email": "zed@other.example", "name": "Zed", "password": "long-enough-password-123",
                    "role": "staff" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{zed}");
    let zed = zed["user"]["id"].as_str().unwrap().to_owned();
    let nobody = "00000000-0000-0000-0000-000000000042".to_owned();
    for id in [zed, nobody] {
        let path = format!("/orgs/AC/members/{id}/chat-limits");
        let (status, _) = app.get(&path, &p.staff).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = app
            .put(&path, &p.staff, json!({ "max_messages_per_chat": 1 }))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
