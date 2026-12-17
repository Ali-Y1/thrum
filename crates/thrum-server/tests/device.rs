//! A terminal signs in through a grant its person approves in the app.

mod common;

use common::{TestApp, org, spawn, spawn_with};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;

const STAFF: &str = "sam@board.example";
const PASSWORD: &str = "long-enough-password-123";

struct Asked {
    device_code: String,
    user_code: String,
}

async fn ask(app: &TestApp, name: &str) -> Asked {
    let (status, body) = app.post("/auth/device", "", json!({ "name": name })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["interval"], 5);
    assert_eq!(body["expires_in"], 600);
    let user_code = body["user_code"].as_str().unwrap().to_owned();
    assert_eq!(user_code.len(), 9, "{user_code}");
    assert_eq!(&user_code[4..5], "-");
    Asked {
        device_code: body["device_code"].as_str().unwrap().to_owned(),
        user_code,
    }
}

async fn poll(app: &TestApp, asked: &Asked) -> (StatusCode, Value) {
    // The interval is the terminal's business; a test asks as often as it likes.
    app.sql("UPDATE device_grants SET polled_at = NULL").await;
    app.post(
        "/auth/device/token",
        "",
        json!({ "device_code": asked.device_code }),
    )
    .await
}

async fn approve(app: &TestApp, token: &str, asked: &Asked) -> (StatusCode, Value) {
    app.post(
        &format!("/auth/device/{}/approve", asked.user_code),
        token,
        json!({ "password": PASSWORD }),
    )
    .await
}

/// A device session for staff, approved by `staff`.
async fn device_token(app: &TestApp, staff: &str) -> String {
    let asked = ask(app, "thrumctl on laptop").await;
    let (status, body) = approve(app, staff, &asked).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = poll(app, &asked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user"]["email"], STAFF);
    body["token"].as_str().unwrap().to_owned()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_terminal_signs_in_once_its_person_approves_it_in_the_app(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let asked = ask(&app, "thrumctl on laptop").await;

    // Until someone decides, the terminal waits, and is told to slow down when it asks too often.
    let (status, body) = poll(&app, &asked).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "authorization_pending");
    let (status, body) = app
        .post(
            "/auth/device/token",
            "",
            json!({ "device_code": asked.device_code }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "slow_down");

    // Only a signed-in person sees the request, by its code however it is typed.
    let typed = asked.user_code.to_lowercase().replace('-', " ");
    let (status, _) = app.get(&format!("/auth/device/{typed}"), "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, request) = app.get(&format!("/auth/device/{typed}"), &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{request}");
    assert_eq!(request["name"], "thrumctl on laptop");
    assert_eq!(request["user_code"], asked.user_code.as_str());

    // Approving takes the password, the same as any change to what protects the account.
    let (status, body) = app
        .post(
            &format!("/auth/device/{}/approve", asked.user_code),
            &p.staff,
            json!({ "password": "not the password at all" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = poll(&app, &asked).await;
    assert_eq!(body["error"], "authorization_pending", "{status} {body}");

    let (status, body) = approve(&app, &p.staff, &asked).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // Decided once.
    let (status, _) = approve(&app, &p.staff, &asked).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, signed_in) = poll(&app, &asked).await;
    assert_eq!(status, StatusCode::OK, "{signed_in}");
    let device = signed_in["token"].as_str().unwrap();
    let (status, body) = app.get(&format!("/orgs/{}/items", p.key), device).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The token is handed over once.
    let (status, body) = poll(&app, &asked).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

    // The person sees the terminal among their sessions, by its name.
    let (status, sessions) = app.get("/me/sessions", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{sessions}");
    let kinds: Vec<(&str, Option<&str>)> = sessions
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["kind"].as_str().unwrap(), s["name"].as_str()))
        .collect();
    assert_eq!(
        kinds,
        [("device", Some("thrumctl on laptop")), ("sign_in", None)]
    );

    let (status, events) = app.get("/me/auth-events", &p.staff).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(events[0]["kind"], "signed_in");
    assert_eq!(events[1]["kind"], "device_approved");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_denied_terminal_is_told_so_once(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let asked = ask(&app, "").await;
    let (status, request) = app
        .get(&format!("/auth/device/{}", asked.user_code), &p.staff)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(request["name"], "thrumctl");
    let (status, _) = app
        .post(
            &format!("/auth/device/{}/deny", asked.user_code),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = poll(&app, &asked).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "access_denied");
    let (status, _) = poll(&app, &asked).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_device_session_cannot_reach_what_guards_the_account_or_the_org(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let device = device_token(&app, &p.staff).await;

    let key = &p.key;
    let other = ask(&app, "someone else's terminal").await;
    for (method, path, body) in [
        (Method::GET, "/me/sessions".to_owned(), None),
        (Method::DELETE, "/me/sessions".to_owned(), None),
        (Method::GET, "/me/auth-events".to_owned(), None),
        (Method::GET, "/me/mfa".to_owned(), None),
        (
            Method::POST,
            "/me/password".to_owned(),
            Some(json!({ "current_password": PASSWORD, "new_password": "x".repeat(20) })),
        ),
        (
            Method::POST,
            format!("/auth/device/{}/approve", other.user_code),
            Some(json!({ "password": PASSWORD })),
        ),
        (
            Method::POST,
            format!("/orgs/{key}/members"),
            Some(json!({ "email": "eve@evil.example", "name": "Eve", "role": "staff" })),
        ),
        (
            Method::POST,
            format!("/orgs/{key}/runners"),
            Some(json!({ "name": "mine", "kind": "device", "labels": [] })),
        ),
        (
            Method::POST,
            format!("/orgs/{key}/webhook-secret/reveal"),
            Some(json!({})),
        ),
    ] {
        let (status, answer) = app.call(method.clone(), &path, &device, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {answer}");
        assert_eq!(answer["error"], "device_cannot", "{method} {path}");
    }

    // Everything else its person may do, it may: here, filing an item and reading the board.
    let item = common::file(&app, &p, &device, "Filed from a terminal").await;
    assert!(item["key"].as_str().unwrap().starts_with("AC-"), "{item}");
    let (status, me) = app.get("/me", &device).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["user"]["email"], STAFF);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_device_session_outlives_an_idle_hour_but_not_two_idle_weeks(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let device = device_token(&app, &p.staff).await;

    // Two hours unused: a person's session has ended, a terminal's has not.
    app.sql("UPDATE sessions SET last_seen_at = now() - interval '2 hours'")
        .await;
    let (status, _) = app.get("/me", &p.staff).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = app.get("/me", &device).await;
    assert_eq!(status, StatusCode::OK);

    app.sql("UPDATE sessions SET last_seen_at = now() - interval '15 days' WHERE kind = 'device'")
        .await;
    let (status, _) = app.get("/me", &device).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // And it ends 90 days after it was approved, however busy.
    let device = device_token(&app, &app.login(STAFF, PASSWORD).await).await;
    let (expires,): (bool,) = sqlx::query_as(
        "SELECT expires_at BETWEEN now() + interval '89 days' AND now() + interval '91 days' \
         FROM sessions WHERE kind = 'device'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert!(expires);
    let (status, _) = app.get("/me", &device).await;
    assert_eq!(status, StatusCode::OK);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn changing_the_password_ends_terminals_and_their_uncollected_grants(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let device = device_token(&app, &p.staff).await;
    let waiting = ask(&app, "approved, not yet collected").await;
    let (status, _) = approve(&app, &p.staff, &waiting).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, body) = app
        .post(
            "/me/password",
            &p.staff,
            json!({ "current_password": PASSWORD,
                    "new_password": "a different long passphrase" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = app.get("/me", &device).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = poll(&app, &waiting).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn one_address_holds_a_few_grants_at_a_time(pool: PgPool) {
    let app = spawn_with(pool, |c| {
        c.client_ip_header = Some("x-client-ip".to_owned())
    })
    .await;
    let from = |ip: &'static str| {
        let app = &app;
        async move {
            app.post_raw(
                "/auth/device",
                &[
                    ("x-client-ip", ip.to_owned()),
                    ("content-type", "application/json".to_owned()),
                ],
                br#"{"name":"thrumctl"}"#.to_vec(),
            )
            .await
            .0
        }
    };
    for _ in 0..5 {
        assert_eq!(from("203.0.113.9").await, StatusCode::OK);
    }
    assert_eq!(from("203.0.113.9").await, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(from("198.51.100.7").await, StatusCode::OK);

    let (status, body) = app
        .post("/auth/device", "", json!({ "name": "x".repeat(61) }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}
