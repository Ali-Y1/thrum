//! The HTTP surface of docs/api.md.

mod auth;
mod chat;
mod connections;
mod context;
mod decisions;
mod device;
mod embeddings;
mod error;
pub mod extract;
mod feature_map;
mod forge;
pub(crate) mod github;
mod handoff;
pub(crate) mod items;
mod mcp;
mod mfa;
mod oauth;
pub(crate) mod orgs;
mod pairing;
mod projects;
mod related;
mod review_findings;

pub use orgs::create_user;
mod routines;
mod runner;
mod saved_views;
mod secrets;
mod sort;
mod stations;

use crate::error::AppError;
use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::Response;
use axum::routing::{delete, get, patch, post, put};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::AppState;

const BODY_LIMIT: usize = 2 * 1024 * 1024;
pub const FILE_LIMIT: usize = 20 * 1024 * 1024;

/// What a browser may load for the app: only the board's own files. Inline styles and
/// WebAssembly stay allowed because the two web apps need them.
const APP_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; \
    style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; \
    connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; \
    frame-ancestors 'none'";

/// The same for the Flutter build, which draws its own text and fetches the fonts for Arabic,
/// Chinese and emoji from Google when a page needs them; without them that text is boxes. Fetched
/// as data only: nothing from there can run, and nobody can read what is sent there.
const FLUTTER_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; \
    style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; \
    connect-src 'self' https://fonts.gstatic.com; object-src 'none'; base-uri 'none'; \
    form-action 'self'; frame-ancestors 'none'";

/// The policy for the app `THRUM_APP_DIR` holds, by the file only a Flutter build has.
fn app_csp(dir: Option<&std::path::Path>) -> &'static str {
    match dir {
        Some(dir) if dir.join("flutter_bootstrap.js").exists() => FLUTTER_CSP,
        _ => APP_CSP,
    }
}

#[derive(Clone)]
struct Headers {
    csp: &'static str,
    https: bool,
}

/// The headers every answer carries. One a handler set wins: a served file's
/// `sandbox` policy is stricter than the app's.
async fn security_headers(State(ours): State<Headers>, request: Request, next: Next) -> Response {
    let api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    let mut set = |name: HeaderName, value: &'static str| {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    };
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(header::REFERRER_POLICY, "no-referrer");
    set(header::X_FRAME_OPTIONS, "DENY");
    set(
        HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    );
    set(
        HeaderName::from_static("permissions-policy"),
        "camera=(), geolocation=(), microphone=(), payment=(), usb=()",
    );
    set(header::CONTENT_SECURITY_POLICY, ours.csp);
    if api {
        set(header::CACHE_CONTROL, "no-store");
    }
    if ours.https {
        set(header::STRICT_TRANSPORT_SECURITY, "max-age=31536000");
    }
    response
}

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/auth/login", post(auth::login))
        .route("/auth/exchange", post(auth::exchange))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/mfa", post(mfa::answer))
        .route("/auth/mfa/passkey", post(mfa::passkey_challenge))
        .route("/auth/device", post(device::start))
        .route("/auth/device/token", post(device::token))
        .route("/auth/device/{code}", get(device::show))
        .route("/auth/device/{code}/approve", post(device::approve))
        .route("/auth/device/{code}/deny", post(device::deny))
        .route("/auth/refresh", post(pairing::refresh))
        .route("/auth/oauth/register", post(oauth::register))
        .route("/auth/oauth/authorize", get(oauth::authorize))
        .route("/auth/oauth/token", post(oauth::token))
        .route("/auth/oauth/requests/{id}", get(oauth::show))
        .route("/auth/oauth/requests/{id}/approve", post(oauth::approve))
        .route("/auth/oauth/requests/{id}/deny", post(oauth::deny))
        .route("/me", get(auth::me))
        .route("/me/password", post(auth::change_password))
        .route(
            "/me/sessions",
            get(auth::sessions).delete(auth::end_other_sessions),
        )
        .route("/me/sessions/{id}", delete(auth::end_session))
        .route("/me/auth-events", get(auth::auth_events))
        .route("/me/pairings", post(pairing::create))
        .route("/me/pairings/{id}", get(pairing::show))
        .route("/me/mfa", get(mfa::status))
        .route("/me/mfa/totp", post(mfa::begin_totp))
        .route("/me/mfa/totp/confirm", post(mfa::confirm_totp))
        .route("/me/mfa/totp/remove", post(mfa::remove_totp))
        .route("/me/mfa/recovery-codes", post(mfa::renew_recovery_codes))
        .route("/me/mfa/passkeys", post(mfa::add_passkey))
        .route("/me/mfa/passkeys/options", post(mfa::passkey_options))
        .route("/me/mfa/passkeys/{id}/remove", post(mfa::remove_passkey))
        .route("/me/epic-board", put(auth::put_epic_board))
        .route("/me/board", get(auth::get_board).put(auth::put_board))
        .route("/orgs", get(orgs::list).post(orgs::create))
        .route("/orgs/{key}", get(orgs::get).patch(orgs::rename))
        .route("/orgs/{key}/workflow", put(orgs::put_workflow))
        .route("/orgs/{key}/changes", get(orgs::changes))
        .route("/workflows/standard", get(orgs::standard_workflow))
        .route(
            "/orgs/{key}/files",
            post(orgs::upload).layer(DefaultBodyLimit::max(FILE_LIMIT)),
        )
        .route("/orgs/{key}/dispatch", put(orgs::put_dispatch))
        .route("/orgs/{key}/insights", get(orgs::insights))
        .route("/orgs/{key}/history/sync", post(orgs::sync_history))
        .route("/orgs/{key}/github", get(github::status))
        .route("/orgs/{key}/github/connect", post(github::connect))
        .route(
            "/orgs/{key}/github/installations/{id}",
            delete(github::disconnect),
        )
        .route("/github/setup", get(github::setup))
        .route("/github/authorized", get(github::authorized))
        .route("/orgs/{key}/stations", get(stations::list))
        .route(
            "/orgs/{key}/stations/{station}",
            get(stations::get).put(stations::put),
        )
        .route(
            "/orgs/{key}/lessons",
            get(stations::lessons).post(stations::add_lesson),
        )
        .route("/orgs/{key}/lessons/{id}", patch(stations::decide))
        .route("/orgs/{key}/decisions", get(decisions::list))
        .route("/orgs/{key}/sort", get(sort::get).put(sort::put))
        .route("/orgs/{key}/embeddings", get(embeddings::get))
        .route(
            "/orgs/{key}/context",
            get(context::get).put(context::put_org),
        )
        .route("/orgs/{key}/context/propose", post(context::propose))
        .route("/orgs/{key}/context/proposals", get(context::proposals))
        .route("/orgs/{key}/context/proposals/{id}", patch(context::decide))
        .route(
            "/orgs/{key}/projects/{slug}/context",
            put(context::put_project),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map",
            get(feature_map::get),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/entries/{entry}",
            put(feature_map::put_entry).delete(feature_map::delete_entry),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/entries/{entry}/mark",
            post(feature_map::mark),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/entries/{entry}/proposals/{field}/accept",
            post(feature_map::accept),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/entries/{entry}/proposals/{field}/dismiss",
            post(feature_map::dismiss),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/entries/{entry}/screenshot",
            get(feature_map::screenshot),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/flows/{flow}",
            put(feature_map::put_flow).delete(feature_map::delete_flow),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/flows/{flow}/proposals/{field}/accept",
            post(feature_map::accept_flow),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/flows/{flow}/proposals/{field}/dismiss",
            post(feature_map::dismiss_flow),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/features",
            get(feature_map::features),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/features/refresh",
            post(feature_map::refresh_features),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/features/{id}",
            get(feature_map::feature),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/changes",
            get(feature_map::changes),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/survey",
            put(feature_map::put_survey),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/surveys",
            get(feature_map::surveys).post(feature_map::start_survey),
        )
        .route("/feature-surveys/{id}", get(feature_map::get_survey))
        .route("/feature-upkeeps/{id}", get(feature_map::get_upkeep))
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/upkeep",
            put(feature_map::put_upkeep),
        )
        .route(
            "/orgs/{key}/projects/{slug}/feature-map/upkeeps",
            get(feature_map::upkeeps).post(feature_map::start_upkeep),
        )
        .route("/orgs/{key}/related/marks", post(related::import))
        .route("/orgs/{key}/related/eval", get(related::run))
        .route("/orgs/{key}/related/tuning", get(related::tuning))
        .route("/orgs/{key}/related/tune", post(related::tune))
        .route("/orgs/{key}/related/tunings/{id}", patch(related::decide))
        .route("/orgs/{key}/sort/tune", post(sort::tune))
        .route("/orgs/{key}/sort/proposals", get(sort::proposals))
        .route("/orgs/{key}/sort/proposals/{id}", patch(sort::decide))
        .route("/orgs/{key}/chat", get(chat::get_file).put(chat::put_file))
        .route("/orgs/{key}/chats", get(chat::list).post(chat::create))
        .route(
            "/chats/{id}",
            get(chat::get).patch(chat::rename).delete(chat::delete),
        )
        .route(
            "/chats/{id}/messages",
            get(chat::messages).post(chat::post_message),
        )
        .route("/chats/{id}/proposals/{pid}/confirm", post(chat::confirm))
        .route("/chats/{id}/proposals/{pid}/reject", post(chat::reject))
        .route("/orgs/{key}/secrets", get(secrets::list))
        .route("/orgs/{key}/secrets/rekey", post(secrets::rekey))
        .route(
            "/orgs/{key}/secrets/{name}",
            put(secrets::put).delete(secrets::delete),
        )
        .route("/orgs/{key}/events", get(secrets::events))
        .route(
            "/orgs/{key}/webhook-secret/reveal",
            post(secrets::reveal_webhook_secret),
        )
        .route(
            "/orgs/{key}/webhook-secret/rotate",
            post(secrets::rotate_webhook_secret),
        )
        .route(
            "/orgs/{key}/handoff-secret/reveal",
            post(secrets::reveal_handoff_secret),
        )
        .route(
            "/orgs/{key}/handoff-secret/rotate",
            post(secrets::rotate_handoff_secret),
        )
        .route(
            "/orgs/{key}/spaces",
            get(orgs::spaces).post(orgs::add_space),
        )
        .route("/orgs/{key}/spaces/{id}", delete(orgs::delete_space))
        .route(
            "/orgs/{key}/views",
            get(saved_views::list).post(saved_views::create),
        )
        .route(
            "/orgs/{key}/views/{id}",
            patch(saved_views::update).delete(saved_views::delete),
        )
        .route(
            "/orgs/{key}/projects",
            get(projects::list).post(projects::create),
        )
        .route(
            "/orgs/{key}/projects/{slug}",
            patch(projects::rename).delete(projects::delete),
        )
        .route(
            "/orgs/{key}/repositories/{id}",
            patch(projects::move_repository),
        )
        .route(
            "/orgs/{key}/projects/{slug}/repositories",
            get(projects::repositories).post(projects::add_repository),
        )
        .route(
            "/orgs/{key}/members",
            get(orgs::members).post(orgs::add_member),
        )
        .route("/orgs/{key}/members/{user_id}", delete(orgs::remove_member))
        .route(
            "/orgs/{key}/members/{user_id}/chat-limits",
            get(chat::get_member_limits).put(chat::put_member_limits),
        )
        .route("/orgs/{key}/attention", get(orgs::attention))
        .route(
            "/orgs/{key}/runners",
            get(orgs::runners).post(orgs::add_runner),
        )
        .route(
            "/orgs/{key}/runners/{id}",
            patch(orgs::patch_runner).delete(orgs::delete_runner),
        )
        .route(
            "/orgs/{key}/runners/{id}/token",
            post(orgs::rotate_runner_token),
        )
        .route("/orgs/{key}/items", get(items::list).post(items::create))
        .route("/orgs/{key}/search", get(items::search))
        .route("/orgs/{key}/connections", get(connections::list))
        .route(
            "/orgs/{key}/connections/{name}",
            get(connections::get)
                .put(connections::put)
                .delete(connections::delete),
        )
        .route(
            "/orgs/{key}/connections/{name}/check",
            post(connections::check),
        )
        .route("/orgs/{key}/routines", get(routines::list))
        .route(
            "/orgs/{key}/routines/{name}",
            get(routines::get)
                .put(routines::put)
                .delete(routines::delete),
        )
        .route("/orgs/{key}/routines/{name}/run", post(routines::run))
        .route("/orgs/{key}/routine-findings", get(routines::findings))
        .route("/routine-runs/{id}", get(routines::get_run))
        .route("/routine-findings/{id}/file", post(routines::file))
        .route("/routine-findings/{id}/attach", post(routines::attach))
        .route("/routine-findings/{id}/dismiss", post(routines::dismiss))
        .route("/review-findings/{id}/wrong", post(review_findings::wrong))
        .route(
            "/review-findings/{id}/restore",
            post(review_findings::restore),
        )
        .route("/items/{key}", get(items::get).patch(items::patch))
        .route("/items/{key}/moves", post(items::move_item))
        .route("/items/{key}/follow-ups", post(items::follow_up))
        .route("/items/{key}/skip", post(items::skip))
        .route("/items/{key}/priority", put(items::put_priority))
        .route("/items/{key}/duplicate-of", put(items::put_duplicate_of))
        .route("/items/{key}/labels", post(items::post_labels))
        .route("/items/{key}/related", get(items::related))
        .route(
            "/items/{key}/messages",
            get(items::messages).post(items::post_message),
        )
        .route("/items/{key}/rerun", post(items::rerun))
        .route("/items/{key}/sort", post(sort::run))
        .route("/items/{key}/claim", post(items::claim))
        .route(
            "/items/{key}/drive",
            post(items::drive).delete(items::release_drive),
        )
        .route("/items/{key}/parts", post(items::split))
        .route("/items/{key}/blockers", post(items::block))
        .route("/items/{key}/unblock", post(items::unblock))
        .route(
            "/items/{key}/messages/{id}/files/{n}",
            get(items::message_file),
        )
        .route("/items/{key}/contract", put(items::put_contract))
        .route(
            "/items/{key}/epic",
            put(items::put_epic).delete(items::delete_epic),
        )
        .route("/items/{key}/space", put(items::put_space))
        .route("/items/{key}/thinking", put(items::put_thinking))
        .route(
            "/items/{key}/decisions/{id}/answer",
            post(decisions::answer),
        )
        .route("/artifacts/{id}", get(items::artifact))
        .route("/items/{key}/features", get(feature_map::item_features))
        .route("/items/{key}/review-findings", get(review_findings::list))
        .route("/artifacts/{id}/files/{name}", get(items::artifact_file))
        .route("/runner/lease", post(runner::lease))
        .route("/runner/health", put(runner::health))
        .route("/runner/jobs/{id}/heartbeat", post(runner::heartbeat))
        .route("/runner/jobs/{id}/search", get(runner::search))
        .route("/runner/jobs/{id}/items/{key}", get(runner::read_item))
        .route("/runner/jobs/{id}/decisions", get(runner::decisions))
        .route(
            "/runner/jobs/{id}/artifacts/{artifact_id}",
            get(runner::read_artifact),
        )
        .route(
            "/runner/jobs/{id}/files",
            post(runner::upload_file).layer(DefaultBodyLimit::max(FILE_LIMIT)),
        )
        .route(
            "/runner/jobs/{id}/messages",
            get(runner::messages).post(runner::post_message),
        )
        .route(
            "/runner/jobs/{id}/messages/{message_id}/files/{n}",
            get(runner::message_file),
        )
        .route("/runner/jobs/{id}/artifact", post(runner::submit_artifact))
        .route("/runner/chat-turns/{id}/heartbeat", post(chat::heartbeat))
        .route("/runner/chat-turns/{id}/proposals", post(chat::propose))
        .route("/runner/chat-turns/{id}/reply", post(chat::reply))
        .route("/runner/tasks/{id}/heartbeat", post(runner::task_heartbeat))
        .route("/runner/tasks/{id}/verdicts", post(runner::task_verdicts))
        .route("/runner/tasks/{id}/finish", post(runner::task_finish))
        .route("/runner/tasks/{id}/report", post(runner::task_report))
        .route("/runner/tasks/{id}/catalog", post(runner::task_catalog))
        .route(
            "/runner/tasks/{id}/files",
            post(runner::task_file).layer(DefaultBodyLimit::max(FILE_LIMIT)),
        )
        .route("/runner/tasks/{id}/map", post(runner::task_map))
        .route("/runner/tasks/{id}/upkeep", post(runner::task_upkeep))
        .route("/forge/github-app", post(forge::github_app))
        .route("/forge/github/{key}", post(forge::github))
        .route("/handoff/{key}/reports", post(handoff::report))
        // An unknown API path is a 404, never the app's page.
        .fallback(|| async { AppError::not_found("no such endpoint") })
        .layer(DefaultBodyLimit::max(BODY_LIMIT));

    let mut app = Router::new()
        .nest("/api/v1", api)
        .route("/healthz", get(|| async { "ok" }))
        .route(
            "/mcp",
            post(mcp::post)
                .get(mcp::no_stream)
                .layer(DefaultBodyLimit::max(mcp::BODY_LIMIT)),
        )
        .route(
            "/.well-known/oauth-protected-resource",
            get(oauth::protected_resource),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(oauth::protected_resource),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(oauth::authorization_server),
        );
    if let Some(dir) = &state.config.app_dir {
        let index = dir.join("index.html");
        app = app.fallback_service(ServeDir::new(dir).fallback(ServeFile::new(index)));
    }
    let origins: Vec<HeaderValue> = state
        .config
        .cors_origins
        .iter()
        .filter_map(|o| o.parse().ok())
        .collect();
    if !origins.is_empty() {
        app = app.layer(
            CorsLayer::new()
                .allow_origin(origins)
                .allow_methods([
                    Method::GET,
                    Method::POST,
                    Method::PUT,
                    Method::PATCH,
                    Method::DELETE,
                ])
                // Never `X-Thrum-CSRF`: only the board's own pages may send it.
                .allow_headers([
                    header::AUTHORIZATION,
                    header::CONTENT_TYPE,
                    HeaderName::from_static(crate::http::extract::IDLE_HEADER),
                ])
                .expose_headers([header::RETRY_AFTER]),
        );
    }
    let ours = Headers {
        csp: app_csp(state.config.app_dir.as_deref()),
        https: state
            .config
            .public_url
            .as_deref()
            .is_some_and(|url| url.starts_with("https://")),
    };
    app.layer(from_fn_with_state(ours, security_headers))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_flutter_build_may_fetch_fonts_and_nothing_may_run_from_there() {
        let dir = std::env::temp_dir().join(format!("thrum-app-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(app_csp(None), APP_CSP);
        assert_eq!(app_csp(Some(&dir)), APP_CSP);
        assert!(!APP_CSP.contains("gstatic"));
        std::fs::write(dir.join("flutter_bootstrap.js"), "").unwrap();
        assert_eq!(app_csp(Some(&dir)), FLUTTER_CSP);
        assert_eq!(FLUTTER_CSP.matches("gstatic").count(), 1);
        assert!(FLUTTER_CSP.contains("connect-src 'self' https://fonts.gstatic.com;"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
