//! Talking on an item and moving it.

use super::*;

/// Write in an item's conversation, with files.
pub async fn say(api: &Api, key: &str, body: &str, files: &[PathBuf]) -> anyhow::Result<Value> {
    let mut refs = Vec::new();
    for f in files {
        refs.push(api.upload(org_of(key), f).await?);
    }
    api.post(
        &format!("/items/{key}/messages"),
        json!({ "body": body, "files": refs }),
    )
    .await
}

/// Report a problem with `key`, in Ship or closed as done: a new bug that follows it
/// up, with files.
pub async fn follow_up(
    api: &Api,
    key: &str,
    title: &str,
    body: &str,
    files: &[PathBuf],
) -> anyhow::Result<Value> {
    let mut refs = Vec::new();
    for f in files {
        refs.push(api.upload(org_of(key), f).await?);
    }
    api.post(
        &format!("/items/{key}/follow-ups"),
        json!({ "title": title, "body": body, "files": refs }),
    )
    .await
}

pub async fn move_to(
    api: &Api,
    key: &str,
    to: &str,
    reason: Option<&str>,
) -> anyhow::Result<Value> {
    api.post(
        &format!("/items/{key}/moves"),
        json!({ "to": to, "reason": reason }),
    )
    .await
}

/// Approve what the item waits for (its plan or its spec): the move that requires it.
/// Drive `key` from this session: no runner takes its jobs, nor its parts', until
/// `release` hands it back or it lapses. Driving it again renews it.
pub async fn drive(api: &Api, key: &str, release: bool) -> anyhow::Result<Value> {
    let path = format!("/items/{key}/drive");
    if release {
        api.delete(&path, json!({})).await
    } else {
        api.post(&path, json!({})).await
    }
}

pub async fn approve(api: &Api, key: &str) -> anyhow::Result<Value> {
    let item = api.get(&format!("/items/{key}")).await?;
    let Some(m) = item["moves"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| m["requires"].as_array().is_some_and(|r| !r.is_empty()))
    else {
        bail!(
            "{key} waits for no approval in {}",
            item["state"].as_str().unwrap_or("?")
        );
    };
    if m["ready"] != true {
        bail!(
            "the {} has not passed yet: send it back or wait for it",
            m["requires"][0].as_str().unwrap_or("station")
        );
    }
    move_to(api, key, m["to"].as_str().unwrap_or_default(), None).await
}

/// Parts from a JSON file: an array of `{title, repository, tasks, after?, thinking?}`, and
/// for a split by hand an optional `pull_request` each. `after` is `[n | {part, wait}]`: a
/// bare number waits for that part to be merged, `wait` is `stack` (the default) or `merged`.
pub fn read_parts(path: &Path) -> anyhow::Result<Vec<Value>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let parts: Vec<Value> = serde_json::from_str(&text)
        .with_context(|| format!("{} is not a JSON array of parts", path.display()))?;
    Ok(parts)
}

/// A spec's parts from a parts file, in the `v3` shape (a bare number in `after` waits for a
/// merge, as in `v2`).
pub fn plan_parts(parts: Vec<Value>) -> anyhow::Result<Vec<PartPlan>> {
    parts
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            serde_json::from_value::<PartAsk>(p)
                .map(Into::into)
                .with_context(|| {
                    format!(
                        "part {}: a part is {{title, repository, tasks, after?: [n | {{part, \
                         wait}}], thinking?: {{model?, effort?}}}}",
                        i + 1
                    )
                })
        })
        .collect()
}

/// Staff split an item into parts by hand, or add parts to one already split. A part's
/// `thinking` is staff's choice for its build: the board's split takes none, so it is set on
/// each new part afterwards (`PUT /items/{part}/thinking`), uncapped as staff's always is.
pub async fn split(api: &Api, key: &str, mut parts: Vec<Value>) -> anyhow::Result<Value> {
    let mut asked = Vec::new();
    for (i, p) in parts.iter_mut().enumerate() {
        if let Some(t) = p.as_object_mut().and_then(|o| o.remove("thinking")) {
            let t: Thinking = serde_json::from_value(t)
                .with_context(|| format!("part {}: thinking is {{model?, effort?}}", i + 1))?;
            asked.push((i, t));
        }
    }
    let count = parts.len();
    let item = api
        .post(&format!("/items/{key}/parts"), json!({ "parts": parts }))
        .await?;
    if asked.is_empty() {
        return Ok(item);
    }
    let mut rows: Vec<&Value> = item["parts"].as_array().into_iter().flatten().collect();
    rows.sort_by_key(|p| p["number"].as_u64().unwrap_or(0));
    let first = rows.len().saturating_sub(count);
    for (i, t) in asked {
        let part = rows
            .get(first + i)
            .and_then(|r| r["key"].as_str())
            .context("the board did not list the new parts")?;
        think(api, part, "build", t.model.map(Some), t.effort.map(Some)).await?;
    }
    api.get(&format!("/items/{key}")).await
}

/// Staff choose what `station` runs with on `key`, uncapped: `None` leaves a half
/// as it is, `Some(None)` clears it (the step's own, or what an artifact asked, applies).
pub async fn think(
    api: &Api,
    key: &str,
    station: &str,
    model: Option<Option<String>>,
    effort: Option<Option<Effort>>,
) -> anyhow::Result<Value> {
    let mut body = serde_json::Map::new();
    body.insert("station".to_owned(), json!(station));
    if let Some(m) = model {
        body.insert("model".to_owned(), json!(m));
    }
    if let Some(e) = effort {
        body.insert("effort".to_owned(), json!(e));
    }
    api.put(&format!("/items/{key}/thinking"), Value::Object(body))
        .await
}

/// One half of `thrumctl think`: given, it is set; not given, it stays, or with `--clear`
/// it is cleared.
pub fn half<T>(given: Option<T>, clear: bool) -> Option<Option<T>> {
    match given {
        Some(v) => Some(Some(v)),
        None if clear => Some(None),
        None => None,
    }
}

/// One station's thinking on an item, as `show` prints it.
pub fn thinking_of(item: &Value, station: &str) -> Option<String> {
    let one = item["thinking"]
        .as_array()?
        .iter()
        .find(|t| t["station"] == station)?;
    thinking_lines(&json!([one])).pop()
}

/// An effort as people type it: `low`, `medium`, `high`, `xhigh` or `max`.
pub fn parse_effort(text: &str) -> anyhow::Result<Effort> {
    serde_json::from_value(Value::String(text.trim().to_lowercase()))
        .with_context(|| format!("{text:?}: an effort is low, medium, high, xhigh or max"))
}

/// `key`'s build waits until `blocker` gets to `until`: `stack` (its build passed; the part
/// builds on it), `merged`, `verified` or `released`.
pub async fn block(api: &Api, key: &str, blocker: &str, until: &str) -> anyhow::Result<Value> {
    api.post(
        &format!("/items/{key}/blockers"),
        json!({ "blocker": blocker, "until": until }),
    )
    .await
}

/// Drop the link that holds `key` for `blocker`, with the reason it no longer holds.
pub async fn unblock(api: &Api, key: &str, blocker: &str, reason: &str) -> anyhow::Result<Value> {
    api.post(
        &format!("/items/{key}/unblock"),
        json!({ "blocker": blocker, "reason": reason }),
    )
    .await
}

/// Skip a station that held the item, with the reason: the column's next one starts.
pub async fn skip(api: &Api, key: &str, station: &str, reason: &str) -> anyhow::Result<Value> {
    api.post(
        &format!("/items/{key}/skip"),
        json!({ "station": station, "reason": reason }),
    )
    .await
}
