//! The board's GitHub App: staff connect an org to GitHub by installing the app on
//! their GitHub account, and every call the board makes to GitHub for that account's
//! repositories carries a short-lived installation token instead of a person's token.
//!
//! - **Credentials**: the app's id, private key (PEM), webhook secret, slug, client id and
//!   client secret, each read from the org's board-own secrets first, then the host's
//!   environment ([`crate::vault::board_value`]). Never logged or returned.
//! - **Installation tokens**: minted with a JWT signed by the app's key (RS256), kept until
//!   five minutes before they expire, one per installation ([`Tokens`]).
//! - **Which credential reads a repository**: the installation on the repository's owner,
//!   else the board's token (`THRUM_GITHUB_TOKEN`) as before ([`for_repository`]).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::KeyPair;
use aws_lc_rs::signature::RSA_PKCS1_SHA256;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AppState;

pub const APP_ID_ENV: &str = "THRUM_GITHUB_APP_ID";
pub const PRIVATE_KEY_ENV: &str = "THRUM_GITHUB_APP_PRIVATE_KEY";
pub const WEBHOOK_SECRET_ENV: &str = "THRUM_GITHUB_APP_WEBHOOK_SECRET";
pub const SLUG_ENV: &str = "THRUM_GITHUB_APP_SLUG";
pub const CLIENT_ID_ENV: &str = "THRUM_GITHUB_APP_CLIENT_ID";
pub const CLIENT_SECRET_ENV: &str = "THRUM_GITHUB_APP_CLIENT_SECRET";

/// Every setting the app needs, in the order a missing one is named.
pub const SETTINGS: [&str; 6] = [
    APP_ID_ENV,
    PRIVATE_KEY_ENV,
    WEBHOOK_SECRET_ENV,
    SLUG_ENV,
    CLIENT_ID_ENV,
    CLIENT_SECRET_ENV,
];

/// How long before it expires an installation token is minted again.
const REFRESH_BEFORE: Duration = Duration::minutes(5);
/// Repositories of an installation the board lists for staff.
const MAX_REPOSITORY_PAGES: u32 = 5;

/// The app, as one org's settings describe it. Its `Debug` names the app, never a secret.
#[derive(Clone)]
pub struct App {
    pub id: String,
    pub slug: String,
    pub webhook_secret: String,
    pub client_id: String,
    client_secret: String,
    key: Arc<KeyPair>,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "App({}, {})", self.id, self.slug)
    }
}

/// What the board knows of the app for an org.
#[derive(Debug, Clone)]
pub enum Configured {
    Yes(App),
    /// None of the settings is set: the board has no app.
    No,
    /// Some are set, or one is wrong: every problem, in [`SETTINGS`] order.
    Broken(Vec<String>),
}

impl Configured {
    pub fn app(self) -> Option<App> {
        match self {
            Configured::Yes(app) => Some(app),
            _ => None,
        }
    }

    /// What staff are told when the app is needed and missing.
    pub fn problem(&self) -> Option<String> {
        match self {
            Configured::Yes(_) => None,
            Configured::No => Some(format!(
                "the board has no GitHub App: set {} on its host (docs: deploy/compose/README.md, \
                 \"Creating the GitHub App\")",
                SETTINGS.join(", ")
            )),
            Configured::Broken(p) => Some(p.join("; ")),
        }
    }
}

/// The app's settings for org `org_id` (its board-own secrets, else the host's), or the
/// host's alone when `org_id` is `None`.
pub async fn app(state: &AppState, org_id: Option<Uuid>) -> Configured {
    let mut values = Vec::with_capacity(SETTINGS.len());
    for name in SETTINGS {
        let value = match org_id {
            Some(org) => crate::vault::board_value(state, org, name).await,
            None => state.config.var(name),
        };
        values.push(value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()));
    }
    if values.iter().all(Option::is_none) {
        return Configured::No;
    }
    let mut problems: Vec<String> = SETTINGS
        .iter()
        .zip(&values)
        .filter(|(_, v)| v.is_none())
        .map(|(name, _)| format!("{name} is not set"))
        .collect();
    let key = match values[1].as_deref().map(parse_key).transpose() {
        Ok(key) => key,
        Err(e) => {
            problems.push(format!("{PRIVATE_KEY_ENV} {e}"));
            None
        }
    };
    let mut values = values.into_iter();
    let mut next = || values.next().flatten();
    let (id, _, webhook_secret, slug, client_id, client_secret) =
        (next(), next(), next(), next(), next(), next());
    match (id, key, webhook_secret, slug, client_id, client_secret) {
        (
            Some(id),
            Some(key),
            Some(webhook_secret),
            Some(slug),
            Some(client_id),
            Some(client_secret),
        ) if problems.is_empty() => Configured::Yes(App {
            id,
            slug,
            webhook_secret,
            client_id,
            client_secret,
            key: Arc::new(key),
        }),
        _ => Configured::Broken(problems),
    }
}

/// The app's private key from its PEM: PKCS#1 (`BEGIN RSA PRIVATE KEY`, what GitHub hands
/// out) or PKCS#8 (`BEGIN PRIVATE KEY`). A key pasted into one line with `\n` reads too.
pub fn parse_key(pem: &str) -> Result<KeyPair, String> {
    let pem = pem.replace("\\n", "\n");
    let pkcs1 = pem.contains("BEGIN RSA PRIVATE KEY");
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with("-----"))
        .collect();
    let der = STANDARD
        .decode(body.as_bytes())
        .map_err(|_| "is not a PEM key".to_owned())?;
    let parsed = if pkcs1 {
        KeyPair::from_der(&der)
    } else {
        KeyPair::from_pkcs8(&der)
    };
    parsed.map_err(|e| format!("is not an RSA private key ({e})"))
}

impl App {
    /// A JWT that speaks for the app for nine minutes (GitHub takes at most ten), issued a
    /// minute early for clocks that disagree.
    pub fn jwt(&self, now: DateTime<Utc>) -> anyhow::Result<String> {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let claims = json!({
            "iat": (now - Duration::seconds(60)).timestamp(),
            "exp": (now + Duration::seconds(540)).timestamp(),
            "iss": self.id,
        });
        let claims = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims)?);
        let signing_input = format!("{header}.{claims}");
        let mut signature = vec![0; self.key.public_modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                signing_input.as_bytes(),
                &mut signature,
            )
            .map_err(|_| anyhow::anyhow!("signing the app's JWT failed"))?;
        Ok(format!(
            "{signing_input}.{}",
            URL_SAFE_NO_PAD.encode(signature)
        ))
    }

    /// The app's client secret; used only to exchange a sign-in code.
    fn client_secret(&self) -> &str {
        &self.client_secret
    }
}

/// An installation token and when GitHub says it expires.
#[derive(Clone)]
struct Minted {
    token: String,
    expires_at: DateTime<Utc>,
}

/// Installation tokens the board minted, by installation id. Its `Debug` lists the ids only.
#[derive(Clone, Default)]
pub struct Tokens(Arc<Mutex<HashMap<i64, Minted>>>);

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ids: Vec<i64> = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect();
        f.debug_set().entries(ids).finish()
    }
}

impl Tokens {
    fn fresh(&self, installation_id: i64, now: DateTime<Utc>) -> Option<String> {
        let cache = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        cache
            .get(&installation_id)
            .filter(|m| m.expires_at - REFRESH_BEFORE > now)
            .map(|m| m.token.clone())
    }

    fn keep(&self, installation_id: i64, minted: Minted) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(installation_id, minted);
    }

    /// Forget an installation's token: it was removed, suspended or refused.
    pub fn forget(&self, installation_id: i64) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&installation_id);
    }
}

fn api_url(state: &AppState, path: &str) -> String {
    format!("{}{path}", state.config.github_api.trim_end_matches('/'))
}

fn github_headers(req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    req.header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
}

#[derive(Debug, Deserialize)]
struct AccessToken {
    token: String,
    expires_at: DateTime<Utc>,
}

/// Mint an installation token, scoped by `body` (`{}`: everything the installation grants).
async fn mint(
    state: &AppState,
    app: &App,
    installation_id: i64,
    body: &Value,
) -> anyhow::Result<AccessToken> {
    let res = github_headers(state.http.post(api_url(
        state,
        &format!("/app/installations/{installation_id}/access_tokens"),
    )))
    .bearer_auth(app.jwt(Utc::now())?)
    .json(body)
    .send()
    .await?;
    let status = res.status();
    if !status.is_success() {
        let text = res.text().await.unwrap_or_default();
        anyhow::bail!(
            "GitHub answered {status} minting a token for installation {installation_id}: {}",
            text.chars().take(200).collect::<String>()
        );
    }
    Ok(res.json().await?)
}

/// A token for everything installation `installation_id` grants, minted once and kept until
/// five minutes before it expires.
pub async fn installation_token(
    state: &AppState,
    app: &App,
    installation_id: i64,
) -> anyhow::Result<String> {
    if let Some(token) = state.github_tokens.fresh(installation_id, Utc::now()) {
        return Ok(token);
    }
    let minted = mint(state, app, installation_id, &json!({})).await?;
    state.github_tokens.keep(
        installation_id,
        Minted {
            token: minted.token.clone(),
            expires_at: minted.expires_at,
        },
    );
    Ok(minted.token)
}

/// A token for `repositories` (names without the owner) of installation `installation_id`
/// with `permissions` alone, minted for one job and never kept.
pub async fn scoped_token(
    state: &AppState,
    app: &App,
    installation_id: i64,
    repositories: &[String],
    permissions: Value,
) -> anyhow::Result<(String, DateTime<Utc>)> {
    let minted = mint(
        state,
        app,
        installation_id,
        &json!({ "repositories": repositories, "permissions": permissions }),
    )
    .await?;
    Ok((minted.token, minted.expires_at))
}

/// An installation as GitHub describes it.
#[derive(Debug, Clone, Deserialize)]
pub struct Installation {
    pub id: i64,
    pub account: Account,
    pub repository_selection: String,
    #[serde(default)]
    pub suspended_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Account {
    pub login: String,
    #[serde(rename = "type")]
    pub kind: String,
}

/// Installation `installation_id` of `app`, read with the app's JWT.
pub async fn installation(
    state: &AppState,
    app: &App,
    installation_id: i64,
) -> anyhow::Result<Installation> {
    let res = github_headers(state.http.get(api_url(
        state,
        &format!("/app/installations/{installation_id}"),
    )))
    .bearer_auth(app.jwt(Utc::now())?)
    .send()
    .await?;
    anyhow::ensure!(
        res.status().is_success(),
        "GitHub answered {} reading installation {installation_id}",
        res.status()
    );
    Ok(res.json().await?)
}

#[derive(Debug, Deserialize)]
struct RepositoryName {
    full_name: String,
}

#[derive(Debug, Deserialize)]
struct InstallationRepositories {
    repositories: Vec<RepositoryName>,
}

/// The repositories `token` (an installation's) reaches, `owner/name`, sorted; at most
/// [`MAX_REPOSITORY_PAGES`] pages.
pub async fn repositories(state: &AppState, token: &str) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::new();
    for page in 1..=MAX_REPOSITORY_PAGES {
        let res = github_headers(state.http.get(api_url(
            state,
            &format!("/installation/repositories?per_page=100&page={page}"),
        )))
        .bearer_auth(token)
        .send()
        .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "GitHub answered {} listing the installation's repositories",
            res.status()
        );
        let listed: InstallationRepositories = res.json().await?;
        let full = listed.repositories.len() == 100;
        out.extend(listed.repositories.into_iter().map(|r| r.full_name));
        if !full {
            break;
        }
    }
    out.sort_by_key(|r| r.to_lowercase());
    Ok(out)
}

/// What a person's GitHub login reaches: whether installation `installation_id` is among the
/// installations of `app` they may use, after GitHub's OAuth handed the board `code`.
pub async fn person_reaches(
    state: &AppState,
    app: &App,
    code: &str,
    redirect_uri: &str,
    installation_id: i64,
) -> anyhow::Result<bool> {
    #[derive(Deserialize)]
    struct UserToken {
        access_token: Option<String>,
        error_description: Option<String>,
    }
    #[derive(Deserialize)]
    struct Listed {
        installations: Vec<IdOnly>,
    }
    #[derive(Deserialize)]
    struct IdOnly {
        id: i64,
    }
    let res = state
        .http
        .post(format!(
            "{}/login/oauth/access_token",
            state.config.github_web.trim_end_matches('/')
        ))
        .header("accept", "application/json")
        .json(&json!({
            "client_id": app.client_id,
            "client_secret": app.client_secret(),
            "code": code,
            "redirect_uri": redirect_uri,
        }))
        .send()
        .await?;
    anyhow::ensure!(
        res.status().is_success(),
        "GitHub answered {} exchanging the sign-in code",
        res.status()
    );
    let answer: UserToken = res.json().await?;
    let Some(user_token) = answer.access_token else {
        anyhow::bail!(
            "GitHub refused the sign-in code: {}",
            answer
                .error_description
                .unwrap_or_else(|| "no reason given".to_owned())
        );
    };
    for page in 1..=MAX_REPOSITORY_PAGES {
        let res = github_headers(state.http.get(api_url(
            state,
            &format!("/user/installations?per_page=100&page={page}"),
        )))
        .bearer_auth(&user_token)
        .send()
        .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "GitHub answered {} listing the person's installations",
            res.status()
        );
        let listed: Listed = res.json().await?;
        if listed.installations.iter().any(|i| i.id == installation_id) {
            return Ok(true);
        }
        if listed.installations.len() < 100 {
            break;
        }
    }
    Ok(false)
}

// ---------------------------------------------------------------------------------------
// Which credential speaks for a repository

/// What the board calls GitHub with for one repository.
#[derive(Clone)]
pub enum Credential {
    /// An installation token of the org's GitHub App.
    App { installation_id: i64, token: String },
    /// A token the board holds (`THRUM_GITHUB_TOKEN` and the like), named.
    Token { name: &'static str, token: String },
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Credential::App {
                installation_id, ..
            } => write!(f, "App({installation_id})"),
            Credential::Token { name, .. } => write!(f, "Token({name})"),
        }
    }
}

impl Credential {
    pub fn token(&self) -> &str {
        match self {
            Credential::App { token, .. } | Credential::Token { token, .. } => token,
        }
    }
}

/// The installation of org `org_id` on `owner` (a GitHub account's login) that is not
/// suspended.
pub async fn installation_on(
    state: &AppState,
    org_id: Uuid,
    owner: &str,
) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT installation_id FROM github_installations \
         WHERE org_id = $1 AND lower(account_login) = lower($2) AND suspended_at IS NULL",
    )
    .bind(org_id)
    .bind(owner)
    .fetch_optional(&state.db)
    .await?)
}

/// The owner of `owner/name`.
pub fn owner_of(repository: &str) -> &str {
    repository.split('/').next().unwrap_or(repository)
}

/// The credential that reads `repository` (`owner/name`) for org `org_id`: the installation of
/// the org's GitHub App on its owner, else the first of `tokens` the board holds (an org
/// secret, else the host's variable). `None`: neither. An installation whose app's settings
/// are missing falls back to the tokens, and is an error without one.
pub async fn for_repository(
    state: &AppState,
    org_id: Uuid,
    repository: &str,
    tokens: &[&'static str],
) -> anyhow::Result<Option<Credential>> {
    let installed = installation_on(state, org_id, owner_of(repository)).await?;
    let mut app_problem = None;
    if let Some(installation_id) = installed {
        match app(state, Some(org_id)).await {
            Configured::Yes(app) => {
                let token = installation_token(state, &app, installation_id).await?;
                return Ok(Some(Credential::App {
                    installation_id,
                    token,
                }));
            }
            other => app_problem = other.problem(),
        }
    }
    for name in tokens {
        if let Some(token) = crate::vault::board_value(state, org_id, name).await {
            return Ok(Some(Credential::Token { name, token }));
        }
    }
    match app_problem {
        Some(problem) => {
            anyhow::bail!("{repository} is connected through the org's GitHub App, but {problem}")
        }
        None => Ok(None),
    }
}

/// Which credential would read `repository` for org `org_id`, without minting one: `app`,
/// `token`, or `None`. What staff see beside each repository.
pub async fn via(state: &AppState, org_id: Uuid, repository: &str) -> Option<&'static str> {
    if let Ok(Some(_)) = installation_on(state, org_id, owner_of(repository)).await {
        return Some("app");
    }
    crate::vault::board_value(state, org_id, crate::integrations::history::TOKEN_ENV)
        .await
        .map(|_| "token")
}

/// Short-lived tokens for a review job: one per repository of the job on GitHub whose owner
/// the org's app is installed on, scoped to the job's repositories of that owner and allowed
/// to write pull requests only. A repository without one is left out; the runner
/// falls back to its own credentials. Never stored, never logged.
pub async fn review_tokens(
    state: &AppState,
    org_id: Uuid,
    repositories: &[String],
) -> BTreeMap<String, String> {
    run_tokens(
        state,
        org_id,
        repositories,
        json!({ "pull_requests": "write" }),
        "review",
    )
    .await
}

/// Short-lived tokens for a check job, as a review's but allowed to read GitHub Actions only: the
/// runner reads the runs on the pull request's head and the failed jobs' logs
/// with them. An app without Actions: read is refused the token by GitHub, and the runner
/// falls back to its own credentials.
pub async fn check_tokens(
    state: &AppState,
    org_id: Uuid,
    repositories: &[String],
) -> BTreeMap<String, String> {
    run_tokens(
        state,
        org_id,
        repositories,
        json!({ "actions": "read" }),
        "check",
    )
    .await
}

/// One token per repository of `repositories` (`owner/name`) whose owner the org's app is
/// installed on, scoped to those repositories of that owner and to `permissions` alone, for a
/// `station` job's lease.
async fn run_tokens(
    state: &AppState,
    org_id: Uuid,
    repositories: &[String],
    permissions: Value,
    station: &str,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(app) = app(state, Some(org_id)).await.app() else {
        return out;
    };
    let mut by_owner: BTreeMap<String, Vec<&String>> = BTreeMap::new();
    for r in repositories {
        by_owner
            .entry(owner_of(r).to_lowercase())
            .or_default()
            .push(r);
    }
    for (owner, repos) in by_owner {
        let installation_id = match installation_on(state, org_id, &owner).await {
            Ok(Some(id)) => id,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(%org_id, %owner, error = %e, "looking up an installation failed");
                continue;
            }
        };
        let names: Vec<String> = repos
            .iter()
            .filter_map(|r| r.split_once('/').map(|(_, n)| n.to_owned()))
            .collect();
        match scoped_token(state, &app, installation_id, &names, permissions.clone()).await {
            Ok((token, _)) => {
                for r in repos {
                    out.insert(r.clone(), token.clone());
                }
            }
            Err(e) => {
                tracing::warn!(%org_id, %owner, station, error = %e, "minting a job's token failed")
            }
        }
    }
    out
}

/// Tokens for a run, by repository (`owner/name`). Serialized as a plain object; its `Debug`
/// lists the repositories only.
#[derive(Clone, Default, Serialize)]
#[serde(transparent)]
pub struct RunTokens(pub BTreeMap<String, String>);

impl std::fmt::Debug for RunTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl RunTokens {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

// ---------------------------------------------------------------------------------------
// The connect flow's state

/// How long a connect link stays good.
pub const STATE_MINUTES: i64 = 15;

/// What a connect link's `state` carries, signed with the org's webhook secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectState {
    /// The org's key.
    pub org: String,
    /// Who asked to connect.
    pub user: Uuid,
    /// The installation GitHub named once it was installed; `None` before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation: Option<i64>,
    /// Unix seconds after which the link is refused.
    pub expires: i64,
    pub nonce: String,
}

fn state_mac(secret: &str, payload: &str) -> String {
    let signed = format!("thrum-github-connect/v1\n{payload}");
    crate::identity::secrets::sign(secret, signed.as_bytes())
        .trim_start_matches("sha256=")
        .to_owned()
}

impl ConnectState {
    pub fn new(org: &str, user: Uuid, now: DateTime<Utc>) -> ConnectState {
        ConnectState {
            org: org.to_owned(),
            user,
            installation: None,
            expires: (now + Duration::minutes(STATE_MINUTES)).timestamp(),
            nonce: crate::identity::secrets::new_token()[..16].to_owned(),
        }
    }

    /// `payload.signature`, both URL-safe.
    pub fn seal(&self, secret: &str) -> String {
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).expect("a state serializes"));
        let mac = state_mac(secret, &payload);
        format!("{payload}.{mac}")
    }

    /// The org a sealed state names, unverified: which secret checks it.
    pub fn org_of(sealed: &str) -> Option<String> {
        let (payload, _) = sealed.split_once('.')?;
        let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
        serde_json::from_slice::<ConnectState>(&bytes)
            .ok()
            .map(|s| s.org)
    }

    /// The state back when `secret` signed it and it has not expired.
    pub fn open(sealed: &str, secret: &str, now: DateTime<Utc>) -> Result<ConnectState, String> {
        let (payload, mac) = sealed
            .split_once('.')
            .ok_or_else(|| "the link is not one the board made".to_owned())?;
        let header = format!("sha256={mac}");
        let signed = format!("thrum-github-connect/v1\n{payload}");
        if !crate::identity::secrets::signature_matches(secret, signed.as_bytes(), Some(&header)) {
            return Err("the link is not one the board made".to_owned());
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(payload)
            .map_err(|_| "the link is not one the board made".to_owned())?;
        let state: ConnectState = serde_json::from_slice(&bytes)
            .map_err(|_| "the link is not one the board made".to_owned())?;
        if state.expires < now.timestamp() {
            return Err(format!(
                "the link expired; connect again from the org's settings (it lasts {STATE_MINUTES} minutes)"
            ));
        }
        Ok(state)
    }
}

/// Where staff remove the installation on GitHub.
pub fn uninstall_url(web: &str, account_kind: &str, login: &str, installation_id: i64) -> String {
    let web = web.trim_end_matches('/');
    if account_kind == "Organization" {
        format!("{web}/organizations/{login}/settings/installations/{installation_id}")
    } else {
        format!("{web}/settings/installations/{installation_id}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::encoding::AsDer;
    use aws_lc_rs::rsa::KeySize;
    use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};

    fn pem_of(key: &KeyPair) -> String {
        let der = key.as_der().unwrap();
        let body = STANDARD.encode(der.as_ref());
        let lines: Vec<&str> = body
            .as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect();
        format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            lines.join("\n")
        )
    }

    #[test]
    fn a_jwt_is_rs256_signed_by_the_app_key_for_nine_minutes() {
        let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
        let public = key.public_key().as_ref().to_vec();
        let parsed = parse_key(&pem_of(&key).replace('\n', "\\n")).unwrap();
        let app = App {
            id: "123".to_owned(),
            slug: "thrum".to_owned(),
            webhook_secret: "w".to_owned(),
            client_id: "c".to_owned(),
            client_secret: "s".to_owned(),
            key: Arc::new(parsed),
        };
        assert_eq!(format!("{app:?}"), "App(123, thrum)");
        let now = Utc::now();
        let jwt = app.jwt(now).unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header, json!({ "alg": "RS256", "typ": "JWT" }));
        let claims: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["iss"], "123");
        assert_eq!(claims["iat"], (now - Duration::seconds(60)).timestamp());
        assert_eq!(claims["exp"], (now + Duration::seconds(540)).timestamp());
        let signature = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &public)
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
            .expect("the signature verifies with the app's public key");
    }

    #[test]
    fn keys_that_are_not_rsa_pem_are_named() {
        assert_eq!(parse_key("hello").err().unwrap(), "is not a PEM key");
        let not_rsa = format!(
            "-----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----",
            STANDARD.encode(b"not a key")
        );
        assert!(
            parse_key(&not_rsa)
                .err()
                .unwrap()
                .starts_with("is not an RSA private key")
        );
    }

    #[test]
    fn connect_state_round_trips_signed_and_expires() {
        let now = Utc::now();
        let user = Uuid::new_v4();
        let state = ConnectState::new("AC", user, now);
        let sealed = state.seal("secret");
        assert_eq!(ConnectState::org_of(&sealed).as_deref(), Some("AC"));
        assert_eq!(ConnectState::open(&sealed, "secret", now).unwrap(), state);
        assert!(ConnectState::open(&sealed, "other", now).is_err());
        let late = now + Duration::minutes(STATE_MINUTES + 1);
        assert!(
            ConnectState::open(&sealed, "secret", late)
                .unwrap_err()
                .contains("expired")
        );
        let (payload, mac) = sealed.split_once('.').unwrap();
        let mut forged = state.clone();
        forged.org = "TT".to_owned();
        let forged_payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&forged).unwrap());
        assert!(ConnectState::open(&format!("{forged_payload}.{mac}"), "secret", now).is_err());
        assert!(ConnectState::open(payload, "secret", now).is_err());
    }

    #[test]
    fn uninstall_links() {
        assert_eq!(
            uninstall_url("https://github.com/", "Organization", "acme", 7),
            "https://github.com/organizations/acme/settings/installations/7"
        );
        assert_eq!(
            uninstall_url("https://github.com", "User", "someone", 8),
            "https://github.com/settings/installations/8"
        );
    }

    #[test]
    fn a_pkcs1_key_as_github_hands_it_out_reads() {
        let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
        let pkcs8 = key.as_der().unwrap();
        // A 2048-bit key's PKCS#8 wrapper is 26 bytes around its PKCS#1 `RSAPrivateKey`.
        let pkcs1 = &pkcs8.as_ref()[26..];
        assert_eq!(pkcs1[0], 0x30, "a DER sequence");
        let pem = format!(
            "-----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----\n",
            STANDARD.encode(pkcs1)
        );
        let parsed = parse_key(&pem).unwrap();
        assert_eq!(parsed.public_key().as_ref(), key.public_key().as_ref());
    }
}
