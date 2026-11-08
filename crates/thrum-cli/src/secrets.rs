//! Org secrets and events.

use super::*;

pub(super) fn scoped(path: String, project: Option<&str>) -> String {
    match project {
        Some(slug) => format!("{path}?project={slug}"),
        None => path,
    }
}

/// The org's secrets: names, scope and who set them, never a value.
pub async fn secrets(api: &Api, org: &str) -> anyhow::Result<String> {
    let list = api.get(&format!("/orgs/{org}/secrets")).await?;
    let mut out = String::new();
    let rows = list.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        let _ = writeln!(out, "{org} keeps no secrets.");
    }
    for s in rows {
        let stations: Vec<&str> = s["stations"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "{:<28} {:<14} {}{}{}  set by {} at {}",
            s["name"].as_str().unwrap_or("?"),
            s["project"].as_str().unwrap_or("(every project)"),
            if s["board_own"].as_bool() == Some(true) {
                "the board's own".to_owned()
            } else {
                stations.join(",")
            },
            match (
                s["sessions"].as_bool() == Some(true),
                s["connections"].as_bool() == Some(true)
            ) {
                (true, true) => " +sessions +connections",
                (true, false) => " +sessions",
                (false, true) => " +connections",
                (false, false) => "",
            },
            match (s["key_matches"].as_bool(), s["opens"].as_bool()) {
                (Some(false), Some(true)) =>
                    "  (under the previous key: run `thrumctl secret rekey`)",
                (Some(false), _) => "  (sealed with a key the board does not have: set it again)",
                _ => "",
            },
            s["set_by"].as_str().unwrap_or("?"),
            s["set_at"].as_str().unwrap_or("?"),
        );
    }
    Ok(out)
}

/// Set a secret (with `value`), or change who receives it (without): `connections`, a
/// connection may name it.
#[allow(clippy::too_many_arguments)]
pub async fn set_secret(
    api: &Api,
    org: &str,
    name: &str,
    project: Option<&str>,
    stations: &[String],
    sessions: bool,
    connections: bool,
    value: Option<&str>,
) -> anyhow::Result<Value> {
    let mut body =
        json!({ "stations": stations, "sessions": sessions, "connections": connections });
    if let Some(value) = value {
        body["value"] = json!(value);
    }
    api.put(
        &scoped(format!("/orgs/{org}/secrets/{name}"), project),
        body,
    )
    .await
}

pub async fn delete_secret(
    api: &Api,
    org: &str,
    name: &str,
    project: Option<&str>,
) -> anyhow::Result<()> {
    api.delete(
        &scoped(format!("/orgs/{org}/secrets/{name}"), project),
        json!({}),
    )
    .await?;
    Ok(())
}

/// The org's webhook or handoff secret (`which`), shown once or rotated.
pub async fn org_hmac(api: &Api, org: &str, which: &str, rotate: bool) -> anyhow::Result<String> {
    let action = if rotate { "rotate" } else { "reveal" };
    let answer = api
        .post(&format!("/orgs/{org}/{which}-secret/{action}"), json!({}))
        .await?;
    Ok(answer[format!("{which}_secret")]
        .as_str()
        .context("the board sent no secret")?
        .to_owned())
}

/// Seal the org's secrets again under the board's current key; what it did, in words.
pub async fn rekey(api: &Api, org: &str) -> anyhow::Result<String> {
    let done = api
        .post(&format!("/orgs/{org}/secrets/rekey"), json!({}))
        .await?;
    let names = |key: &str| -> Vec<String> {
        done[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let (rekeyed, unreadable) = (names("rekeyed"), names("unreadable"));
    let mut out = format!(
        "{org}: {} sealed again under the current key, {} already under it.\n",
        rekeyed.len(),
        done["skipped"].as_u64().unwrap_or(0)
    );
    if !unreadable.is_empty() {
        let _ = writeln!(
            out,
            "Sealed with a key the board does not have, so left as they are: {}. Set each again.",
            unreadable.join(", ")
        );
    }
    Ok(out)
}

/// The org's audit events, newest first: secrets set, rotated, deleted, delivered.
pub async fn org_events(api: &Api, org: &str, kind: Option<&str>) -> anyhow::Result<String> {
    let path = match kind {
        Some(k) => format!("/orgs/{org}/events?kind={k}"),
        None => format!("/orgs/{org}/events"),
    };
    let list = api.get(&path).await?;
    let mut out = String::new();
    for e in list.as_array().cloned().unwrap_or_default() {
        let _ = writeln!(
            out,
            "{}  {:<24} {:<10} {}",
            e["created_at"].as_str().unwrap_or("?"),
            e["kind"].as_str().unwrap_or("?"),
            e["actor"]
                .as_str()
                .or(e["actor_kind"].as_str())
                .unwrap_or("?"),
            e["data"]
        );
    }
    Ok(out)
}
