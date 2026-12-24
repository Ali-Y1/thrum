//! An MCP client signs in by OAuth and uses the board through `/mcp`, as its person.

mod common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::{
    PLAN_PASS, SPEC_PASS, TRIAGE_PASS, TestApp, answer, artifact, file, kinds, lease, org, submit,
};
use reqwest::StatusCode;
use reqwest::header::{LOCATION, WWW_AUTHENTICATE};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

const PASSWORD: &str = "long-enough-password-123";
const REDIRECT: &str = "http://127.0.0.1:33418/callback";
const VERIFIER: &str = "a-verifier-of-enough-length-for-pkce-0123456789";

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// A client that sees each redirect instead of following it.
fn browser() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

async fn register(app: &TestApp, name: &str) -> String {
    let (status, body) = app
        .post(
            "/auth/oauth/register",
            "",
            json!({ "client_name": name, "redirect_uris": [REDIRECT],
                    "token_endpoint_auth_method": "none", "scope": "ignored",
                    "grant_types": ["authorization_code", "refresh_token"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["client_name"], name);
    assert_eq!(body["redirect_uris"], json!([REDIRECT]));
    body["client_id"].as_str().unwrap().to_owned()
}

/// Sends the browser to the authorize endpoint; answers the request id the app's page gets.
async fn authorize(app: &TestApp, client_id: &str, verifier: &str) -> String {
    let response = browser()
        .get(format!("{}/api/v1/auth/oauth/authorize", app.url))
        .query(&[
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", REDIRECT),
            ("state", "xyz"),
            ("code_challenge", &challenge(verifier)),
            ("code_challenge_method", "S256"),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let location = response.headers()[LOCATION].to_str().unwrap();
    let prefix = format!("{}/#/connect?request=", app.url);
    assert!(location.starts_with(&prefix), "{location}");
    location[prefix.len()..].to_owned()
}

/// The code in the redirect the app is told to follow, after checking it goes back to the
/// client with its state.
fn code_in(redirect: &Value) -> String {
    let url = url::Url::parse(redirect.as_str().unwrap()).unwrap();
    assert_eq!(
        url.origin().unicode_serialization(),
        "http://127.0.0.1:33418"
    );
    assert_eq!(url.path(), "/callback");
    let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    assert_eq!(pairs[1], ("state".to_owned(), "xyz".to_owned()));
    assert_eq!(pairs[0].0, "code");
    pairs[0].1.clone()
}

async fn exchange(
    app: &TestApp,
    client_id: &str,
    code: &str,
    verifier: &str,
) -> (StatusCode, Value) {
    let response = app
        .http
        .post(format!("{}/api/v1/auth/oauth/token", app.url))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs([
                    ("grant_type", "authorization_code"),
                    ("code", code),
                    ("redirect_uri", REDIRECT),
                    ("client_id", client_id),
                    ("code_verifier", verifier),
                ])
                .finish(),
        )
        .send()
        .await
        .unwrap();
    (response.status(), response.json().await.unwrap())
}

/// The whole sign-in for the person at `session`: an MCP client's token.
async fn connect(app: &TestApp, session: &str) -> String {
    let client_id = register(app, "Claude Code").await;
    let request = authorize(app, &client_id, VERIFIER).await;
    let (status, body) = app
        .post(
            &format!("/auth/oauth/requests/{request}/approve"),
            session,
            json!({ "password": PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let code = code_in(&body["redirect_uri"]);
    let (status, body) = exchange(app, &client_id, &code, VERIFIER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["token_type"], "Bearer");
    body["access_token"].as_str().unwrap().to_owned()
}

async fn rpc(app: &TestApp, token: &str, message: Value) -> (StatusCode, Value) {
    let mut request = app.http.post(format!("{}/mcp", app.url)).json(&message);
    if !token.is_empty() {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// Calls tool `name`: its text as JSON when it worked, else `Err` with what it said.
async fn tool(app: &TestApp, token: &str, name: &str, arguments: Value) -> Result<Value, String> {
    let (status, body) = rpc(
        app,
        token,
        json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": { "name": name, "arguments": arguments } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], 7);
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    if body["result"]["isError"] == true {
        return Err(text.to_owned());
    }
    Ok(serde_json::from_str(text).unwrap())
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_board_says_where_an_mcp_client_signs_in(pool: PgPool) {
    let app = common::spawn(pool).await;
    let get = |path: &str| {
        let url = format!("{}{path}", app.url);
        let http = app.http.clone();
        async move {
            let response = http.get(url).send().await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            response.json::<Value>().await.unwrap()
        }
    };
    let resource = get("/.well-known/oauth-protected-resource").await;
    assert_eq!(resource["resource"], format!("{}/mcp", app.url));
    assert_eq!(resource["authorization_servers"], json!([app.url]));
    assert_eq!(
        get("/.well-known/oauth-protected-resource/mcp").await,
        resource
    );
    let server = get("/.well-known/oauth-authorization-server").await;
    assert_eq!(server["issuer"], app.url);
    let api = format!("{}/api/v1/auth/oauth", app.url);
    assert_eq!(server["authorization_endpoint"], format!("{api}/authorize"));
    assert_eq!(server["token_endpoint"], format!("{api}/token"));
    assert_eq!(server["registration_endpoint"], format!("{api}/register"));
    assert_eq!(server["code_challenge_methods_supported"], json!(["S256"]));

    // Without a session, `/mcp` says where to get one.
    let response = app
        .http
        .post(format!("{}/mcp", app.url))
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[WWW_AUTHENTICATE].to_str().unwrap(),
        format!(
            "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
            app.url
        )
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_client_signs_in_once_its_person_approves_it(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let client_id = register(&app, "Claude Code").await;
    let request = authorize(&app, &client_id, VERIFIER).await;

    // Only a signed-in person sees what asks.
    let path = format!("/auth/oauth/requests/{request}");
    let (status, _) = app.get(&path, "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, shown) = app.get(&path, &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["client_name"], "Claude Code");
    assert_eq!(shown["redirect_uri"], REDIRECT);

    // Approving takes the password.
    let approve = format!("{path}/approve");
    let (status, _) = app
        .post(
            &approve,
            &p.staff,
            json!({ "password": "not the password at all" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = app
        .post(&approve, &p.staff, json!({ "password": PASSWORD }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let code = code_in(&body["redirect_uri"]);
    // Decided once.
    let (status, _) = app
        .post(&approve, &p.staff, json!({ "password": PASSWORD }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The code needs the verifier, and is good for one try.
    let (status, body) = exchange(
        &app,
        &client_id,
        &code,
        "another-verifier-that-is-long-enough-0123456789",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "invalid_grant");
    let (status, body) = exchange(&app, &client_id, &code, VERIFIER).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "invalid_grant");

    let token = connect(&app, &p.staff).await;
    // The session works through `/mcp` only.
    let (status, _) = app.get(&format!("/orgs/{}/items", p.key), &token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = rpc(
        &app,
        &token,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-06-18" } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(body["result"]["serverInfo"]["name"], "thrum");

    // The person sees the client among their sessions, and the record says what happened.
    let (status, sessions) = app.get("/me/sessions", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{sessions}");
    let kinds: Vec<(&str, Option<&str>)> = sessions
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["kind"].as_str().unwrap(), s["name"].as_str()))
        .collect();
    assert_eq!(kinds, [("mcp", Some("Claude Code")), ("sign_in", None)]);
    let (_, events) = app.get("/me/auth-events", &p.staff).await;
    let kinds: Vec<&str> = events
        .as_array()
        .unwrap()
        .iter()
        .take(4)
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["signed_in", "mcp_approved", "mcp_approved", "signed_in"]
    );

    // Ending it ends the client.
    let id = sessions[0]["id"].as_str().unwrap();
    let (status, _) = app
        .call(
            reqwest::Method::DELETE,
            &format!("/me/sessions/{id}"),
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = rpc(
        &app,
        &token,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_denied_client_is_sent_back_with_access_denied(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let client_id = register(&app, "Claude Code").await;
    let request = authorize(&app, &client_id, VERIFIER).await;
    let (status, body) = app
        .post(
            &format!("/auth/oauth/requests/{request}/deny"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["redirect_uri"],
        format!("{REDIRECT}?error=access_denied&state=xyz")
    );
    let (status, _) = app
        .get(&format!("/auth/oauth/requests/{request}"), &p.staff)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn what_the_board_does_not_know_is_refused_not_redirected(pool: PgPool) {
    let app = common::spawn(pool).await;
    let (status, body) = app
        .post(
            "/auth/oauth/register",
            "",
            json!({ "redirect_uris": ["http://evil.example/cb"] }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_redirect_uri");
    let (status, body) = app
        .post(
            "/auth/oauth/register",
            "",
            json!({ "redirect_uris": [REDIRECT], "token_endpoint_auth_method": "client_secret_basic" }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_client_metadata");

    let client_id = register(&app, "Claude Code").await;
    let ask = |query: Vec<(&'static str, String)>| {
        let url = format!("{}/api/v1/auth/oauth/authorize", app.url);
        async move { browser().get(url).query(&query).send().await.unwrap() }
    };
    // Another redirect URI is never sent to.
    let response = ask(vec![
        ("response_type", "code".to_owned()),
        ("client_id", client_id.clone()),
        ("redirect_uri", "http://127.0.0.1:1/elsewhere".to_owned()),
        ("code_challenge", challenge(VERIFIER)),
        ("code_challenge_method", "S256".to_owned()),
    ])
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    // Without PKCE, the client is told so.
    let response = ask(vec![
        ("response_type", "code".to_owned()),
        ("client_id", client_id.clone()),
        ("redirect_uri", REDIRECT.to_owned()),
        ("state", "s".to_owned()),
    ])
    .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[LOCATION],
        format!("{REDIRECT}?error=invalid_request&state=s").as_str()
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_tools_act_as_the_person_and_see_what_they_see(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let reporter = connect(&app, &p.reporter).await;
    let other = connect(&app, &p.other_reporter).await;

    let (status, listed) = rpc(
        &app,
        &reporter,
        json!({ "jsonrpc": "2.0", "id": "l", "method": "tools/list" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "list_orgs",
            "search_items",
            "list_items",
            "read_item",
            "read_artifact",
            "read_file",
            "related_items",
            "list_decisions",
            "create_item",
            "comment",
            "file_follow_up",
            "approve",
            "move_item",
            "send_back",
            "run_station",
            "skip_station",
            "answer_decision",
            "set_priority",
            "change_labels",
            "set_space",
            "set_project",
            "mark_duplicate",
            "edit_contract",
            "set_epic",
            "remove_from_epic",
            "block",
            "unblock",
            "split_item",
            "set_thinking",
            "sort_item"
        ]
    );

    let orgs = tool(&app, &reporter, "list_orgs", json!({})).await.unwrap();
    assert_eq!(orgs[0]["key"], p.key.as_str());
    assert_eq!(orgs[0]["role"], "reporter");
    assert!(orgs[0]["projects"].is_array(), "{orgs}");

    // With one org, the tools need no org.
    let filed = tool(
        &app,
        &reporter,
        "create_item",
        json!({ "kind": "bug", "title": "Export to CSV drops the last row",
                "body": "Export any report: the last row is missing.",
                "context": { "version": "1.4.2" } }),
    )
    .await
    .unwrap();
    let key = filed["key"].as_str().unwrap().to_owned();
    assert_eq!(filed["title"], "Export to CSV drops the last row");

    let found = tool(&app, &reporter, "search_items", json!({ "query": key }))
        .await
        .unwrap();
    assert_eq!(found[0]["item"]["key"], key.as_str(), "{found}");
    let listed = tool(&app, &reporter, "list_items", json!({ "q": "CSV" }))
        .await
        .unwrap();
    assert_eq!(listed[0]["key"], key.as_str(), "{listed}");

    let said = tool(
        &app,
        &reporter,
        "comment",
        json!({ "key": key, "body": "It also happens in PDF." }),
    )
    .await
    .unwrap();
    assert_eq!(said["body"], "It also happens in PDF.");
    let read = tool(&app, &reporter, "read_item", json!({ "key": key }))
        .await
        .unwrap();
    assert_eq!(read["key"], key.as_str());

    // Another space's reporter does not see it, by any tool.
    let refused = tool(&app, &other, "read_item", json!({ "key": key }))
        .await
        .unwrap_err();
    assert!(refused.starts_with("the board answered 404"), "{refused}");
    let refused = tool(
        &app,
        &other,
        "comment",
        json!({ "key": key, "body": "Me too." }),
    )
    .await
    .unwrap_err();
    assert!(refused.starts_with("the board answered 404"), "{refused}");
    let listed = tool(&app, &other, "list_items", json!({})).await.unwrap();
    assert_eq!(listed, json!([]));

    // A reporter is still a reporter: labels are staff's.
    let refused = tool(
        &app,
        &reporter,
        "create_item",
        json!({ "kind": "bug", "title": "t", "body": "b", "labels": ["ui"] }),
    )
    .await
    .unwrap_err();
    assert!(refused.starts_with("the board answered 403"), "{refused}");
    let refused = tool(&app, &reporter, "create_item", json!({ "kind": "bug" }))
        .await
        .unwrap_err();
    assert_eq!(refused, "create_item needs title");

    // Staff's own item, for a follow-up once shipped, is not the reporter's to see.
    let staffs = file(&app, &p, &p.staff, "Internal").await;
    let refused = tool(
        &app,
        &reporter,
        "read_item",
        json!({ "key": staffs["key"] }),
    )
    .await
    .unwrap_err();
    assert!(refused.starts_with("the board answered 404"), "{refused}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_decide_and_approve_through_mcp_as_themselves(pool: PgPool) {
    use thrum_protocol::{ArtifactSchema, Decision, DecisionOption, StationKind, Verdict};
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let staff = connect(&app, &p.staff).await;
    let reporter = connect(&app, &p.reporter).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    let plan = lease(&app, &p.runner).await.expect("the plan");
    let mut asked = artifact(&plan.job, Verdict::Pass, PLAN_PASS);
    asked.schema = ArtifactSchema::V3;
    asked.decisions = vec![Decision {
        id: "header-scope".to_owned(),
        question: "Fix the PDF header too?".to_owned(),
        why: None,
        options: ["Yes, both", "Screen only"]
            .into_iter()
            .map(|label| DecisionOption {
                label: label.to_owned(),
                effect: None,
                recommended: false,
            })
            .collect(),
        other: false,
        answered: None,
    }];
    let (status, body) = submit(&app, &plan, &asked).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The person reads the plan where they are, then decides.
    let item = tool(&app, &staff, "read_item", json!({ "key": "AC-1" }))
        .await
        .unwrap();
    let id = item["stations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["station"] == "plan")
        .unwrap()["artifact_id"]
        .clone();
    let read = tool(&app, &staff, "read_artifact", json!({ "id": id }))
        .await
        .unwrap();
    assert_eq!(read["body"], PLAN_PASS);
    let refused = tool(&app, &staff, "approve", json!({ "key": "AC-1" }))
        .await
        .unwrap_err();
    assert!(
        refused.starts_with("the board answered 409: answer the open decisions first"),
        "{refused}"
    );
    let refused = tool(
        &app,
        &staff,
        "answer_decision",
        json!({ "key": "AC-1", "decision": "header-scope", "choice": 1, "other": "both" }),
    )
    .await
    .unwrap_err();
    assert_eq!(
        refused,
        "answer_decision needs exactly one of choice and other"
    );
    let item = tool(
        &app,
        &staff,
        "answer_decision",
        json!({ "key": "AC-1", "decision": "header-scope", "choice": 2,
                "note": "PDF is a separate bug" }),
    )
    .await
    .unwrap();
    assert_eq!(item["decisions"][0]["status"], "answered", "{item}");
    assert_eq!(item["decisions"][0]["answer"]["choice"], 1, "{item}");
    let item = tool(&app, &staff, "approve", json!({ "key": "AC-1" }))
        .await
        .unwrap();
    assert_eq!(item["state"], "spec");

    // A spec not yet passed is not approved; once passed, it is, and the build starts.
    let refused = tool(&app, &staff, "approve", json!({ "key": "AC-1" }))
        .await
        .unwrap_err();
    assert_eq!(
        refused,
        "the spec of AC-1 has not passed yet: send it back or wait for it"
    );
    answer(&app, &p.runner, StationKind::Spec, Verdict::Pass, SPEC_PASS).await;
    let refused = tool(&app, &reporter, "approve", json!({ "key": "AC-1" }))
        .await
        .unwrap_err();
    assert_eq!(refused, "AC-1 waits for no approval in spec");
    let item = tool(&app, &staff, "approve", json!({ "key": "AC-1" }))
        .await
        .unwrap();
    assert_eq!(item["state"], "build");
    let moved = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|e| e["kind"] == "moved")
        .unwrap();
    assert_eq!(
        moved["actor"],
        json!({ "kind": "staff", "name": "sam@board.example" })
    );

    // The rest of staff's day on an item.
    let item = tool(
        &app,
        &staff,
        "set_priority",
        json!({ "key": "AC-1", "priority": "High", "reason": "a customer waits" }),
    )
    .await
    .unwrap();
    assert_eq!(item["priority"], "high");
    let item = tool(
        &app,
        &staff,
        "change_labels",
        json!({ "key": "AC-1", "add": ["ui"] }),
    )
    .await
    .unwrap();
    assert_eq!(item["labels"], json!(["ui"]));
    let item = tool(
        &app,
        &staff,
        "send_back",
        json!({ "key": "AC-1", "station": "build", "feedback": "Keep the old box size." }),
    )
    .await
    .unwrap();
    assert!(kinds(&item).contains(&"sent_back".to_owned()), "{item}");
    let refused = tool(
        &app,
        &staff,
        "move_item",
        json!({ "key": "AC-1", "to": "nowhere" }),
    )
    .await
    .unwrap_err();
    assert!(refused.starts_with("the board answered 422"), "{refused}");
    let item = tool(
        &app,
        &staff,
        "move_item",
        json!({ "key": "AC-1", "to": "close", "reason": "Fixed by AC-9 already." }),
    )
    .await
    .unwrap();
    assert_eq!(item["state"], "close");
    assert_eq!(item["outcome"], "wont_do");

    // A reporter is still a reporter.
    let refused = tool(
        &app,
        &reporter,
        "set_priority",
        json!({ "key": "AC-1", "priority": "urgent" }),
    )
    .await
    .unwrap_err();
    assert!(refused.starts_with("the board answered 403"), "{refused}");
}

/// A picture of one pixel.
const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

/// Calls tool `name` for its content blocks, as they came.
async fn blocks(app: &TestApp, token: &str, name: &str, arguments: Value) -> Value {
    let (status, body) = rpc(
        app,
        token,
        json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/call",
                "params": { "name": name, "arguments": arguments } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_ne!(body["result"]["isError"], true, "{body}");
    body["result"]["content"].clone()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn files_travel_both_ways_and_the_conversation_is_read_with_the_item(pool: PgPool) {
    use thrum_protocol::{StationKind, Verdict};
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let reporter = connect(&app, &p.reporter).await;
    let staff = connect(&app, &p.staff).await;
    let filed = tool(
        &app,
        &reporter,
        "create_item",
        json!({ "kind": "bug", "title": "Totals outside the box", "body": "See the picture.",
                "files": [{ "name": "totals.png", "data": PIXEL }] }),
    )
    .await
    .unwrap();
    assert_eq!(filed["key"], "AC-1");
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    let said = tool(
        &app,
        &reporter,
        "comment",
        json!({ "key": "ac-1", "body": "Here it is again.",
                "files": [{ "name": "again.png", "data": PIXEL }] }),
    )
    .await
    .unwrap();
    assert_eq!(said["files"][0]["name"], "again.png", "{said}");
    let id = said["id"].as_i64().unwrap();

    let item = tool(&app, &staff, "read_item", json!({ "key": "AC-1" }))
        .await
        .unwrap();
    let conversation = item["conversation"].as_array().unwrap();
    assert!(
        conversation.iter().any(|m| m["id"] == id),
        "{conversation:?}"
    );
    let content = blocks(
        &app,
        &staff,
        "read_file",
        json!({ "key": "AC-1", "message": id, "n": 0 }),
    )
    .await;
    assert_eq!(
        content,
        json!([{ "type": "image", "data": PIXEL, "mimeType": "image/png" }])
    );

    let refused = tool(
        &app,
        &reporter,
        "comment",
        json!({ "key": "AC-1", "files": [{ "name": "run.exe", "data": "AA==" }] }),
    )
    .await
    .unwrap_err();
    assert_eq!(
        refused,
        "run.exe: pictures, PDFs and plain text can be attached; give media_type"
    );
    let refused = tool(&app, &reporter, "read_file", json!({ "key": "AC-1" }))
        .await
        .unwrap_err();
    assert_eq!(
        refused,
        "read_file needs key, message and n, or artifact and name"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_shape_items_through_mcp(pool: PgPool) {
    use thrum_protocol::{StationKind, Verdict};
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let staff = connect(&app, &p.staff).await;
    let reporter = connect(&app, &p.reporter).await;
    let other = connect(&app, &p.other_reporter).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;

    // Spaces by name: the other company sees it once it is theirs.
    let orgs = tool(&app, &staff, "list_orgs", json!({})).await.unwrap();
    assert_eq!(orgs[0]["spaces"], json!(["Acme", "Globex"]));
    let item = tool(
        &app,
        &staff,
        "set_space",
        json!({ "key": "AC-1", "space": "globex", "reason": "Globex reported it" }),
    )
    .await
    .unwrap();
    assert_eq!(item["space"]["name"], "Globex", "{item}");
    tool(&app, &other, "read_item", json!({ "key": "AC-1" }))
        .await
        .unwrap();
    let refused = tool(
        &app,
        &staff,
        "set_space",
        json!({ "key": "AC-1", "space": "Initech" }),
    )
    .await
    .unwrap_err();
    assert_eq!(
        refused,
        "AC has no space \"Initech\"; its spaces: Acme, Globex"
    );
    tool(
        &app,
        &staff,
        "set_space",
        json!({ "key": "AC-1", "space": "Acme" }),
    )
    .await
    .unwrap();

    // The contract: a first one needs all three; then a field at a time.
    let refused = tool(
        &app,
        &staff,
        "edit_contract",
        json!({ "key": "AC-1", "directive": "Totals fit." }),
    )
    .await
    .unwrap_err();
    assert_eq!(
        refused,
        "AC-1 has no contract yet: give context and verification too"
    );
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    let before = tool(&app, &staff, "read_item", json!({ "key": "AC-1" }))
        .await
        .unwrap();
    let item = tool(
        &app,
        &staff,
        "edit_contract",
        json!({ "key": "AC-1", "context": "The PDF header too." }),
    )
    .await
    .unwrap();
    assert_eq!(item["contract"]["context"], "The PDF header too.");
    assert_eq!(
        item["contract"]["directive"],
        before["contract"]["directive"]
    );

    // Stations: what the plan runs with, and running it again.
    let item = tool(
        &app,
        &staff,
        "set_thinking",
        json!({ "key": "AC-1", "station": "plan", "model": "opus", "effort": "high" }),
    )
    .await
    .unwrap();
    let plan = item["thinking"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["station"] == "plan")
        .unwrap()
        .clone();
    assert_eq!(plan["chosen_by"], "staff", "{plan}");
    assert_eq!(plan["effort"], "high", "{plan}");
    let item = tool(
        &app,
        &staff,
        "run_station",
        json!({ "key": "AC-1", "station": "plan" }),
    )
    .await
    .unwrap();
    assert_eq!(item["jobs"][0]["station"], "plan", "{item}");

    // Epics, duplicates and blockers.
    let epic = tool(
        &app,
        &staff,
        "create_item",
        json!({ "kind": "epic", "title": "Statements", "body": "Every statement reads well." }),
    )
    .await
    .unwrap();
    let epic = epic["key"].as_str().unwrap().to_owned();
    let item = tool(
        &app,
        &staff,
        "set_epic",
        json!({ "key": "AC-1", "epic": epic }),
    )
    .await
    .unwrap();
    assert_eq!(item["epic"]["key"], epic.as_str());
    let item = tool(
        &app,
        &staff,
        "remove_from_epic",
        json!({ "key": "AC-1", "reason": "Not a statement problem" }),
    )
    .await
    .unwrap();
    assert_eq!(item["epic"], Value::Null);
    let again = file(&app, &p, &p.reporter, "Totals overflow").await;
    let item = tool(
        &app,
        &staff,
        "mark_duplicate",
        json!({ "key": again["key"], "of": "AC-1" }),
    )
    .await
    .unwrap();
    assert_eq!(item["state"], "close");
    assert_eq!(item["duplicate_of"]["key"], "AC-1");
    let blocker = file(&app, &p, &p.staff, "New totals widget").await;
    let item = tool(
        &app,
        &staff,
        "block",
        json!({ "key": "AC-1", "blocker": blocker["key"], "until": "merged" }),
    )
    .await
    .unwrap();
    assert!(kinds(&item).contains(&"blocked".to_owned()), "{item}");
    let item = tool(
        &app,
        &staff,
        "unblock",
        json!({ "key": "AC-1", "blocker": blocker["key"], "reason": "Built without it" }),
    )
    .await
    .unwrap();
    assert!(kinds(&item).contains(&"unblocked".to_owned()), "{item}");

    // What the board refuses comes back as the board says it.
    let refused = tool(
        &app,
        &staff,
        "split_item",
        json!({ "key": "AC-1", "parts": [] }),
    )
    .await
    .unwrap_err();
    assert!(refused.starts_with("the board answered 422"), "{refused}");
    let refused = tool(&app, &staff, "sort_item", json!({ "key": "AC-1" }))
        .await
        .unwrap_err();
    assert!(refused.starts_with("the board answered 409"), "{refused}");
    let refused = tool(
        &app,
        &staff,
        "set_project",
        json!({ "key": "AC-1", "project": "none" }),
    )
    .await
    .unwrap_err();
    assert!(refused.starts_with("the board answered 4"), "{refused}");
    let related = tool(&app, &staff, "related_items", json!({ "key": "AC-1" }))
        .await
        .unwrap();
    assert!(related.is_array(), "{related}");
    let open = tool(&app, &staff, "list_decisions", json!({}))
        .await
        .unwrap();
    assert_eq!(open, json!([]));
    let refused = tool(&app, &reporter, "list_decisions", json!({}))
        .await
        .unwrap_err();
    assert!(refused.starts_with("the board answered 403"), "{refused}");
    let waiting = tool(
        &app,
        &reporter,
        "list_items",
        json!({ "waiting_for_me": true }),
    )
    .await
    .unwrap();
    assert!(
        waiting
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["needs_you"] == true),
        "{waiting}"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn mcp_speaks_json_rpc_and_refuses_other_sites(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let token = connect(&app, &p.staff).await;

    // A notification gets no answer, and an unknown method an error.
    let (status, _) = rpc(
        &app,
        &token,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let (status, body) = rpc(
        &app,
        &token,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/list" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["error"]["code"], -32601);
    let (status, body) = rpc(
        &app,
        &token,
        json!([{ "jsonrpc": "2.0", "id": 1, "method": "ping" },
               { "jsonrpc": "2.0", "method": "notifications/initialized" }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([{ "jsonrpc": "2.0", "id": 1, "result": {} }]));

    // A page on another site cannot drive it through a browser.
    let response = app
        .http
        .post(format!("{}/mcp", app.url))
        .bearer_auth(&token)
        .header("origin", "https://evil.example")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // A person's own session is not an MCP client's.
    let (status, _) = rpc(
        &app,
        &p.staff,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let response = app
        .http
        .get(format!("{}/mcp", app.url))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
}
