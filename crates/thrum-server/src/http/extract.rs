//! What a request says about its caller: its token, its cookie and where it came from. The
//! checks on what it finds live in `identity`.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts, Path};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, header};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::db::JobRow;
use crate::error::{AppError, AppResult};
use crate::identity::auth::{
    self, CHAT_MAY_ONLY_PROPOSE, ChatIdentity, ChatTurnAuth, Client, RunnerAuth, Session,
    cookie_name,
};
use crate::identity::secrets::token_hash;
use crate::{AppState, Config};

/// What a browser sends on every write made with its cookie. A page on another site cannot
/// add it without a preflight, which the board refuses.
pub const CSRF_HEADER: &str = "x-thrum-csrf";

/// What an app sends when nobody has touched it for a while: its background refreshes are not
/// a person being there.
pub const IDLE_HEADER: &str = "x-thrum-idle";

/// Marks a request the MCP endpoint makes on its caller's behalf. Only the board can add it, so
/// an MCP client's session works there and nowhere else.
#[derive(Debug, Clone, Copy)]
pub struct ViaMcp;

pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

fn cookie<'a>(headers: &'a HeaderMap, config: &Config) -> Option<&'a str> {
    let name = cookie_name(config);
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(key, value)| (key == name && !value.is_empty()).then_some(value))
}

/// The origin this board answers on, from what it was told or else from the request.
fn board_origins(headers: &HeaderMap, config: &Config) -> Vec<String> {
    if let Some(url) = &config.public_url {
        return vec![url.clone()];
    }
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    host.map(|h| vec![format!("https://{h}"), format!("http://{h}")])
        .unwrap_or_default()
}

/// The board's own address, for what must name it in full (OAuth's metadata, the app's pages):
/// `THRUM_PUBLIC_URL`, else the request's host, by plain HTTP only on this machine.
pub fn board_url(headers: &HeaderMap, config: &Config) -> String {
    if let Some(url) = &config.public_url {
        return url.clone();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost");
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    let local = matches!(name, "localhost" | "127.0.0.1" | "[::1]");
    format!("{}://{host}", if local { "http" } else { "https" })
}

/// Refuses a request that a browser made on another site's behalf: the custom header proves
/// a same-origin script, `Origin` and `Sec-Fetch-Site` say where it came from. For every
/// write with a cookie, and for a sign-in that asks for one.
pub fn same_site_browser(headers: &HeaderMap, config: &Config) -> AppResult<()> {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let from_board = text("origin").is_some_and(|origin| {
        board_origins(headers, config)
            .iter()
            .any(|ours| ours == origin)
    });
    let fetch_site = text("sec-fetch-site");
    if headers.contains_key(CSRF_HEADER)
        && from_board
        && fetch_site.is_none_or(|site| site == "same-origin")
    {
        return Ok(());
    }
    Err(AppError::forbidden("this request came from another site"))
}

/// A session token and where it came from. An `Authorization` header wins: it is never sent
/// by itself, so it needs no protection from other sites.
struct Credential<'a> {
    token: &'a str,
    from_cookie: bool,
}

fn credential<'a>(headers: &'a HeaderMap, config: &Config) -> Option<Credential<'a>> {
    if let Some(token) = bearer(headers) {
        return Some(Credential {
            token,
            from_cookie: false,
        });
    }
    cookie(headers, config).map(|token| Credential {
        token,
        from_cookie: true,
    })
}

/// The address in the proxy's header: its last entry, the one the proxy itself added; those
/// before it are whatever the caller sent.
fn forwarded(headers: &HeaderMap, name: &str) -> Option<IpAddr> {
    headers
        .get_all(name)
        .iter()
        .next_back()?
        .to_str()
        .ok()?
        .rsplit(',')
        .next()?
        .trim()
        .parse()
        .ok()
        .map(|ip: IpAddr| ip.to_canonical())
}

impl FromRequestParts<AppState> for Client {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Client, Self::Rejection> {
        let proxy = state
            .config
            .client_ip_header
            .as_deref()
            .and_then(|name| forwarded(&parts.headers, name));
        let socket = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|info| info.0.ip());
        Ok(Client {
            ip: proxy.or(socket.map(|ip| ip.to_canonical())),
            user_agent: parts
                .headers
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .map(|ua| ua.chars().take(200).collect()),
        })
    }
}

impl FromRequestParts<AppState> for Session {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Session, AppError> {
        let Credential { token, from_cookie } =
            credential(&parts.headers, &state.config).ok_or_else(AppError::unauthenticated)?;
        let hash = token_hash(token);
        let mut conn = state.db.acquire().await?;
        let found = auth::session_by_token(&mut conn, &state.config, &hash).await?;
        if let Some(found) = found {
            let writes = !matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS);
            if from_cookie && writes {
                same_site_browser(&parts.headers, &state.config)?;
            }
            if found.kind == "mcp" && parts.extensions.get::<ViaMcp>().is_none() {
                return Err(AppError::unauthenticated());
            }
            // A phone session is the person's own app, as wide as a browser's.
            let on_device = !matches!(found.kind.as_str(), "sign_in" | "phone");
            if on_device && !device_may(&parts.method, parts.uri.path()) {
                return Err(AppError::device_cannot());
            }
            if found.kind == "phone" && !found.access_used {
                auth::mark_access_used(&mut conn, &hash).await?;
            }
            if is_use(parts) && auth::touch_due(found.last_seen_at) {
                auth::touch_session(&mut conn, &hash).await?;
            }
            let mut user = found.user;
            user.session_id = Some(found.session_id);
            user.session_in_cookie = from_cookie;
            user.on_device = on_device;
            if state.config.require_staff_mfa && !may_skip_enrolment(parts) {
                if auth::must_enrol(&mut conn, &state.config, &user).await? {
                    return Err(AppError::enrol_first());
                }
            }
            return Ok(Session(user));
        }
        let chat = auth::chat_by_token(&mut conn, &hash).await?;
        let Some(ChatIdentity { mut user, org_id }) = chat else {
            return Err(AppError::unauthenticated());
        };
        if parts.method != Method::GET && parts.method != Method::HEAD {
            return Err(AppError::forbidden(CHAT_MAY_ONLY_PROPOSE));
        }
        user.chat_org = Some(org_id);
        Ok(Session(user))
    }
}

/// Whether this request shows a person is there: an open tab waiting for news is not, and
/// neither is what an app refreshes on its own.
fn is_use(parts: &Parts) -> bool {
    let waiting = parts.uri.path().ends_with("/changes")
        || parts
            .uri
            .query()
            .is_some_and(|q| q.split('&').any(|pair| pair.starts_with("wait=")));
    !waiting && !parts.headers.contains_key(IDLE_HEADER)
}

/// Whether a terminal's device session, or an MCP client's, may make this request: everything
/// its person may, but nothing that would let a stolen copy outlive its discovery or lock the
/// owner out: the account's own security, approving another terminal or MCP client, and what
/// adds a person, a runner or a credential to an org.
pub fn device_may(method: &Method, path: &str) -> bool {
    let path = path.strip_prefix("/api/v1").unwrap_or(path);
    let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
    let own_security = matches!(
        segments.as_slice(),
        [
            "me",
            "password" | "sessions" | "auth-events" | "mfa" | "pairings",
            ..
        ] | ["auth", "device", _, ..]
            | ["auth", "oauth", "requests", ..]
    );
    let grants_access = *method == Method::POST
        && matches!(
            segments.as_slice(),
            ["orgs", _, "members"]
                | ["orgs", _, "runners"]
                | ["orgs", _, "runners", _, "token"]
                | ["orgs", _, "webhook-secret" | "handoff-secret", _]
                | ["orgs", _, "github", "connect"]
        );
    !own_security && !grants_access
}

/// What a person who must enrol can still reach: their own account, and the org list the
/// apps need to start.
fn may_skip_enrolment(parts: &Parts) -> bool {
    let path = parts.uri.path();
    let path = path.strip_prefix("/api/v1").unwrap_or(path);
    path == "/me" || path.starts_with("/me/") || (path == "/orgs" && parts.method == Method::GET)
}

impl FromRequestParts<AppState> for ChatTurnAuth {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<ChatTurnAuth, AppError> {
        let token = bearer(&parts.headers)
            .ok_or_else(AppError::unauthenticated)?
            .to_owned();
        let Path(id) = Path::<Uuid>::from_request_parts(parts, state)
            .await
            .map_err(|_| AppError::not_found("no such chat turn"))?;
        let mut conn = state.db.acquire().await?;
        crate::chat::leased_turn(&mut conn, id, &token, false)
            .await
            .map(ChatTurnAuth)
    }
}

impl FromRequestParts<AppState> for RunnerAuth {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<RunnerAuth, AppError> {
        let token = bearer(&parts.headers).ok_or_else(AppError::unauthenticated)?;
        let mut conn = state.db.acquire().await?;
        let runner = auth::runner_by_token(&mut conn, token).await?;
        runner.map(RunnerAuth).ok_or_else(AppError::unauthenticated)
    }
}

/// The leased job `job_id` whose token the caller holds; locked for the transaction.
pub async fn leased_job(
    conn: &mut PgConnection,
    job_id: Uuid,
    headers: &HeaderMap,
) -> AppResult<JobRow> {
    let token = bearer(headers).ok_or_else(AppError::unauthenticated)?;
    let job = auth::leased_job_by_token(conn, job_id, token).await?;
    job.ok_or_else(AppError::unauthenticated)
}

/// Ends the session the request presented, if any, and answers whose it was.
pub async fn end_presented_session(
    conn: &mut PgConnection,
    headers: &HeaderMap,
    config: &Config,
) -> AppResult<Option<Uuid>> {
    let Some(Credential { token, from_cookie }) = credential(headers, config) else {
        return Ok(None);
    };
    if from_cookie {
        same_site_browser(headers, config)?;
    }
    auth::end_session_by_token(conn, token).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::auth::session_cookie;
    use axum::http::HeaderValue;

    fn config(public_url: Option<&str>) -> Config {
        let mut config = Config::for_tests("/nowhere".into());
        config.public_url = public_url.map(str::to_owned);
        config
    }

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut out = HeaderMap::new();
        for (name, value) in pairs {
            out.insert(*name, HeaderValue::from_static(value));
        }
        out
    }

    #[test]
    fn the_cookie_is_out_of_reach_of_scripts_and_other_sites() {
        let https = config(Some("https://board.example"));
        assert_eq!(
            session_cookie(&https, "t", 60),
            "__Host-thrum_session=t; Path=/; Max-Age=60; HttpOnly; SameSite=Strict; Secure"
        );
        // An unconfigured board assumes HTTPS: the failure is a missing cookie, not a leak.
        assert!(session_cookie(&config(None), "t", 60).ends_with("; Secure"));
        assert_eq!(
            session_cookie(&config(Some("http://localhost:8080")), "t", 60),
            "thrum_session=t; Path=/; Max-Age=60; HttpOnly; SameSite=Strict"
        );
    }

    #[test]
    fn a_cookie_is_read_by_its_exact_name() {
        let c = config(Some("https://board.example"));
        let sent = headers(&[("cookie", "a=1; __Host-thrum_session=tok; b=2")]);
        assert_eq!(cookie(&sent, &c), Some("tok"));
        let other = headers(&[("cookie", "thrum_session=tok")]);
        assert_eq!(cookie(&other, &c), None);
    }

    #[test]
    fn a_bearer_token_wins_and_needs_no_csrf_check() {
        let c = config(None);
        let sent = headers(&[
            ("authorization", "Bearer abc"),
            ("cookie", "__Host-thrum_session=tok"),
        ]);
        let found = credential(&sent, &c).unwrap();
        assert_eq!(found.token, "abc");
        assert!(!found.from_cookie);
    }

    #[test]
    fn only_the_boards_own_pages_may_write_with_the_cookie() {
        let c = config(Some("https://board.example"));
        let good = [
            (CSRF_HEADER, "1"),
            ("origin", "https://board.example"),
            ("sec-fetch-site", "same-origin"),
        ];
        assert!(same_site_browser(&headers(&good), &c).is_ok());
        for bad in [
            vec![("origin", "https://board.example")],
            vec![(CSRF_HEADER, "1")],
            vec![(CSRF_HEADER, "1"), ("origin", "https://evil.example")],
            vec![(CSRF_HEADER, "1"), ("origin", "null")],
            vec![
                (CSRF_HEADER, "1"),
                ("origin", "https://board.example"),
                ("sec-fetch-site", "same-site"),
            ],
        ] {
            assert!(same_site_browser(&headers(&bad), &c).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn without_a_public_url_the_origin_must_match_the_host() {
        let c = config(None);
        let sent = [
            (CSRF_HEADER, "1"),
            ("host", "localhost:5173"),
            ("origin", "http://localhost:5173"),
        ];
        assert!(same_site_browser(&headers(&sent), &c).is_ok());
        let sent = [
            (CSRF_HEADER, "1"),
            ("host", "localhost:5173"),
            ("origin", "http://localhost:9999"),
        ];
        assert!(same_site_browser(&headers(&sent), &c).is_err());
    }

    #[test]
    fn only_the_entry_the_proxy_added_counts() {
        let sent = headers(&[("x-forwarded-for", "6.6.6.6, 203.0.113.9")]);
        assert_eq!(
            forwarded(&sent, "x-forwarded-for"),
            Some("203.0.113.9".parse().unwrap())
        );
        let sent = headers(&[("x-forwarded-for", "not an address")]);
        assert_eq!(forwarded(&sent, "x-forwarded-for"), None);
    }

    #[test]
    fn an_ipv4_address_is_itself_however_it_arrives() {
        let sent = headers(&[("x-forwarded-for", "::ffff:203.0.113.9")]);
        assert_eq!(
            forwarded(&sent, "x-forwarded-for"),
            Some("203.0.113.9".parse().unwrap())
        );
    }

    #[test]
    fn with_two_header_lines_the_proxys_counts() {
        let mut sent = HeaderMap::new();
        sent.append("x-forwarded-for", HeaderValue::from_static("6.6.6.6"));
        sent.append("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        assert_eq!(
            forwarded(&sent, "x-forwarded-for"),
            Some("203.0.113.9".parse().unwrap())
        );
    }

    #[test]
    fn a_device_session_reaches_the_board_but_not_what_guards_it() {
        let may = |method: Method, path: &str| device_may(&method, path);
        for (method, path) in [
            (Method::GET, "/api/v1/me"),
            (Method::GET, "/api/v1/orgs/AC/members"),
            (Method::GET, "/api/v1/orgs/AC/runners"),
            (Method::POST, "/api/v1/items/AC-1/moves"),
            (Method::POST, "/api/v1/items/AC-1/claim"),
            (Method::PUT, "/api/v1/orgs/AC/secrets/OPENROUTER_API_KEY"),
            (Method::DELETE, "/api/v1/orgs/AC/members/1"),
            (Method::POST, "/api/v1/auth/logout"),
            (Method::PUT, "/api/v1/me/epic-board"),
        ] {
            assert!(may(method.clone(), path), "{method} {path}");
        }
        for (method, path) in [
            (Method::POST, "/api/v1/me/password"),
            (Method::GET, "/api/v1/me/sessions"),
            (Method::DELETE, "/api/v1/me/sessions"),
            (Method::DELETE, "/api/v1/me/sessions/1"),
            (Method::GET, "/api/v1/me/auth-events"),
            (Method::GET, "/api/v1/me/mfa"),
            (Method::POST, "/api/v1/me/mfa/totp/remove"),
            (Method::POST, "/api/v1/me/pairings"),
            (Method::GET, "/api/v1/me/pairings/1"),
            (Method::GET, "/api/v1/auth/device/BCDFGHJK"),
            (Method::POST, "/api/v1/auth/device/BCDFGHJK/approve"),
            (Method::POST, "/api/v1/orgs/AC/members"),
            (Method::POST, "/api/v1/orgs/AC/runners"),
            (Method::POST, "/api/v1/orgs/AC/runners/1/token"),
            (Method::POST, "/api/v1/orgs/AC/webhook-secret/reveal"),
            (Method::POST, "/api/v1/orgs/AC/handoff-secret/rotate"),
            (Method::POST, "/api/v1/orgs/AC/github/connect"),
        ] {
            assert!(!may(method.clone(), path), "{method} {path}");
        }
    }

    #[test]
    fn one_ipv6_machine_is_one_address() {
        let of = |ip: &str| Client {
            ip: Some(ip.parse().unwrap()),
            user_agent: None,
        };
        assert_eq!(
            of("2001:db8:1:2:aaaa::1").throttle_address(),
            of("2001:db8:1:2:bbbb::2").throttle_address()
        );
        assert_eq!(of("203.0.113.9").throttle_address().unwrap(), "203.0.113.9");
    }
}
