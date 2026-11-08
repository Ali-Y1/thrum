//! An org's GitHub connection.

use super::*;

/// The org's GitHub connection, in words.
pub async fn github_status(api: &Api, org: &str) -> anyhow::Result<String> {
    let g = api.get(&format!("/orgs/{org}/github")).await?;
    let mut out = String::new();
    let app = &g["app"];
    if app["configured"].as_bool() == Some(true) {
        let _ = writeln!(out, "GitHub App: {}", app["slug"].as_str().unwrap_or("?"));
    } else {
        let problems: Vec<&str> = app["problems"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "GitHub App: not set up on the board{}",
            if problems.is_empty() {
                String::new()
            } else {
                format!(" ({})", problems.join("; "))
            }
        );
    }
    let _ = writeln!(
        out,
        "THRUM_GITHUB_TOKEN: {}",
        if g["token"].as_bool() == Some(true) {
            "held (used where no installation reaches)"
        } else {
            "none"
        }
    );
    let installations = g["installations"].as_array().cloned().unwrap_or_default();
    if installations.is_empty() {
        let _ = writeln!(
            out,
            "No installation connected: `thrumctl github connect {org}`."
        );
    }
    for i in installations {
        let selection = match i["repository_selection"].as_str() {
            Some("all") => "all repositories".to_owned(),
            _ => i["repositories"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default(),
        };
        let _ = writeln!(
            out,
            "installation {} on {} ({}): {}{}  connected by {} at {}",
            i["installation_id"],
            i["account_login"].as_str().unwrap_or("?"),
            i["account_type"].as_str().unwrap_or("?"),
            selection,
            if i["suspended_at"].is_null() {
                ""
            } else {
                "  SUSPENDED"
            },
            i["connected_by"].as_str().unwrap_or("?"),
            i["connected_at"].as_str().unwrap_or("?"),
        );
    }
    for r in g["repositories"].as_array().cloned().unwrap_or_default() {
        let _ = writeln!(
            out,
            "  {:<36} via {:<6} read {}{}",
            r["github_full_name"].as_str().unwrap_or("?"),
            r["via"].as_str().unwrap_or("-"),
            r["synced_at"].as_str().unwrap_or("never"),
            r["error"]
                .as_str()
                .map(|e| format!("  error: {e}"))
                .unwrap_or_default(),
        );
    }
    if let Some(w) = g["warning"].as_str() {
        let _ = writeln!(out, "{w}");
    }
    Ok(out)
}

/// The link that installs the board's GitHub App and connects it to the org, and until when it
/// holds.
pub async fn github_connect(api: &Api, org: &str) -> anyhow::Result<(String, String)> {
    let link = api
        .post(&format!("/orgs/{org}/github/connect"), json!({}))
        .await?;
    Ok((
        link["url"]
            .as_str()
            .context("the board sent no link")?
            .to_owned(),
        link["expires_at"].as_str().unwrap_or("?").to_owned(),
    ))
}

/// Forget an installation; what to do on GitHub, in words.
pub async fn github_disconnect(
    api: &Api,
    org: &str,
    installation_id: i64,
) -> anyhow::Result<String> {
    let done = api
        .delete(
            &format!("/orgs/{org}/github/installations/{installation_id}"),
            json!({}),
        )
        .await?;
    Ok(done["message"]
        .as_str()
        .unwrap_or("Disconnected.")
        .to_owned())
}
