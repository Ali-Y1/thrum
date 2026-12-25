use crate::store::{
    self,
    auth::{AuthEventView, SessionView},
};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::AppState;
use crate::db::{Role, SpaceRow, UserRow};
use crate::error::{AppError, AppResult};
use crate::http::extract::same_site_browser;
use crate::identity::auth::{
    self, Client, Rotated, Session, new_session, rotate_session, session_cookie,
};
use crate::identity::mfa;
use crate::identity::passwords::{self, MAX_CHARS};
use crate::identity::phone::{self, PhoneTokens};
use crate::identity::secrets::{
    check_password, hash_password_off_thread, needs_rehash, token_hash,
};
use crate::identity::throttle;

#[derive(Debug, Serialize)]
pub struct UserView {
    pub id: Uuid,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
}

impl From<&UserRow> for UserView {
    fn from(u: &UserRow) -> UserView {
        UserView {
            id: u.id,
            email: u.email.clone(),
            name: u.name.clone(),
            is_admin: u.is_admin,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SignedIn {
    /// Absent when the session went into a cookie: page scripts never see it.
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    /// A phone session's refresh token, and how many seconds its access token lasts.
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_in: Option<i64>,
    user: UserView,
}

impl SignedIn {
    pub(super) fn with_token(token: String, user: &UserRow) -> SignedIn {
        SignedIn {
            token: Some(token),
            refresh_token: None,
            expires_in: None,
            user: user.into(),
        }
    }

    pub(super) fn phone(tokens: PhoneTokens, user: &UserRow) -> SignedIn {
        SignedIn {
            token: Some(tokens.token),
            refresh_token: Some(tokens.refresh_token),
            expires_in: Some(phone::ACCESS_SECONDS),
            user: user.into(),
        }
    }
}

/// How a sign-in hands over its session: a browser's cookie, a phone's refreshing pair named
/// after the phone, or a plain token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Handover {
    Token,
    Cookie,
    Phone(String),
}

impl Handover {
    /// From what the sign-in asked for; a browser never holds a refresh token.
    fn asked(cookie: bool, phone: Option<&str>) -> AppResult<Handover> {
        match (cookie, phone) {
            (true, Some(_)) => Err(AppError::bad_request(
                "a browser keeps its session in a cookie: send `cookie` or `phone`, not both",
            )),
            (true, None) => Ok(Handover::Cookie),
            (false, Some(name)) => Ok(Handover::Phone(super::device::device_name(
                Some(name),
                "phone",
            )?)),
            (false, None) => Ok(Handover::Token),
        }
    }

    pub(super) fn from_ticket(ticket: &mfa::Ticket) -> Handover {
        match (&ticket.phone, ticket.cookie) {
            (Some(name), _) => Handover::Phone(name.clone()),
            (None, true) => Handover::Cookie,
            (None, false) => Handover::Token,
        }
    }
}

/// Starts `user`'s session and commits `tx`, which holds the account, handed over as `handover`
/// says. `with_factor` says it proved a second factor just now.
pub(super) async fn open_session(
    mut tx: Transaction<'_, Postgres>,
    state: &AppState,
    user: &UserRow,
    client: &Client,
    handover: &Handover,
    with_factor: bool,
) -> AppResult<Response> {
    if let Handover::Phone(name) = handover {
        let tokens =
            phone::new_phone_session(&mut tx, &state.config, user.id, name, client, with_factor)
                .await?;
        auth::record(&mut tx, user.id, "signed_in", client).await?;
        tx.commit().await?;
        return Ok(Json(SignedIn::phone(tokens, user)).into_response());
    }
    let token = new_session(&mut tx, &state.config, user.id, client, with_factor).await?;
    auth::record(&mut tx, user.id, "signed_in", client).await?;
    tx.commit().await?;
    if *handover == Handover::Cookie {
        let max_age = i64::from(state.config.session_max_hours) * 3600;
        let value = session_cookie(&state.config, &token, max_age);
        let body = SignedIn {
            token: None,
            refresh_token: None,
            expires_in: None,
            user: user.into(),
        };
        return Ok(([(header::SET_COOKIE, value)], Json(body)).into_response());
    }
    Ok(Json(SignedIn::with_token(token, user)).into_response())
}

/// The answer to a change that rotated the session: `body`, with the new token or cookie.
pub(super) fn rotated_answer(rotated: Rotated, mut body: Value) -> Response {
    if let Some(token) = rotated.token {
        body["token"] = json!(token);
    }
    if let Some(refresh) = rotated.refresh_token {
        body["refresh_token"] = json!(refresh);
        body["expires_in"] = json!(phone::ACCESS_SECONDS);
    }
    let mut response = Json(body).into_response();
    if let Some(value) = rotated.cookie.and_then(|c| HeaderValue::from_str(&c).ok()) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response
}

/// Finds an account as `create_user` stored it: the same lowercase the throttle counts by, since
/// PostgreSQL and Rust disagree about a few letters and a gap between them is a way round it.
async fn user_by_email(state: &AppState, email: &str) -> AppResult<Option<UserRow>> {
    Ok(store::auth::user_by_email(&state.db, email.trim().to_lowercase()).await?)
}

#[derive(Debug, Deserialize)]
pub struct Login {
    email: String,
    password: String,
    /// A browser asks for the session in a cookie.
    #[serde(default)]
    cookie: bool,
    /// The native app asks for a phone session, named so.
    #[serde(default)]
    phone: Option<String>,
}

pub async fn login(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
    Json(body): Json<Login>,
) -> AppResult<Response> {
    let handover = Handover::asked(body.cookie, body.phone.as_deref())?;
    if body.cookie {
        same_site_browser(&headers, &state.config)?;
    }
    let address = client.throttle_address().map(|a| throttle::address_key(&a));
    if let Some(key) = &address {
        throttle::reserve(&state.db, key, &throttle::ADDRESS).await?;
    }
    let account = throttle::account_key(&body.email);
    throttle::reserve(&state.db, &account, &throttle::ACCOUNT).await?;

    let user = user_by_email(&state, &body.email).await?;
    // A password too long to have been set is wrong, after the same work as any other.
    let settable = passwords::normalized(&body.password).chars().count() <= MAX_CHARS;
    let stored = user
        .as_ref()
        .and_then(|u| u.password_hash.as_deref())
        .filter(|_| settable);
    let matches = check_password(&body.password, stored).await?;
    let known = user.as_ref().map(|u| u.id);
    let Some(mut user) = user.filter(|_| matches) else {
        // Outside the answer, so a real account takes no longer to refuse than an unknown one.
        if let Some(user_id) = known {
            let db = state.db.clone();
            tokio::spawn(async move {
                if let Ok(mut conn) = db.acquire().await {
                    let _ = auth::record(&mut conn, user_id, "sign_in_failed", &client).await;
                }
            });
        }
        return Err(auth::refused());
    };

    throttle::clear(&state.db, &account).await?;
    if let Some(key) = &address {
        throttle::refund(&state.db, key).await?;
    }
    if let Some(old) = user.password_hash.clone().filter(|h| needs_rehash(h)) {
        let hash = hash_password_off_thread(&body.password).await?;
        // Only over the hash just checked: the owner may be changing the password right now.
        let redone = store::auth::swap_password(&state.db, user.id, &hash, &old).await?;
        if redone.rows_affected() == 1 {
            user.password_hash = Some(hash);
        }
    }
    let mut tx = state.db.begin().await?;
    auth::hold_account(&mut tx, &user).await?;
    let factors = mfa::factors(&mut tx, user.id).await?;
    if factors.any() {
        let phone = match &handover {
            Handover::Phone(name) => Some(name.as_str()),
            _ => None,
        };
        let ticket = mfa::new_ticket(&mut tx, user.id, body.cookie, phone).await?;
        tx.commit().await?;
        return Ok(Json(json!({
            "mfa_required": true,
            "ticket": ticket,
            "methods": factors.methods(),
        }))
        .into_response());
    }
    open_session(tx, &state, &user, &client, &handover, false).await
}

#[derive(Debug, Deserialize)]
pub struct Exchange {
    code: String,
    #[serde(default)]
    cookie: bool,
}

pub async fn exchange(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
    Json(body): Json<Exchange>,
) -> AppResult<Response> {
    if body.cookie {
        same_site_browser(&headers, &state.config)?;
    }
    let used = || AppError {
        message: "that sign-in link is used or expired".to_owned(),
        ..AppError::unauthenticated()
    };
    let mut tx = state.db.begin().await?;
    let code: Option<(Uuid, Uuid)> =
        store::auth::use_login_code(&mut *tx, token_hash(body.code.trim())).await?;
    let (user_id, org_id) = code.ok_or_else(used)?;
    // Checked again: since the code was issued, the person may have become staff.
    if !auth::may_sign_in_by_code(&mut tx, user_id, org_id).await? {
        return Err(used());
    }
    let user: UserRow = store::auth::user_row(&mut *tx, user_id).await?;
    auth::hold_account(&mut tx, &user).await?;
    let handover = if body.cookie {
        Handover::Cookie
    } else {
        Handover::Token
    };
    open_session(tx, &state, &user, &client, &handover, false).await
}

pub async fn logout(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
) -> AppResult<Response> {
    let mut tx = state.db.begin().await?;
    if let Some(user_id) =
        crate::http::extract::end_presented_session(&mut tx, &headers, &state.config).await?
    {
        auth::record(&mut tx, user_id, "signed_out", &client).await?;
    }
    tx.commit().await?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    // Only for the board's own pages: another site must not be able to clear the cookie.
    if same_site_browser(&headers, &state.config).is_ok() {
        let expired = session_cookie(&state.config, "", 0);
        if let Ok(value) = HeaderValue::from_str(&expired) {
            response.headers_mut().insert(header::SET_COOKIE, value);
        }
    }
    Ok(response)
}

/// A chat turn acts as its owner, but an account's own security is never its business.
pub(super) fn refuse_chat(user: &UserRow) -> AppResult<()> {
    if user.chat_org.is_some() {
        return Err(AppError::forbidden(auth::CHAT_MAY_ONLY_PROPOSE));
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPassword {
    current_password: String,
    new_password: String,
    /// A second factor's code, when the session has not proved one recently.
    #[serde(default)]
    code: Option<String>,
}

/// `POST /me/password`: the current password again, then the new one; every other session
/// ends, since whoever else was signed in may be why it is changing.
pub async fn change_password(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Json(body): Json<NewPassword>,
) -> AppResult<Response> {
    refuse_chat(&user)?;
    // Before the identity check, which may spend a recovery code on a change that was going to
    // be refused anyway.
    passwords::check(&state, &body.new_password, &user.email, &user.name).await?;
    confirm_identity(
        &state,
        &user,
        &client,
        &body.current_password,
        body.code.as_deref(),
    )
    .await?;
    let hash = hash_password_off_thread(&body.new_password).await?;
    let mut tx = state.db.begin().await?;
    store::auth::set_password(&mut *tx, user.id, hash).await?;
    auth::end_sessions(&mut tx, user.id, user.session_id).await?;
    let rotated = rotate_session(&mut tx, &state.config, &user).await?;
    auth::record(&mut tx, user.id, "password_changed", &client).await?;
    tx.commit().await?;
    Ok(rotated_answer(rotated, json!({})))
}

/// Proves the person at a session is its owner, before anything that protects the account
/// changes: the password again, and when the account has a second factor, a code unless this
/// session proved one recently. A stolen session alone changes nothing.
pub(super) async fn confirm_identity(
    state: &AppState,
    user: &UserRow,
    client: &Client,
    password: &str,
    code: Option<&str>,
) -> AppResult<()> {
    let Some(stored) = user.password_hash.as_deref() else {
        return Err(AppError::conflict(
            "this account signs in without a password",
        ));
    };
    let key = throttle::account_key(&user.email);
    throttle::reserve(&state.db, &key, &throttle::ACCOUNT).await?;
    if !check_password(password, Some(stored)).await? {
        return Err(AppError::forbidden("the current password is wrong"));
    }
    throttle::clear(&state.db, &key).await?;
    let mut conn = state.db.acquire().await?;
    if !mfa::factors(&mut conn, user.id).await?.any() {
        return Ok(());
    }
    let recent: bool =
        store::auth::factor_is_recent(&mut *conn, user.session_id, mfa::RECENT_FACTOR_MINUTES)
            .await?
            .flatten()
            .unwrap_or(false);
    drop(conn);
    if recent {
        return Ok(());
    }
    let code = code.ok_or_else(AppError::factor_required)?;
    if !super::mfa::prove(state, user.id, client, code).await? {
        return Err(AppError::factor_required());
    }
    // Proved now: a retry within the window must not spend another code.
    store::auth::mark_factor(&state.db, user.session_id).await?;
    Ok(())
}

/// `GET /me/sessions`: where the caller is signed in, newest first.
pub async fn sessions(
    State(state): State<AppState>,
    Session(user): Session,
) -> AppResult<Json<Vec<SessionView>>> {
    refuse_chat(&user)?;
    let rows = store::auth::sessions_of(
        &state.db,
        user.id,
        user.session_id,
        state.config.session_idle_minutes,
        state.config.device_idle_days,
        state.config.phone_idle_days,
    )
    .await?;
    Ok(Json(rows))
}

/// `DELETE /me/sessions/{id}`: signs one device out; another person's is a 404.
pub async fn end_session(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    refuse_chat(&user)?;
    let mut tx = state.db.begin().await?;
    let ended = store::auth::end_own_session(&mut *tx, id, user.id).await?;
    if ended.rows_affected() == 0 {
        return Err(AppError::not_found("no such session"));
    }
    auth::record(&mut tx, user.id, "session_ended", &client).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /me/sessions`: signs out everywhere but here.
pub async fn end_other_sessions(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
) -> AppResult<StatusCode> {
    refuse_chat(&user)?;
    let mut tx = state.db.begin().await?;
    auth::end_sessions(&mut tx, user.id, user.session_id).await?;
    auth::record(&mut tx, user.id, "sessions_ended", &client).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /me/auth-events`: the latest sign-ins and security changes on the caller's account.
pub async fn auth_events(
    State(state): State<AppState>,
    Session(user): Session,
) -> AppResult<Json<Vec<AuthEventView>>> {
    refuse_chat(&user)?;
    let rows = store::auth::auth_events(&state.db, user.id).await?;
    Ok(Json(rows))
}

#[derive(Debug, Serialize)]
pub struct MembershipView {
    org: String,
    role: Role,
    space: Option<SpaceRow>,
}

#[derive(Debug, Serialize)]
pub struct Me {
    user: UserView,
    memberships: Vec<MembershipView>,
    /// The board asks this person to set up a second factor before anything else.
    must_enrol_mfa: bool,
}

pub async fn me(State(state): State<AppState>, Session(user): Session) -> AppResult<Json<Me>> {
    let rows: Vec<(String, String, Option<Uuid>)> =
        store::auth::memberships(&state.db, user.id, user.chat_org).await?;
    let mut conn = state.db.acquire().await?;
    let mut memberships = Vec::new();
    for (org, role, space) in rows {
        let space = match space {
            Some(id) => Some(crate::db::space(&mut conn, id).await?),
            None => None,
        };
        memberships.push(MembershipView {
            org,
            role: crate::db::from_text(&role)?,
            space,
        });
    }
    let must_enrol_mfa = auth::must_enrol(&mut conn, &state.config, &user).await?;
    Ok(Json(Me {
        user: (&user).into(),
        memberships,
        must_enrol_mfa,
    }))
}

/// `{ "<epic key>": bool }` in the order sent: a key sent twice keeps its first
/// place and its last value, as a JSON object reads.
#[derive(Debug, Default)]
pub struct BoardChoices(Vec<(String, bool)>);

impl<'de> Deserialize<'de> for BoardChoices {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = BoardChoices;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object of epic keys to booleans")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<BoardChoices, A::Error> {
                let mut out: Vec<(String, bool)> = Vec::new();
                let mut place = std::collections::HashMap::new();
                while let Some((key, value)) = map.next_entry::<String, bool>()? {
                    match place.get(&key) {
                        Some(&i) => out[i] = (key, value),
                        None => {
                            place.insert(key.clone(), out.len());
                            out.push((key, value));
                        }
                    }
                }
                Ok(BoardChoices(out))
            }
        }
        deserializer.deserialize_map(Visit)
    }
}

impl Serialize for BoardChoices {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EpicBoard {
    in_columns: BoardChoices,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BoardView {
    flat: bool,
}

/// `GET /me/board`: whether the caller flattened the board.
pub async fn get_board(
    State(state): State<AppState>,
    Session(user): Session,
) -> AppResult<Json<BoardView>> {
    let mut conn = state.db.acquire().await?;
    let flat = crate::board::epics::board_flat(&mut conn, user.id).await?;
    Ok(Json(BoardView { flat }))
}

/// `PUT /me/board`: the caller's own choice, for the whole board, whether every
/// epic's members stand in the columns with no epics lane.
pub async fn put_board(
    State(state): State<AppState>,
    Session(user): Session,
    Json(body): Json<BoardView>,
) -> AppResult<Json<BoardView>> {
    let mut conn = state.db.acquire().await?;
    let flat = crate::board::epics::choose_board_flat(&mut conn, user.id, body.flat).await?;
    Ok(Json(BoardView { flat }))
}

/// `PUT /me/epic-board`: the caller's own choice, per epic they read, whether its
/// members stand in the board's columns or stay grouped on its card.
pub async fn put_epic_board(
    State(state): State<AppState>,
    Session(user): Session,
    Json(body): Json<EpicBoard>,
) -> AppResult<Json<EpicBoard>> {
    let mut tx = state.db.begin().await?;
    let stored =
        crate::board::epics::choose_board_views(&mut tx, &user, &body.in_columns.0).await?;
    tx.commit().await?;
    Ok(Json(EpicBoard {
        in_columns: BoardChoices(stored),
    }))
}
