//! Routines, their runs and findings.

use super::*;

/// The org's routines, one a line: name, when, its next and last run, what waits.
pub async fn routines(api: &Api, org: &str) -> anyhow::Result<String> {
    let list = api.get(&format!("/orgs/{org}/routines")).await?;
    Ok(routines_text(org, &list))
}

pub fn routines_text(org: &str, list: &Value) -> String {
    let rows = list.as_array().cloned().unwrap_or_default();
    let mut out = String::new();
    if rows.is_empty() {
        let _ = writeln!(
            out,
            "{org} has no routines: `thrumctl routine set {org} NAME FILE` adds one."
        );
    }
    for r in rows {
        let last = &r["last_run"];
        let _ = writeln!(
            out,
            "{:<24} {:<9} {}  next {}  last {}{}",
            r["name"].as_str().unwrap_or("?"),
            if r["enabled"] == true { "on" } else { "paused" },
            r["schedule_text"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or(r["schedule"].as_str())
                .unwrap_or("?"),
            r["next_run_at"].as_str().unwrap_or("none"),
            if last.is_null() {
                "none".to_owned()
            } else {
                format!(
                    "{} ({})",
                    last["status"].as_str().unwrap_or("?"),
                    last["created_at"].as_str().unwrap_or("?")
                )
            },
            match r["proposed"].as_i64().unwrap_or(0) {
                0 => String::new(),
                n => format!("  {n} finding(s) wait"),
            },
        );
    }
    out
}

/// One routine: what it is, its body, and its latest runs.
pub async fn routine_show(api: &Api, org: &str, name: &str) -> anyhow::Result<String> {
    let detail = api.get(&format!("/orgs/{org}/routines/{name}")).await?;
    Ok(routine_text(&detail))
}

pub fn routine_text(detail: &Value) -> String {
    let r = &detail["routine"];
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} — {} (project {}, {})",
        r["name"].as_str().unwrap_or("?"),
        r["title"].as_str().unwrap_or("?"),
        r["project"].as_str().unwrap_or("?"),
        if r["enabled"] == true { "on" } else { "paused" },
    );
    let _ = writeln!(
        out,
        "Runs {} ({} in {}); next {}.",
        r["schedule_text"].as_str().unwrap_or("?"),
        r["schedule"].as_str().unwrap_or("?"),
        r["timezone"].as_str().unwrap_or("UTC"),
        r["next_run_at"].as_str().unwrap_or("only by hand"),
    );
    let _ = writeln!(
        out,
        "\n{}\n",
        serde_json::to_string_pretty(&r["body"]).unwrap_or_default()
    );
    let runs = detail["runs"].as_array().cloned().unwrap_or_default();
    if runs.is_empty() {
        let _ = writeln!(out, "No runs yet.");
    } else {
        let _ = writeln!(out, "Runs:");
    }
    for run in runs {
        let _ = writeln!(
            out,
            "  {}  {:<8} {:<8} {}  {} proposed, {} seen again{}  {}",
            run["created_at"].as_str().unwrap_or("?"),
            run["status"].as_str().unwrap_or("?"),
            run["trigger"].as_str().unwrap_or("?"),
            usd_text(run["cost_usd_micros"].as_u64().unwrap_or(0)),
            run["proposed"],
            run["repeats"],
            run["summary"]
                .as_str()
                .or(run["cause"].as_str())
                .map(|s| format!(": {s}"))
                .unwrap_or_default(),
            run["id"].as_str().unwrap_or("?"),
        );
    }
    out
}

/// Create or replace a routine from its body.
pub async fn routine_set(api: &Api, org: &str, name: &str, body: Value) -> anyhow::Result<Value> {
    api.put(&format!("/orgs/{org}/routines/{name}"), body).await
}

/// Turn a routine's schedule on or off, keeping the rest of its body.
pub async fn routine_enable(
    api: &Api,
    org: &str,
    name: &str,
    enabled: bool,
) -> anyhow::Result<Value> {
    let detail = api.get(&format!("/orgs/{org}/routines/{name}")).await?;
    let mut body = detail["routine"]["body"].clone();
    body["enabled"] = json!(enabled);
    routine_set(api, org, name, body).await
}

pub async fn routine_delete(api: &Api, org: &str, name: &str) -> anyhow::Result<()> {
    api.delete(&format!("/orgs/{org}/routines/{name}"), json!({}))
        .await?;
    Ok(())
}

/// Run a routine now: its run, queued.
pub async fn routine_run(api: &Api, org: &str, name: &str) -> anyhow::Result<Value> {
    api.post(&format!("/orgs/{org}/routines/{name}/run"), json!({}))
        .await
}

/// A run: its report and each finding with what to do about it.
pub async fn routine_report(api: &Api, run: &str) -> anyhow::Result<String> {
    let view = api.get(&format!("/routine-runs/{run}")).await?;
    Ok(report_text(&view))
}

pub fn report_text(view: &Value) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} run of {} ({}), {} on {}, {}",
        view["trigger"].as_str().unwrap_or("?"),
        view["routine"].as_str().unwrap_or("?"),
        view["routine_title"].as_str().unwrap_or("?"),
        view["status"].as_str().unwrap_or("?"),
        view["created_at"].as_str().unwrap_or("?"),
        usd_text(view["cost_usd_micros"].as_u64().unwrap_or(0)),
    );
    if let Some(cause) = view["cause"].as_str() {
        let _ = writeln!(out, "Why: {cause}");
    }
    if let Some(summary) = view["summary"].as_str() {
        let _ = writeln!(out, "\n{summary}");
    }
    if let Some(report) = view["report"].as_str().filter(|r| !r.is_empty()) {
        let _ = writeln!(out, "\n{report}");
    }
    let findings = view["findings"].as_array().cloned().unwrap_or_default();
    if !findings.is_empty() {
        let _ = writeln!(out, "\nFindings:");
        out.push_str(&findings_text(&findings));
    }
    out
}

/// What waits for staff, or the findings of `status`.
pub async fn routine_findings(
    api: &Api,
    org: &str,
    status: Option<&str>,
) -> anyhow::Result<String> {
    let path = match status {
        Some(s) => format!("/orgs/{org}/routine-findings?status={s}"),
        None => format!("/orgs/{org}/routine-findings"),
    };
    let list = api.get(&path).await?;
    let rows = list.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return Ok(format!(
            "{org} has no {}findings.\n",
            status.map(|s| format!("{s} ")).unwrap_or_default()
        ));
    }
    Ok(findings_text(&rows))
}

/// Findings, each with its status, what it is like and the commands that decide it.
pub fn findings_text(findings: &[Value]) -> String {
    let mut out = String::new();
    for f in findings {
        let id = f["id"].as_str().unwrap_or("?");
        let _ = writeln!(
            out,
            "- [{}] {} ({}, {}{}){}",
            f["severity"].as_str().unwrap_or("?"),
            f["title"].as_str().unwrap_or("?"),
            f["status"].as_str().unwrap_or("?"),
            f["routine"].as_str().unwrap_or("?"),
            match f["seen"].as_i64().unwrap_or(1) {
                1 => String::new(),
                n => format!(", seen {n} times"),
            },
            f["item"]["key"]
                .as_str()
                .map(|k| format!(" → {k}"))
                .unwrap_or_default(),
        );
        if let Some(body) = f["body"].as_str().filter(|b| !b.is_empty()) {
            for line in body.lines().take(6) {
                let _ = writeln!(out, "    {line}");
            }
        }
        let matches = f["matches"].as_array().cloned().unwrap_or_default();
        if !matches.is_empty() {
            let like: Vec<String> = matches
                .iter()
                .map(|m| {
                    format!(
                        "{} {} ({})",
                        m["key"].as_str().unwrap_or("?"),
                        m["title"].as_str().unwrap_or("?"),
                        m["state"].as_str().unwrap_or("?")
                    )
                })
                .collect();
            let _ = writeln!(out, "    Like: {}", like.join("; "));
        }
        if f["status"] == "proposed" {
            let _ = writeln!(
                out,
                "    thrumctl routine file {id} | attach {id} KEY | dismiss {id}"
            );
        }
    }
    out
}

/// File a proposed finding as an internal item; what changes from the finding's own.
pub async fn finding_file(
    api: &Api,
    finding: &str,
    project: Option<&str>,
    kind: Option<&str>,
    title: Option<&str>,
) -> anyhow::Result<Value> {
    let mut body = json!({});
    if let Some(p) = project {
        body["project"] = json!(p);
    }
    if let Some(k) = kind {
        body["item_kind"] = json!(k);
    }
    if let Some(t) = title {
        body["title"] = json!(t);
    }
    api.post(&format!("/routine-findings/{finding}/file"), body)
        .await
}

/// Add a proposed finding to an item's conversation.
pub async fn finding_attach(api: &Api, finding: &str, item: &str) -> anyhow::Result<Value> {
    api.post(
        &format!("/routine-findings/{finding}/attach"),
        json!({ "item": item }),
    )
    .await
}

pub async fn finding_dismiss(api: &Api, finding: &str) -> anyhow::Result<Value> {
    api.post(&format!("/routine-findings/{finding}/dismiss"), json!({}))
        .await
}
