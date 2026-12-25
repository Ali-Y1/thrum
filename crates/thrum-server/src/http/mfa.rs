//! The second-factor half of signing in, and a person's own factors.

use crate::store::{self, mfa::PasskeyView};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;
use webauthn_rs::prelude::{
    PasskeyAuthentication, PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential,
};

use super::auth::{confirm_identity, open_session, refuse_chat, rotated_answer};
use crate::AppState;
use crate::db::UserRow;
use crate::error::{AppError, AppResult};
use crate::http::extract::same_site_browser;
use crate::identity::auth::{self, Client, Session, rotate_session};
use crate::identity::mfa::{self, Factors};
use crate::identity::throttle;
use crate::vault;

const WRONG_CODE: &str = "that code is not right";
const NAME_CHARS: usize = 60;

fn wrong_code() -> AppError {
    AppError {
        message: WRONG_CODE.to_owned(),
        ..AppError::unauthenticated()
    }
}

/// A second factor's code: TOTP, else a recovery code, which it spends. Counted on the person's
/// own throttle, since six digits can be guessed. It takes its connection only after counting:
/// the throttle needs one too, and many guesses each holding one while waiting for a second
/// would stop the whole board.
pub(super) async fn prove(
    state: &AppState,
    user_id: Uuid,
    client: &Client,
    code: &str,
) -> AppResult<bool> {
    let key = throttle::second_factor_key(user_id);
    throttle::reserve(&state.db, &key, &throttle::ACCOUNT).await?;
    let mut conn = state.db.acquire().await?;
    let proved = if mfa::check_totp(&mut conn, &state.config, user_id, code).await? {
        true
    } else if mfa::use_recovery_code(&mut conn, user_id, code).await? {
        auth::record(&mut conn, user_id, "recovery_code_used", client).await?;
        true
    } else {
        auth::record(&mut conn, user_id, "factor_failed", client).await?;
        false
    };
    drop(conn);
    if proved {
        throttle::clear(&state.db, &key).await?;
    }
    Ok(proved)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TicketOnly {
    ticket: String,
}

/// `POST /auth/mfa/passkey`: the challenge a passkey signs to finish this sign-in.
pub async fn passkey_challenge(
    State(state): State<AppState>,
    Json(body): Json<TicketOnly>,
) -> AppResult<Json<Value>> {
    let webauthn = mfa::webauthn(&state.config)?;
    let mut tx = state.db.begin().await?;
    let ticket = mfa::ticket(&mut tx, &body.ticket).await?;
    let keys: Vec<_> = mfa::passkeys_of(&mut tx, ticket.user_id)
        .await?
        .into_iter()
        .map(|row| row.passkey.0)
        .collect();
    if keys.is_empty() {
        return Err(AppError::conflict("this account has no passkey"));
    }
    let (options, challenge) = webauthn
        .start_passkey_authentication(&keys)
        .map_err(AppError::internal)?;
    mfa::hold_challenge(&mut tx, &body.ticket, &challenge).await?;
    tx.commit().await?;
    Ok(Json(json!({ "options": options })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    ticket: String,
    /// A TOTP or recovery code.
    code: Option<String>,
    /// What the browser's passkey answered to `/auth/mfa/passkey`.
    passkey: Option<Box<PublicKeyCredential>>,
}

/// `POST /auth/mfa`: finishes a sign-in `/auth/login` answered with a ticket.
pub async fn answer(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
    Json(body): Json<Answer>,
) -> AppResult<Response> {
    let ticket = {
        let mut conn = state.db.acquire().await?;
        mfa::ticket(&mut conn, &body.ticket).await?
    };
    if ticket.cookie {
        same_site_browser(&headers, &state.config)?;
    }
    let proved = match (&body.passkey, &body.code) {
        (Some(credential), None) => {
            let key = throttle::second_factor_key(ticket.user_id);
            throttle::reserve(&state.db, &key, &throttle::ACCOUNT).await?;
            let mut conn = state.db.acquire().await?;
            let proved = check_passkey(&state, &mut conn, &ticket, credential).await?;
            if !proved {
                auth::record(&mut conn, ticket.user_id, "factor_failed", &client).await?;
            }
            drop(conn);
            if proved {
                throttle::clear(&state.db, &key).await?;
            }
            proved
        }
        (None, Some(code)) => prove(&state, ticket.user_id, &client, code).await?,
        _ => return Err(AppError::bad_request("send one of `code` and `passkey`")),
    };
    if !proved {
        return Err(wrong_code());
    }
    let mut tx = state.db.begin().await?;
    let user: UserRow = store::mfa::user_row(&mut *tx, ticket.user_id).await?;
    auth::hold_account(&mut tx, &user).await?;
    // A ticket buys one session, however many requests raced with the same right answer; and a
    // password changed meanwhile took the ticket with it.
    if !mfa::spend_ticket(&mut tx, &body.ticket).await? {
        return Err(wrong_code());
    }
    let handover = super::auth::Handover::from_ticket(&ticket);
    open_session(tx, &state, &user, &client, &handover, true).await
}

/// Checks a passkey's answer against the challenge held on its ticket, and keeps the counter
/// it reports, which is how a cloned key shows.
async fn check_passkey(
    state: &AppState,
    conn: &mut PgConnection,
    ticket: &mfa::Ticket,
    credential: &PublicKeyCredential,
) -> AppResult<bool> {
    let webauthn = mfa::webauthn(&state.config)?;
    let Some(held) = &ticket.passkey_state else {
        return Err(AppError::conflict("ask for a passkey challenge first"));
    };
    let challenge: PasskeyAuthentication =
        serde_json::from_value(held.clone()).map_err(AppError::internal)?;
    let Ok(result) = webauthn.finish_passkey_authentication(credential, &challenge) else {
        return Ok(false);
    };
    let rows = mfa::passkeys_of(conn, ticket.user_id).await?;
    let used = rows
        .into_iter()
        .find(|row| row.passkey.0.cred_id() == result.cred_id());
    let Some(mut row) = used else {
        return Ok(false);
    };
    row.passkey.0.update_credential(&result);
    store::mfa::save_passkey_use(conn, row.id, sqlx::types::Json(&row.passkey.0)).await?;
    Ok(true)
}

/// `GET /me/mfa`: what protects the caller's account, and what this board can offer.
pub async fn status(
    State(state): State<AppState>,
    Session(user): Session,
) -> AppResult<Json<Value>> {
    refuse_chat(&user)?;
    let mut conn = state.db.acquire().await?;
    let Factors {
        totp,
        recovery_codes,
        ..
    } = mfa::factors(&mut conn, user.id).await?;
    let passkeys: Vec<PasskeyView> = store::mfa::passkeys_of(&mut *conn, user.id).await?;
    Ok(Json(json!({
        "has_password": user.password_hash.is_some(),
        "totp": totp,
        "passkeys": passkeys,
        "recovery_codes": recovery_codes,
        "totp_available": state.config.secrets_key.is_some(),
        "passkeys_available": state.config.public_url.is_some(),
    })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Confirm {
    password: String,
    #[serde(default)]
    code: Option<String>,
}

/// `POST /me/mfa/totp`: a new seed to scan; `/me/mfa/totp/confirm` turns it on.
pub async fn begin_totp(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Json(body): Json<Confirm>,
) -> AppResult<Json<Value>> {
    refuse_chat(&user)?;
    let key = vault::require_key(&state)?;
    confirm_identity(&state, &user, &client, &body.password, body.code.as_deref()).await?;
    let mut tx = state.db.begin().await?;
    if mfa::factors(&mut tx, user.id).await?.totp {
        return Err(AppError::conflict("this account already has TOTP"));
    }
    let Some(seed) = mfa::begin_totp(&mut tx, key, user.id).await? else {
        return Err(AppError::conflict("this account already has TOTP"));
    };
    tx.commit().await?;
    let uri = mfa::otpauth_uri(&user.email, &seed);
    let qr = mfa::qr_rows(&uri)?;
    Ok(Json(json!({ "secret": seed, "uri": uri, "qr": qr })))
}

/// The session that just added a factor has proved it; every other one ends. Holds the account,
/// so no sign-in with the password alone slips in behind.
async fn factor_added(
    conn: &mut PgConnection,
    user: &UserRow,
    client: &Client,
    kind: &str,
) -> AppResult<Option<Vec<String>>> {
    store::mfa::lock_user(&mut *conn, user.id).await?;
    store::mfa::mark_factor(&mut *conn, user.session_id).await?;
    auth::end_sessions(conn, user.id, user.session_id).await?;
    auth::record(conn, user.id, kind, client).await?;
    // The first factor brings recovery codes; later ones keep those.
    if mfa::factors(conn, user.id).await?.recovery_codes > 0 {
        return Ok(None);
    }
    Ok(Some(mfa::new_recovery_codes(conn, user.id).await?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    code: String,
}

/// `POST /me/mfa/totp/confirm`: the first code proves the app has the seed, and turns it on.
pub async fn confirm_totp(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Json(body): Json<Code>,
) -> AppResult<Response> {
    refuse_chat(&user)?;
    // Counted only with an enrolment under way: a session alone, without the password, must not
    // be able to run the owner's second factor into the limit.
    {
        let mut conn = state.db.acquire().await?;
        if !mfa::totp_pending(&mut conn, user.id).await? {
            return Err(AppError::invalid(WRONG_CODE, Vec::new()));
        }
    }
    let key = throttle::second_factor_key(user.id);
    throttle::reserve(&state.db, &key, &throttle::ACCOUNT).await?;
    let mut tx = state.db.begin().await?;
    if !mfa::confirm_totp(&mut tx, &state.config, user.id, &body.code).await? {
        tx.commit().await?;
        return Err(AppError::invalid(WRONG_CODE, Vec::new()));
    }
    let codes = factor_added(&mut tx, &user, &client, "totp_enabled").await?;
    let rotated = rotate_session(&mut tx, &state.config, &user).await?;
    tx.commit().await?;
    throttle::clear(&state.db, &key).await?;
    Ok(rotated_answer(rotated, json!({ "recovery_codes": codes })))
}

/// Recovery codes guard nothing once the last factor is gone.
async fn factor_removed(
    conn: &mut PgConnection,
    user: &UserRow,
    client: &Client,
    kind: &str,
) -> AppResult<()> {
    if !mfa::factors(conn, user.id).await?.any() {
        store::mfa::delete_recovery_codes(&mut *conn, user.id).await?;
    }
    auth::end_sessions(conn, user.id, user.session_id).await?;
    auth::record(conn, user.id, kind, client).await
}

/// `POST /me/mfa/totp/remove`
pub async fn remove_totp(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Json(body): Json<Confirm>,
) -> AppResult<StatusCode> {
    refuse_chat(&user)?;
    confirm_identity(&state, &user, &client, &body.password, body.code.as_deref()).await?;
    let mut tx = state.db.begin().await?;
    store::mfa::delete_totp(&mut *tx, user.id).await?;
    factor_removed(&mut tx, &user, &client, "totp_removed").await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /me/mfa/recovery-codes`: ten new ones; the old ones stop working.
pub async fn renew_recovery_codes(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Json(body): Json<Confirm>,
) -> AppResult<Response> {
    refuse_chat(&user)?;
    confirm_identity(&state, &user, &client, &body.password, body.code.as_deref()).await?;
    let mut tx = state.db.begin().await?;
    if !mfa::factors(&mut tx, user.id).await?.any() {
        return Err(AppError::conflict("set up a second factor first"));
    }
    let codes = mfa::new_recovery_codes(&mut tx, user.id).await?;
    // Renewing is what someone does who fears their codes were seen.
    auth::end_sessions(&mut tx, user.id, user.session_id).await?;
    let rotated = rotate_session(&mut tx, &state.config, &user).await?;
    auth::record(&mut tx, user.id, "recovery_codes_renewed", &client).await?;
    tx.commit().await?;
    Ok(rotated_answer(rotated, json!({ "recovery_codes": codes })))
}

/// `POST /me/mfa/passkeys/options`: what the browser needs to create a passkey.
pub async fn passkey_options(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Json(body): Json<Confirm>,
) -> AppResult<Json<Value>> {
    refuse_chat(&user)?;
    let webauthn = mfa::webauthn(&state.config)?;
    confirm_identity(&state, &user, &client, &body.password, body.code.as_deref()).await?;
    let mut tx = state.db.begin().await?;
    let existing: Vec<_> = mfa::passkeys_of(&mut tx, user.id)
        .await?
        .into_iter()
        .map(|row| row.passkey.0.cred_id().clone())
        .collect();
    let (options, registration) = webauthn
        .start_passkey_registration(user.id, &user.email, &user.name, Some(existing))
        .map_err(AppError::internal)?;
    store::mfa::hold_registration(
        &mut *tx,
        user.id,
        serde_json::to_value(&registration).map_err(AppError::internal)?,
        mfa::REGISTRATION_MINUTES,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "options": options })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPasskey {
    name: String,
    credential: Box<RegisterPublicKeyCredential>,
}

/// `POST /me/mfa/passkeys`: what the browser created, against the options just issued.
pub async fn add_passkey(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Json(body): Json<NewPasskey>,
) -> AppResult<Response> {
    refuse_chat(&user)?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > NAME_CHARS {
        return Err(AppError::invalid(
            format!("a passkey needs a name of at most {NAME_CHARS} characters"),
            Vec::new(),
        ));
    }
    let webauthn = mfa::webauthn(&state.config)?;
    let mut tx = state.db.begin().await?;
    let held: Option<Value> = store::mfa::take_registration(&mut *tx, user.id).await?;
    let held = held.ok_or_else(|| AppError::conflict("start the registration again"))?;
    let registration: PasskeyRegistration =
        serde_json::from_value(held).map_err(AppError::internal)?;
    let passkey = webauthn
        .finish_passkey_registration(&body.credential, &registration)
        .map_err(|e| AppError::invalid("the passkey was refused", vec![e.to_string()]))?;
    let id = Uuid::new_v4();
    let credential_id = hex::encode(AsRef::<[u8]>::as_ref(passkey.cred_id()));
    let added = store::mfa::add_passkey(
        &mut *tx,
        id,
        user.id,
        name,
        credential_id,
        sqlx::types::Json(&passkey),
    )
    .await?;
    if added.rows_affected() == 0 {
        return Err(AppError::conflict("that passkey is already registered"));
    }
    let codes = factor_added(&mut tx, &user, &client, "passkey_added").await?;
    let rotated = rotate_session(&mut tx, &state.config, &user).await?;
    tx.commit().await?;
    Ok(rotated_answer(
        rotated,
        json!({ "id": id, "name": name, "recovery_codes": codes }),
    ))
}

/// `POST /me/mfa/passkeys/{id}/remove`
pub async fn remove_passkey(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Path(id): Path<Uuid>,
    Json(body): Json<Confirm>,
) -> AppResult<StatusCode> {
    refuse_chat(&user)?;
    confirm_identity(&state, &user, &client, &body.password, body.code.as_deref()).await?;
    let mut tx = state.db.begin().await?;
    let removed = store::mfa::remove_passkey(&mut *tx, id, user.id).await?;
    if removed.rows_affected() == 0 {
        return Err(AppError::not_found("no such passkey"));
    }
    factor_removed(&mut tx, &user, &client, "passkey_removed").await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
