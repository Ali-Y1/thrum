//! Epics: their members and where they stand.

use super::*;

/// Put each of `keys` in `epic`, or move it there from another epic with `reason`. Every key
/// is tried; the ones refused are listed in the error.
pub async fn epic_add(
    api: &Api,
    epic: &str,
    keys: &[String],
    reason: Option<&str>,
) -> anyhow::Result<Vec<String>> {
    let mut added = Vec::new();
    let mut refused = Vec::new();
    for key in keys {
        let key = normalize_key(key);
        let mut body = json!({ "epic": epic });
        if let Some(reason) = reason {
            body["reason"] = json!(reason);
        }
        match api.put(&format!("/items/{key}/epic"), body).await {
            Ok(_) => added.push(key),
            Err(e) => refused.push(format!("{key}: {e}")),
        }
    }
    if !refused.is_empty() {
        let done = if added.is_empty() {
            String::new()
        } else {
            format!("added {}; ", added.join(", "))
        };
        bail!("{done}refused:\n{}", refused.join("\n"));
    }
    Ok(added)
}

/// Take `key` out of `epic`, with the reason; refused when it is not in that epic.
pub async fn epic_remove(api: &Api, epic: &str, key: &str, reason: &str) -> anyhow::Result<Value> {
    let item = api.get(&format!("/items/{key}")).await?;
    let current = item["epic"]["key"].as_str();
    if current != Some(epic) {
        bail!(
            "{key} is not in {epic}{}",
            current
                .map(|c| format!(": it is in {c}"))
                .unwrap_or_default()
        );
    }
    api.delete(&format!("/items/{key}/epic"), json!({ "reason": reason }))
        .await
}

/// The most epics one `PUT /me/epic-board` takes.
pub(super) const EPIC_BOARD_KEYS: usize = 200;

/// The body of `PUT /me/epic-board`: the same choice for every key, each once.
pub fn epic_board_body(keys: &[String], in_columns: bool) -> Value {
    let choices: serde_json::Map<String, Value> = keys
        .iter()
        .map(|k| (normalize_key(k), Value::Bool(in_columns)))
        .collect();
    json!({ "in_columns": choices })
}

/// Every epic in `org`'s board list (the only org you belong to when not named): the ones
/// you read.
pub async fn org_epics(api: &Api, org: Option<&str>) -> anyhow::Result<Vec<String>> {
    let org = one_org(api, org).await?;
    let find = Find {
        kind: Some("epic".to_owned()),
        ..Find::default()
    };
    let items = api.get(&find.items_path(&org)).await?;
    let keys: Vec<String> = items
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["kind"] == "epic")
        .filter_map(|i| i["key"].as_str().map(str::to_owned))
        .collect();
    if keys.is_empty() {
        bail!("{org} has no epic you read");
    }
    Ok(keys)
}

/// Set your own board's choice for `keys`: their members in the columns, or grouped
/// on their cards. One request per 200 keys (the board's limit); the board refuses a request
/// whole when a key names no epic you read, and says which. Answers the stored choice of each
/// key, in the order given.
pub async fn set_epic_board(
    api: &Api,
    keys: &[String],
    in_columns: bool,
) -> anyhow::Result<Vec<(String, bool)>> {
    let mut keys: Vec<String> = keys.iter().map(|k| normalize_key(k)).collect();
    let mut seen = std::collections::HashSet::new();
    keys.retain(|k| seen.insert(k.clone()));
    let mut stored = Vec::new();
    for chunk in keys.chunks(EPIC_BOARD_KEYS) {
        let answer = api
            .put("/me/epic-board", epic_board_body(chunk, in_columns))
            .await?;
        stored.extend(
            chunk
                .iter()
                .filter_map(|k| Some((k.clone(), answer["in_columns"][k].as_bool()?))),
        );
    }
    Ok(stored)
}

/// The stored choices, one line per epic.
pub fn epic_board_text(stored: &[(String, bool)]) -> String {
    stored
        .iter()
        .map(|(key, in_columns)| {
            if *in_columns {
                format!("{key}: its members stand in the columns\n")
            } else {
                format!("{key}: its members are grouped on its card\n")
            }
        })
        .collect()
}
