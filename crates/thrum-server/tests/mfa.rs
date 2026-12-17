//! Second factors, through the API, with a software passkey that speaks real
//! WebAuthn: what it signs is what a browser's authenticator would.

mod common;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::{TestApp, org, spawn, spawn_with};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use thrum_server::identity::mfa::totp_code;
use thrum_server::vault::SecretsKey;

const EMAIL: &str = "admin@example.com";
const PASSWORD: &str = "admin-password";
const ORIGIN: &str = "https://board.example";

fn key_of(byte: &str) -> SecretsKey {
    SecretsKey::parse(&byte.repeat(32)).unwrap()
}

async fn board(pool: PgPool) -> TestApp {
    spawn_with(pool, |c| {
        c.secrets_key = Some(key_of("ab"));
        c.public_url = Some(ORIGIN.to_owned());
    })
    .await
}

fn step_now() -> i64 {
    chrono::Utc::now().timestamp() / 30
}

/// The step before this one, for a code that leaves the current step to later sign-ins. A step
/// about to end is waited out first: should it end before the board checks, the code would be
/// two steps old and refused.
async fn the_step_before() -> i64 {
    let left = 30 - chrono::Utc::now().timestamp() % 30;
    if left <= 3 {
        tokio::time::sleep(std::time::Duration::from_secs(left as u64)).await;
    }
    step_now() - 1
}

fn seed_bytes(secret: &str) -> Vec<u8> {
    data_encoding::BASE32_NOPAD
        .decode(secret.as_bytes())
        .unwrap()
}

/// Turns TOTP on for the admin; answers the seed and the recovery codes, and leaves `token`
/// holding the session's new token.
async fn enrol_totp(app: &TestApp, token: &mut String) -> (Vec<u8>, Vec<String>) {
    let (status, begun) = app
        .post("/me/mfa/totp", token, json!({ "password": PASSWORD }))
        .await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    let seed = seed_bytes(begun["secret"].as_str().unwrap());
    let (status, done) = app
        .post(
            "/me/mfa/totp/confirm",
            token,
            json!({ "code": totp_code(&seed, the_step_before().await) }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    *token = done["token"].as_str().unwrap().to_owned();
    let codes = done["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    (seed, codes)
}

async fn password_step(app: &TestApp) -> Value {
    let (status, body) = app
        .post(
            "/auth/login",
            "",
            json!({ "email": EMAIL, "password": PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.get("token").is_none(), "{body}");
    assert_eq!(body["mfa_required"], true, "{body}");
    body
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn totp_turns_a_password_into_half_a_sign_in(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    let other = app.login(EMAIL, PASSWORD).await;
    let (seed, codes) = enrol_totp(&app, &mut token).await;
    assert_eq!(codes.len(), 10);
    // Turning it on ended the session that did not.
    assert_eq!(app.get("/me", &other).await.0, StatusCode::UNAUTHORIZED);

    let ticket = password_step(&app).await;
    assert_eq!(ticket["methods"], json!(["totp", "recovery_code"]));
    let ticket = ticket["ticket"].as_str().unwrap();
    // A ticket is not a session.
    assert_eq!(app.get("/me", ticket).await.0, StatusCode::UNAUTHORIZED);

    let (status, _) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket, "code": "000000" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let code = totp_code(&seed, step_now());
    let (status, session) = app
        .post("/auth/mfa", "", json!({ "ticket": ticket, "code": code }))
        .await;
    assert_eq!(status, StatusCode::OK, "{session}");
    let token = session["token"].as_str().unwrap();
    assert_eq!(app.get("/me", token).await.0, StatusCode::OK);

    // The ticket and the code are both spent.
    let (status, _) = app
        .post("/auth/mfa", "", json!({ "ticket": ticket, "code": code }))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let ticket = password_step(&app).await;
    let (status, body) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "code": code }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn guessing_six_digits_is_throttled_and_a_wrong_password_gets_no_ticket(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    enrol_totp(&app, &mut token).await;

    let (status, _) = app
        .post(
            "/auth/login",
            "",
            json!({ "email": EMAIL, "password": "wrong" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let ticket = password_step(&app).await;
    let guess = json!({ "ticket": ticket["ticket"], "code": "000000" });
    for _ in 0..6 {
        let (status, _) = app.post("/auth/mfa", "", guess.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, body) = app.post("/auth/mfa", "", guess).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_recovery_code_works_once_however_it_is_typed(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    let (_, codes) = enrol_totp(&app, &mut token).await;
    let typed = codes[0].to_lowercase().replace('-', " ");

    let ticket = password_step(&app).await;
    let (status, session) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "code": typed }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{session}");

    let ticket = password_step(&app).await;
    let (status, _) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "code": codes[0] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let token = session["token"].as_str().unwrap();
    let (_, status_now) = app.get("/me/mfa", token).await;
    assert_eq!(status_now["recovery_codes"], 9);
    let (_, events) = app.get("/me/auth-events", token).await;
    assert!(
        events.to_string().contains("recovery_code_used"),
        "{events}"
    );
    // Codes are kept hashed.
    let stored: Vec<String> = sqlx::query_scalar("SELECT code_hash FROM recovery_codes")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    assert_eq!(stored.len(), 10);
    assert!(!stored.iter().any(|h| codes.contains(h)));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_stolen_session_and_password_cannot_change_factors(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    let (seed, codes) = enrol_totp(&app, &mut token).await;

    // A session with no recent factor, as one found on a laptop an hour later would be.
    app.sql("UPDATE sessions SET factor_at = now() - interval '16 minutes'")
        .await;

    let remove = json!({ "password": PASSWORD });
    let (status, body) = app.post("/me/mfa/totp/remove", &token, remove).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "factor_required");
    let (status, body) = app
        .post(
            "/me/mfa/passkeys/options",
            &token,
            json!({ "password": PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "factor_required");
    let (status, body) = app
        .post(
            "/me/password",
            &token,
            json!({ "current_password": PASSWORD, "new_password": "another good passphrase" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "factor_required");
    let (status, _) = app
        .post(
            "/me/mfa/recovery-codes",
            &token,
            json!({ "password": PASSWORD, "code": "000000" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // The real owner has the code.
    let (status, renewed) = app
        .post(
            "/me/mfa/recovery-codes",
            &token,
            json!({ "password": PASSWORD, "code": totp_code(&seed, step_now()) }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{renewed}");
    assert_eq!(renewed["recovery_codes"].as_array().unwrap().len(), 10);
    assert!(renewed["token"].is_string());
    // The old codes stopped.
    let ticket = password_step(&app).await;
    let (status, _) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "code": codes[0] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn changing_a_password_ends_a_sign_in_waiting_for_its_factor(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    let (seed, _) = enrol_totp(&app, &mut token).await;
    // Whoever knew the old password got this far.
    let ticket = password_step(&app).await;
    let (status, body) = app
        .post(
            "/me/password",
            &token,
            json!({ "current_password": PASSWORD, "new_password": "a different long passphrase" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "code": totp_code(&seed, step_now()) }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_project_called_me_is_not_a_way_past_enrolment(pool: PgPool) {
    let app = spawn_with(pool, |c| c.require_staff_mfa = true).await;
    let token = app.login(EMAIL, PASSWORD).await;
    let (status, body) = app.get("/orgs/AC/projects/me/repositories", &token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "enrol_required");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_refused_password_spends_no_recovery_code_and_a_retry_needs_no_second(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    let (_, codes) = enrol_totp(&app, &mut token).await;
    app.sql("UPDATE sessions SET factor_at = now() - interval '16 minutes'")
        .await;

    let (status, _) = app
        .post(
            "/me/password",
            &token,
            json!({ "current_password": PASSWORD, "new_password": "short", "code": codes[0] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, now) = app.get("/me/mfa", &token).await;
    assert_eq!(now["recovery_codes"], 10, "the code is still good");

    let (status, body) = app
        .post(
            "/me/mfa/recovery-codes",
            &token,
            json!({ "password": PASSWORD, "code": codes[0] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // That code proved a factor, so the next change within the window asks for none.
    let (status, body) = app
        .post(
            "/me/password",
            body["token"].as_str().unwrap(),
            json!({ "current_password": PASSWORD, "new_password": "a different long passphrase" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_status_says_whether_there_is_a_password_to_confirm_with(pool: PgPool) {
    let app = board(pool).await;
    let token = app.login(EMAIL, PASSWORD).await;
    let (_, now) = app.get("/me/mfa", &token).await;
    assert_eq!(now["has_password"], true);
    app.sql("UPDATE users SET password_hash = NULL").await;
    let (_, now) = app.get("/me/mfa", &token).await;
    assert_eq!(now["has_password"], false);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn removing_the_last_factor_goes_back_to_a_password(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    enrol_totp(&app, &mut token).await;
    // The session that enrolled just proved it, so no code is asked for yet.
    let (status, body) = app
        .post(
            "/me/mfa/totp/remove",
            &token,
            json!({ "password": PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, now) = app.get("/me/mfa", &token).await;
    assert_eq!(now["totp"], false);
    assert_eq!(now["recovery_codes"], 0);
    app.login(EMAIL, PASSWORD).await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_seed_is_sealed_for_its_owner_and_never_shown_again(pool: PgPool) {
    let app = board(pool).await;
    let token = app.login(EMAIL, PASSWORD).await;
    let (_, begun) = app
        .post("/me/mfa/totp", &token, json!({ "password": PASSWORD }))
        .await;
    let secret = begun["secret"].as_str().unwrap();
    let (sealed, key_id): (Vec<u8>, String) =
        sqlx::query_as("SELECT ciphertext, key_id FROM user_totp")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(key_id, key_of("ab").id());
    assert!(!String::from_utf8_lossy(&sealed).contains(secret));
    let (_, status_now) = app.get("/me/mfa", &token).await;
    assert!(!status_now.to_string().contains(secret));
    // A seed never confirmed protects nothing yet.
    assert_eq!(status_now["totp"], false);
    app.login(EMAIL, PASSWORD).await;
    // Another code cannot confirm it.
    let (status, _) = app
        .post("/me/mfa/totp/confirm", &token, json!({ "code": "000000" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_lost_secrets_key_leaves_the_recovery_codes_working(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    let (_, codes) = enrol_totp(&app, &mut token).await;
    app.sql("UPDATE user_totp SET key_id = 'gone'").await;
    let ticket = password_step(&app).await;
    let (status, session) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "code": codes[1] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{session}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_the_secrets_key_totp_is_refused_plainly(pool: PgPool) {
    let app = spawn(pool).await;
    let token = app.login(EMAIL, PASSWORD).await;
    let (status, _) = app
        .post("/me/mfa/totp", &token, json!({ "password": PASSWORD }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (_, now) = app.get("/me/mfa", &token).await;
    assert_eq!(now["totp_available"], false);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_rotation_seals_seeds_under_the_new_key(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    let (seed, _) = enrol_totp(&app, &mut token).await;
    let mut config = (*app.state.config).clone();
    config.secrets_key = Some(key_of("cd"));
    config.secrets_key_previous = Some(key_of("ab"));
    let keys = thrum_server::vault::Keys::of(&config);
    let mut conn = app.state.db.acquire().await.unwrap();
    let done = thrum_server::identity::mfa::rekey(&mut conn, keys)
        .await
        .unwrap();
    assert_eq!(done, (1, 0));
    let mut alone = config.clone();
    alone.secrets_key_previous = None;
    assert!(
        thrum_server::identity::mfa::check_totp(
            &mut conn,
            &alone,
            uuid_of(&app).await,
            &totp_code(&seed, step_now())
        )
        .await
        .unwrap()
    );
}

async fn uuid_of(app: &TestApp) -> uuid::Uuid {
    sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(EMAIL)
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn required_mfa_holds_staff_at_enrolment(pool: PgPool) {
    let app = spawn_with(pool, |c| {
        c.secrets_key = Some(key_of("ab"));
        c.public_url = Some(ORIGIN.to_owned());
        c.require_staff_mfa = true;
    })
    .await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    let (status, me) = app.get("/me", &token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["must_enrol_mfa"], true);
    assert_eq!(app.get("/orgs", &token).await.0, StatusCode::OK);
    let (status, body) = app
        .post("/orgs", &token, json!({ "key": "AC", "name": "S" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "enrol_required");

    let (seed, _) = enrol_totp(&app, &mut token).await;
    let (_, me) = app.get("/me", &token).await;
    assert_eq!(me["must_enrol_mfa"], false);
    let (status, body) = app
        .post("/orgs", &token, json!({ "key": "AC", "name": "S" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!seed.is_empty());
}

/// A passkey in software: the one authenticator a test can hold.
struct SoftPasskey {
    key: EcdsaKeyPair,
    id: Vec<u8>,
    counter: u32,
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn rp_hash() -> Vec<u8> {
    Sha256::digest(b"board.example").to_vec()
}

impl SoftPasskey {
    fn new() -> SoftPasskey {
        let doc = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).unwrap();
        SoftPasskey {
            key: doc,
            id: b"a software passkey credential".to_vec(),
            counter: 0,
        }
    }

    fn cose_key(&self) -> Vec<u8> {
        let point = self.key.public_key().as_ref();
        let mut out = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        out.extend_from_slice(&point[1..33]);
        out.extend_from_slice(&[0x22, 0x58, 0x20]);
        out.extend_from_slice(&point[33..65]);
        out
    }

    fn client_data(&self, kind: &str, options: &Value, origin: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "type": kind,
            "challenge": options["publicKey"]["challenge"],
            "origin": origin,
            "crossOrigin": false,
        }))
        .unwrap()
    }

    fn register(&self, options: &Value, origin: &str) -> Value {
        let mut auth = rp_hash();
        auth.push(0x45); // user present, user verified, credential included
        auth.extend_from_slice(&0u32.to_be_bytes());
        auth.extend_from_slice(&[0u8; 16]);
        auth.extend_from_slice(&(self.id.len() as u16).to_be_bytes());
        auth.extend_from_slice(&self.id);
        auth.extend_from_slice(&self.cose_key());

        let mut object = vec![0xa3];
        object.extend_from_slice(b"\x63fmt\x64none");
        object.extend_from_slice(b"\x67attStmt\xa0");
        object.extend_from_slice(b"\x68authData\x59");
        object.extend_from_slice(&(auth.len() as u16).to_be_bytes());
        object.extend_from_slice(&auth);

        json!({
            "id": b64(&self.id),
            "rawId": b64(&self.id),
            "type": "public-key",
            "extensions": {},
            "response": {
                "attestationObject": b64(&object),
                "clientDataJSON": b64(&self.client_data("webauthn.create", options, origin)),
            },
        })
    }

    fn assert(&mut self, options: &Value, origin: &str) -> Value {
        self.counter += 1;
        let mut auth = rp_hash();
        auth.push(0x05); // user present, user verified
        auth.extend_from_slice(&self.counter.to_be_bytes());
        let client = self.client_data("webauthn.get", options, origin);
        let mut signed = auth.clone();
        signed.extend_from_slice(&Sha256::digest(&client));
        let signature = self.key.sign(&SystemRandom::new(), &signed).unwrap();
        json!({
            "id": b64(&self.id),
            "rawId": b64(&self.id),
            "type": "public-key",
            "extensions": {},
            "response": {
                "authenticatorData": b64(&auth),
                "clientDataJSON": b64(&client),
                "signature": b64(signature.as_ref()),
                "userHandle": null,
            },
        })
    }
}

/// Adds a passkey; answers what the board said, and leaves `token` holding the new token.
async fn enrol_passkey(app: &TestApp, token: &mut String, passkey: &SoftPasskey) -> Value {
    let (status, begun) = app
        .post(
            "/me/mfa/passkeys/options",
            token,
            json!({ "password": PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    assert_eq!(
        begun["options"]["publicKey"]["authenticatorSelection"]["userVerification"],
        "required"
    );
    let credential = passkey.register(&begun["options"], ORIGIN);
    let (status, added) = app
        .post(
            "/me/mfa/passkeys",
            token,
            json!({ "name": "Laptop", "credential": credential }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{added}");
    *token = added["token"].as_str().unwrap().to_owned();
    added
}

async fn challenge(app: &TestApp) -> (Value, Value) {
    let ticket = password_step(app).await;
    let (status, begun) = app
        .post(
            "/auth/mfa/passkey",
            "",
            json!({ "ticket": ticket["ticket"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    (ticket, begun["options"].clone())
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_passkey_signs_in_and_a_phishing_site_cannot_use_it(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    let mut passkey = SoftPasskey::new();
    let added = enrol_passkey(&app, &mut token, &passkey).await;
    assert_eq!(added["recovery_codes"].as_array().unwrap().len(), 10);

    let (ticket, options) = challenge(&app).await;
    assert_eq!(ticket["methods"], json!(["passkey", "recovery_code"]));

    // The same person on a look-alike site: the browser reports the true origin, and it fails.
    let phished = passkey.assert(&options, "https://board.example.evil.test");
    let (status, _) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "passkey": phished }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let answer = passkey.assert(&options, ORIGIN);
    let (status, session) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "passkey": answer.clone() }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{session}");
    let session = session["token"].as_str().unwrap().to_owned();
    assert_eq!(app.get("/me", &session).await.0, StatusCode::OK);

    // A recorded answer does not sign in again: the next sign-in has its own challenge.
    let (ticket, _) = challenge(&app).await;
    let (status, _) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "passkey": answer }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (_, now) = app.get("/me/mfa", &session).await;
    assert_eq!(now["passkeys"][0]["name"], "Laptop");
    assert!(now["passkeys"][0]["last_used_at"].is_string(), "{now}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_passkey_for_another_address_is_not_registered(pool: PgPool) {
    let app = board(pool).await;
    let token = app.login(EMAIL, PASSWORD).await;
    let passkey = SoftPasskey::new();
    let (_, begun) = app
        .post(
            "/me/mfa/passkeys/options",
            &token,
            json!({ "password": PASSWORD }),
        )
        .await;
    let credential = passkey.register(&begun["options"], "https://evil.example");
    let (status, _) = app
        .post(
            "/me/mfa/passkeys",
            &token,
            json!({ "name": "Stolen", "credential": credential }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, now) = app.get("/me/mfa", &token).await;
    assert_eq!(now["passkeys"], json!([]));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_passkey_belongs_to_one_person(pool: PgPool) {
    let app = board(pool).await;
    let p = org(&app).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    let passkey = SoftPasskey::new();
    let added = enrol_passkey(&app, &mut token, &passkey).await;
    let id = added["id"].as_str().unwrap();
    let (status, _) = app
        .post(
            &format!("/me/mfa/passkeys/{id}/remove"),
            &p.staff,
            json!({ "password": "long-enough-password-123" }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = app
        .post(
            &format!("/me/mfa/passkeys/{id}/remove"),
            &token,
            json!({ "password": PASSWORD }),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_handoff_stops_signing_in_someone_with_a_factor(pool: PgPool) {
    let app = board(pool).await;
    org(&app).await;
    let user = uuid_of(&app).await;
    app.sql(&format!(
        "UPDATE users SET password_hash = NULL, is_admin = false WHERE id = '{user}'"
    ))
    .await;
    let org_id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM orgs WHERE key = 'AC'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let mut conn = app.state.db.acquire().await.unwrap();
    assert!(
        thrum_server::identity::auth::may_sign_in_by_code(&mut conn, user, org_id)
            .await
            .unwrap()
    );
    app.sql(&format!(
        "INSERT INTO passkeys (id, user_id, name, credential_id, passkey) \
         VALUES (gen_random_uuid(), '{user}', 'k', 'c', '{{}}')"
    ))
    .await;
    assert!(
        !thrum_server::identity::auth::may_sign_in_by_code(&mut conn, user, org_id)
            .await
            .unwrap()
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn many_guesses_at_once_do_not_stop_the_board(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    enrol_totp(&app, &mut token).await;
    let ticket = password_step(&app).await;
    let guess = json!({ "ticket": ticket["ticket"], "code": "000000" });
    let mut guesses = Vec::new();
    for _ in 0..30 {
        let (http, url, guess) = (app.http.clone(), app.url.clone(), guess.clone());
        guesses.push(tokio::spawn(async move {
            http.post(format!("{url}/api/v1/auth/mfa"))
                .json(&guess)
                .send()
                .await
                .unwrap()
                .status()
        }));
    }
    let done = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        for guess in guesses {
            let status = guess.await.unwrap();
            assert!(
                [StatusCode::UNAUTHORIZED, StatusCode::TOO_MANY_REQUESTS].contains(&status),
                "{status}"
            );
        }
    })
    .await;
    assert!(done.is_ok(), "the board stalled");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_alone_cannot_run_a_factor_into_its_limit(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    enrol_totp(&app, &mut token).await;
    for _ in 0..8 {
        let (status, _) = app
            .post("/me/mfa/totp/confirm", &token, json!({ "code": "000000" }))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let ticket = password_step(&app).await;
    let (status, _) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "code": "000000" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "not 429");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_seed_in_use_is_never_replaced(pool: PgPool) {
    let app = board(pool).await;
    let mut token = app.login(EMAIL, PASSWORD).await;
    let (seed, _) = enrol_totp(&app, &mut token).await;
    let key = key_of("ab");
    let mut conn = app.state.db.acquire().await.unwrap();
    let again = thrum_server::identity::mfa::begin_totp(&mut conn, &key, uuid_of(&app).await)
        .await
        .unwrap();
    assert_eq!(again, None);
    drop(conn);
    let ticket = password_step(&app).await;
    assert_eq!(ticket["methods"], json!(["totp", "recovery_code"]));
    let (status, body) = app
        .post(
            "/auth/mfa",
            "",
            json!({ "ticket": ticket["ticket"], "code": totp_code(&seed, step_now()) }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
