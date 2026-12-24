//! GitHub webhooks move items: a pull request ready for review takes its item to
//! Review, back to draft to Build, a merge to Test; a published release links what its commits
//! contain and closes what waits in Ship for it ([`crate::board::releases`]).
//! A merged part's stacked pull request is retargeted, and a push makes the parts stacked on
//! it behind ([`crate::integrations::forge`]).

use crate::store::{self};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use thrum_lifecycle::State as ItemState;
use thrum_protocol::LinkKind;

use crate::AppState;
use crate::board::engine::{self, ForgeAsk};
use crate::board::releases::{self, Release};
use crate::error::{AppError, AppResult};
use crate::identity::secrets::signature_matches;
use crate::{board::parts, db};

/// What one webhook asks, before it is applied to the items it names.
struct Ask {
    event: String,
    /// What it asks of the items; nothing for a push to a draft.
    ask: Option<ForgeAsk>,
    /// New commits: the parts stacked on the items' parts are behind.
    pushed: bool,
    keys_from: Vec<String>,
    link: Option<(LinkKind, String, Option<String>)>,
    /// A closed pull request: merged as this commit (`Some(sha)`), or not merged (`None`).
    merge: Option<Option<String>>,
    /// The pull request's head commit, when the event names it.
    head: Option<String>,
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

fn read(event: &str, p: &Value) -> Option<Ask> {
    match event {
        "pull_request" => {
            let pr = &p["pull_request"];
            let action = s(&p["action"]);
            let draft = pr["draft"].as_bool().unwrap_or(false);
            let merged = pr["merged"].as_bool().unwrap_or(false);
            let ask = match action.as_str() {
                "opened" | "reopened" | "ready_for_review" if !draft => {
                    Some(ForgeAsk::Reach(ItemState::Review))
                }
                "synchronize" if !draft => Some(ForgeAsk::Rerun),
                "synchronize" => None,
                "converted_to_draft" => Some(ForgeAsk::BackToWork),
                "closed" if merged => Some(ForgeAsk::Reach(ItemState::Test)),
                "closed" => Some(ForgeAsk::BackToWork),
                _ => return None,
            };
            Some(Ask {
                event: format!("pull_request.{action}"),
                ask,
                pushed: action == "synchronize",
                keys_from: vec![s(&pr["head"]["ref"]), s(&pr["title"])],
                link: Some((
                    LinkKind::PullRequest,
                    s(&pr["html_url"]),
                    Some(s(&pr["title"])),
                )),
                // A merge whose commit the event does not carry is looked up at the release.
                merge: match (action.as_str(), merged, s(&pr["merge_commit_sha"])) {
                    ("closed", true, sha) if !sha.is_empty() => Some(Some(sha)),
                    ("closed", false, _) => Some(None),
                    _ => None,
                },
                head: Some(s(&pr["head"]["sha"])).filter(|h| !h.is_empty()),
            })
        }
        _ => None,
    }
}

/// A published release, which carries no keys the board reads: its commits say what it
/// contains.
fn release_of(p: &Value) -> Option<Release> {
    if s(&p["action"]) != "published" {
        return None;
    }
    let r = &p["release"];
    Some(Release {
        repository: s(&p["repository"]["full_name"]),
        tag: s(&r["tag_name"]),
        url: s(&r["html_url"]),
        published_at: r["published_at"]
            .as_str()
            .and_then(|t| t.parse::<DateTime<Utc>>().ok()),
    })
}

fn bad_signature() -> AppError {
    AppError {
        message: "the webhook signature does not match".to_owned(),
        ..AppError::unauthenticated()
    }
}

fn event_of(headers: &HeaderMap) -> String {
    headers
        .get("x-github-event")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

/// An org's own webhook, signed with its webhook secret.
pub async fn github(
    State(state): State<AppState>,
    Path(key): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Json<Value>> {
    let org = {
        let mut conn = state.db.acquire().await?;
        db::org_by_key(&mut conn, &key)
            .await?
            .ok_or_else(|| AppError::not_found("no such org"))?
    };
    let signature = headers
        .get("x-hub-signature-256")
        .and_then(|v| v.to_str().ok());
    if !signature_matches(&org.webhook_secret, &body, signature) {
        return Err(bad_signature());
    }
    let payload: Value = serde_json::from_slice(&body)
        .map_err(|e| AppError::bad_request(format!("not JSON: {e}")))?;
    deliver(&state, &org, &event_of(&headers), &payload).await
}

/// The GitHub App's webhook: one endpoint for every installation, signed with the
/// app's webhook secret and routed to the org that connected the installation. Installation
/// events keep the board's record of it; every other event is handled as the org's own
/// webhook would.
pub async fn github_app(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Json<Value>> {
    let payload: Value = serde_json::from_slice(&body)
        .map_err(|e| AppError::bad_request(format!("not JSON: {e}")))?;
    let installation_id = payload["installation"]["id"].as_i64();
    let org_id: Option<uuid::Uuid> = match installation_id {
        Some(id) => store::forge::org_of_installation(&state.db, id).await?,
        None => None,
    };
    // The org's app settings when it has its own, else the host's: unverified, the payload
    // only chooses which secret checks it.
    let secret = crate::integrations::github_app::app(&state, org_id)
        .await
        .app()
        .map(|a| a.webhook_secret);
    let signature = headers
        .get("x-hub-signature-256")
        .and_then(|v| v.to_str().ok());
    if !secret.is_some_and(|s| signature_matches(&s, &body, signature)) {
        return Err(bad_signature());
    }
    let event = event_of(&headers);
    let (Some(installation_id), Some(org_id)) = (installation_id, org_id) else {
        // Installed, but not yet connected (the setup callback does that), or a ping.
        return Ok(Json(json!({
            "event": event, "items": [],
            "ignored": "no org of this board connected this installation",
        })));
    };
    let org = {
        let mut conn = state.db.acquire().await?;
        db::org_by_id(&mut conn, org_id).await?
    };
    match event.as_str() {
        "installation" | "installation_repositories" => {
            let changed = crate::http::github::installation_event(
                &state,
                &org,
                installation_id,
                &event,
                &payload,
            )
            .await?;
            Ok(Json(
                json!({ "event": event, "items": [], "installation": changed }),
            ))
        }
        _ => deliver(&state, &org, &event, &payload).await,
    }
}

/// Apply one GitHub event to org `org`'s items: the same for an org's webhook and the app's.
async fn deliver(
    state: &AppState,
    org: &db::OrgRow,
    event: &str,
    payload: &Value,
) -> AppResult<Json<Value>> {
    let state = state.clone();
    let event = event.to_owned();
    // A finished CI run of a pull request an item links; it may also be what the
    // board's merge waited for.
    if event == "workflow_run" {
        let answer = crate::ci::workflow_run(&state, org, payload).await?;
        crate::merge::soon_for_pull(&state, org.id, checked_pulls(payload, "workflow_run"));
        return Ok(Json(answer));
    }
    // A finished check run or suite: GitHub's required checks may let the board merge now.
    if matches!(event.as_str(), "check_run" | "check_suite") {
        let urls = checked_pulls(payload, &event);
        let answer = json!({ "event": event, "items": [], "pulls": urls });
        crate::merge::soon_for_pull(&state, org.id, urls);
        return Ok(Json(answer));
    }
    // A push to a default branch: its features are read again.
    if event == "push" {
        let read = crate::features::on_push(&state, org.id, payload).await;
        return Ok(Json(
            json!({ "event": event, "items": [], "features": read["features"] }),
        ));
    }
    let mut tx = state.db.begin().await?;
    if event == "release" {
        tx.commit().await?;
        let Some(release) = release_of(payload) else {
            return Ok(Json(json!({ "event": event, "items": [] })));
        };
        let mut answer = match releases::published(&state, org.id, &release).await {
            Ok(answer) => answer,
            Err(e) => {
                // The history sync matches it on its next read.
                tracing::warn!(url = %release.url, error = %e, "matching a release failed");
                json!({ "items": [], "ignored": format!("reading the release failed: {e}") })
            }
        };
        answer["event"] = json!("release.published");
        return Ok(Json(answer));
    }
    let Some(ask) = read(&event, payload) else {
        return Ok(Json(json!({ "event": event, "items": [] })));
    };
    let texts: Vec<&str> = ask.keys_from.iter().map(String::as_str).collect();
    let mut keys: Vec<String> = engine::keys_in(&org.key, &texts)
        .iter()
        .map(ToString::to_string)
        .collect();
    // The items that already link this pull request: a build's branch (`thrum/ac-2`) carries
    // no key the case-exact scan reads.
    if let Some((LinkKind::PullRequest, url, _)) = &ask.link {
        let linked: Vec<String> = store::forge::items_linking(&mut *tx, url, org.id).await?;
        for k in linked {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
    }
    if let (Some(merge), Some((_, url, _))) = (&ask.merge, &ask.link) {
        releases::record_merge(&mut tx, org.id, url, merge.as_deref()).await?;
        // A stack merge the board asked for has landed.
        crate::merge::landed(&mut tx, org.id, url, merge.as_deref()).await?;
    }
    // What became of its review findings is judged once it ends.
    if let Some((_, url, _)) = &ask.link {
        match ask.event.as_str() {
            "pull_request.closed" => {
                let merged = ask.ask == Some(ForgeAsk::Reach(ItemState::Test));
                crate::review_findings::pull_ended(&mut tx, org.id, url, merged).await?;
            }
            "pull_request.reopened" => {
                crate::review_findings::pull_reopened(&mut tx, org.id, url).await?;
            }
            _ => {}
        }
    }
    // The history sync keeps each pull request's head: the head this event was acted on is no
    // longer news to it, so new commits restart a Review column once, not again at the next
    // read.
    if let (Some(head), Some((_, url, _))) = (&ask.head, &ask.link) {
        store::forge::set_head_sha(&mut *tx, org.id, url, head).await?;
    }
    let mut results = Vec::new();
    for item_key in keys {
        let Some(item) = db::item_by_key(&mut tx, &item_key, true).await? else {
            continue;
        };
        // An epic's key in a branch or a title links and moves nothing.
        if item.is_epic() {
            results.push(
                json!({ "key": item.key, "ignored": "an epic runs no stations; its members do" }),
            );
            continue;
        }
        let split = parts::has_parts(&mut tx, item.id).await?;
        // A push to a draft only makes the parts stacked on it behind.
        if let Some((kind, url, title)) = ask.link.as_ref().filter(|_| ask.ask.is_some()) {
            if !url.is_empty() && !split {
                engine::link(&mut tx, item.id, *kind, url, title.as_deref()).await?;
            }
        }
        let url = ask.link.as_ref().map(|(_, u, _)| u.clone());
        let mut ignored = None;
        if let Some(a) = ask.ask {
            ignored = engine::forge_apply(&mut tx, org, &item, a).await?;
            engine::event(
                &mut tx,
                item.id,
                "forge",
                engine::Actor::forge(),
                json!({ "event": ask.event, "url": url, "ignored": ignored }),
            )
            .await?;
            if a == ForgeAsk::Reach(ItemState::Test) {
                let item = db::item_by_id(&mut tx, item.id, false).await?;
                crate::integrations::forge::after_merge(&state, &mut tx, &item).await?;
            }
        }
        if ask.pushed {
            parts::lower_changed(&mut tx, &item, url.as_deref()).await?;
        }
        results.push(json!({ "key": item.key, "ignored": ignored }));
    }
    tx.commit().await?;
    // A push, a ready pull request: the board's merge looks again.
    if let Some((LinkKind::PullRequest, url, _)) = &ask.link {
        crate::merge::soon_for_pull(&state, org.id, vec![url.clone()]);
    }
    Ok(Json(json!({ "event": event, "items": results })))
}

/// The pull requests a completed `check_run`, `check_suite` or `workflow_run` names, as links;
/// none for any other action.
fn checked_pulls(payload: &Value, key: &str) -> Vec<String> {
    if s(&payload["action"]) != "completed" {
        return Vec::new();
    }
    let base = s(&payload["repository"]["html_url"]);
    if base.is_empty() {
        return Vec::new();
    }
    payload[key]["pull_requests"]
        .as_array()
        .map(|pulls| {
            pulls
                .iter()
                .filter_map(|p| p["number"].as_u64())
                .map(|n| format!("{}/pull/{n}", base.trim_end_matches('/')))
                .collect()
        })
        .unwrap_or_default()
}
