//! A product's *Report a problem* button: a signed report becomes an item, filed by its
//! reporter, who gets a one-time code to open it in the app.

use crate::store::{self};
use std::collections::BTreeMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use thrum_protocol::ItemKind;
use uuid::Uuid;

use super::orgs::create_user;
use crate::AppState;
use crate::board::engine::{self, Actor, NewItem};
use crate::db::{self, Role};
use crate::error::{AppError, AppResult};
use crate::identity::secrets::{new_token, signature_matches, token_hash};

const CLOCK_SKEW_MINUTES: i64 = 5;
const LOGIN_CODE_MINUTES: i32 = 15;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    report_id: String,
    issued_at: DateTime<Utc>,
    reporter: Reporter,
    /// The space the reporter belongs to. `client` is its old name, still
    /// read for one release so products that send it keep working; deprecated.
    #[serde(alias = "client")]
    space: Space,
    /// The project's slug; optional when the org has exactly one.
    #[serde(default)]
    project: Option<String>,
    item: ReportedItem,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reporter {
    #[allow(dead_code)]
    external_id: String,
    email: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Space {
    external_id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportedItem {
    title: String,
    #[serde(default)]
    body: String,
    kind: ItemKind,
    #[serde(default)]
    context: BTreeMap<String, String>,
}

pub async fn report(
    State(state): State<AppState>,
    Path(key): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Json<Value>> {
    let mut tx = state.db.begin().await?;
    let org = db::org_by_key(&mut tx, &key)
        .await?
        .ok_or_else(|| AppError::not_found("no such org"))?;
    // Deprecated: a product made before the rename signs with X-Cairn-Signature, read for
    // one release.
    let signature = headers
        .get("x-thrum-signature")
        .or_else(|| headers.get("x-cairn-signature"))
        .and_then(|v| v.to_str().ok());
    if !signature_matches(&org.handoff_secret, &body, signature) {
        return Err(AppError {
            message: "the report signature does not match".to_owned(),
            ..AppError::unauthenticated()
        });
    }
    let report: Report = serde_json::from_slice(&body)
        .map_err(|e| AppError::invalid("not a report", vec![e.to_string()]))?;
    if (Utc::now() - report.issued_at).abs() > Duration::minutes(CLOCK_SKEW_MINUTES) {
        return Err(AppError::invalid(
            "issued_at is more than five minutes off",
            Vec::new(),
        ));
    }
    if report.report_id.trim().is_empty() || !report.reporter.email.contains('@') {
        return Err(AppError::invalid(
            "a report needs a report_id and the reporter's email",
            Vec::new(),
        ));
    }

    let earlier: Option<Uuid> =
        store::handoff::earlier_report(&mut *tx, org.id, &report.report_id).await?;

    let space_id: Uuid =
        match store::handoff::space_by_external_id(&mut *tx, org.id, &report.space.external_id)
            .await?
        {
            Some(id) => id,
            None => {
                store::handoff::create_space(
                    &mut *tx,
                    Uuid::new_v4(),
                    org.id,
                    report.space.name.trim(),
                    &report.space.external_id,
                )
                .await?
            }
        };

    let email = report.reporter.email.trim().to_lowercase();
    let user_id: Uuid = match store::handoff::user_by_email(&mut *tx, &email).await? {
        Some(id) => id,
        None => create_user(&mut tx, &email, report.reporter.name.trim(), None, false).await?,
    };
    let membership: Option<(String, Option<Uuid>)> =
        store::handoff::membership(&mut *tx, org.id, user_id).await?;
    let role = match membership {
        None => {
            store::handoff::add_reporter(&mut *tx, org.id, user_id, space_id).await?;
            Role::Reporter
        }
        Some((role, space)) => {
            let role: Role = db::from_text(&role)?;
            if role != Role::Staff && space != Some(space_id) {
                return Err(AppError::conflict(
                    "the reporter belongs to another space in this org",
                ));
            }
            role
        }
    };

    let mut filed = None;
    let item_key = match earlier {
        Some(item_id) => db::item_by_id(&mut tx, item_id, false).await?.key,
        None => {
            let project =
                db::project_for_filing(&mut tx, org.id, report.project.as_deref()).await?;
            let item = engine::file_item(
                &mut tx,
                &org,
                &project,
                Some(space_id),
                Some(user_id),
                Actor::person(role.actor(), user_id),
                NewItem {
                    title: report.item.title,
                    body: report.item.body,
                    kind: report.item.kind,
                    context: report.item.context,
                    files: Vec::new(),
                    follows_up: None,
                },
            )
            .await?;
            store::handoff::record_report(&mut *tx, org.id, &report.report_id, item.id).await?;
            filed = Some(item.id);
            item.key
        }
    };

    // A product vouches for its own reporters, never for the board's staff.
    let code = if crate::identity::auth::may_sign_in_by_code(&mut tx, user_id, org.id).await? {
        let code = new_token();
        store::handoff::create_login_code(
            &mut *tx,
            token_hash(&code),
            user_id,
            org.id,
            LOGIN_CODE_MINUTES,
        )
        .await?;
        Some(code)
    } else {
        None
    };
    tx.commit().await?;
    if let Some(id) = filed {
        crate::triage::sort::spawn(&state, id);
        crate::triage::embeddings::spawn(&state, id);
    }
    let url = state.config.public_url.as_ref().map(|base| match &code {
        Some(code) => format!("{base}/#/exchange?code={code}&item={item_key}"),
        None => format!("{base}/#/items/{item_key}"),
    });
    Ok(Json(
        json!({ "key": item_key, "login_code": code, "url": url }),
    ))
}
