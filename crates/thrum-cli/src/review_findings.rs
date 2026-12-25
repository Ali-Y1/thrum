//! Review finding outcomes.

use super::*;

/// An item's review findings, one a line, newest review first: what became of each.
pub async fn review_findings(api: &Api, key: &str) -> anyhow::Result<String> {
    let list = api.get(&format!("/items/{key}/review-findings")).await?;
    let rows = list.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return Ok(format!("{key} has no review findings.\n"));
    }
    Ok(rows.iter().map(review_finding_line).collect())
}

/// One finding: id, round, severity, place, effective outcome (and the board's under a wrong
/// mark), who marked it wrong and when.
pub fn review_finding_line(f: &Value) -> String {
    let s = |k: &str| f[k].as_str().unwrap_or_default();
    let mut place = String::new();
    if let Some(repo) = f["repository"].as_str() {
        place.push_str(repo);
        place.push(':');
    }
    place.push_str(s("file"));
    if let Some(line) = f["line"].as_i64() {
        place.push_str(&format!(":{line}"));
    }
    let mut outcome = s("outcome").to_owned();
    match (s("outcome"), f["computed"].as_str(), f["basis"].as_str()) {
        ("wrong", Some(computed), _) => outcome.push_str(&format!(" (board: {computed})")),
        (_, _, Some(basis)) => outcome.push_str(&format!(" ({basis})")),
        _ => {}
    }
    let mut line = format!(
        "{}  round {}  {:<8}  {place}  {outcome}",
        s("id"),
        f["round"].as_i64().unwrap_or(0),
        s("severity"),
    );
    if let Some(at) = f["wrong_at"].as_str() {
        line.push_str(&format!(
            "  by {} at {at}",
            f["wrong_by"].as_str().unwrap_or("someone gone")
        ));
        if let Some(reason) = f["wrong_reason"].as_str() {
            line.push_str(&format!(": {reason}"));
        }
    }
    line.push('\n');
    line
}

pub async fn review_finding_wrong(
    api: &Api,
    id: &str,
    reason: Option<&str>,
) -> anyhow::Result<Value> {
    let body = match reason {
        Some(r) => json!({ "reason": r }),
        None => json!({}),
    };
    api.post(&format!("/review-findings/{id}/wrong"), body)
        .await
}

pub async fn review_finding_restore(api: &Api, id: &str) -> anyhow::Result<Value> {
    api.post(&format!("/review-findings/{id}/restore"), json!({}))
        .await
}
