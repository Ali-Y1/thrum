//! Staff's acts from a terminal that the app also has: ruling a duplicate, deciding the root
//! context's proposals, and where the org's jobs labelled `github` start (the dispatch).

use super::*;

/// Rule `key` a duplicate of `of`, as a triage does (staff).
pub async fn duplicate(api: &Api, key: &str, of: &str) -> anyhow::Result<Value> {
    api.put(&format!("/items/{key}/duplicate-of"), json!({ "of": of }))
        .await
}

/// What staff decide on a proposal of the org's root context.
pub enum ProposalDecision {
    /// Accept it, as drafted or with staff's own `body`.
    Accept {
        body: Option<String>,
    },
    Reject,
}

/// The org's proposals for its root context, newest first.
pub async fn context_proposals(api: &Api, org: &str) -> anyhow::Result<String> {
    let org = org.to_uppercase();
    let list = api.get(&format!("/orgs/{org}/context/proposals")).await?;
    Ok(proposals_text(&list))
}

/// Accept or reject the proposal whose id starts with `id`: what it became.
pub async fn decide_context(
    api: &Api,
    org: &str,
    id: &str,
    decision: ProposalDecision,
    note: Option<&str>,
) -> anyhow::Result<String> {
    let org = org.to_uppercase();
    let list = api.get(&format!("/orgs/{org}/context/proposals")).await?;
    let id = id.trim();
    let found: Vec<&Value> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["id"].as_str().is_some_and(|u| u.starts_with(id)))
        .collect();
    let proposal = match found.as_slice() {
        [one] => one["id"].as_str().unwrap_or_default().to_owned(),
        [] => bail!("{org} has no context proposal {id:?} (thrumctl context {org} --proposals)"),
        _ => bail!("more than one proposal of {org} starts with {id:?}; give more of its id"),
    };
    let mut body = match decision {
        ProposalDecision::Accept { body: None } => json!({ "status": "accepted" }),
        ProposalDecision::Accept { body: Some(text) } => {
            json!({ "status": "accepted", "body": text })
        }
        ProposalDecision::Reject => json!({ "status": "rejected" }),
    };
    if let Some(note) = note {
        body["note"] = json!(note);
    }
    let decided = api
        .patch(&format!("/orgs/{org}/context/proposals/{proposal}"), body)
        .await?;
    Ok(match decided["accepted_version"].as_i64() {
        Some(v) => format!(
            "Accepted{}: the org's context is now version {v}.\n",
            if decided["edited"] == true {
                " with your edit"
            } else {
                ""
            }
        ),
        None => "Rejected.\n".to_owned(),
    })
}

pub(super) fn proposals_text(list: &Value) -> String {
    let mut o = String::new();
    for p in list.as_array().into_iter().flatten() {
        let id = p["id"].as_str().unwrap_or("?");
        let _ = writeln!(
            o,
            "## {} · {} · from version {} · {}",
            &id[..id.len().min(8)],
            p["status"].as_str().unwrap_or("?"),
            p["base_version"],
            p["created_at"].as_str().unwrap_or("?")
        );
        for r in p["reasons"].as_array().into_iter().flatten() {
            let _ = writeln!(
                o,
                "- {}: {}",
                r["change"].as_str().unwrap_or(""),
                r["reason"].as_str().unwrap_or("")
            );
        }
        if p["status"] == "proposed" {
            let _ = writeln!(o, "\n{}\n", p["body"].as_str().unwrap_or("").trim_end());
        } else {
            o.push('\n');
        }
    }
    if o.is_empty() {
        o.push_str("No proposals.\n");
    }
    o
}

/// What `thrumctl dispatch` sets: every field, or nothing at all.
pub struct DispatchSet {
    pub repo: String,
    pub workflow: String,
    pub git_ref: String,
    pub token_env: String,
}

/// The org's dispatch after `set` (`Some(None)` clears it, `None` only reads it), as text.
pub async fn dispatch(
    api: &Api,
    org: &str,
    set: Option<Option<DispatchSet>>,
) -> anyhow::Result<String> {
    let org = org.to_uppercase();
    let now = match set {
        Some(Some(d)) => {
            api.put(
                &format!("/orgs/{org}/dispatch"),
                json!({ "repo": d.repo, "workflow": d.workflow, "ref": d.git_ref,
                        "token_env": d.token_env }),
            )
            .await?
        }
        Some(None) => {
            api.put(&format!("/orgs/{org}/dispatch"), Value::Null)
                .await?
        }
        None => api.get(&format!("/orgs/{org}")).await?["dispatch"].clone(),
    };
    Ok(dispatch_text(&org, &now))
}

pub(super) fn dispatch_text(org: &str, d: &Value) -> String {
    if d.is_null() {
        return format!(
            "{org} starts no workflow: jobs labelled github wait for a runner that has the label.\n"
        );
    }
    format!(
        "{org}'s jobs labelled github start {} on {} at {}, with the token {}.\n",
        d["workflow"].as_str().unwrap_or("?"),
        d["repo"].as_str().unwrap_or("?"),
        d["ref"].as_str().unwrap_or("?"),
        d["token_env"].as_str().unwrap_or("?"),
    )
}
