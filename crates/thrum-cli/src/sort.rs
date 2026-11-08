//! The sort file, its runs and proposals.

use super::*;

/// The org's sort file, as `GET /orgs/{key}/sort` answers.
pub async fn sort_show(api: &Api, org: &str) -> anyhow::Result<Value> {
    api.get(&format!("/orgs/{org}/sort")).await
}

/// Replace the org's sort file; `null` removes it.
pub async fn sort_set(api: &Api, org: &str, file: Value) -> anyhow::Result<Value> {
    api.put(&format!("/orgs/{org}/sort"), file).await
}

/// Sort `key` now.
pub async fn sort_run(api: &Api, key: &str) -> anyhow::Result<Value> {
    api.post(&format!("/items/{key}/sort"), json!({})).await
}

/// Start a tuning run of the org's sort file.
pub async fn sort_tune(api: &Api, org: &str) -> anyhow::Result<Value> {
    api.post(&format!("/orgs/{org}/sort/tune"), json!({})).await
}

/// The org's sort proposals, newest first.
pub async fn sort_proposals(api: &Api, org: &str) -> anyhow::Result<Value> {
    api.get(&format!("/orgs/{org}/sort/proposals")).await
}

/// The proposal whose id is `id` or starts with it, when exactly one does.
pub fn proposal_id(list: &Value, id: &str) -> anyhow::Result<String> {
    let id = id.trim().to_lowercase();
    let found: Vec<&str> = list
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p["id"].as_str())
                .filter(|p| p.starts_with(&id))
                .collect()
        })
        .unwrap_or_default();
    match found.as_slice() {
        [one] => Ok((*one).to_owned()),
        [] => anyhow::bail!("no sort proposal {id}"),
        _ => anyhow::bail!("{id} names {} proposals: give more of it", found.len()),
    }
}

/// Accept (`file`: staff's edit) or reject a proposal.
pub async fn sort_decide(
    api: &Api,
    org: &str,
    id: &str,
    accept: bool,
    note: Option<String>,
    file: Option<Value>,
) -> anyhow::Result<Value> {
    let id = proposal_id(&sort_proposals(api, org).await?, id)?;
    let mut body = json!({ "status": if accept { "accepted" } else { "rejected" } });
    if let Some(n) = note {
        body["note"] = json!(n);
    }
    if let Some(f) = file {
        body["file"] = f;
    }
    api.patch(&format!("/orgs/{org}/sort/proposals/{id}"), body)
        .await
}

pub(super) fn share(n: &Value, of: &Value) -> String {
    match (n.as_u64(), of.as_u64()) {
        (Some(n), Some(of)) if of > 0 => format!("{n}/{of} {}%", n * 100 / of),
        (Some(n), _) => n.to_string(),
        _ => "-".to_owned(),
    }
}

/// The lines of `a` and `b` that differ, as `- ` and `+ ` lines (a plain longest common
/// subsequence; sort files are short).
pub fn line_diff(a: &str, b: &str) -> Vec<String> {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            out.push(format!("- {}", a[i]));
            i += 1;
        } else {
            out.push(format!("+ {}", b[j]));
            j += 1;
        }
    }
    out
}

/// The org's proposals as text: each one's status, its score table, its regressions, its
/// reasons and the lines it changes.
pub fn sort_proposals_text(org: &str, list: &Value) -> String {
    let mut o = String::new();
    let all = list.as_array().cloned().unwrap_or_default();
    if all.is_empty() {
        let _ = writeln!(o, "{org} has no sort proposals.");
        return o;
    }
    for p in &all {
        let _ = writeln!(
            o,
            "{} {} — from version {}, {} examples, ${:.4}{}",
            p["id"].as_str().unwrap_or("?"),
            p["status"].as_str().unwrap_or("?"),
            p["base_version"],
            p["examples"],
            p["cost_usd_micros"].as_u64().unwrap_or(0) as f64 / 1_000_000.0,
            match p["decided_by"].as_str() {
                Some(by) => format!(", decided by {by}"),
                None => String::new(),
            }
        );
        if p["status"] != "proposed" {
            continue;
        }
        let _ = writeln!(
            o,
            "\n  question         examples  agree now     agree draft   auto-set now  auto-set draft"
        );
        for r in p["scores"].as_array().into_iter().flatten() {
            let n = &r["examples"];
            let _ = writeln!(
                o,
                "  {:<16} {:>8}  {:<12}  {:<12}  {:<12}  {}",
                r["question"].as_str().unwrap_or("?"),
                n.as_u64().unwrap_or(0),
                share(&r["current"]["agree"], n),
                share(&r["draft"]["agree"], n),
                share(&r["current"]["auto_set"], n),
                share(&r["draft"]["auto_set"], n),
            );
        }
        let regressions = p["regressions"].as_array().cloned().unwrap_or_default();
        if !regressions.is_empty() {
            let _ = writeln!(o, "\n  Regressions (right now, wrong with the draft):");
            for r in &regressions {
                let _ = writeln!(
                    o,
                    "  - {} {} ({}): {} → {}",
                    r["item"].as_str().unwrap_or("?"),
                    r["question"].as_str().unwrap_or("?"),
                    r["source"].as_str().unwrap_or("?"),
                    r["truth"].as_str().unwrap_or("?"),
                    r["draft"].as_str().unwrap_or("no answer"),
                );
            }
        }
        let reasons = p["reasons"].as_array().cloned().unwrap_or_default();
        if !reasons.is_empty() {
            let _ = writeln!(o, "\n  Reasons:");
            for r in &reasons {
                let _ = writeln!(
                    o,
                    "  - {}: {}",
                    r["change"].as_str().unwrap_or(""),
                    r["reason"].as_str().unwrap_or("")
                );
            }
        }
        let base = serde_json::to_string_pretty(&p["base"]).unwrap_or_default();
        let draft = serde_json::to_string_pretty(&p["draft"]).unwrap_or_default();
        let _ = writeln!(o, "\n  Changes:");
        for line in line_diff(&base, &draft) {
            let _ = writeln!(o, "  {line}");
        }
        let _ = writeln!(o);
    }
    o
}

/// The sort file as text: its version and author, the key, then the file itself.
pub fn sort_text(org: &str, view: &Value) -> String {
    let mut o = String::new();
    let key = if view["key"] == true {
        "the board holds THRUM_OPENROUTER_KEY"
    } else {
        "the board holds no THRUM_OPENROUTER_KEY: every sort ends in an error"
    };
    if view["file"].is_null() {
        let _ = writeln!(
            o,
            "{org} has no sort file: its items are not sorted ({key})."
        );
        return o;
    }
    let _ = writeln!(
        o,
        "{org} sort file, version {} by {} ({key}):\n",
        view["version"],
        view["created_by"].as_str().unwrap_or("?")
    );
    let _ = writeln!(
        o,
        "{}",
        serde_json::to_string_pretty(&view["file"]).unwrap_or_default()
    );
    if let Some(n) = view["open_proposals"].as_u64().filter(|n| *n > 0) {
        let _ = writeln!(
            o,
            "\n{n} proposal{} of a tuned file wait{} for staff: thrumctl sort proposals {org}",
            if n == 1 { "" } else { "s" },
            if n == 1 { "s" } else { "" }
        );
    }
    o
}

/// A sort run as text: its verdict and summary, then its body.
pub fn sort_run_text(key: &str, run: &Value) -> String {
    let a = &run["artifact"];
    if a.is_null() {
        return format!("{key}: nothing to ask; staff set every mark the sort file covers.\n");
    }
    format!(
        "{key}: sort {} — {}\n\n{}\n",
        a["verdict"].as_str().unwrap_or("?"),
        a["summary"].as_str().unwrap_or(""),
        a["body"].as_str().unwrap_or("").trim_end()
    )
}
