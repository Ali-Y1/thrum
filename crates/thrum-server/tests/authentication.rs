//! Signing in: what an attacker tries, and what a person can do about it.

mod common;

use chrono::Utc;
use common::{TestApp, org, signed, spawn, spawn_with};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;

const NEW_PASSWORD: &str = "a different long passphrase";

fn report(id: &str, email: &str) -> Value {
    json!({
        "report_id": id,
        "issued_at": Utc::now(),
        "reporter": { "external_id": "u-1", "email": email, "name": "Someone" },
        "space": { "external_id": "c-1", "name": "Space" },
        "item": { "title": "Totals are off", "body": "On the statement.", "kind": "bug",
                  "context": { "app_version": "1.4.0" } },
    })
}

async fn hand_off(app: &TestApp, secret: &str, id: &str, email: &str) -> (StatusCode, Value) {
    let (bytes, signature) = signed(secret, &report(id, email));
    app.post_raw(
        "/handoff/SB/reports",
        &[("x-thrum-signature", signature)],
        bytes,
    )
    .await
}

async fn try_login(app: &TestApp, email: &str, password: &str) -> (StatusCode, Value) {
    app.post(
        "/auth/login",
        "",
        json!({ "email": email, "password": password }),
    )
    .await
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_handoff_cannot_sign_in_as_staff_an_admin_or_anyone_with_a_password(pool: PgPool) {
    let app = spawn_with(pool, |c| {
        c.public_url = Some("https://thrum.example".to_owned())
    })
    .await;
    let p = org(&app).await;

    // Admin, staff, and a reporter who has a password: a valid signature opens none of them.
    for (id, email) in [
        ("r-1", "admin@example.com"),
        ("r-2", "sam@board.example"),
        ("r-3", "ana@acme.example"),
    ] {
        let (status, body) = hand_off(&app, &p.handoff_secret, id, email).await;
        if email == "ana@acme.example" {
            // That reporter belongs to another space than this report's, so it stops earlier.
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            continue;
        }
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["login_code"], Value::Null, "{email}");
        let key = body["key"].as_str().unwrap();
        assert_eq!(body["url"], format!("https://thrum.example/#/items/{key}"));
    }

    // A reporter who arrived by handoff has no other way in, so a code signs them in.
    let (status, body) = hand_off(&app, &p.handoff_secret, "r-4", "new@client.example").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let code = body["login_code"].as_str().unwrap();
    let (status, session) = app
        .post("/auth/exchange", "", json!({ "code": code }))
        .await;
    assert_eq!(status, StatusCode::OK, "{session}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_code_stops_working_when_its_holder_becomes_staff(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (_, body) = hand_off(&app, &p.handoff_secret, "r-1", "new@client.example").await;
    let code = body["login_code"].as_str().unwrap().to_owned();
    app.sql(
        "UPDATE memberships SET role = 'staff', space_id = NULL WHERE user_id = \
         (SELECT id FROM users WHERE email = 'new@client.example')",
    )
    .await;
    let (status, _) = app
        .post("/auth/exchange", "", json!({ "code": code }))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn failures_wait_for_real_and_unknown_accounts_alike(pool: PgPool) {
    let app = spawn(pool).await;
    for email in ["admin@example.com", "nobody@example.com"] {
        for _ in 0..6 {
            let (status, body) = try_login(&app, email, "wrong").await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
            assert_eq!(body["message"], "wrong email or password");
        }
        let (status, body) = try_login(&app, email, "wrong").await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{email}");
        assert_eq!(body["error"], "too_many_attempts");
    }

    // The right password does not get through a wait, and says so with Retry-After.
    let res = app
        .http
        .post(format!("{}/api/v1/auth/login", app.url))
        .json(&json!({ "email": "admin@example.com", "password": "admin-password" }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait: i64 = res.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=31).contains(&wait), "{wait}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn parallel_guesses_cannot_share_one_allowance(pool: PgPool) {
    let app = spawn(pool).await;
    let tries = (0..12).map(|_| try_login(&app, "admin@example.com", "wrong"));
    let answers = futures_join(tries).await;
    let checked = answers
        .iter()
        .filter(|(status, _)| *status == StatusCode::UNAUTHORIZED)
        .count();
    assert_eq!(checked, 6, "{answers:?}");
}

/// Waits for every future, all polled together.
async fn futures_join<F: Future>(futures: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut pinned: Vec<_> = futures.map(Box::pin).collect();
    let mut out: Vec<Option<F::Output>> = pinned.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut waiting = false;
        for (future, slot) in pinned.iter_mut().zip(out.iter_mut()) {
            if slot.is_none() {
                match future.as_mut().poll(cx) {
                    std::task::Poll::Ready(value) => *slot = Some(value),
                    std::task::Poll::Pending => waiting = true,
                }
            }
        }
        if waiting {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    out.into_iter().map(Option::unwrap).collect()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_standards_limit_stops_an_account_until_an_administrator_acts(pool: PgPool) {
    let app = spawn(pool).await;
    let key = thrum_server::identity::throttle::account_key("admin@example.com");
    app.sql(&format!(
        "INSERT INTO login_throttle (key, failures) VALUES ('{key}', 99)"
    ))
    .await;
    let (status, _) = try_login(&app, "admin@example.com", "wrong").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    app.sql("UPDATE login_throttle SET blocked_until = NULL")
        .await;
    let res = app
        .http
        .post(format!("{}/api/v1/auth/login", app.url))
        .json(&json!({ "email": "admin@example.com", "password": "admin-password" }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(res.headers().get("retry-after").is_none());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_good_password_clears_an_accounts_count(pool: PgPool) {
    let app = spawn(pool).await;
    for _ in 0..5 {
        try_login(&app, "admin@example.com", "wrong").await;
    }
    app.login("admin@example.com", "admin-password").await;
    for _ in 0..5 {
        let (status, _) = try_login(&app, "admin@example.com", "wrong").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_new_member_needs_a_password_the_standard_accepts(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let add = |email: &'static str, password: &'static str| {
        let app = &app;
        let staff = p.staff.clone();
        async move {
            app.post(
                "/orgs/SB/members",
                &staff,
                json!({ "email": email, "name": "Lea", "password": password, "role": "staff" }),
            )
            .await
        }
    };
    let (status, body) = add("lea@board.example", "short").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body["details"],
        json!(["a password needs at least 15 characters"])
    );
    let (status, body) = add("lea@board.example", "lea@board.example").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body["details"],
        json!(["that password is too common or too easy to guess"])
    );
    let (status, body) = add("lea@board.example", NEW_PASSWORD).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_breached_password_is_refused_and_an_outage_lets_it_through(pool: PgPool) {
    use wiremock::matchers::{header, method, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let corpus = MockServer::start().await;
    let digest = {
        use sha1::{Digest, Sha1};
        hex::encode_upper(Sha1::digest(NEW_PASSWORD.as_bytes()))
    };
    Mock::given(method("GET"))
        .and(path_regex(format!("^/range/{}$", &digest[..5])))
        .and(header("add-padding", "true"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(format!("{}:12\r\n", &digest[5..])),
        )
        .mount(&corpus)
        .await;
    let url = corpus.uri();
    let app = spawn_with(pool, |c| c.pwned_passwords_url = Some(url)).await;
    let token = app.login("admin@example.com", "admin-password").await;
    let (status, body) = app
        .post(
            "/me/password",
            &token,
            json!({ "current_password": "admin-password", "new_password": NEW_PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body["details"],
        json!(["that password appeared in a data breach"])
    );
    // Not in the corpus, or the corpus not answering: 404 from the mock either way.
    let (status, body) = app
        .post(
            "/me/password",
            &token,
            json!({ "current_password": "admin-password",
                    "new_password": "something else entirely 77" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn changing_a_password_ends_every_other_session(pool: PgPool) {
    let app = spawn(pool).await;
    let here = app.login("admin@example.com", "admin-password").await;
    let there = app.login("admin@example.com", "admin-password").await;

    let (status, _) = app
        .post(
            "/me/password",
            &here,
            json!({ "current_password": "wrong", "new_password": NEW_PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = app.get("/me", &there).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = app
        .post(
            "/me/password",
            &here,
            json!({ "current_password": "admin-password", "new_password": NEW_PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The session goes on under a new token: if the old one was the stolen one, it is dead too.
    assert_eq!(app.get("/me", &here).await.0, StatusCode::UNAUTHORIZED);
    let rotated = body["token"].as_str().unwrap();
    assert_eq!(app.get("/me", rotated).await.0, StatusCode::OK);
    assert_eq!(app.get("/me", &there).await.0, StatusCode::UNAUTHORIZED);
    let (status, _) = try_login(&app, "admin@example.com", "admin-password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    app.login("admin@example.com", NEW_PASSWORD).await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn guessing_the_current_password_is_throttled(pool: PgPool) {
    let app = spawn(pool).await;
    let stolen = app.login("admin@example.com", "admin-password").await;
    let change = json!({ "current_password": "guess", "new_password": NEW_PASSWORD });
    for _ in 0..6 {
        let (status, _) = app.post("/me/password", &stolen, change.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, _) = app.post("/me/password", &stolen, change).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_handoff_session_cannot_give_itself_a_password(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (_, body) = hand_off(&app, &p.handoff_secret, "r-1", "new@client.example").await;
    let (_, session) = app
        .post(
            "/auth/exchange",
            "",
            json!({ "code": body["login_code"].as_str().unwrap() }),
        )
        .await;
    let (status, _) = app
        .post(
            "/me/password",
            session["token"].as_str().unwrap(),
            json!({ "current_password": "", "new_password": NEW_PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_ends_when_idle_and_when_too_old(pool: PgPool) {
    let app = spawn(pool).await;
    let idle = app.login("admin@example.com", "admin-password").await;
    let old = app.login("admin@example.com", "admin-password").await;
    let token = thrum_server::identity::secrets::token_hash(&idle);
    app.sql(&format!(
        "UPDATE sessions SET last_seen_at = now() - interval '61 minutes' \
         WHERE token_hash = '{token}'"
    ))
    .await;
    let token = thrum_server::identity::secrets::token_hash(&old);
    app.sql(&format!(
        "UPDATE sessions SET expires_at = now() - interval '1 second' \
         WHERE token_hash = '{token}'"
    ))
    .await;
    assert_eq!(app.get("/me", &idle).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(app.get("/me", &old).await.0, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_is_issued_for_the_configured_time(pool: PgPool) {
    let app = spawn_with(pool, |c| c.session_max_hours = 2).await;
    app.login("admin@example.com", "admin-password").await;
    let hours: f64 = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM expires_at - now())::float8 / 3600 FROM sessions",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert!((1.9..=2.0).contains(&hours), "{hours}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_open_board_waiting_for_changes_does_not_keep_a_session_alive(pool: PgPool) {
    let app = spawn(pool).await;
    org(&app).await;
    let token = app.login("admin@example.com", "admin-password").await;
    let hash = thrum_server::identity::secrets::token_hash(&token);
    app.sql(&format!(
        "UPDATE sessions SET last_seen_at = now() - interval '30 minutes' \
         WHERE token_hash = '{hash}'"
    ))
    .await;
    let quiet = |app: &TestApp| {
        let db = app.state.db.clone();
        let hash = hash.clone();
        async move {
            let minutes: f64 = sqlx::query_scalar(
                "SELECT EXTRACT(EPOCH FROM now() - last_seen_at)::float8 / 60 \
                 FROM sessions WHERE token_hash = $1",
            )
            .bind(hash)
            .fetch_one(&db)
            .await
            .unwrap();
            minutes
        }
    };
    let (status, _) = app.get("/orgs/SB/changes", &token).await;
    assert_eq!(status, StatusCode::OK);
    assert!(quiet(&app).await > 29.0);
    assert_eq!(app.get("/me", &token).await.0, StatusCode::OK);
    assert!(quiet(&app).await < 1.0);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_person_sees_and_ends_their_sessions_and_only_theirs(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let here = app.login("admin@example.com", "admin-password").await;
    let there = app.login("admin@example.com", "admin-password").await;
    let (status, sessions) = app.get("/me/sessions", &here).await;
    assert_eq!(status, StatusCode::OK);
    let mine = sessions.as_array().unwrap();
    // The one `spawn` opened, and these two.
    assert_eq!(mine.len(), 3, "{sessions}");
    assert_eq!(
        mine.iter().filter(|s| s["current"] == true).count(),
        1,
        "{sessions}"
    );
    let other = mine.iter().find(|s| s["current"] == false).unwrap()["id"]
        .as_str()
        .unwrap();

    // Someone else's session is not there to be ended.
    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("/me/sessions/{other}"),
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("/me/sessions/{other}"),
            &here,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, sessions) = app.get("/me/sessions", &here).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sessions.as_array().unwrap().len(), 2);

    let (status, _) = app.call(Method::DELETE, "/me/sessions", &here, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(app.get("/me", &here).await.0, StatusCode::OK);
    assert_eq!(app.get("/me", &there).await.0, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_account_keeps_a_record_without_secrets(pool: PgPool) {
    let app = spawn(pool).await;
    try_login(&app, "admin@example.com", "the-password-typed-wrong").await;
    let token = app.login("admin@example.com", "admin-password").await;
    let mut kinds = Vec::new();
    // The failure is written after the answer, so it may need a moment.
    for _ in 0..50 {
        let (_, events) = app.get("/me/auth-events", &token).await;
        kinds = events
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["kind"].as_str().unwrap().to_owned())
            .collect();
        if kinds.iter().any(|k| k == "sign_in_failed") {
            assert!(!events.to_string().contains("the-password-typed-wrong"));
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("no failure recorded: {kinds:?}");
}

async fn with_cookie(
    app: &TestApp,
    method: Method,
    path: &str,
    cookie: &str,
    headers: &[(&str, &str)],
) -> StatusCode {
    let mut req = app
        .http
        .request(method, format!("{}/api/v1{path}", app.url))
        .header("cookie", cookie)
        .json(&json!({ "name": "Renamed" }));
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    req.send().await.unwrap().status()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_browser_session_lives_in_a_cookie_scripts_cannot_read(pool: PgPool) {
    let app = spawn_with(pool, |c| {
        c.public_url = Some("https://board.example".to_owned())
    })
    .await;
    org(&app).await;

    // Without the same-site proof, a page elsewhere could sign a victim in as itself.
    let body = json!({ "email": "admin@example.com", "password": "admin-password",
                       "cookie": true });
    let res = app
        .http
        .post(format!("{}/api/v1/auth/login", app.url))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let res = app
        .http
        .post(format!("{}/api/v1/auth/login", app.url))
        .header("x-thrum-csrf", "1")
        .header("origin", "https://board.example")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let set = res.headers()["set-cookie"].to_str().unwrap().to_owned();
    assert!(set.starts_with("__Host-thrum_session="), "{set}");
    for attribute in ["; Path=/", "; HttpOnly", "; SameSite=Strict", "; Secure"] {
        assert!(set.contains(attribute), "{set}");
    }
    assert!(!set.contains("Domain"), "{set}");
    let signed_in: Value = res.json().await.unwrap();
    assert!(signed_in.get("token").is_none(), "{signed_in}");
    assert_eq!(signed_in["user"]["email"], "admin@example.com");
    let cookie = set.split(';').next().unwrap();

    // It reads...
    assert_eq!(
        with_cookie(&app, Method::GET, "/me", cookie, &[]).await,
        StatusCode::OK
    );
    // ...but a write needs proof it came from the board's own pages.
    for headers in [
        vec![],
        vec![("origin", "https://board.example")],
        vec![("x-thrum-csrf", "1")],
        vec![("x-thrum-csrf", "1"), ("origin", "https://evil.example")],
    ] {
        assert_eq!(
            with_cookie(&app, Method::PATCH, "/orgs/SB", cookie, &headers).await,
            StatusCode::FORBIDDEN,
            "{headers:?}"
        );
    }
    let ours = [
        ("x-thrum-csrf", "1"),
        ("origin", "https://board.example"),
        ("sec-fetch-site", "same-origin"),
    ];
    assert_eq!(
        with_cookie(&app, Method::PATCH, "/orgs/SB", cookie, &ours).await,
        StatusCode::OK
    );

    // Signing out ends it on the server and tells the browser to forget it.
    assert_eq!(
        with_cookie(&app, Method::POST, "/auth/logout", cookie, &[]).await,
        StatusCode::FORBIDDEN
    );
    let res = app
        .http
        .post(format!("{}/api/v1/auth/logout", app.url))
        .header("cookie", cookie)
        .header("x-thrum-csrf", "1")
        .header("origin", "https://board.example")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(
        res.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(
        with_cookie(&app, Method::GET, "/me", cookie, &[]).await,
        StatusCode::UNAUTHORIZED
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn every_answer_carries_the_security_headers(pool: PgPool) {
    let app = spawn_with(pool, |c| {
        c.public_url = Some("https://board.example".to_owned())
    })
    .await;
    let res = app
        .http
        .get(format!("{}/api/v1/me", app.url))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let h = res.headers();
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["x-frame-options"], "DENY");
    assert_eq!(h["referrer-policy"], "no-referrer");
    assert_eq!(h["cache-control"], "no-store");
    assert_eq!(h["strict-transport-security"], "max-age=31536000");
    let csp = h["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
    assert!(!csp.contains("script-src 'self' 'unsafe"), "{csp}");

    // Only API answers are kept out of caches.
    let res = app
        .http
        .get(format!("{}/healthz", app.url))
        .send()
        .await
        .unwrap();
    assert!(res.headers().get("cache-control").is_none());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_hash_at_old_settings_is_redone_at_sign_in(pool: PgPool) {
    use argon2::password_hash::{PasswordHasher, SaltString};
    let app = spawn(pool).await;
    let salt = SaltString::encode_b64(&[1u8; 16]).unwrap();
    let old = argon2::Argon2::default()
        .hash_password(b"short-old-pass", &salt)
        .unwrap()
        .to_string();
    app.sql(&format!(
        "UPDATE users SET password_hash = '{old}' WHERE email = 'admin@example.com'"
    ))
    .await;
    // An existing password keeps working though it is under today's minimum.
    app.login("admin@example.com", "short-old-pass").await;
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_ne!(hash, old);
    assert!(!thrum_server::identity::secrets::needs_rehash(&hash));
    app.login("admin@example.com", "short-old-pass").await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_opened_as_a_reporter_does_not_wake_up_as_staff(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    // The reporter holds a session and has a password, so promotion is allowed.
    let (status, _) = app
        .post(
            "/orgs/SB/members",
            &p.staff,
            json!({ "email": "ana@acme.example", "role": "staff" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        app.get("/me", &p.reporter).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn someone_who_only_came_through_a_product_cannot_be_made_staff(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    hand_off(&app, &p.handoff_secret, "r-1", "new@client.example").await;
    let (status, body) = app
        .post(
            "/orgs/SB/members",
            &p.staff,
            json!({ "email": "new@client.example", "role": "staff" }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn one_orgs_handoff_cannot_sign_in_another_orgs_people(pool: PgPool) {
    let app = spawn(pool).await;
    let sb = org(&app).await;
    // A reporter of SB who came through SB's product.
    let (_, first) = hand_off(&app, &sb.handoff_secret, "r-1", "new@client.example").await;
    assert!(first["login_code"].is_string(), "{first}");

    // XY's staff hold their own secret, and name SB's reporter.
    let (status, created) = app
        .post("/orgs", &app.admin, json!({ "key": "XY", "name": "Other" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let secret = created["handoff_secret"].as_str().unwrap();
    let (bytes, signature) = signed(secret, &report("r-1", "new@client.example"));
    let (status, body) = app
        .post_raw(
            "/handoff/XY/reports",
            &[("x-thrum-signature", signature)],
            bytes,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["login_code"], Value::Null, "{body}");

    // SB's own code, issued before, stops too: the person now belongs to two orgs.
    let (status, _) = app
        .post("/auth/exchange", "", json!({ "code": first["login_code"] }))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_changed_password_stops_a_sign_in_already_past_its_check(pool: PgPool) {
    let app = spawn(pool).await;
    let stale: thrum_server::db::UserRow = sqlx::query_as(
        "SELECT id, email, name, password_hash, is_admin FROM users WHERE email = 'admin@example.com'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    app.sql("UPDATE users SET password_hash = 'changed'").await;
    let mut conn = app.state.db.acquire().await.unwrap();
    assert!(
        thrum_server::identity::auth::hold_account(&mut conn, &stale)
            .await
            .is_err()
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_letter_postgres_and_rust_lower_differently_is_no_way_round_the_count(pool: PgPool) {
    let app = spawn(pool).await;
    // U+0130: PostgreSQL lowers it to `i`, Rust to `i` and a combining dot.
    let (status, _) = try_login(&app, "adm\u{130}n@example.com", "admin-password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn removing_a_member_ends_what_they_hold(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (_, members) = app.get("/orgs/SB/members", &p.staff).await;
    let id_of = |email: &str| {
        members
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["user"]["email"] == email)
            .unwrap()["user"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let tester = id_of("tom@acme.example");
    let staff = id_of("sam@board.example");

    // Only staff remove, and another member cannot.
    let path = format!("/orgs/SB/members/{tester}");
    let (status, _) = app.call(Method::DELETE, &path, &p.reporter, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = app.call(Method::DELETE, &path, &p.staff, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(app.get("/me", &p.tester).await.0, StatusCode::UNAUTHORIZED);
    let (status, _) = app.call(Method::DELETE, &path, &p.staff, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // An org keeps someone who can run it.
    let path = format!("/orgs/SB/members/{staff}");
    let (status, body) = app.call(Method::DELETE, &path, &p.staff, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_claimed_job_dies_with_the_claimers_place(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    common::file(&app, &p, &p.reporter, "A bug").await;
    let (status, claimed) = app
        .post(
            "/items/SB-1/claim",
            &p.staff,
            json!({ "station": "triage" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{claimed}");
    let job = claimed["job"]["job_id"]
        .as_str()
        .or(claimed["job"]["id"].as_str())
        .unwrap()
        .to_owned();
    let token = claimed["job_token"].as_str().unwrap().to_owned();
    let beat = format!("/runner/jobs/{job}/heartbeat");
    assert_eq!(app.post(&beat, &token, json!({})).await.0, StatusCode::OK);

    // The org keeps someone to run it.
    let (status, body) = app
        .post(
            "/orgs/SB/members",
            &app.admin,
            json!({ "email": "lea@board.example", "name": "Lea", "password": NEW_PASSWORD,
                    "role": "staff" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, members) = app.get("/orgs/SB/members", &p.staff).await;
    let staff = members
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["user"]["email"] == "sam@board.example")
        .unwrap()["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("/orgs/SB/members/{staff}"),
            &app.admin,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        app.post(&beat, &token, json!({})).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_disabled_account_cannot_get_back_in_by_any_door(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (_, body) = hand_off(&app, &p.handoff_secret, "r-1", "new@client.example").await;
    let code = body["login_code"].as_str().unwrap().to_owned();
    let ids: Vec<(uuid::Uuid, String)> = sqlx::query_as("SELECT id, email FROM users")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    let id = |email: &str| ids.iter().find(|(_, e)| e == email).unwrap().0;
    let mut conn = app.state.db.acquire().await.unwrap();
    let config = app.state.config.clone();
    thrum_server::identity::auth::disable_user(&mut conn, &config, id("sam@board.example"))
        .await
        .unwrap();
    thrum_server::identity::auth::disable_user(&mut conn, &config, id("new@client.example"))
        .await
        .unwrap();
    drop(conn);

    assert_eq!(app.get("/me", &p.staff).await.0, StatusCode::UNAUTHORIZED);
    let (status, _) = try_login(&app, "sam@board.example", "long-enough-password-123").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = app
        .post("/auth/exchange", "", json!({ "code": code }))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = hand_off(&app, &p.handoff_secret, "r-2", "new@client.example").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["login_code"], Value::Null);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn what_an_open_tab_does_alone_is_not_use(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let item = common::file(&app, &p, &p.reporter, "A bug").await;
    let key = item["key"].as_str().unwrap();
    let hash = thrum_server::identity::secrets::token_hash(&p.reporter);
    let age = |app: &TestApp| {
        let (db, hash) = (app.state.db.clone(), hash.clone());
        async move {
            sqlx::query_scalar::<_, f64>(
                "SELECT EXTRACT(EPOCH FROM now() - last_seen_at)::float8 \
                 FROM sessions WHERE token_hash = $1",
            )
            .bind(hash)
            .fetch_one(&db)
            .await
            .unwrap()
        }
    };
    app.sql(&format!(
        "UPDATE sessions SET last_seen_at = now() - interval '30 minutes' \
         WHERE token_hash = '{hash}'"
    ))
    .await;
    // A conversation long-polling, and a refresh an app marks as its own.
    app.get(&format!("/items/{key}/messages?wait=0"), &p.reporter)
        .await;
    let res = app
        .http
        .get(format!("{}/api/v1/items/{key}", app.url))
        .bearer_auth(&p.reporter)
        .header("x-thrum-idle", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(age(&app).await > 1700.0);
    app.get(&format!("/items/{key}"), &p.reporter).await;
    assert!(age(&app).await < 60.0);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_browsers_password_change_moves_its_cookie(pool: PgPool) {
    let app = spawn_with(pool, |c| {
        c.public_url = Some("https://board.example".to_owned())
    })
    .await;
    let ours = [("x-thrum-csrf", "1"), ("origin", "https://board.example")];
    let post = |path: &str, cookie: Option<String>, body: Value| {
        let mut req = app
            .http
            .post(format!("{}/api/v1{path}", app.url))
            .json(&body);
        for (name, value) in ours {
            req = req.header(name, value);
        }
        if let Some(cookie) = cookie {
            req = req.header("cookie", cookie);
        }
        req.send()
    };
    let cookie_of = |res: &reqwest::Response| {
        res.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    };
    let res = post(
        "/auth/login",
        None,
        json!({ "email": "admin@example.com", "password": "admin-password", "cookie": true }),
    )
    .await
    .unwrap();
    let old = cookie_of(&res);
    let res = post(
        "/me/password",
        Some(old.clone()),
        json!({ "current_password": "admin-password", "new_password": NEW_PASSWORD }),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let new = cookie_of(&res);
    let body: Value = res.json().await.unwrap();
    assert!(body.get("token").is_none(), "{body}");
    assert_ne!(old, new);
    assert_eq!(
        with_cookie(&app, Method::GET, "/me", &old, &[]).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        with_cookie(&app, Method::GET, "/me", &new, &[]).await,
        StatusCode::OK
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn another_site_cannot_clear_the_cookie(pool: PgPool) {
    let app = spawn(pool).await;
    let res = app
        .http
        .post(format!("{}/api/v1/auth/logout", app.url))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(res.headers().get("set-cookie").is_none());
}
