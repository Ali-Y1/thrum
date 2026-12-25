//! Features and upkeep.

use super::*;

/// A sub-feature's last result as one character: `✓` proved, `✗` failed, `!` unreachable, `-`
/// not run, `·` none yet.
fn status_mark(last: &Value) -> &'static str {
    match last["status"].as_str() {
        Some("proved") => "✓",
        Some("failed") => "✗",
        Some("unreachable") => "!",
        Some(_) => "-",
        None => "·",
    }
}

/// The project's features as the board last read them (`thrumctl features list`).
pub async fn features_list(api: &Api, org: &str, project: &str) -> anyhow::Result<Value> {
    api.get(&format!("{}/features", map_path(org, project)))
        .await
}

/// One feature with its text and history (`thrumctl features show`).
pub async fn feature_show(
    api: &Api,
    org: &str,
    project: &str,
    id: &str,
    repository: Option<&str>,
) -> anyhow::Result<Value> {
    let mut path = format!("{}/features/{id}", map_path(org, project));
    if let Some(r) = repository {
        path.push_str(&format!("?repository={r}"));
    }
    api.get(&path).await
}

/// Read every repository's features now (`thrumctl features refresh`).
pub async fn features_refresh(api: &Api, org: &str, project: &str) -> anyhow::Result<Value> {
    api.post(
        &format!("{}/features/refresh", map_path(org, project)),
        json!({}),
    )
    .await
}

/// Start an upkeep now (`thrumctl features upkeep`).
pub async fn upkeep_start(api: &Api, org: &str, project: &str) -> anyhow::Result<Value> {
    api.post(&format!("{}/upkeeps", map_path(org, project)), json!({}))
        .await
}

/// The project's upkeeps (`thrumctl features upkeeps`).
pub async fn upkeeps_list(api: &Api, org: &str, project: &str) -> anyhow::Result<Value> {
    api.get(&format!("{}/upkeeps", map_path(org, project)))
        .await
}

fn problems_lines(o: &mut String, problems: &Value, path: &str, pad: &str) {
    for p in problems.as_array().into_iter().flatten() {
        let line = p["line"].as_u64().unwrap_or(0);
        let message = p["message"].as_str().unwrap_or("");
        if line == 0 {
            let _ = writeln!(o, "{pad}problem: {path}: {message}");
        } else {
            let _ = writeln!(o, "{pad}problem: {path}:{line}: {message}");
        }
    }
}

/// `thrumctl features list`: the sources, then the features by area, each with a mark per
/// sub-feature, when it was last proved, and its problems.
pub fn features_text(f: &Value) -> String {
    let mut o = String::new();
    let c = &f["counts"];
    let _ = writeln!(
        o,
        "{} features of {}: {} sub-features proved, {} failed, {} unreachable, {} not run, {} \
         untested; {} with problems (not used)",
        c["features"],
        f["project"].as_str().unwrap_or("?"),
        c["proved"],
        c["failed"],
        c["unreachable"],
        c["not_run"],
        c["untested"],
        c["with_problems"]
    );
    for s in f["sources"].as_array().into_iter().flatten() {
        let repo = s["repository"].as_str().unwrap_or("?");
        match (s["sha"].as_str(), s["error"].as_str()) {
            (_, Some(e)) => {
                let _ = writeln!(o, "- {repo}: not read: {e}");
            }
            (Some(sha), None) => {
                let _ = writeln!(
                    o,
                    "- {repo}: {} at {}",
                    s["branch"].as_str().unwrap_or("?"),
                    sha.get(..7).unwrap_or(sha)
                );
            }
            (None, None) if s["github_full_name"].is_null() => {
                let _ = writeln!(o, "- {repo}: no GitHub name, not read");
            }
            (None, None) => {
                let _ = writeln!(o, "- {repo}: not read yet");
            }
        }
        problems_lines(
            &mut o,
            &s["readme_problems"],
            ".thrum/features/README.md",
            "  ",
        );
    }
    let mut area = String::new();
    for feat in f["features"].as_array().into_iter().flatten() {
        let this = feat["area"].as_str().unwrap_or("(no area)");
        if this != area {
            let _ = writeln!(o, "\n{this}");
            area = this.to_owned();
        }
        let marks: String = feat["sub_features"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| status_mark(&s["last"]))
            .collect();
        let _ = writeln!(
            o,
            "  {} {} ({}) [{}]",
            feat["id"].as_str().unwrap_or("?"),
            feat["title"].as_str().unwrap_or(""),
            feat["repository"].as_str().unwrap_or("?"),
            marks
        );
        let proved: Vec<String> = feat["sub_features"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| {
                let p = &s["last_proved"];
                Some(format!(
                    "{} {} by {}",
                    s["id"].as_str()?,
                    p["at"].as_str()?.get(..10)?,
                    p["item"].as_str().unwrap_or("?")
                ))
            })
            .collect();
        if !proved.is_empty() {
            let _ = writeln!(o, "    last proved: {}", proved.join("; "));
        }
        problems_lines(
            &mut o,
            &feat["problems"],
            feat["path"].as_str().unwrap_or("?"),
            "    ",
        );
        for w in feat["warnings"].as_array().into_iter().flatten() {
            let _ = writeln!(o, "    warning: {}", w.as_str().unwrap_or(""));
        }
    }
    let up = &f["upkeep"]["last"];
    if up.is_object() {
        let _ = writeln!(
            o,
            "\nlast upkeep: {} {}{}",
            up["status"].as_str().unwrap_or("?"),
            up["outcome"].as_str().unwrap_or(""),
            up["summary"]
                .as_str()
                .map(|s| format!(": {s}"))
                .unwrap_or_default()
        );
        for pr in up["pull_requests"].as_array().into_iter().flatten() {
            let _ = writeln!(o, "  draft: {}", pr["url"].as_str().unwrap_or("?"));
        }
    }
    let _ = writeln!(
        o,
        "\n✓ proved  ✗ failed  ! unreachable  - not run  · untested"
    );
    o
}

/// `thrumctl features show`: one feature, each sub-feature's results, its notes, its file.
pub fn feature_text(f: &Value) -> String {
    let mut o = format!(
        "{} {} ({}, {})\n",
        f["id"].as_str().unwrap_or("?"),
        f["title"].as_str().unwrap_or(""),
        f["repository"].as_str().unwrap_or("?"),
        f["path"].as_str().unwrap_or("?")
    );
    if let Some(url) = f["url"].as_str() {
        let _ = writeln!(o, "{url}");
    }
    problems_lines(
        &mut o,
        &f["problems"],
        f["path"].as_str().unwrap_or("?"),
        "",
    );
    for w in f["warnings"].as_array().into_iter().flatten() {
        let _ = writeln!(o, "warning: {}", w.as_str().unwrap_or(""));
    }
    for e in f["entry_points"].as_array().into_iter().flatten() {
        let _ = writeln!(o, "entry point: {}", e.as_str().unwrap_or(""));
    }
    for s in f["sub_features"].as_array().into_iter().flatten() {
        let _ = writeln!(
            o,
            "\n{} {}: {}",
            status_mark(&s["last"]),
            s["id"].as_str().unwrap_or("?"),
            s["text"].as_str().unwrap_or("")
        );
        for r in s["history"].as_array().into_iter().flatten() {
            let evidence: Vec<&str> = r["evidence"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e["name"].as_str())
                .collect();
            let _ = writeln!(
                o,
                "  {} {} by {}{}{}",
                r["at"].as_str().and_then(|a| a.get(..16)).unwrap_or("?"),
                r["status"].as_str().unwrap_or("?"),
                r["item"].as_str().unwrap_or("?"),
                r["reason"]
                    .as_str()
                    .map(|x| format!(": {x}"))
                    .unwrap_or_default(),
                if evidence.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", evidence.join(", "))
                }
            );
        }
    }
    let notes: Vec<String> = f["notes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|n| {
            format!(
                "- {} ({}): {}",
                n["kind"].as_str().unwrap_or("?"),
                n["item"].as_str().unwrap_or("?"),
                n["text"].as_str().unwrap_or("")
            )
        })
        .collect();
    if !notes.is_empty() {
        let _ = writeln!(o, "\nproposed by verify runs:\n{}", notes.join("\n"));
    }
    if let Some(text) = f["text"].as_str() {
        let _ = writeln!(o, "\n{}", text.trim_end());
    }
    o
}

/// `thrumctl features refresh`: what each repository's read did.
pub fn refreshed_text(r: &Value) -> String {
    let mut o = String::new();
    for x in r["refreshed"].as_array().into_iter().flatten() {
        let _ = writeln!(
            o,
            "- {}: {}{}{}",
            x["repository"].as_str().unwrap_or("?"),
            x["outcome"].as_str().unwrap_or("?"),
            x["sha"]
                .as_str()
                .map(|s| format!(" at {}", s.get(..7).unwrap_or(s)))
                .unwrap_or_default(),
            x["error"]
                .as_str()
                .map(|e| format!(": {e}"))
                .unwrap_or_default()
        );
    }
    if o.is_empty() {
        o.push_str("No repository of the project has a GitHub name.\n");
    }
    o
}

/// `thrumctl features upkeeps`: one line per upkeep, then its pull requests and findings.
pub fn upkeeps_text(runs: &Value) -> String {
    let mut o = String::new();
    for r in runs.as_array().into_iter().flatten() {
        let _ = writeln!(
            o,
            "{} {} {}{}{}",
            r["created_at"]
                .as_str()
                .and_then(|a| a.get(..16))
                .unwrap_or("?"),
            r["status"].as_str().unwrap_or("?"),
            r["outcome"].as_str().unwrap_or("-"),
            r["summary"]
                .as_str()
                .map(|s| format!(": {s}"))
                .unwrap_or_default(),
            r["cause"]
                .as_str()
                .map(|s| format!(" ({s})"))
                .unwrap_or_default()
        );
        for pr in r["pull_requests"].as_array().into_iter().flatten() {
            let _ = writeln!(o, "  draft: {}", pr["url"].as_str().unwrap_or("?"));
        }
        for f in r["findings"].as_array().into_iter().flatten() {
            let _ = writeln!(
                o,
                "  finding{}: {}{}",
                f["feature"]
                    .as_str()
                    .map(|x| format!(" ({x})"))
                    .unwrap_or_default(),
                f["text"].as_str().unwrap_or(""),
                f["source"]
                    .as_str()
                    .map(|s| format!(" [{s}]"))
                    .unwrap_or_default()
            );
        }
    }
    if o.is_empty() {
        o.push_str("No upkeep yet.\n");
    }
    o
}
