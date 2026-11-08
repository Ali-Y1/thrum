//! Connections.

use super::*;

/// The org's connections, one a line: name, kind, health, who may use it.
pub async fn connections(api: &Api, org: &str) -> anyhow::Result<String> {
    let list = api.get(&format!("/orgs/{org}/connections")).await?;
    Ok(connections_text(org, &list))
}

/// Who a connection is granted to, in words: station kinds, chat roles, routines.
pub(super) fn granted(c: &Value) -> String {
    let mut who: Vec<String> = c["body"]["grants"]["stations"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|g| g["station"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if let Some(roles) = c["body"]["grants"]["chat"]["roles"].as_array() {
        let roles: Vec<&str> = roles.iter().filter_map(Value::as_str).collect();
        if !roles.is_empty() {
            who.push(format!("chat ({})", roles.join(", ")));
        }
    }
    if let Some(r) = c["routines"].as_array() {
        who.extend(
            r.iter()
                .filter_map(Value::as_str)
                .map(|n| format!("routine {n}")),
        );
    }
    if who.is_empty() {
        "nobody yet".to_owned()
    } else {
        who.join(", ")
    }
}

pub fn connections_text(org: &str, list: &Value) -> String {
    let rows = list.as_array().cloned().unwrap_or_default();
    let mut out = String::new();
    if rows.is_empty() {
        let _ = writeln!(
            out,
            "{org} has no connections: `thrumctl connection set {org} NAME FILE` adds one."
        );
    }
    for c in rows {
        let _ = writeln!(
            out,
            "{:<20} {:<5} {:<8}{} used by {}",
            c["name"].as_str().unwrap_or("?"),
            c["kind"].as_str().unwrap_or("?"),
            c["health"].as_str().unwrap_or("?"),
            if c["enabled"] == true { "" } else { " (off)" },
            granted(&c),
        );
    }
    out
}

/// One connection: what it reaches, its check, its tools and who may use them.
pub async fn connection_show(api: &Api, org: &str, name: &str) -> anyhow::Result<String> {
    let c = api.get(&format!("/orgs/{org}/connections/{name}")).await?;
    Ok(connection_text(&c))
}

pub fn connection_text(c: &Value) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} — {} ({}, {})",
        c["name"].as_str().unwrap_or("?"),
        c["title"].as_str().unwrap_or("?"),
        c["kind"].as_str().unwrap_or("?"),
        if c["enabled"] == true { "on" } else { "off" },
    );
    let _ = writeln!(
        out,
        "Health: {}{}",
        c["health"].as_str().unwrap_or("?"),
        c["health_message"]
            .as_str()
            .map(|m| format!(" ({m})"))
            .unwrap_or_default()
    );
    let _ = writeln!(out, "Used by: {}", granted(c));
    if let Some(tools) = c["tools"].as_array() {
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        let _ = writeln!(out, "Tools: {}", names.join(", "));
    }
    let _ = writeln!(
        out,
        "\n{}",
        serde_json::to_string_pretty(&c["body"]).unwrap_or_default()
    );
    out
}

pub async fn connection_set(
    api: &Api,
    org: &str,
    name: &str,
    body: Value,
) -> anyhow::Result<Value> {
    api.put(&format!("/orgs/{org}/connections/{name}"), body)
        .await
}

pub async fn connection_delete(api: &Api, org: &str, name: &str) -> anyhow::Result<()> {
    api.delete(&format!("/orgs/{org}/connections/{name}"), json!({}))
        .await?;
    Ok(())
}

/// Check it now: its health and the tools it offers.
pub async fn connection_check(api: &Api, org: &str, name: &str) -> anyhow::Result<Value> {
    api.post(&format!("/orgs/{org}/connections/{name}/check"), json!({}))
        .await
}
