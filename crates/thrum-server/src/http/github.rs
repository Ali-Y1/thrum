//! Connecting an org to GitHub through the board's GitHub App.
//!
//! 1. Staff ask for a connect link (`POST /orgs/{key}/github/connect`): the app's install page
//!    with a signed, short-lived `state` that names the org and who asked.
//! 2. GitHub sends the browser back to the setup URL (`GET /github/setup`) with the
//!    installation's id. The id in a URL proves nothing, so the board sends the browser on to
//!    GitHub's sign-in for the app.
//! 3. GitHub sends it back to the callback URL (`GET /github/authorized`) with a code: the board
//!    keeps the installation only when the person who signed in can reach it on GitHub, and
//!    only for one org.

use crate::store::{
    self,
    github::{InstallationView, RepositoryView},
};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AppState;
use crate::db::{self, Access, OrgRow, UserRow};
use crate::error::{AppError, AppResult};
use crate::identity::auth::Session;
use crate::integrations::github_app::{self, Configured, ConnectState};
use crate::vault::{By, org_event};

async fn staff(state: &AppState, user: &UserRow, key: &str) -> AppResult<Access> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, user, key).await?;
    access.require_staff()?;
    Ok(access)
}

#[derive(Debug, Serialize)]
pub struct AppView {
    configured: bool,
    slug: Option<String>,
    problems: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct GitHubView {
    app: AppView,
    /// The board holds `THRUM_GITHUB_TOKEN` for the org (an org secret or the host's).
    token: bool,
    installations: Vec<InstallationView>,
    repositories: Vec<RepositoryView>,
    /// What staff should know: the board reads none of the org's repositories.
    warning: Option<String>,
}

async fn installations(state: &AppState, org_id: Uuid) -> AppResult<Vec<InstallationView>> {
    let mut rows: Vec<InstallationView> = store::github::installations(&state.db, org_id).await?;
    for row in &mut rows {
        row.uninstall_url = github_app::uninstall_url(
            &state.config.github_web,
            &row.account_type,
            &row.account_login,
            row.installation_id,
        );
    }
    Ok(rows)
}

/// The org's GitHub connection (staff): the app, its installations, and how each repository
/// is read.
pub async fn status(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<GitHubView>> {
    let access = staff(&state, &user, &key).await?;
    let org_id = access.org.id;
    let configured = github_app::app(&state, Some(org_id)).await;
    let app = AppView {
        configured: matches!(configured, Configured::Yes(_)),
        slug: match &configured {
            Configured::Yes(app) => Some(app.slug.clone()),
            _ => None,
        },
        problems: match &configured {
            Configured::Broken(p) => p.clone(),
            _ => Vec::new(),
        },
    };
    let token = crate::vault::board_value(&state, org_id, crate::integrations::history::TOKEN_ENV)
        .await
        .is_some();
    let mut repositories: Vec<RepositoryView> =
        store::github::repositories(&state.db, org_id).await?;
    for r in &mut repositories {
        r.via = github_app::via(&state, org_id, &r.github_full_name).await;
    }
    let installations = installations(&state, org_id).await?;
    let warning = (installations.is_empty() && !token).then(|| {
        "The board reads GitHub with neither a GitHub App installation nor THRUM_GITHUB_TOKEN: \
         pull requests, releases and stack retargeting are not read for this org. Connect \
         GitHub here."
            .to_owned()
    });
    Ok(Json(GitHubView {
        app,
        token,
        installations,
        repositories,
        warning,
    }))
}

#[derive(Debug, Serialize)]
pub struct ConnectLink {
    url: String,
    expires_at: DateTime<Utc>,
}

/// The board's own URL, which GitHub sends people back to.
fn public_url(state: &AppState) -> AppResult<&str> {
    state.config.public_url.as_deref().ok_or_else(|| {
        AppError::conflict(
            "THRUM_PUBLIC_URL is not set on the board's host: GitHub needs it to send people back",
        )
    })
}

/// A link that installs the app on a GitHub account and connects it to the org (staff).
pub async fn connect(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<ConnectLink>> {
    let access = staff(&state, &user, &key).await?;
    let configured = github_app::app(&state, Some(access.org.id)).await;
    let problem = configured.problem();
    let Some(app) = configured.app() else {
        return Err(AppError::conflict(problem.unwrap_or_default()));
    };
    public_url(&state)?;
    let now = Utc::now();
    let link_state = ConnectState::new(&access.org.key, user.id, now);
    let mut url: url::Url = format!(
        "{}/apps/{}/installations/new",
        state.config.github_web.trim_end_matches('/'),
        app.slug
    )
    .parse()
    .map_err(AppError::internal)?;
    url.query_pairs_mut()
        .append_pair("state", &link_state.seal(&access.org.webhook_secret));
    Ok(Json(ConnectLink {
        url: url.to_string(),
        expires_at: DateTime::from_timestamp(link_state.expires, 0).unwrap_or(now),
    }))
}

/// Forget an installation (staff). The app stays installed on GitHub until someone removes it
/// there: the answer says where.
pub async fn disconnect(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, installation_id)): Path<(String, i64)>,
) -> AppResult<Json<Value>> {
    let access = staff(&state, &user, &key).await?;
    let mut tx = state.db.begin().await?;
    let removed: Option<(String, String)> =
        store::github::disconnect(&mut *tx, installation_id, access.org.id).await?;
    let Some((login, kind)) = removed else {
        return Err(AppError::not_found(
            "no such installation is connected to this org",
        ));
    };
    org_event(
        &mut tx,
        access.org.id,
        "github_disconnected",
        By::Staff(user.id),
        json!({ "installation_id": installation_id, "account": login }),
    )
    .await?;
    tx.commit().await?;
    state.github_tokens.forget(installation_id);
    let uninstall_url =
        github_app::uninstall_url(&state.config.github_web, &kind, &login, installation_id);
    Ok(Json(json!({
        "installation_id": installation_id,
        "account_login": login,
        "uninstall_url": uninstall_url,
        "message": format!(
            "The board no longer uses this installation. The app is still installed on {login}: \
             uninstall it on GitHub at {uninstall_url}"
        ),
    })))
}

// ---------------------------------------------------------------------------------------
// The browser's side: pages, not JSON

/// A small page for the person GitHub sent back.
fn page(status: StatusCode, title: &str, text: &str, back: Option<&str>) -> Response {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let link = back
        .map(|b| format!("<p><a href=\"{}\">Back to the board</a></p>", escape(b)))
        .unwrap_or_default();
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{t}</title><style>body{{font:16px/1.5 system-ui,sans-serif;max-width:36rem;\
         margin:4rem auto;padding:0 1rem}}</style></head><body><h1>{t}</h1><p>{x}</p>{link}\
         </body></html>",
        t = escape(title),
        x = escape(text),
    );
    (status, Html(html)).into_response()
}

/// Where the apps show the org's settings, with what happened.
fn settings_url(state: &AppState, org: &str, outcome: &str) -> Option<String> {
    state
        .config
        .public_url
        .as_deref()
        .map(|base| format!("{base}/#/settings/github?org={org}&github={outcome}"))
}

fn refused(state: &AppState, org: Option<&str>, text: &str) -> Response {
    let back = org.and_then(|o| settings_url(state, o, "failed"));
    page(
        StatusCode::BAD_REQUEST,
        "GitHub was not connected",
        text,
        back.as_deref(),
    )
}

/// The state of a link the board made for org `org`, checked with that org's secret, whose
/// asker is still its staff.
async fn opened(state: &AppState, sealed: &str) -> Result<(OrgRow, ConnectState), String> {
    let not_ours = || "the link is not one the board made".to_owned();
    let key = ConnectState::org_of(sealed).ok_or_else(not_ours)?;
    let mut conn = state.db.acquire().await.map_err(|e| e.to_string())?;
    let org = db::org_by_key(&mut conn, &key)
        .await
        .map_err(|e| e.message)?
        .ok_or_else(not_ours)?;
    let link = ConnectState::open(sealed, &org.webhook_secret, Utc::now())?;
    let user: Option<UserRow> = store::github::user_row(&mut *conn, link.user)
        .await
        .map_err(|e| e.to_string())?;
    let staff = match user {
        Some(user) => db::access(&mut conn, &user, &key)
            .await
            .is_ok_and(|a| a.is_staff()),
        None => false,
    };
    if !staff {
        return Err(format!("only staff of {key} may connect it to GitHub"));
    }
    Ok((org, link))
}

#[derive(Debug, Deserialize)]
pub struct SetupQuery {
    installation_id: Option<i64>,
    setup_action: Option<String>,
    state: Option<String>,
}

/// GitHub's setup URL: the app was installed (or its repositories changed). The board asks
/// GitHub who the person is before it keeps the installation.
pub async fn setup(State(state): State<AppState>, Query(q): Query<SetupQuery>) -> Response {
    let Some(installation_id) = q.installation_id else {
        return refused(&state, None, "GitHub sent no installation.");
    };
    let Some(sealed) = q.state.as_deref() else {
        // Changed on GitHub's side (`setup_action=update`): the webhook keeps the board's
        // record current; nothing is connected from here.
        let text = if q.setup_action.as_deref() == Some("update") {
            "GitHub saved the change. The board reads it from the app's webhook."
        } else {
            "Connect GitHub from the org's settings in the board, so the board knows which org \
             this installation is for."
        };
        return page(
            StatusCode::OK,
            "GitHub",
            text,
            state.config.public_url.as_deref(),
        );
    };
    let (org, mut link) = match opened(&state, sealed).await {
        Ok(opened) => opened,
        Err(e) => return refused(&state, None, &e),
    };
    let Some(app) = github_app::app(&state, Some(org.id)).await.app() else {
        return refused(
            &state,
            Some(&org.key),
            "the board's GitHub App is not set up",
        );
    };
    let Ok(base) = public_url(&state) else {
        return refused(&state, Some(&org.key), "THRUM_PUBLIC_URL is not set");
    };
    link.installation = Some(installation_id);
    let mut url: url::Url = match format!(
        "{}/login/oauth/authorize",
        state.config.github_web.trim_end_matches('/')
    )
    .parse()
    {
        Ok(url) => url,
        Err(e) => return refused(&state, Some(&org.key), &e.to_string()),
    };
    url.query_pairs_mut()
        .append_pair("client_id", &app.client_id)
        .append_pair("redirect_uri", &format!("{base}/api/v1/github/authorized"))
        .append_pair("state", &link.seal(&org.webhook_secret));
    Redirect::to(url.as_str()).into_response()
}

#[derive(Debug, Deserialize)]
pub struct AuthorizedQuery {
    code: Option<String>,
    state: Option<String>,
    error_description: Option<String>,
}

/// GitHub's callback URL: the person signed in. The installation is kept for the org when they
/// can reach it, and when no other org of the board connected it.
pub async fn authorized(
    State(state): State<AppState>,
    Query(q): Query<AuthorizedQuery>,
) -> Response {
    let Some(sealed) = q.state.as_deref() else {
        return refused(&state, None, "GitHub sent no state.");
    };
    let (org, link) = match opened(&state, sealed).await {
        Ok(opened) => opened,
        Err(e) => return refused(&state, None, &e),
    };
    let fail = |text: &str| refused(&state, Some(&org.key), text);
    let (Some(code), Some(installation_id)) = (q.code.as_deref(), link.installation) else {
        return fail(&format!(
            "GitHub did not sign you in: {}",
            q.error_description.as_deref().unwrap_or("no code")
        ));
    };
    match connect_installation(&state, &org, link.user, code, installation_id).await {
        Ok(login) => match settings_url(&state, &org.key, "connected") {
            Some(url) => Redirect::to(&url).into_response(),
            None => page(
                StatusCode::OK,
                "GitHub connected",
                &format!(
                    "{} now reads {login}'s repositories through the GitHub App.",
                    org.key
                ),
                None,
            ),
        },
        Err(e) => fail(&e),
    }
}

/// Check, fetch and keep installation `installation_id` for `org`; the account's login.
async fn connect_installation(
    state: &AppState,
    org: &OrgRow,
    user: Uuid,
    code: &str,
    installation_id: i64,
) -> Result<String, String> {
    let app = github_app::app(state, Some(org.id))
        .await
        .app()
        .ok_or("the board's GitHub App is not set up")?;
    let base = public_url(state).map_err(|e| e.message)?;
    let redirect_uri = format!("{base}/api/v1/github/authorized");
    let reaches = github_app::person_reaches(state, &app, code, &redirect_uri, installation_id)
        .await
        .map_err(|e| format!("{e:#}"))?;
    if !reaches {
        return Err(format!(
            "your GitHub account cannot reach installation {installation_id} of the app; \
             install it from the org's settings with an account that administers it"
        ));
    }
    let installation = github_app::installation(state, &app, installation_id)
        .await
        .map_err(|e| format!("{e:#}"))?;
    let repositories = match github_app::installation_token(state, &app, installation_id).await {
        Ok(token) => github_app::repositories(state, &token)
            .await
            .unwrap_or_default(),
        Err(e) => {
            tracing::warn!(installation_id, error = %e, "listing an installation's repositories failed");
            Vec::new()
        }
    };
    let keep = async {
        let mut tx = state.db.begin().await?;
        let elsewhere: Option<Uuid> =
            store::github::installed_elsewhere(&mut *tx, installation_id, org.id).await?;
        if elsewhere.is_some() {
            return Ok::<_, AppError>(Err(
                "another org of this board connected this installation; disconnect it there first"
                    .to_owned(),
            ));
        }
        // The account's earlier installation, if any, is replaced.
        store::github::replace_account(
            &mut *tx,
            org.id,
            &installation.account.login,
            installation_id,
        )
        .await?;
        store::github::save_installation(
            &mut *tx,
            installation_id,
            org.id,
            &installation.account.login,
            &installation.account.kind,
            &installation.repository_selection,
            &repositories,
            installation.suspended_at,
            user,
        )
        .await?;
        org_event(
            &mut tx,
            org.id,
            "github_connected",
            By::Staff(user),
            json!({
                "installation_id": installation_id,
                "account": installation.account.login,
                "repository_selection": installation.repository_selection,
            }),
        )
        .await?;
        tx.commit().await?;
        Ok(Ok(()))
    };
    keep.await.map_err(|e| e.message)??;
    Ok(installation.account.login)
}

// ---------------------------------------------------------------------------------------
// The app's installation events

fn names(list: &Value) -> Vec<String> {
    list.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|r| r["full_name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// What an `installation` or `installation_repositories` event changes of org `org`'s record
/// of installation `installation_id`: removed, suspended, unsuspended, or its repositories.
pub async fn installation_event(
    state: &AppState,
    org: &OrgRow,
    installation_id: i64,
    event: &str,
    payload: &Value,
) -> AppResult<Value> {
    let action = payload["action"].as_str().unwrap_or_default();
    let mut tx = state.db.begin().await?;
    let changed = match (event, action) {
        ("installation", "deleted") => {
            store::github::delete_installation(&mut *tx, installation_id).await?;
            true
        }
        ("installation", "suspend") => {
            store::github::suspend(&mut *tx, installation_id).await?;
            true
        }
        ("installation", "unsuspend") => {
            store::github::unsuspend(&mut *tx, installation_id).await?;
            true
        }
        ("installation_repositories", "added" | "removed") => {
            let added = names(&payload["repositories_added"]);
            let removed: Vec<String> = names(&payload["repositories_removed"])
                .iter()
                .map(|r| r.to_lowercase())
                .collect();
            store::github::update_repositories(
                &mut *tx,
                installation_id,
                payload["repository_selection"].as_str(),
                &added,
                &removed,
            )
            .await?;
            true
        }
        _ => false,
    };
    if changed {
        org_event(
            &mut tx,
            org.id,
            &format!("github_{event}_{action}"),
            By::Board,
            json!({ "installation_id": installation_id }),
        )
        .await?;
    }
    tx.commit().await?;
    if changed {
        state.github_tokens.forget(installation_id);
    }
    Ok(json!({ "installation_id": installation_id, "action": action, "changed": changed }))
}
