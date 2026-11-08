//! Decisions staff answer.

use super::*;

pub async fn decisions(api: &Api, org: Option<&str>, status: &str) -> anyhow::Result<String> {
    let orgs = api.get("/orgs").await?;
    let mut o = String::new();
    let mut seen = false;
    for p in orgs.as_array().into_iter().flatten() {
        let key = p["key"].as_str().unwrap_or_default();
        if org.is_some_and(|want| !want.eq_ignore_ascii_case(key)) {
            continue;
        }
        if org.is_none() && p["role"] != "staff" {
            continue;
        }
        seen = true;
        let list = api
            .get(&format!("/orgs/{key}/decisions?status={status}"))
            .await?;
        for d in list.as_array().into_iter().flatten() {
            let _ = writeln!(
                o,
                "- {} {}",
                d["item"]["key"].as_str().unwrap_or("?"),
                decision_line(d)
            );
        }
    }
    if !seen {
        bail!("no such org, or you are not staff in one");
    }
    if o.is_empty() {
        o = format!("No {status} decisions.\n");
    }
    Ok(o)
}

/// The decision of `key` that `id` names: the start of its uuid, or its key (`adr-number`);
/// an open one first when the key was asked more than once.
pub(super) fn decision_of<'a>(item: &'a Value, key: &str, id: &str) -> anyhow::Result<&'a Value> {
    let id = id.trim();
    let all: Vec<&Value> = item["decisions"].as_array().into_iter().flatten().collect();
    let found: Vec<&Value> = all
        .iter()
        .copied()
        .filter(|d| d["key"] == id || d["id"].as_str().is_some_and(|u| u.starts_with(id)))
        .collect();
    let open: Vec<&Value> = found
        .iter()
        .copied()
        .filter(|d| d["status"] == "open")
        .collect();
    match (found.as_slice(), open.as_slice()) {
        ([], _) => bail!("{key} has no decision {id:?} (thrumctl show {key} lists them)"),
        ([one], _) | (_, [one]) => Ok(one),
        _ => bail!("more than one decision of {key} matches {id:?}; give more of its id"),
    }
}

/// How staff answer with `thrumctl decide`.
#[derive(Debug, Clone, Default)]
pub struct Decide {
    /// The option, counted from 1 as `show` and `decisions` print them.
    pub choice: Option<usize>,
    pub other: Option<String>,
    pub note: Option<String>,
    /// Propose a lesson for the station that asked.
    pub lesson: bool,
}

/// Answer a decision of `key` (by the start of its id, or its key); the item afterwards.
pub async fn decide(api: &Api, key: &str, id: &str, answer: Decide) -> anyhow::Result<Value> {
    let item = api.get(&format!("/items/{key}")).await?;
    let d = decision_of(&item, key, id)?;
    let uuid = d["id"].as_str().context("a decision without an id")?;
    let mut body = serde_json::Map::new();
    match (answer.choice, answer.other) {
        (Some(0), _) => bail!("--choice counts from 1"),
        (Some(n), None) => {
            body.insert("choice".to_owned(), json!(n - 1));
        }
        (None, Some(text)) => {
            body.insert("other".to_owned(), json!(text));
        }
        _ => bail!("give exactly one of --choice and --other"),
    }
    if let Some(note) = answer.note {
        body.insert("note".to_owned(), json!(note));
    }
    if answer.lesson {
        body.insert("lesson".to_owned(), json!(true));
    }
    api.post(
        &format!("/items/{key}/decisions/{uuid}/answer"),
        Value::Object(body),
    )
    .await
}

/// Decisions a session asks, from a JSON file: an array of `{id, question, why?, options:
/// [{label, effect?, recommended?}], other?}`.
pub fn read_decisions(path: &Path) -> anyhow::Result<Vec<Decision>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| {
        format!(
            "{} is not a JSON array of decisions {{id, question, why?, options: [{{label, \
             effect?, recommended?}}], other?}}",
            path.display()
        )
    })
}

/// A review's findings from a JSON file: an array of `{severity, repository?, file,
/// line?, problem, fix}`.
pub fn read_findings(path: &Path) -> anyhow::Result<Vec<thrum_protocol::Finding>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| {
        format!(
            "{} is not a JSON array of findings {{severity: blocking|major|minor|nit, \
             repository?, file, line?, problem, fix}}",
            path.display()
        )
    })
}
