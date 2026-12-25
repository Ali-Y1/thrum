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

/// An open decision with the option its station recommends, as `decide --recommended` takes
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecommendedAnswer {
    /// The decision's uuid.
    pub id: String,
    pub question: String,
    /// The recommended option, from 0 as the answer sends it.
    pub choice: usize,
    pub label: String,
    /// What choosing it does, when the station said.
    pub effect: Option<String>,
}

/// What `thrumctl decide KEY --recommended` did, or in a dry run would do.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recommended {
    /// Answered with their recommended option, in the item's order; in a dry run, what would
    /// be.
    pub taken: Vec<RecommendedAnswer>,
    /// Open with no recommended option: a person chooses these one by one.
    pub left: Vec<Value>,
    /// No longer open when their turn came (answered or dropped meanwhile): not answered.
    pub gone: Vec<RecommendedAnswer>,
    /// The item after the last answer; as it was read when nothing was answered.
    pub item: Value,
}

/// The open decisions of `item`: those with a recommended option and that option, then those
/// without one.
pub fn recommended_of(item: &Value) -> (Vec<RecommendedAnswer>, Vec<Value>) {
    let mut with = Vec::new();
    let mut without = Vec::new();
    for d in item["decisions"].as_array().into_iter().flatten() {
        if d["status"] != "open" {
            continue;
        }
        let recommended = d["options"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .find(|(_, o)| o["recommended"] == true);
        match (recommended, d["id"].as_str()) {
            (Some((choice, option)), Some(id)) => with.push(RecommendedAnswer {
                id: id.to_owned(),
                question: d["question"].as_str().unwrap_or("").trim().to_owned(),
                choice,
                label: option["label"].as_str().unwrap_or("?").to_owned(),
                effect: option["effect"]
                    .as_str()
                    .map(str::trim)
                    .filter(|e| !e.is_empty())
                    .map(str::to_owned),
            }),
            _ => without.push(d.clone()),
        }
    }
    (with, without)
}

/// Answer every open decision of `key` that has a recommended option with that option (staff):
/// the ordinary answer, one call per decision, as whoever is signed in. One with no recommended
/// option stays open. `dry_run` answers nothing and says what would be.
pub async fn decide_recommended(
    api: &Api,
    key: &str,
    dry_run: bool,
) -> anyhow::Result<Recommended> {
    let mut item = api.get(&format!("/items/{key}")).await?;
    let (planned, left) = recommended_of(&item);
    if dry_run {
        return Ok(Recommended {
            taken: planned,
            left,
            gone: Vec::new(),
            item,
        });
    }
    let total = planned.len();
    let mut taken = Vec::new();
    let mut gone = Vec::new();
    for answer in planned {
        // An earlier answer may have run the station again, which drops its open decisions.
        let open = item["decisions"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|d| d["id"] == answer.id.as_str() && d["status"] == "open");
        if !open {
            gone.push(answer);
            continue;
        }
        item = api
            .post(
                &format!("/items/{key}/decisions/{}/answer", answer.id),
                json!({ "choice": answer.choice }),
            )
            .await
            .with_context(|| {
                format!(
                    "{} of {total} answered (they stand); the board refused the answer to {:?}",
                    taken.len(),
                    answer.question
                )
            })?;
        taken.push(answer);
    }
    Ok(Recommended {
        taken,
        left,
        gone,
        item,
    })
}

/// What `decide --recommended` did: each question → the option taken (its effect under it),
/// then the decisions left open, then where the item stands.
pub fn recommended_text(key: &str, r: &Recommended, dry_run: bool) -> String {
    let count = |n: usize| format!("{n} decision{}", if n == 1 { "" } else { "s" });
    let mut o = String::new();
    if r.taken.is_empty() {
        let _ = writeln!(
            o,
            "{key} has no open decision with a recommended option; nothing {}.",
            if dry_run { "to answer" } else { "answered" }
        );
    } else if dry_run {
        let _ = writeln!(
            o,
            "{key}: would take the recommended option of {} (a dry run: nothing answered):",
            count(r.taken.len())
        );
    } else {
        let _ = writeln!(
            o,
            "{key}: took the recommended option of {}:",
            count(r.taken.len())
        );
    }
    for a in &r.taken {
        let _ = writeln!(o, "- {} → {}", a.question, a.label);
        if let Some(effect) = &a.effect {
            let _ = writeln!(o, "  {effect}");
        }
    }
    if !r.gone.is_empty() {
        o.push_str("No longer open when their turn came, not answered:\n");
        for a in &r.gone {
            let _ = writeln!(o, "- {}", a.question);
        }
    }
    if !r.left.is_empty() {
        o.push_str("Left open, no option is recommended:\n");
        for d in &r.left {
            let _ = writeln!(o, "- {}", decision_line(d));
        }
    }
    if dry_run || r.taken.is_empty() {
        return o;
    }
    let open = r.item["decisions_open"].as_i64().unwrap_or(0);
    let queued: Vec<&str> = r.item["jobs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|j| j["station"].as_str())
        .collect();
    if open > 0 {
        let _ = writeln!(o, "{key} has {open} open decision(s) left.");
    }
    if !queued.is_empty() {
        let _ = writeln!(o, "Queued: {}.", queued.join(", "));
    }
    o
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
/// line?, locations?, problem, fix}`. A finding with a `verification` is refused: only the runner's
/// verifier sets one.
pub fn read_findings(path: &Path) -> anyhow::Result<Vec<thrum_protocol::Finding>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let findings: Vec<thrum_protocol::Finding> =
        serde_json::from_str(&text).with_context(|| {
            format!(
                "{} is not a JSON array of findings {{severity: blocking|major|minor|nit, \
             repository?, file, line?, locations?: [{{file, line?}}], problem, fix}}",
                path.display()
            )
        })?;
    if let Some(n) = findings.iter().position(|f| f.verification.is_some()) {
        anyhow::bail!(
            "{}: finding {}: only the runner's verifier sets `verification`; leave it \
             out",
            path.display(),
            n + 1
        );
    }
    Ok(findings)
}

/// A fix round's statuses from a JSON file: an array of `{finding, status:
/// fixed|not_fixed|not_applicable, reason?}`, `finding` numbering the job's
/// `last_review.findings` from 1.
pub fn read_previous_findings(path: &Path) -> anyhow::Result<Vec<thrum_protocol::PreviousFinding>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| {
        format!(
            "{} is not a JSON array of statuses {{finding, status: \
             fixed|not_fixed|not_applicable, reason?}}",
            path.display()
        )
    })
}
