//! A phone signs in by scanning a pairing its person's browser shows, and stays signed in with
//! a refresh token that turns over on every use.

mod common;

use common::{TestApp, spawn, spawn_with};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_server::identity::mfa::totp_code;
use thrum_server::vault::SecretsKey;

const KIM: &str = "kim@example.com";
const LEE: &str = "lee@example.com";
const PASSWORD: &str = "long-enough-password-123";

/// Org AC with Kim and Lee on its staff; answers Kim's browser session.
async fn kim(app: &TestApp) -> String {
    let (status, body) = app
        .post("/orgs", &app.admin, json!({ "key": "AC", "name": "Acme" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for (email, name) in [(KIM, "Kim"), (LEE, "Lee")] {
        let (status, body) = app
            .post(
                "/orgs/AC/members",
                &app.admin,
                json!({ "email": email, "name": name, "password": PASSWORD, "role": "staff" }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    app.login(KIM, PASSWORD).await
}

struct Pairing {
    id: String,
    secret: String,
}

async fn pair(app: &TestApp, browser: &str) -> Pairing {
    let (status, body) = app.post("/me/pairings", browser, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["expires_in"], 600);
    let payload: Value = serde_json::from_str(body["payload"].as_str().unwrap()).unwrap();
    assert_eq!(payload["thrum"], "pair", "{payload}");
    assert!(
        payload["board"]
            .as_str()
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    let rows = body["qr"].as_array().unwrap();
    assert!(rows.len() >= 21, "{} rows", rows.len());
    Pairing {
        id: body["id"].as_str().unwrap().to_owned(),
        secret: payload["pairing"].as_str().unwrap().to_owned(),
    }
}

struct Asked {
    device_code: String,
    user_code: String,
}

async fn ask(app: &TestApp, pairing: &Pairing, name: &str) -> (StatusCode, Value) {
    app.post(
        "/auth/device",
        "",
        json!({ "name": name, "pairing": pairing.secret }),
    )
    .await
}

async fn asked(app: &TestApp, pairing: &Pairing) -> Asked {
    let (status, body) = ask(app, pairing, "Pixel 9").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    Asked {
        device_code: body["device_code"].as_str().unwrap().to_owned(),
        user_code: body["user_code"].as_str().unwrap().to_owned(),
    }
}

async fn poll(app: &TestApp, asked: &Asked) -> (StatusCode, Value) {
    app.sql("UPDATE device_grants SET polled_at = NULL").await;
    app.post(
        "/auth/device/token",
        "",
        json!({ "device_code": asked.device_code }),
    )
    .await
}

async fn status_of(app: &TestApp, browser: &str, pairing: &Pairing) -> (StatusCode, Value) {
    app.get(&format!("/me/pairings/{}", pairing.id), browser)
        .await
}

struct Phone {
    token: String,
    refresh: String,
}

impl Phone {
    fn of(body: &Value) -> Phone {
        assert_eq!(body["expires_in"], 900, "{body}");
        Phone {
            token: body["token"].as_str().unwrap().to_owned(),
            refresh: body["refresh_token"].as_str().unwrap().to_owned(),
        }
    }
}

/// A phone Kim paired and approved.
async fn phone(app: &TestApp, browser: &str) -> Phone {
    let pairing = pair(app, browser).await;
    let asked = asked(app, &pairing).await;
    let (status, body) = app
        .post(
            &format!("/auth/device/{}/approve", asked.user_code),
            browser,
            json!({ "password": PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = poll(app, &asked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    Phone::of(&body)
}

async fn refresh(app: &TestApp, refresh: &str) -> (StatusCode, Value) {
    app.post("/auth/refresh", "", json!({ "refresh_token": refresh }))
        .await
}

async fn refreshed(app: &TestApp, phone: &Phone) -> Phone {
    let (status, body) = refresh(app, &phone.refresh).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    Phone::of(&body)
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_phone_signs_in_with_the_pairing_its_person_shows_and_approves(pool: PgPool) {
    let app = spawn(pool).await;
    let browser = kim(&app).await;
    let pairing = pair(&app, &browser).await;

    let (status, body) = status_of(&app, &browser, &pairing).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "waiting");
    assert_eq!(body["request"], Value::Null);

    let asked = asked(&app, &pairing).await;
    let (_, body) = status_of(&app, &browser, &pairing).await;
    assert_eq!(body["status"], "asked", "{body}");
    assert_eq!(body["request"]["name"], "Pixel 9");
    assert_eq!(body["request"]["user_code"], asked.user_code.as_str());

    let (status, body) = poll(&app, &asked).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "authorization_pending");

    // The approval is a terminal's: the password, the same as any change to the account.
    let (status, _) = app
        .post(
            &format!("/auth/device/{}/approve", asked.user_code),
            &browser,
            json!({ "password": "not the password at all" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = app
        .post(
            &format!("/auth/device/{}/approve", asked.user_code),
            &browser,
            json!({ "password": PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, body) = status_of(&app, &browser, &pairing).await;
    assert_eq!(body["status"], "approved", "{body}");

    let (status, body) = poll(&app, &asked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user"]["email"], KIM);
    let phone = Phone::of(&body);

    // A phone session is the person's own app: it reaches what a terminal's cannot.
    let (status, sessions) = app.get("/me/sessions", &phone.token).await;
    assert_eq!(status, StatusCode::OK, "{sessions}");
    let kinds: Vec<(&str, Option<&str>)> = sessions
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["kind"].as_str().unwrap(), s["name"].as_str()))
        .collect();
    assert_eq!(kinds, [("phone", Some("Pixel 9")), ("sign_in", None)]);

    // Neither the pairing's secret nor a token is kept in the clear.
    let (clear,): (i64,) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM device_pairings WHERE secret_hash = $1) \
              + (SELECT count(*) FROM sessions WHERE token_hash = $2 OR refresh_hash = $3)",
    )
    .bind(&pairing.secret)
    .bind(&phone.token)
    .bind(&phone.refresh)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(clear, 0);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_pairing_is_used_once_and_expires(pool: PgPool) {
    let app = spawn(pool).await;
    let browser = kim(&app).await;
    let pairing = pair(&app, &browser).await;
    asked(&app, &pairing).await;
    let (status, body) = ask(&app, &pairing, "someone else's phone").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let late = pair(&app, &browser).await;
    app.sql("UPDATE device_pairings SET expires_at = now() - interval '1 second' WHERE asked_at IS NULL")
        .await;
    let (status, body) = ask(&app, &late, "Pixel 9").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _) = status_of(&app, &browser, &late).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Holding a pairing is no credential: without its person's approval nothing signs in.
    let (status, body) = ask(
        &app,
        &Pairing {
            id: late.id,
            secret: "0".repeat(64),
        },
        "x",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_denied_phone_is_told_so(pool: PgPool) {
    let app = spawn(pool).await;
    let browser = kim(&app).await;
    let pairing = pair(&app, &browser).await;
    let asked = asked(&app, &pairing).await;
    let (status, _) = app
        .post(
            &format!("/auth/device/{}/deny", asked.user_code),
            &browser,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = status_of(&app, &browser, &pairing).await;
    assert_eq!(body["status"], "denied", "{body}");
    let (status, body) = poll(&app, &asked).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "access_denied");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn only_the_pairings_person_sees_or_decides_what_asks_with_it(pool: PgPool) {
    let app = spawn(pool).await;
    let browser = kim(&app).await;
    let lee = app.login(LEE, PASSWORD).await;
    let pairing = pair(&app, &browser).await;
    let asked = asked(&app, &pairing).await;

    let (status, _) = status_of(&app, &lee, &pairing).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = app
        .get(&format!("/auth/device/{}", asked.user_code), &lee)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for decision in ["approve", "deny"] {
        let (status, _) = app
            .post(
                &format!("/auth/device/{}/{decision}", asked.user_code),
                &lee,
                json!({ "password": PASSWORD }),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{decision}");
    }
    let (_, body) = status_of(&app, &browser, &pairing).await;
    assert_eq!(body["status"], "asked", "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn wrong_pairings_from_one_address_wait_and_a_person_holds_a_few(pool: PgPool) {
    let app = spawn_with(pool, |c| {
        c.client_ip_header = Some("x-client-ip".to_owned())
    })
    .await;
    let browser = kim(&app).await;
    let from = |ip: &'static str, secret: String| {
        let app = &app;
        async move {
            app.post_raw(
                "/auth/device",
                &[
                    ("x-client-ip", ip.to_owned()),
                    ("content-type", "application/json".to_owned()),
                ],
                json!({ "name": "scanner", "pairing": secret })
                    .to_string()
                    .into_bytes(),
            )
            .await
            .0
        }
    };
    // Ten free, an eleventh counted, then the address waits.
    for _ in 0..11 {
        assert_eq!(
            from("203.0.113.9", "f".repeat(64)).await,
            StatusCode::NOT_FOUND
        );
    }
    let good = pair(&app, &browser).await;
    assert_eq!(
        from("203.0.113.9", good.secret.clone()).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(from("198.51.100.7", good.secret).await, StatusCode::OK);

    // Five open pairings at a time; a sixth waits for one to end.
    for _ in 0..4 {
        pair(&app, &browser).await;
    }
    let (status, body) = app.post("/me/pairings", &browser, json!({})).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_refresh_turns_the_pair_over_and_a_spent_one_ends_the_session(pool: PgPool) {
    let app = spawn(pool).await;
    let browser = kim(&app).await;
    let first = phone(&app, &browser).await;
    let second = refreshed(&app, &first).await;
    assert_ne!(second.token, first.token);
    assert_ne!(second.refresh, first.refresh);

    // The old access token stopped with the turn; the new one works.
    let (status, _) = app.get("/me", &first.token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = app.get("/me", &second.token).await;
    assert_eq!(status, StatusCode::OK);

    // The first refresh token comes back after the second pair was used: a copy. The whole
    // session ends, the phone's own pair with it.
    let (status, body) = refresh(&app, &first.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let (status, _) = app.get("/me", &second.token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = refresh(&app, &second.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (_, sessions) = app.get("/me/sessions", &browser).await;
    assert_eq!(sessions.as_array().unwrap().len(), 1, "{sessions}");
    let (_, events) = app.get("/me/auth-events", &browser).await;
    assert_eq!(events[0]["kind"], "refresh_reused", "{events}");
    let (status, _) = refresh(&app, "not a token").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_refresh_whose_answer_was_lost_may_be_asked_again_but_only_until_the_pair_is_used(
    pool: PgPool,
) {
    let app = spawn(pool).await;
    let browser = kim(&app).await;
    let first = phone(&app, &browser).await;
    // The answer to this one never reaches the phone, which asks again with what it holds.
    let lost = refreshed(&app, &first).await;
    let again = refreshed(&app, &first).await;
    let (status, _) = app.get("/me", &lost.token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = app.get("/me", &again.token).await;
    assert_eq!(status, StatusCode::OK);
    // Now the pair is used: the lost one coming back is a copy.
    let (status, _) = refresh(&app, &lost.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = app.get("/me", &again.token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // And the retry has a time limit, used or not.
    let first = phone(&app, &browser).await;
    let _lost = refreshed(&app, &first).await;
    app.sql(
        "UPDATE sessions SET refreshed_at = refreshed_at - interval '1 minute' WHERE kind = 'phone'",
    )
    .await;
    app.sql("UPDATE spent_refresh_tokens SET spent_at = spent_at - interval '1 minute'")
        .await;
    let (status, _) = refresh(&app, &first.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM sessions WHERE kind = 'phone'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_access_token_lasts_a_quarter_hour_and_the_session_slides_ninety_days(pool: PgPool) {
    let app = spawn(pool).await;
    let browser = kim(&app).await;
    let phone = phone(&app, &browser).await;

    app.sql(
        "UPDATE sessions SET access_expires_at = now() - interval '1 second' WHERE kind = 'phone'",
    )
    .await;
    let (status, _) = app.get("/me", &phone.token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let phone = refreshed(&app, &phone).await;
    let (status, _) = app.get("/me", &phone.token).await;
    assert_eq!(status, StatusCode::OK);

    // Two idle hours end a browser's session, not a phone's; 89 idle days neither, and a
    // refresh starts the 90 again.
    app.sql("UPDATE sessions SET last_seen_at = now() - interval '2 hours'")
        .await;
    let (status, _) = app.get("/me", &browser).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    app.sql("UPDATE sessions SET last_seen_at = now() - interval '89 days' WHERE kind = 'phone'")
        .await;
    let phone = refreshed(&app, &phone).await;
    let (fresh,): (bool,) = sqlx::query_as(
        "SELECT last_seen_at > now() - interval '1 minute' FROM sessions WHERE kind = 'phone'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert!(fresh);
    app.sql("UPDATE sessions SET last_seen_at = now() - interval '91 days' WHERE kind = 'phone'")
        .await;
    let (status, _) = refresh(&app, &phone.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // However busy, a phone session ends a year after it began.
    let browser = app.login(KIM, PASSWORD).await;
    let phone = self::phone(&app, &browser).await;
    let (year,): (bool,) = sqlx::query_as(
        "SELECT expires_at BETWEEN now() + interval '364 days' AND now() + interval '366 days' \
         FROM sessions WHERE kind = 'phone'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert!(year);
    app.sql("UPDATE sessions SET expires_at = now() - interval '1 second' WHERE kind = 'phone'")
        .await;
    let (status, _) = refresh(&app, &phone.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_phone_ends_by_revoking_signing_out_or_a_new_password(pool: PgPool) {
    let app = spawn(pool).await;
    let browser = kim(&app).await;

    let revoked = phone(&app, &browser).await;
    let (_, sessions) = app.get("/me/sessions", &browser).await;
    let id = sessions
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "phone")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, _) = app
        .call(
            reqwest::Method::DELETE,
            &format!("/me/sessions/{id}"),
            &browser,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = refresh(&app, &revoked.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Signing out works with an access token that ran out: it still names the session.
    let out = phone(&app, &browser).await;
    app.sql(
        "UPDATE sessions SET access_expires_at = now() - interval '1 second' WHERE kind = 'phone'",
    )
    .await;
    let (status, _) = app.post("/auth/logout", &out.token, json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = refresh(&app, &out.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let reset = phone(&app, &browser).await;
    let waiting = pair(&app, &browser).await;
    let (status, body) = app
        .post(
            "/me/password",
            &browser,
            json!({ "current_password": PASSWORD,
                    "new_password": "a different long passphrase" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = refresh(&app, &reset.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // A pairing shown before the change is gone with the sessions.
    let (status, _) = ask(&app, &waiting, "Pixel 9").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_new_password_on_the_phone_turns_its_refresh_token_too(pool: PgPool) {
    let app = spawn(pool).await;
    let browser = kim(&app).await;
    let phone = phone(&app, &browser).await;
    let (status, body) = app
        .post(
            "/me/password",
            &phone.token,
            json!({ "current_password": PASSWORD,
                    "new_password": "a different long passphrase" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let turned = Phone::of(&body);
    // The old refresh token is simply dead: not a copy that ends the session.
    let (status, _) = refresh(&app, &phone.refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = app.get("/me", &turned.token).await;
    assert_eq!(status, StatusCode::OK);
    refreshed(&app, &turned).await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_app_may_sign_in_by_hand_for_a_phone_session(pool: PgPool) {
    let app = spawn_with(pool, |c| {
        c.secrets_key = Some(SecretsKey::parse(&"ab".repeat(32)).unwrap());
    })
    .await;
    let mut browser = kim(&app).await;
    let (status, body) = app
        .post(
            "/auth/login",
            "",
            json!({ "email": KIM, "password": PASSWORD, "phone": "Kim's tablet" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let phone = Phone::of(&body);
    refreshed(&app, &phone).await;

    let (status, body) = app
        .post(
            "/auth/login",
            "",
            json!({ "email": KIM, "password": PASSWORD, "phone": "x", "cookie": true }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // With a second factor, the phone session comes after it, and counts it as proved.
    let (status, begun) = app
        .post("/me/mfa/totp", &browser, json!({ "password": PASSWORD }))
        .await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    let seed = data_encoding::BASE32_NOPAD
        .decode(begun["secret"].as_str().unwrap().as_bytes())
        .unwrap();
    let step = chrono::Utc::now().timestamp() / 30;
    let (status, done) = app
        .post(
            "/me/mfa/totp/confirm",
            &browser,
            json!({ "code": totp_code(&seed, step - 1) }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    browser = done["token"].as_str().unwrap().to_owned();
    let (status, ticket) = app
        .post(
            "/auth/login",
            "",
            json!({ "email": KIM, "password": PASSWORD, "phone": "Kim's tablet" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{ticket}");
    assert_eq!(ticket["mfa_required"], true, "{ticket}");
    let (status, body) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "code": totp_code(&seed, step) }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    Phone::of(&body);
    let (_, sessions) = app.get("/me/sessions", &browser).await;
    let phones = sessions
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["kind"] == "phone" && s["name"] == "Kim's tablet")
        .count();
    assert_eq!(phones, 1, "{sessions}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_terminal_cannot_make_pairings(pool: PgPool) {
    let app = spawn(pool).await;
    let browser = kim(&app).await;
    let (_, body) = app
        .post("/auth/device", "", json!({ "name": "thrumctl" }))
        .await;
    let terminal = Asked {
        device_code: body["device_code"].as_str().unwrap().to_owned(),
        user_code: body["user_code"].as_str().unwrap().to_owned(),
    };
    let (status, _) = app
        .post(
            &format!("/auth/device/{}/approve", terminal.user_code),
            &browser,
            json!({ "password": PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = poll(&app, &terminal).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.get("refresh_token").is_none(), "{body}");
    let device = body["token"].as_str().unwrap();
    let (status, body) = app.post("/me/pairings", device, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "device_cannot");
}
