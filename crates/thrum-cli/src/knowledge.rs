//! Root context, related items and their tuning.

use super::*;

/// The decisions of every org you are staff in (or of one), one per line with its item:
/// `status` is `open`, `answered` or `dropped`.
/// What `thrumctl context` does.
pub enum ContextChange {
    Show,
    Set(String),
    Clear,
    Propose,
}

/// The org's root context or a project's, after `change`.
pub async fn context(
    api: &Api,
    org: &str,
    project: Option<&str>,
    change: ContextChange,
) -> anyhow::Result<String> {
    let org = org.to_uppercase();
    let path = match project {
        Some(p) => format!("/orgs/{org}/projects/{p}/context"),
        None => format!("/orgs/{org}/context"),
    };
    match change {
        ContextChange::Propose => {
            api.post(&format!("/orgs/{org}/context/propose"), json!({}))
                .await?;
            return Ok(
                "The board is drafting a proposal; it waits for staff in the app.\n".to_owned(),
            );
        }
        ContextChange::Set(body) => {
            api.put(&path, json!({ "body": body })).await?;
        }
        ContextChange::Clear => {
            api.put(&path, json!({ "body": null })).await?;
        }
        ContextChange::Show => {}
    }
    let view = api.get(&format!("/orgs/{org}/context")).await?;
    let doc = match project {
        None => view["org"].clone(),
        Some(p) => view["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|x| x["slug"] == p)
            .map(|x| x["context"].clone())
            .ok_or_else(|| anyhow::anyhow!("no project {p} in {org}"))?,
    };
    Ok(context_text(
        &doc,
        view["open_proposals"].as_i64().unwrap_or(0),
    ))
}

pub(super) fn context_text(doc: &Value, open: i64) -> String {
    let mut o = match (doc["version"].as_i64(), doc["body"].as_str()) {
        (None, _) => "No context yet.\n".to_owned(),
        (Some(v), None) => format!("Version {v}: cleared.\n"),
        (Some(v), Some(body)) => format!("Version {v}:\n\n{}\n", body.trim_end()),
    };
    if open > 0 {
        let _ = writeln!(o, "\n{open} proposal(s) wait for staff.");
    }
    o
}

/// The related-items search scored on `org`'s marks, as a table.
pub async fn eval(api: &Api, org: &str, floor: Option<&str>) -> anyhow::Result<String> {
    let org = org.to_uppercase();
    let path = match floor {
        Some(f) => format!("/orgs/{org}/related/eval?floor={}", f.replace(' ', "")),
        None => format!("/orgs/{org}/related/eval"),
    };
    Ok(eval_text(&api.get(&path).await?))
}

pub(super) fn eval_text(e: &Value) -> String {
    let mut o = String::new();
    let _ = writeln!(
        o,
        "{} items judged: {} related pairs, {} not related.",
        e["judged_items"], e["related_pairs"], e["not_related_pairs"]
    );
    let _ = writeln!(
        o,
        "{:<16} {:>6} {:>8} {:>6} {:>12}",
        "search", "right", "found", "given", "left empty"
    );
    let share = |v: &Value| v.as_f64().map_or("-".to_owned(), |x| format!("{x:.2}"));
    for s in e["scores"].as_array().into_iter().flatten() {
        let name = match s["floor"].as_f64() {
            Some(f) => format!("meaning {f:.2}"),
            None => "words".to_owned(),
        };
        let _ = writeln!(
            o,
            "{:<16} {:>6} {:>8} {:>6} {:>12}",
            name,
            share(&s["right_among_given"]),
            share(&s["found_share"]),
            s["given"].as_u64().unwrap_or(0),
            format!("{}/{}", s["left_empty"], s["none_related"]),
        );
    }
    o
}

/// Load the marks of a JSON file into `org` as `import` marks.
pub async fn import_marks(api: &Api, org: &str, file: &std::path::Path) -> anyhow::Result<String> {
    let body: Value = serde_json::from_str(&std::fs::read_to_string(file)?)?;
    let done = api
        .post(&format!("/orgs/{}/related/marks", org.to_uppercase()), body)
        .await?;
    let unknown: Vec<&str> = done["unknown"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut o = format!("Imported {} marks.\n", done["imported"]);
    if !unknown.is_empty() {
        let _ = writeln!(o, "No such items: {}", unknown.join(", "));
    }
    Ok(o)
}

/// The items like `key`, with how alike, as its stations get them.
pub async fn related(api: &Api, key: &str) -> anyhow::Result<String> {
    let list = api.get(&format!("/items/{key}/related")).await?;
    Ok(related_text(key, &list))
}

/// What `thrumctl tune` does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuneAction {
    Show,
    Start,
    /// Accept (`true`) or reject a proposed run.
    Decide(String, bool),
}

/// Related items tuning of `org`.
pub async fn tune(api: &Api, org: &str, action: TuneAction) -> anyhow::Result<String> {
    let org = org.to_uppercase();
    let mut o = String::new();
    match action {
        TuneAction::Show => {}
        TuneAction::Start => {
            api.post(&format!("/orgs/{org}/related/tune"), json!({}))
                .await?;
            o.push_str("Started; it judges, scores and proposes in the background.\n");
        }
        TuneAction::Decide(id, accept) => {
            let status = if accept { "accepted" } else { "rejected" };
            api.patch(
                &format!("/orgs/{org}/related/tunings/{id}"),
                json!({ "status": status }),
            )
            .await?;
            let _ = writeln!(o, "Run {id} {status}.");
        }
    }
    o.push_str(&tune_text(
        &api.get(&format!("/orgs/{org}/related/tuning")).await?,
    ));
    Ok(o)
}

pub(super) fn tune_text(v: &Value) -> String {
    let mut o = String::new();
    let s = &v["setting"];
    let identifiers = |b: &Value| {
        if b.as_bool() == Some(false) {
            "identifiers not first"
        } else {
            "identifiers first"
        }
    };
    let _ = writeln!(
        o,
        "Floor {:.2}, {}{}{}",
        s["min_similarity"].as_f64().unwrap_or(0.0),
        identifiers(&s["identifiers_first"]),
        if s["tuned"] == true {
            " (tuned)"
        } else {
            " (the board's)"
        },
        if v["embeddings"] == false {
            "; embeddings are off"
        } else {
            ""
        },
    );
    let f1 = |s: &Value| {
        let (p, r) = (s["right_among_given"].as_f64(), s["found_share"].as_f64());
        match (p, r) {
            (Some(p), Some(r)) if p + r > 0.0 => format!("{:.2}", 2.0 * p * r / (p + r)),
            _ => "-".to_owned(),
        }
    };
    for t in v["tunings"].as_array().into_iter().flatten() {
        let status = t["status"].as_str().unwrap_or("?");
        let _ = write!(
            o,
            "- {} {} {}",
            t["id"].as_str().unwrap_or("?"),
            t["started_at"]
                .as_str()
                .unwrap_or("?")
                .get(..16)
                .unwrap_or(""),
            status
        );
        if status == "running" {
            let _ = write!(o, " · judged {}/{}", t["judged"], t["to_judge"]);
        }
        if let Some(floor) = t["min_similarity"].as_f64() {
            let _ = write!(
                o,
                " · floor {floor:.2}, {} · F1 {} → {}",
                identifiers(&t["identifiers_first"]),
                f1(&t["scores"]["base"]),
                f1(&t["scores"]["best"]),
            );
        }
        if let Some(cause) = t["cause"].as_str() {
            let _ = write!(o, " · {cause}");
        }
        let _ = writeln!(o);
    }
    o
}

pub(super) fn related_text(key: &str, list: &Value) -> String {
    let mut o = String::new();
    for s in list.as_array().into_iter().flatten() {
        let alike = s["similarity"]
            .as_f64()
            .map(|x| format!(" · {}% alike", (x * 100.0).round()))
            .unwrap_or_default();
        let _ = writeln!(
            o,
            "- {} {} [{}]{alike}",
            s["key"].as_str().unwrap_or("?"),
            s["title"].as_str().unwrap_or(""),
            s["state"].as_str().unwrap_or("?"),
        );
    }
    if o.is_empty() {
        o = format!("Nothing like {key}.\n");
    }
    o
}
