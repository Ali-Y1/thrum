//! Filing and editing items.

use super::*;

/// `org` as its key, or the only org you belong to when not named.
pub(super) async fn one_org(api: &Api, org: Option<&str>) -> anyhow::Result<String> {
    if let Some(o) = org {
        return Ok(o.to_uppercase());
    }
    let orgs = api.get("/orgs").await?;
    let keys: Vec<String> = orgs
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| o["key"].as_str().map(str::to_owned))
        .collect();
    match keys.as_slice() {
        [one] => Ok(one.clone()),
        _ => bail!("name the org with --org: you belong to {}", keys.join(", ")),
    }
}

/// File an epic (staff) in `org` (the only org you belong to when not named), in
/// `project` when the org has several, for the space named `space` (none: internal).
pub async fn new_epic(
    api: &Api,
    org: Option<&str>,
    title: &str,
    body: &str,
    project: Option<&str>,
    space: Option<&str>,
) -> anyhow::Result<Value> {
    let org = one_org(api, org).await?;
    let space_id = match space {
        Some(name) => space_named(api, &org, name).await?,
        None => None,
    };
    api.post(
        &format!("/orgs/{org}/items"),
        json!({ "title": title, "body": body, "kind": "epic", "project": project,
                "space_id": space_id }),
    )
    .await
}

/// An item to file with `thrumctl new`: a bug, a feature or a task.
#[derive(Debug, Default)]
pub struct NewItem {
    /// The org, when you belong to several.
    pub org: Option<String>,
    /// `bug`, `feature` or `task`; an epic is `thrumctl epic new`.
    pub kind: String,
    pub title: String,
    pub body: String,
    /// The project's slug, when the org has several.
    pub project: Option<String>,
    /// The space it is filed for, by name; `internal` or none: no space (staff only).
    pub space: Option<String>,
    /// `urgent`, `high`, `normal` or `low` (staff only).
    pub priority: Option<String>,
    /// Staff only.
    pub labels: Vec<String>,
    /// What the reporter adds beside the body: a page, a booking reference.
    pub context: BTreeMap<String, String>,
    /// Screenshots and other files; they open the conversation.
    pub files: Vec<PathBuf>,
    /// Driven from this session from the start (staff only): no runner takes its
    /// jobs, its triage included.
    pub drive: bool,
}

/// File a bug, a feature or a task in `item.org` (the only org you belong to when not named).
/// Intake starts on it as on any item filed in the apps.
pub async fn new_item(api: &Api, item: &NewItem) -> anyhow::Result<Value> {
    let kind = item.kind.trim().to_lowercase();
    match kind.as_str() {
        "bug" | "feature" | "task" => {}
        "epic" => bail!("an epic is filed with `thrumctl epic new`"),
        other => bail!("{other:?} is not a kind: bug, feature or task"),
    }
    let org = one_org(api, item.org.as_deref()).await?;
    let mut body = json!({ "title": item.title, "body": item.body, "kind": kind });
    if let Some(project) = &item.project {
        body["project"] = json!(project.trim());
    }
    if let Some(name) = &item.space {
        body["space_id"] = json!(space_named(api, &org, name).await?);
    }
    if let Some(priority) = &item.priority {
        body["priority"] = json!(priority.trim().to_lowercase());
    }
    if !item.labels.is_empty() {
        body["labels"] = json!(item.labels);
    }
    if !item.context.is_empty() {
        body["context"] = json!(item.context);
    }
    if item.drive {
        body["drive"] = json!(true);
    }
    if !item.files.is_empty() {
        let mut refs = Vec::new();
        for f in &item.files {
            refs.push(api.upload(&org, f).await?);
        }
        body["files"] = json!(refs);
    }
    api.post(&format!("/orgs/{org}/items"), body).await
}

/// What `thrumctl edit` changes on an item; a contract field left out keeps its text.
#[derive(Debug, Default)]
pub struct ItemEdit {
    /// The project to move it (with its parts) to, by slug.
    pub project: Option<String>,
    pub directive: Option<String>,
    pub context: Option<String>,
    pub verification: Option<String>,
}

impl ItemEdit {
    pub(super) fn touches_contract(&self) -> bool {
        self.directive.is_some() || self.context.is_some() || self.verification.is_some()
    }
}

/// Edit `key` (staff): move it to another project, and replace its contract's directive,
/// context or verification. Every problem found before a write is reported at once, and
/// nothing is written then. Answers the item as it ends.
pub async fn edit_item(api: &Api, key: &str, edit: &ItemEdit) -> anyhow::Result<Value> {
    if edit.project.is_none() && !edit.touches_contract() {
        bail!("nothing to change: give --project, or a contract field");
    }
    let mut contract = None;
    if edit.touches_contract() {
        let item = api.get(&format!("/items/{key}")).await?;
        let current = &item["contract"];
        let mut missing = Vec::new();
        let mut field = |name: &str, given: &Option<String>| match given {
            Some(text) => text.clone(),
            None => match current[name].as_str() {
                Some(text) => text.to_owned(),
                None => {
                    missing.push(format!("--{name}-file"));
                    String::new()
                }
            },
        };
        let next = json!({
            "directive": field("directive", &edit.directive),
            "context": field("context", &edit.context),
            "verification": field("verification", &edit.verification),
        });
        if !missing.is_empty() {
            bail!(
                "{key} has no contract yet: give {} too",
                missing.join(" and ")
            );
        }
        contract = Some(next);
    }
    let mut item = Value::Null;
    if let Some(project) = &edit.project {
        item = api
            .patch(
                &format!("/items/{key}"),
                json!({ "project": project.trim() }),
            )
            .await?;
    }
    if let Some(contract) = contract {
        item = api.put(&format!("/items/{key}/contract"), contract).await?;
    }
    Ok(item)
}

/// The id of the space of `org` called `name` (any case); `internal` is no space at all. The API
/// addresses spaces by id, `thrumctl` by name.
pub async fn space_named(api: &Api, org: &str, name: &str) -> anyhow::Result<Option<String>> {
    let name = name.trim();
    if name.eq_ignore_ascii_case("internal") {
        return Ok(None);
    }
    let spaces = api.get(&format!("/orgs/{org}/spaces")).await?;
    let all: Vec<&Value> = spaces.as_array().into_iter().flatten().collect();
    match all.iter().find(|s| {
        s["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
    }) {
        Some(s) => Ok(s["id"].as_str().map(str::to_owned)),
        None => bail!(
            "{org} has no space {name:?}; its spaces: {}",
            if all.is_empty() {
                "none".to_owned()
            } else {
                all.iter()
                    .filter_map(|s| s["name"].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ),
    }
}

/// Move `key` to the space called `space`, or make it internal with `internal` (staff); its parts follow it. Answers the item.
pub async fn set_space(
    api: &Api,
    key: &str,
    space: &str,
    reason: Option<&str>,
) -> anyhow::Result<Value> {
    let org = key
        .split_once('-')
        .map(|(o, _)| o)
        .ok_or_else(|| anyhow::anyhow!("{key} is not an item key"))?;
    let space_id = space_named(api, org, space).await?;
    let mut body = json!({ "space_id": space_id });
    if let Some(reason) = reason {
        body["reason"] = json!(reason);
    }
    api.put(&format!("/items/{key}/space"), body).await
}

/// Set how soon `key` is worked on: `urgent`, `high`, `normal` or `low`.
pub async fn set_priority(
    api: &Api,
    key: &str,
    priority: &str,
    reason: Option<&str>,
) -> anyhow::Result<Value> {
    let mut body = json!({ "priority": priority.trim().to_lowercase() });
    if let Some(reason) = reason {
        body["reason"] = json!(reason);
    }
    api.put(&format!("/items/{key}/priority"), body).await
}

/// The org's projects, one per line: slug and name.
pub async fn projects(api: &Api, org: &str) -> anyhow::Result<String> {
    let list = api.get(&format!("/orgs/{org}/projects")).await?;
    let mut o = String::new();
    for p in list.as_array().into_iter().flatten() {
        let _ = writeln!(
            o,
            "- {}: {}",
            p["slug"].as_str().unwrap_or("?"),
            p["name"].as_str().unwrap_or("")
        );
    }
    if o.is_empty() {
        o.push_str("No projects.\n");
    }
    Ok(o)
}

/// Split `+money -refunds gdpr` into the labels to add and to remove: a bare word adds.
pub fn label_changes(changes: &[String]) -> (Vec<String>, Vec<String>) {
    let mut add = Vec::new();
    let mut remove = Vec::new();
    for c in changes {
        match c.strip_prefix('-') {
            Some(l) => remove.push(l.to_owned()),
            None => add.push(c.strip_prefix('+').unwrap_or(c).to_owned()),
        }
    }
    (add, remove)
}

/// Add and remove `key`'s labels in one change.
pub async fn change_labels(api: &Api, key: &str, changes: &[String]) -> anyhow::Result<Value> {
    let (add, remove) = label_changes(changes);
    api.post(
        &format!("/items/{key}/labels"),
        json!({ "add": add, "remove": remove }),
    )
    .await
}
