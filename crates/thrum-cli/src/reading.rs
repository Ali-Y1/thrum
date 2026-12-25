//! Reading what the board holds in full: a station's artifact, a search by meaning, a file.

use super::*;

/// The artifact `what` names: an artifact id, or an item key and a station (its latest
/// artifact there, as `show` lists it).
pub async fn artifact(api: &Api, what: &str, station: Option<&str>) -> anyhow::Result<Value> {
    let id = match station {
        None => what.trim().to_owned(),
        Some(station) => {
            let key = normalize_key(what);
            let item = api.get(&format!("/items/{key}")).await?;
            latest_artifact(&item, &key, station)?
        }
    };
    api.get(&format!("/artifacts/{id}")).await
}

/// The id of `item`'s latest artifact of `station`.
pub(super) fn latest_artifact(item: &Value, key: &str, station: &str) -> anyhow::Result<String> {
    let station = station.trim().to_lowercase();
    let stations: Vec<&Value> = item["stations"].as_array().into_iter().flatten().collect();
    match stations.iter().find(|s| s["station"] == station.as_str()) {
        Some(s) => Ok(s["artifact_id"].as_str().unwrap_or_default().to_owned()),
        None => {
            let ran: Vec<&str> = stations
                .iter()
                .filter_map(|s| s["station"].as_str())
                .collect();
            bail!(
                "{key} has no {station} artifact; stations that ran: {}",
                if ran.is_empty() {
                    "none".to_owned()
                } else {
                    ran.join(", ")
                }
            )
        }
    }
}

/// An artifact in full, as a person reads it: what ran, its verdict, its body, and what it
/// asks, found, links and holds.
pub fn artifact_text(a: &Value) -> String {
    let mut o = String::new();
    let _ = writeln!(
        o,
        "{} {} · {} · {}",
        a["item"].as_str().unwrap_or("?"),
        a["station"]["kind"].as_str().unwrap_or("?"),
        a["verdict"].as_str().unwrap_or("?"),
        a["finished_at"].as_str().unwrap_or("?"),
    );
    let model = a["model"]["name"].as_str().unwrap_or("no model");
    let cost = a["cost"]["usd_micros"].as_u64().unwrap_or(0);
    let _ = writeln!(
        o,
        "artifact {} · {model} · ${}.{:06}",
        a["id"].as_str().unwrap_or("?"),
        cost / 1_000_000,
        cost % 1_000_000
    );
    let _ = writeln!(o, "\n{}\n", a["summary"].as_str().unwrap_or("").trim());
    let body = a["body"].as_str().unwrap_or("").trim();
    if !body.is_empty() {
        let _ = writeln!(o, "{body}\n");
    }
    let findings: Vec<&Value> = a["findings"].as_array().into_iter().flatten().collect();
    if !findings.is_empty() {
        let _ = writeln!(o, "## Findings\n");
        for f in findings {
            let place = match (f["file"].as_str(), f["line"].as_u64()) {
                (Some(file), Some(line)) => format!("{file}:{line}"),
                (Some(file), None) => file.to_owned(),
                _ => "?".to_owned(),
            };
            let _ = writeln!(
                o,
                "- [{}] {place}: {}\n  Fix: {}",
                f["severity"].as_str().unwrap_or("?"),
                f["problem"].as_str().unwrap_or("").trim(),
                f["fix"].as_str().unwrap_or("").trim()
            );
            let others: Vec<String> = f["locations"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|l| match (l["file"].as_str(), l["line"].as_u64()) {
                    (Some(file), Some(line)) => format!("{file}:{line}"),
                    (Some(file), None) => file.to_owned(),
                    _ => "?".to_owned(),
                })
                .collect();
            if !others.is_empty() {
                let _ = writeln!(o, "  Also at: {}", others.join(", "));
            }
            if let Some(v) = f.get("verification") {
                let _ = writeln!(
                    o,
                    "  Verified: {}: {}",
                    v["result"].as_str().unwrap_or("?"),
                    v["reason"].as_str().unwrap_or("").trim()
                );
            }
        }
        o.push('\n');
    }
    let statuses: Vec<&Value> = a["previous_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    if !statuses.is_empty() {
        let _ = writeln!(o, "## Previous finding statuses\n");
        for p in statuses {
            let reason = p["reason"]
                .as_str()
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(|r| format!(": {r}"))
                .unwrap_or_default();
            let _ = writeln!(
                o,
                "- {}. {}{reason}",
                p["finding"].as_u64().unwrap_or(0),
                p["status"].as_str().unwrap_or("?")
            );
        }
        o.push('\n');
    }
    let decisions: Vec<&Value> = a["decisions"].as_array().into_iter().flatten().collect();
    if !decisions.is_empty() {
        let _ = writeln!(o, "## Asks staff\n");
        for d in decisions {
            let _ = writeln!(
                o,
                "- {}: {}",
                d["id"].as_str().unwrap_or("?"),
                d["question"].as_str().unwrap_or("")
            );
            for (i, option) in d["options"].as_array().into_iter().flatten().enumerate() {
                let _ = writeln!(
                    o,
                    "  {}. {}{}",
                    i + 1,
                    option["label"].as_str().unwrap_or(""),
                    if option["recommended"] == true {
                        " (recommended)"
                    } else {
                        ""
                    }
                );
            }
        }
        o.push('\n');
    }
    for l in a["links"].as_array().into_iter().flatten() {
        let _ = writeln!(
            o,
            "- Link {}: {}",
            l["kind"].as_str().unwrap_or("?"),
            l["url"].as_str().unwrap_or("?")
        );
    }
    for f in a["files"].as_array().into_iter().flatten() {
        let _ = writeln!(
            o,
            "- File {} (thrumctl download --artifact {} {})",
            f["name"].as_str().unwrap_or("?"),
            a["id"].as_str().unwrap_or("?"),
            f["name"].as_str().unwrap_or("?")
        );
    }
    o
}

/// `org`'s items like `query`, by meaning and by words, best first.
pub async fn search(
    api: &Api,
    org: &str,
    query: &str,
    limit: Option<u32>,
) -> anyhow::Result<Value> {
    let mut pairs = vec![("q", query.to_owned())];
    if let Some(limit) = limit {
        pairs.push(("limit", limit.to_string()));
    }
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(&pairs)
        .finish();
    api.get(&format!("/orgs/{}/search?{query}", org.to_uppercase()))
        .await
}

/// A search's answer, one item per line, best first.
pub fn search_text(found: &Value) -> String {
    let mut o = String::new();
    for f in found.as_array().into_iter().flatten() {
        let i = &f["item"];
        let alike = f["similarity"]
            .as_f64()
            .map(|x| format!(" · {}% alike", (x * 100.0).round()))
            .unwrap_or_else(|| " · by words".to_owned());
        let _ = writeln!(
            o,
            "- {} {} [{}]{alike}",
            i["key"].as_str().unwrap_or("?"),
            i["title"].as_str().unwrap_or(""),
            i["state"].as_str().unwrap_or("?"),
        );
    }
    if o.is_empty() {
        o.push_str("Nothing found.\n");
    }
    o
}

/// A file the board holds: one of a message of an item's conversation, or of an artifact.
pub enum Download {
    Message { key: String, message: i64, n: u32 },
    Artifact { id: String, name: String },
}

/// Saves the file `what` names at `to` (a directory keeps the file's own name; default the
/// current directory): where it was saved.
pub async fn download(api: &Api, what: &Download, to: Option<&Path>) -> anyhow::Result<PathBuf> {
    let (path, fallback) = match what {
        Download::Message { key, message, n } => {
            (format!("/items/{key}/messages/{message}/files/{n}"), None)
        }
        Download::Artifact { id, name } => (
            format!(
                "/artifacts/{}/files/{}",
                id.trim(),
                url::form_urlencoded::byte_serialize(name.as_bytes()).collect::<String>()
            ),
            Some(name.clone()),
        ),
    };
    let name = match (what, &fallback) {
        (_, Some(name)) => name.clone(),
        (Download::Message { key, message, n }, None) => {
            let said = api.get(&format!("/items/{key}/messages")).await?;
            said["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|m| m["id"].as_i64() == Some(*message))
                .and_then(|m| m["files"][*n as usize]["name"].as_str())
                .map(str::to_owned)
                .with_context(|| format!("{key}'s message {message} has no file {n}"))?
        }
        _ => unreachable!("an artifact's file is named"),
    };
    // Only the last part of a name the board gave: never a path elsewhere.
    let name = Path::new(&name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && *n != "..")
        .unwrap_or("file")
        .to_owned();
    let (bytes, _) = api.get_bytes(&path).await?;
    let target = match to {
        Some(to) if to.is_dir() => to.join(&name),
        Some(to) => to.to_owned(),
        None => PathBuf::from(&name),
    };
    std::fs::write(&target, bytes).with_context(|| format!("writing {}", target.display()))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::staff::proposals_text;

    #[test]
    fn an_artifact_reads_in_full() {
        let a = json!({ "id": "a1", "item": "AC-1", "station": { "kind": "review" },
            "verdict": "fail", "finished_at": "2026-11-21T10:00:00Z", "model": { "name": "opus" },
            "cost": { "usd_micros": 1_250_000 }, "summary": "Two problems.", "body": "## Findings\nSee below.",
            "findings": [{ "severity": "blocking", "file": "app.rs", "line": 4,
                          "problem": "It panics.", "fix": "Return an error." },
                         { "severity": "major", "file": "app.rs", "line": 9,
                           "problem": "It leaks.", "fix": "Close it.",
                           "verification": { "result": "rejected",
                                             "reason": "app.rs:9 closes it on drop." } }],
            "decisions": [{ "id": "scope", "question": "PDF too?",
                           "options": [{ "label": "Yes", "recommended": true }, { "label": "No" }] }],
            "links": [{ "kind": "pull_request", "url": "https://github.com/o/r/pull/1" }],
            "files": [{ "name": "trace.txt" }] });
        assert_eq!(
            artifact_text(&a),
            "AC-1 review · fail · 2026-11-21T10:00:00Z\n\
             artifact a1 · opus · $1.250000\n\n\
             Two problems.\n\n\
             ## Findings\nSee below.\n\n\
             ## Findings\n\n\
             - [blocking] app.rs:4: It panics.\n  Fix: Return an error.\n\
             - [major] app.rs:9: It leaks.\n  Fix: Close it.\n  \
             Verified: rejected: app.rs:9 closes it on drop.\n\n\
             ## Asks staff\n\n\
             - scope: PDF too?\n  1. Yes (recommended)\n  2. No\n\n\
             - Link pull_request: https://github.com/o/r/pull/1\n\
             - File trace.txt (thrumctl download --artifact a1 trace.txt)\n"
        );
    }

    #[test]
    fn the_latest_artifact_of_a_station_is_found_by_name() {
        let item = json!({ "stations": [
            { "station": "plan", "artifact_id": "p1" },
            { "station": "spec", "artifact_id": "s1" },
        ] });
        assert_eq!(latest_artifact(&item, "AC-1", " Spec ").unwrap(), "s1");
        assert_eq!(
            latest_artifact(&item, "AC-1", "build")
                .unwrap_err()
                .to_string(),
            "AC-1 has no build artifact; stations that ran: plan, spec"
        );
    }

    #[test]
    fn search_results_and_proposals_read_as_text() {
        let found = json!([
            { "item": { "key": "AC-1", "title": "Totals", "state": "plan" }, "similarity": 0.81 },
            { "item": { "key": "AC-4", "title": "Header", "state": "close" }, "similarity": null },
        ]);
        assert_eq!(
            search_text(&found),
            "- AC-1 Totals [plan] · 81% alike\n- AC-4 Header [close] · by words\n"
        );
        assert_eq!(search_text(&json!([])), "Nothing found.\n");
        let proposals = json!([
            { "id": "0123456789", "status": "proposed", "base_version": 2,
              "created_at": "2026-11-20", "body": "Accounting.\n",
              "reasons": [{ "change": "Name the ledger", "reason": "Three plans asked" }] },
            { "id": "abcdef0123", "status": "rejected", "base_version": 1,
              "created_at": "2026-11-01", "body": "Old.", "reasons": [] },
        ]);
        assert_eq!(
            proposals_text(&proposals),
            "## 01234567 · proposed · from version 2 · 2026-11-20\n\
             - Name the ledger: Three plans asked\n\nAccounting.\n\n\
             ## abcdef01 · rejected · from version 1 · 2026-11-01\n\n"
        );
    }
}
