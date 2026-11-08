//! Lessons and station definitions.

use super::*;

/// The org's lessons as text: each with its short id, station, status, text,
/// and the feedback it came from.
pub async fn lessons(
    api: &Api,
    org: &str,
    station: Option<&str>,
    status: Option<&str>,
) -> anyhow::Result<String> {
    let mut query = Vec::new();
    if let Some(s) = station {
        query.push(format!("station={s}"));
    }
    if let Some(s) = status {
        query.push(format!("status={s}"));
    }
    let path = format!(
        "/orgs/{org}/lessons{}{}",
        if query.is_empty() { "" } else { "?" },
        query.join("&")
    );
    let list = api.get(&path).await?;
    let list = list.as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        return Ok("No lessons.\n".to_owned());
    }
    let mut o = String::new();
    for l in list {
        let id = l["id"].as_str().unwrap_or("?");
        let _ = writeln!(
            o,
            "- {} [{} · {}] {}",
            &id[..id.len().min(8)],
            l["station"].as_str().unwrap_or("?"),
            l["status"].as_str().unwrap_or("?"),
            l["text"].as_str().unwrap_or("").trim()
        );
        if let (Some(key), Some(feedback)) = (l["item_key"].as_str(), l["feedback"].as_str()) {
            let _ = writeln!(o, "  from {key}: \"{}\"", feedback.trim());
        }
    }
    Ok(o)
}

/// The lesson whose id starts with `prefix`, when exactly one does.
pub(super) async fn lesson_id(api: &Api, org: &str, prefix: &str) -> anyhow::Result<String> {
    let list = api.get(&format!("/orgs/{org}/lessons")).await?;
    let ids: Vec<String> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| l["id"].as_str())
        .filter(|id| id.starts_with(prefix.trim()))
        .map(str::to_owned)
        .collect();
    match ids.as_slice() {
        [one] => Ok(one.clone()),
        [] => bail!("no lesson of {org} starts with {prefix:?}"),
        _ => bail!("more than one lesson starts with {prefix:?}; give more of its id"),
    }
}

/// Accept (with an edited text), reject or retire a lesson; `status` is active, rejected or
/// retired.
pub async fn decide_lesson(
    api: &Api,
    org: &str,
    prefix: &str,
    status: &str,
    text: Option<&str>,
) -> anyhow::Result<Value> {
    let id = lesson_id(api, org, prefix).await?;
    api.patch(
        &format!("/orgs/{org}/lessons/{id}"),
        json!({ "status": status, "text": text }),
    )
    .await
}

/// Staff write a lesson for a station themselves; it is followed from the next run.
pub async fn add_lesson(api: &Api, org: &str, station: &str, text: &str) -> anyhow::Result<Value> {
    api.post(
        &format!("/orgs/{org}/lessons"),
        json!({ "station": station, "text": text }),
    )
    .await
}

/// A station's definition in the org, with its version and lessons count.
pub async fn station(api: &Api, org: &str, station: &str) -> anyhow::Result<String> {
    let s = api.get(&format!("/orgs/{org}/stations/{station}")).await?;
    let d = &s["definition"];
    Ok(format!(
        "# {station} (version {}{}) · {} active and {} proposed lessons · sent back {} times in 30 days ({} the 30 before)\n\n{}\n",
        d["version"].as_str().unwrap_or("?"),
        if d["custom"] == true {
            ", this org's"
        } else {
            ", built in"
        },
        s["active_lessons"],
        s["proposed_lessons"],
        s["sent_back_30d"],
        s["sent_back_previous_30d"],
        d["body"].as_str().unwrap_or("").trim()
    ))
}

/// Save a new version of a station's definition; `None` returns to the built-in one.
pub async fn set_station(
    api: &Api,
    org: &str,
    station: &str,
    body: Option<&str>,
) -> anyhow::Result<Value> {
    api.put(
        &format!("/orgs/{org}/stations/{station}"),
        json!({ "body": body }),
    )
    .await
}

/// Run a station again where the item stands, with feedback when sending it back.
pub async fn rerun(
    api: &Api,
    key: &str,
    station: &str,
    feedback: Option<&str>,
) -> anyhow::Result<Value> {
    api.post(
        &format!("/items/{key}/rerun"),
        json!({ "station": station, "feedback": feedback }),
    )
    .await
}
