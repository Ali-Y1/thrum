//! The feature map.

use super::*;

pub(super) fn map_path(org: &str, project: &str) -> String {
    format!(
        "/orgs/{}/projects/{project}/feature-map",
        org.to_uppercase()
    )
}

/// How to reach an entry: the step from the screen it lives in, its path and its menu path.
fn reach(e: &Value) -> String {
    let mut parts = Vec::new();
    match (e["parent"].as_str(), e["step"].as_str()) {
        (Some(_), Some(step)) => parts.push(step.to_owned()),
        (Some(parent), None) => parts.push(format!("inside {parent}")),
        _ => {}
    }
    if let Some(url) = e["url"].as_str() {
        parts.push(url.to_owned());
    }
    let menu: Vec<&str> = e["menu"]
        .as_array()
        .map(|m| m.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !menu.is_empty() {
        parts.push(menu.join(" › "));
    }
    if parts.is_empty() {
        "no way to reach it yet".to_owned()
    } else {
        parts.join(" · ")
    }
}

/// Who last reached it: an item's verify or a survey, and when.
fn seen_by(e: &Value) -> String {
    let seen = &e["seen"];
    if seen.is_null() {
        return "never seen by a run".to_owned();
    }
    let by = match seen["item"].as_str() {
        Some(key) => format!("{key}'s verify"),
        None => "a survey".to_owned(),
    };
    format!(
        "seen {} by {by}",
        seen["at"].as_str().unwrap_or("?").get(..10).unwrap_or("?")
    )
}

/// An action as staff write it on one line, the same in both apps and here:
/// `Label [kind] ! → slug: state | condition`. The kind (left out: a button), `!` (it changes
/// data), where it leads (`→ slug`, `→ slug: state`, `→ : state` when it stays on its screen)
/// and the condition are each optional; `->` reads as `→`.
pub fn action_line(a: &Value) -> String {
    let mut line = a["label"].as_str().unwrap_or("?").to_owned();
    if let Some(kind) = a["kind"].as_str().filter(|k| *k != "button") {
        let _ = write!(line, " [{kind}]");
    }
    if a["changes_data"] == true {
        line.push_str(" !");
    }
    let to = a["to"].as_str();
    let state = a["state"].as_str();
    if to.is_some() || state.is_some() {
        let _ = write!(
            line,
            " → {}{}",
            to.unwrap_or(""),
            state.map(|s| format!(": {s}")).unwrap_or_default()
        );
    }
    if let Some(condition) = a["condition"].as_str() {
        let _ = write!(line, " | {condition}");
    }
    line
}

/// [`action_line`] read back as docs/api.md `ActionEdit`; `None` for a line that names no
/// action.
pub fn parse_action_line(text: &str) -> Option<Value> {
    let mut rest = text.trim().to_owned();
    let mut condition = Value::Null;
    if let Some(at) = rest.find(" | ") {
        let c = rest[at + 3..].trim().to_owned();
        if !c.is_empty() {
            condition = json!(c);
        }
        rest.truncate(at);
    }
    let (mut to, mut state) = (Value::Null, Value::Null);
    let padded = format!(" {rest} ");
    let arrow = [" → ", " -> "]
        .iter()
        .filter_map(|a| padded.find(a).map(|at| (at, a.len())))
        .min();
    if let Some((at, len)) = arrow {
        let leads = padded[at + len..].trim().to_owned();
        rest = padded[..at].trim().to_owned();
        let (t, s) = match leads.split_once(':') {
            Some((t, s)) => (t.trim(), s.trim()),
            None => (leads.as_str(), ""),
        };
        if !t.is_empty() {
            to = json!(t);
        }
        if !s.is_empty() {
            state = json!(s);
        }
    } else {
        rest = rest.trim().to_owned();
    }
    let mut changes = false;
    if let Some(r) = rest.strip_suffix(" !") {
        changes = true;
        rest = r.trim_end().to_owned();
    }
    let mut kind = "button".to_owned();
    if let Some(open) = rest.rfind(" [")
        && rest.ends_with(']')
    {
        let named = &rest[open + 2..rest.len() - 1];
        if ["menu", "button", "tab", "tile", "row", "link", "shortcut"].contains(&named) {
            kind = named.to_owned();
            rest.truncate(open);
        }
    }
    let label = rest.trim();
    if label.is_empty() {
        return None;
    }
    Some(
        json!({ "label": label, "kind": kind, "to": to, "state": state,
                 "changes_data": changes, "condition": condition }),
    )
}

/// A flow's step on one line: `entry: Action label | note`; one that takes no action is
/// `entry: | note`.
pub fn step_line(s: &Value) -> String {
    let action = s["action"].as_str().unwrap_or("");
    let note = s["note"]
        .as_str()
        .map(|n| format!("{}| {n}", if action.is_empty() { "" } else { " " }))
        .unwrap_or_default();
    format!("{}: {action}{note}", s["entry"].as_str().unwrap_or("?"))
        .trim_end()
        .to_owned()
}

/// [`step_line`] read back as a step of docs/api.md `FlowEdit`; `None` for a line that names no
/// screen, or neither an action nor a note.
pub fn parse_step_line(text: &str) -> Option<Value> {
    let (entry, rest) = text.trim().split_once(':')?;
    let entry = entry.trim();
    let rest = rest.trim();
    let (action, note) = if let Some(n) = rest.strip_prefix('|') {
        ("", n.trim())
    } else {
        match rest.split_once(" | ") {
            Some((a, n)) => (a.trim(), n.trim()),
            None => (rest, ""),
        }
    };
    if entry.is_empty() || (action.is_empty() && note.is_empty()) {
        return None;
    }
    let mut step = json!({ "entry": entry });
    if !action.is_empty() {
        step["action"] = json!(action);
    }
    if !note.is_empty() {
        step["note"] = json!(note);
    }
    Some(step)
}

/// The project's map, one line per entry, each screen under the one it lives in; or one entry
/// in full.
pub async fn map_show(
    api: &Api,
    org: &str,
    project: &str,
    entry: Option<&str>,
) -> anyhow::Result<String> {
    let map = api.get(&map_path(org, project)).await?;
    match entry {
        None => Ok(map_text(org, &map)),
        Some(slug) => {
            let found = map["entries"]
                .as_array()
                .and_then(|list| list.iter().find(|e| e["slug"] == slug))
                .with_context(|| format!("{project}'s feature map has no entry {slug}"))?;
            Ok(entry_text(found))
        }
    }
}

/// The entries in the order a tree lists them, each with how deep it stands: each screen that
/// lives in no other (or whose parent is not in the map), then the screens inside it.
fn tree(entries: &[Value]) -> Vec<(&Value, usize)> {
    let slug = |e: &Value| e["slug"].as_str().unwrap_or("").to_owned();
    let known: std::collections::BTreeSet<String> = entries.iter().map(slug).collect();
    let mut rows = Vec::new();
    let mut placed = std::collections::BTreeSet::new();
    fn place<'a>(
        e: &'a Value,
        depth: usize,
        all: &'a [Value],
        rows: &mut Vec<(&'a Value, usize)>,
        placed: &mut std::collections::BTreeSet<String>,
    ) {
        let me = e["slug"].as_str().unwrap_or("").to_owned();
        if !placed.insert(me.clone()) {
            return;
        }
        rows.push((e, depth));
        for child in all
            .iter()
            .filter(|c| c["parent"].as_str() == Some(me.as_str()))
        {
            place(child, depth + 1, all, rows, placed);
        }
    }
    for e in entries {
        let root = e["parent"]
            .as_str()
            .is_none_or(|p| !known.contains(p) || Some(p) == e["slug"].as_str());
        if root {
            place(e, 0, entries, &mut rows, &mut placed);
        }
    }
    for e in entries {
        place(e, 0, entries, &mut rows, &mut placed);
    }
    rows
}

pub fn map_text(org: &str, map: &Value) -> String {
    let project = map["project"].as_str().unwrap_or("?");
    let mut out = String::new();
    let counts = &map["counts"];
    let _ = writeln!(
        out,
        "{project}'s feature map, version {}: {} seen, {} stale, {} proposals.",
        map["version"], counts["seen"], counts["stale"], counts["proposals"]
    );
    let survey = &map["survey"];
    let schedule = survey["schedule_text"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| format!("{s}, next {}", survey["next_at"].as_str().unwrap_or("?")))
        .unwrap_or_else(|| "by hand only".to_owned());
    let last = &survey["last"];
    let _ = writeln!(
        out,
        "Surveys: {schedule}; last {}.{}",
        if last.is_null() {
            "none".to_owned()
        } else {
            format!(
                "{} {} ({})",
                last["status"].as_str().unwrap_or("?"),
                last["created_at"].as_str().unwrap_or("?"),
                last["summary"]
                    .as_str()
                    .or(last["cause"].as_str())
                    .unwrap_or("no summary")
            )
        },
        if survey["browser"] == true {
            ""
        } else {
            " No connection is granted to verify: a survey needs the browser."
        }
    );
    let flows = map["flows"].as_array().map_or(0, Vec::len);
    let backlog = map["backlog"].as_array().map_or(0, Vec::len);
    if flows > 0 || backlog > 0 {
        let stale = counts["stale_flows"].as_u64().unwrap_or(0);
        let _ = writeln!(
            out,
            "Flows: {flows}{} (`thrumctl map flows {} {project}`). Not opened yet: {backlog}{}.",
            if stale > 0 {
                format!(", {stale} with a stale step")
            } else {
                String::new()
            },
            org.to_uppercase(),
            if backlog > 0 {
                " (the next survey starts with them)"
            } else {
                ""
            }
        );
    }
    let entries = map["entries"].as_array().cloned().unwrap_or_default();
    if entries.is_empty() {
        let _ = writeln!(
            out,
            "\nNothing is mapped yet: verify runs fill it, and `thrumctl map survey {org} {project}` \
             walks the whole app."
        );
        return out;
    }
    out.push('\n');
    for (e, depth) in tree(&entries) {
        let proposals = e["proposals"].as_array().map_or(0, Vec::len);
        let stale_actions = e["actions"]
            .as_array()
            .map_or(0, |a| a.iter().filter(|a| a["status"] == "stale").count());
        let kind = e["kind"]
            .as_str()
            .filter(|k| *k != "page")
            .map(|k| format!("{k}: "))
            .unwrap_or_default();
        let slug = format!(
            "{}{}",
            "  ".repeat(depth),
            e["slug"].as_str().unwrap_or("?")
        );
        let _ = writeln!(
            out,
            "{slug:<28} {:<5} {kind}{} — {}{}{}  ({})",
            e["status"].as_str().unwrap_or("?"),
            e["title"].as_str().unwrap_or("?"),
            reach(e),
            if proposals > 0 {
                format!("  [{proposals} proposed]")
            } else {
                String::new()
            },
            if stale_actions > 0 {
                format!(
                    "  [{stale_actions} stale action{}]",
                    if stale_actions == 1 { "" } else { "s" }
                )
            } else {
                String::new()
            },
            seen_by(e)
        );
    }
    if backlog > 0 {
        let _ = writeln!(out, "\nNot opened yet:");
        for b in map["backlog"].as_array().into_iter().flatten() {
            let _ = writeln!(
                out,
                "- {}{}{}",
                b["label"].as_str().unwrap_or("?"),
                b["where"]
                    .as_str()
                    .map(|w| format!(" ({w})"))
                    .unwrap_or_default(),
                b["reason"]
                    .as_str()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default()
            );
        }
    }
    out
}

/// A run, as a line says who saw something: `AC-12's verify`, `a survey`.
fn run_by(seen: &Value) -> String {
    match seen["item"].as_str() {
        Some(key) => format!("{key}'s verify"),
        None => "a survey".to_owned(),
    }
}

pub fn entry_text(e: &Value) -> String {
    let mut out = String::new();
    let staff: Vec<&str> = e["staff_fields"]
        .as_array()
        .map(|f| f.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mark = |field: &str| {
        if staff.contains(&field) {
            " (staff's)"
        } else {
            ""
        }
    };
    let _ = writeln!(
        out,
        "{} — {}{} [{}]",
        e["slug"].as_str().unwrap_or("?"),
        e["title"].as_str().unwrap_or("?"),
        mark("title"),
        e["status"].as_str().unwrap_or("?")
    );
    if let Some(why) = e["status_reason"].as_str() {
        let _ = writeln!(out, "Stale: {why}");
    }
    let list = |v: &Value| -> String {
        v.as_array()
            .map(|l| {
                l.iter()
                    .map(|x| match x {
                        Value::String(s) => s.clone(),
                        Value::Object(o) if o.contains_key("label") => action_line(x),
                        Value::Object(o) if o.contains_key("keys") => format!(
                            "{} {}",
                            o["keys"].as_str().unwrap_or(""),
                            o["does"].as_str().unwrap_or("")
                        ),
                        Value::Object(o) => format!(
                            "{} {}",
                            o["method"].as_str().unwrap_or(""),
                            o["path"].as_str().unwrap_or("")
                        ),
                        other => other.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default()
    };
    if let Some(kind) = e["kind"].as_str().filter(|k| *k != "page") {
        let _ = writeln!(out, "Kind{}: {kind}", mark("kind"));
    }
    for (label, field) in [
        ("Inside", "parent"),
        ("Step", "step"),
        ("Area", "area"),
        ("Path", "url"),
        ("Shows", "summary"),
        ("Notes", "notes"),
    ] {
        if let Some(v) = e[field].as_str() {
            let _ = writeln!(out, "{label}{}: {v}", mark(field));
        }
    }
    for (label, field, sep) in [
        ("Menu", "menu", " › "),
        ("Fields", "fields", ""),
        ("Shortcuts", "shortcuts", ""),
        ("API", "api", ""),
    ] {
        let text = if sep.is_empty() {
            list(&e[field])
        } else {
            e[field]
                .as_array()
                .map(|l| {
                    l.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(sep)
                })
                .unwrap_or_default()
        };
        if !text.is_empty() {
            let _ = writeln!(out, "{label}{}: {text}", mark(field));
        }
    }
    let actions = e["actions"].as_array().cloned().unwrap_or_default();
    if !actions.is_empty() {
        let _ = writeln!(
            out,
            "Actions{} (Label [kind] ! → screen: state | condition; ! changes data):",
            mark("actions")
        );
        for a in &actions {
            let seen = &a["seen"];
            let _ = writeln!(
                out,
                "  - {}{}  ({})",
                action_line(a),
                match (a["status"].as_str(), a["status_reason"].as_str()) {
                    (Some("stale"), Some(why)) => format!("  [stale: {why}]"),
                    (Some("stale"), None) => "  [stale]".to_owned(),
                    _ => String::new(),
                },
                if seen.is_null() {
                    "no run has seen it yet".to_owned()
                } else {
                    format!(
                        "seen {} by {}",
                        seen["at"].as_str().unwrap_or("?").get(..10).unwrap_or("?"),
                        run_by(seen)
                    )
                }
            );
        }
    }
    let _ = writeln!(out, "{}", seen_by(e));
    if let Some(shot) = e["screenshot"]["name"].as_str() {
        let _ = writeln!(out, "Screenshot: {shot}");
    }
    let proposals = e["proposals"].as_array().cloned().unwrap_or_default();
    if !proposals.is_empty() {
        let _ = writeln!(
            out,
            "\nA run saw these otherwise (`thrumctl map accept|dismiss … FIELD`):"
        );
        for p in proposals {
            let by = p["item"]
                .as_str()
                .map(|k| format!("{k}'s verify"))
                .unwrap_or_else(|| "a survey".to_owned());
            let value = match p["field"].as_str() {
                Some("actions") => list(&p["value"]),
                _ => p["value"].to_string(),
            };
            let _ = writeln!(
                out,
                "- {}: {value} ({by})",
                p["field"].as_str().unwrap_or("?"),
            );
        }
    }
    out
}

/// The project's flows, one line each.
pub async fn map_flows(api: &Api, org: &str, project: &str) -> anyhow::Result<String> {
    let map = api.get(&map_path(org, project)).await?;
    let flows = map["flows"].as_array().cloned().unwrap_or_default();
    if flows.is_empty() {
        return Ok(format!(
            "No flow in {project}'s feature map yet: a verify run records the one it walked, and \
             `thrumctl map flow edit {} {project} SLUG --title … --step …` writes one.\n",
            org.to_uppercase()
        ));
    }
    let mut out = String::new();
    for f in &flows {
        let steps = f["steps"].as_array().map_or(0, Vec::len);
        let stale = f["steps"]
            .as_array()
            .map_or(0, |s| s.iter().filter(|s| !s["stale"].is_null()).count());
        let _ = writeln!(
            out,
            "{:<28} {:<5} {} — {steps} step{}{}{}  ({})",
            f["slug"].as_str().unwrap_or("?"),
            f["status"].as_str().unwrap_or("?"),
            f["title"].as_str().unwrap_or("?"),
            if steps == 1 { "" } else { "s" },
            if stale > 0 {
                format!(", {stale} stale")
            } else {
                String::new()
            },
            match f["proposals"].as_array().map_or(0, Vec::len) {
                0 => String::new(),
                n => format!("  [{n} proposed]"),
            },
            walked(f)
        );
    }
    Ok(out)
}

/// When a flow was last walked, and for which item.
fn walked(f: &Value) -> String {
    let w = &f["walked"];
    if w.is_null() {
        return "never walked by a run".to_owned();
    }
    format!(
        "walked {}{}",
        w["at"].as_str().unwrap_or("?").get(..10).unwrap_or("?"),
        w["item"]
            .as_str()
            .map(|k| format!(" for {k}"))
            .unwrap_or_default()
    )
}

/// One flow in full: its steps, each with where its action leads and why it no longer holds.
pub fn flow_text(f: &Value) -> String {
    let staff: Vec<&str> = f["staff_fields"]
        .as_array()
        .map(|s| s.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mark = |field: &str| {
        if staff.contains(&field) {
            " (staff's)"
        } else {
            ""
        }
    };
    let mut out = format!(
        "{} — {}{} [{}]\n",
        f["slug"].as_str().unwrap_or("?"),
        f["title"].as_str().unwrap_or("?"),
        mark("title"),
        f["status"].as_str().unwrap_or("?")
    );
    if let Some(summary) = f["summary"].as_str() {
        let _ = writeln!(out, "{summary}{}", mark("summary"));
    }
    let _ = writeln!(out, "Steps{} (screen: action | note):", mark("steps"));
    for (n, s) in f["steps"].as_array().into_iter().flatten().enumerate() {
        let mut leads = String::new();
        if s["changes_data"] == true {
            leads.push_str(" ! changes data");
        }
        if let Some(to) = s["to"].as_str() {
            let _ = write!(leads, " → {to}");
        }
        if let Some(state) = s["state"].as_str() {
            let _ = write!(leads, ": {state}");
        }
        let _ = writeln!(
            out,
            "{:>3}. {}{leads}{}",
            n + 1,
            step_line(s),
            s["stale"]
                .as_str()
                .map(|w| format!("  [stale: {w}]"))
                .unwrap_or_default()
        );
    }
    let _ = writeln!(out, "{}", walked(f));
    let proposals = f["proposals"].as_array().cloned().unwrap_or_default();
    if !proposals.is_empty() {
        let _ = writeln!(
            out,
            "\nA run walked it otherwise (`thrumctl map flow accept|dismiss … FIELD`):"
        );
        for p in proposals {
            let value = match p["field"].as_str() {
                Some("steps") => p["value"]
                    .as_array()
                    .map(|s| s.iter().map(step_line).collect::<Vec<_>>().join("; "))
                    .unwrap_or_default(),
                _ => p["value"].to_string(),
            };
            let _ = writeln!(
                out,
                "- {}: {value} ({})",
                p["field"].as_str().unwrap_or("?"),
                run_by(&p)
            );
        }
    }
    out
}

/// One flow of the project's map in full.
pub async fn map_flow_show(
    api: &Api,
    org: &str,
    project: &str,
    flow: &str,
) -> anyhow::Result<String> {
    let map = api.get(&map_path(org, project)).await?;
    let found = map["flows"]
        .as_array()
        .and_then(|list| list.iter().find(|f| f["slug"] == flow))
        .with_context(|| format!("{project}'s feature map has no flow {flow}"))?;
    Ok(flow_text(found))
}

/// Staff's edit of a flow, or a new one (docs/api.md `FlowEdit`).
pub async fn map_flow_edit(
    api: &Api,
    org: &str,
    project: &str,
    flow: &str,
    edit: Value,
) -> anyhow::Result<Value> {
    api.put(&format!("{}/flows/{flow}", map_path(org, project)), edit)
        .await
}

pub async fn map_flow_delete(
    api: &Api,
    org: &str,
    project: &str,
    flow: &str,
) -> anyhow::Result<()> {
    api.delete(
        &format!("{}/flows/{flow}", map_path(org, project)),
        json!({}),
    )
    .await?;
    Ok(())
}

/// Accept or dismiss what a run walked of a flow's `field` (`title`, `summary`, `steps`).
pub async fn map_flow_decide(
    api: &Api,
    org: &str,
    project: &str,
    flow: &str,
    field: &str,
    accept: bool,
) -> anyhow::Result<Value> {
    api.post(
        &format!(
            "{}/flows/{flow}/proposals/{field}/{}",
            map_path(org, project),
            if accept { "accept" } else { "dismiss" }
        ),
        json!({}),
    )
    .await
}

/// Staff's edit of an entry, or a new one (docs/api.md `EntryEdit`).
pub async fn map_edit(
    api: &Api,
    org: &str,
    project: &str,
    entry: &str,
    edit: Value,
) -> anyhow::Result<Value> {
    api.put(&format!("{}/entries/{entry}", map_path(org, project)), edit)
        .await
}

pub async fn map_mark(
    api: &Api,
    org: &str,
    project: &str,
    entry: &str,
    status: &str,
    reason: Option<&str>,
) -> anyhow::Result<Value> {
    let mut body = json!({ "status": status });
    if let Some(r) = reason {
        body["reason"] = json!(r);
    }
    api.post(
        &format!("{}/entries/{entry}/mark", map_path(org, project)),
        body,
    )
    .await
}

pub async fn map_delete(api: &Api, org: &str, project: &str, entry: &str) -> anyhow::Result<()> {
    api.delete(
        &format!("{}/entries/{entry}", map_path(org, project)),
        json!({}),
    )
    .await?;
    Ok(())
}

/// Accept or dismiss a run's proposal of `field`.
pub async fn map_decide(
    api: &Api,
    org: &str,
    project: &str,
    entry: &str,
    field: &str,
    accept: bool,
) -> anyhow::Result<Value> {
    api.post(
        &format!(
            "{}/entries/{entry}/proposals/{field}/{}",
            map_path(org, project),
            if accept { "accept" } else { "dismiss" }
        ),
        json!({}),
    )
    .await
}

/// What changed, newest first: of one entry, or of the whole map.
pub async fn map_history(
    api: &Api,
    org: &str,
    project: &str,
    entry: Option<&str>,
) -> anyhow::Result<String> {
    let path = match entry {
        Some(e) => format!("{}/changes?entry={e}", map_path(org, project)),
        None => format!("{}/changes", map_path(org, project)),
    };
    Ok(changes_text(&api.get(&path).await?))
}

/// What changed of one flow, newest first.
pub async fn map_flow_history(
    api: &Api,
    org: &str,
    project: &str,
    flow: &str,
) -> anyhow::Result<String> {
    let path = format!("{}/changes?flow={flow}", map_path(org, project));
    Ok(changes_text(&api.get(&path).await?))
}

pub fn changes_text(list: &Value) -> String {
    let rows = list.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return "Nothing changed yet.\n".to_owned();
    }
    let mut out = String::new();
    for c in rows {
        let by = c["by"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| c["item"].as_str().map(|k| format!("{k}'s verify")))
            .unwrap_or_else(|| "a survey".to_owned());
        let fields: Vec<String> = c["fields"]
            .as_object()
            .map(|f| f.keys().cloned().collect())
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "v{:<4} {} {:<24} {:<9} by {by}{}",
            c["version"],
            c["at"].as_str().unwrap_or("?").get(..16).unwrap_or("?"),
            // A flow's change names it as one.
            c["entry"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| c["flow"].as_str().map(|f| format!("flow {f}")))
                .unwrap_or_else(|| "?".to_owned()),
            c["kind"].as_str().unwrap_or("?"),
            if fields.is_empty() {
                String::new()
            } else {
                format!(": {}", fields.join(", "))
            }
        );
    }
    out
}

/// Start a survey of the project now.
pub async fn map_survey(api: &Api, org: &str, project: &str) -> anyhow::Result<Value> {
    api.post(&format!("{}/surveys", map_path(org, project)), json!({}))
        .await
}

/// The project's surveys, newest first.
pub async fn map_surveys(api: &Api, org: &str, project: &str) -> anyhow::Result<String> {
    let list = api
        .get(&format!("{}/surveys", map_path(org, project)))
        .await?;
    let rows = list.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return Ok(format!(
            "No survey of {project} yet: `thrumctl map survey {} {project}` starts one.\n",
            org.to_uppercase()
        ));
    }
    let mut out = String::new();
    for r in rows {
        let _ = writeln!(
            out,
            "{}  {:<8} {:<8} {}  seen {} added {} stale {} not opened {}  {}  {}",
            r["id"].as_str().unwrap_or("?"),
            r["status"].as_str().unwrap_or("?"),
            r["trigger"].as_str().unwrap_or("?"),
            r["created_at"]
                .as_str()
                .unwrap_or("?")
                .get(..16)
                .unwrap_or("?"),
            r["seen"],
            r["added"],
            r["stale"],
            r["not_opened"].as_u64().unwrap_or(0),
            usd_text(r["cost_usd_micros"].as_u64().unwrap_or(0)),
            r["summary"].as_str().or(r["cause"].as_str()).unwrap_or("")
        );
    }
    Ok(out)
}

/// One survey with its report.
pub async fn survey_report(api: &Api, id: &str) -> anyhow::Result<String> {
    let r = api.get(&format!("/feature-surveys/{id}")).await?;
    let mut out = format!(
        "Survey of {} ({}, {}): {}\nSeen {}, added {}, stale {}, proposed {}, not opened {}; cost \
         {}.\n",
        r["project"].as_str().unwrap_or("?"),
        r["status"].as_str().unwrap_or("?"),
        r["trigger"].as_str().unwrap_or("?"),
        r["summary"]
            .as_str()
            .or(r["cause"].as_str())
            .unwrap_or("no summary"),
        r["seen"],
        r["added"],
        r["stale"],
        r["proposed"],
        r["not_opened"].as_u64().unwrap_or(0),
        usd_text(r["cost_usd_micros"].as_u64().unwrap_or(0)),
    );
    if let Some(report) = r["report"].as_str() {
        let _ = write!(out, "\n{report}\n");
    }
    Ok(out)
}

/// What `thrumctl map schedule` changes; the settings it does not name keep their value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScheduleChange {
    /// `Some(None)`: by hand only.
    pub cron: Option<Option<String>>,
    pub timezone: Option<String>,
    pub max_usd_micros: Option<u64>,
    /// The most turns one survey may take (1 to 400).
    pub max_turns: Option<u32>,
    /// The labels a runner needs to take a survey; `Some(vec![])`: any runner with tasks.
    /// `None` keeps them; never set, they are the workflow's verify step's.
    pub runner_labels: Option<Vec<String>>,
}

/// The survey's settings with `change` made, sent whole (the board's own defaults kept).
pub async fn map_schedule(
    api: &Api,
    org: &str,
    project: &str,
    change: &ScheduleChange,
) -> anyhow::Result<Value> {
    let map = api.get(&map_path(org, project)).await?;
    let mut settings = map["survey"]["settings"].clone();
    if let Some(cron) = &change.cron {
        settings["schedule"] = json!(cron);
    }
    if let Some(tz) = &change.timezone {
        settings["timezone"] = json!(tz);
    }
    if let Some(usd) = change.max_usd_micros {
        settings["max_usd_micros"] = json!(usd);
    }
    if let Some(turns) = change.max_turns {
        settings["max_turns"] = json!(turns);
    }
    if let Some(labels) = &change.runner_labels {
        settings["runner_labels"] = json!(labels);
    }
    api.put(&format!("{}/survey", map_path(org, project)), settings)
        .await
}

/// A file a verify session attaches (`thrumctl submit --feature-results-file`): what
/// it proved of each sub-feature, `{ features, notes? }` as a verify answers it, the features
/// alone as an array, or a whole `feature-results/v1` file. Read as the runner reads an answer;
/// anything it would leave out is said instead, so the session mends it.
pub fn feature_results_file(text: &str) -> anyhow::Result<thrum_protocol::FeatureResults> {
    let value: Value = serde_json::from_str(text).context("the feature results are not JSON")?;
    let (results, left_out) = thrum_protocol::FeatureResults::salvage(&value);
    match results {
        Some(r) if left_out.is_empty() => Ok(r),
        _ => anyhow::bail!(
            "the feature results do not hold:\n- {}",
            if left_out.is_empty() {
                "they name no feature".to_owned()
            } else {
                left_out.join("\n- ")
            }
        ),
    }
}

/// A spec session's `--features-file`: the features its change touches, a JSON
/// array of `{ id, repository?, change: add|change|remove|uses, sub_features? }`.
pub fn read_feature_changes(path: &Path) -> anyhow::Result<Vec<thrum_protocol::FeatureChange>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let changes: Vec<thrum_protocol::FeatureChange> =
        serde_json::from_str(&text).with_context(|| {
            format!(
                "{}: [{{id, repository?, change: add|change|remove|uses, sub_features?}}]",
                path.display()
            )
        })?;
    let problems = thrum_protocol::check_feature_changes(&changes);
    anyhow::ensure!(
        problems.is_empty(),
        "{}:\n- {}",
        path.display(),
        problems.join("\n- ")
    );
    Ok(changes)
}

/// A file a verify session attaches (`thrumctl submit --feature-map-file`): a `feature-map/v2`
/// (or `v1`) report, `{ screens, flows? }` as a verify answers it, or the bare list of its
/// screens. It is read as the board reads a run's file, and anything the board would leave out
/// is said instead, so a person's session mends it; what holds is written as `feature-map/v2`.
pub fn feature_map_file(text: &str) -> anyhow::Result<Vec<u8>> {
    let value: Value = serde_json::from_str(text).context("the feature map is not JSON")?;
    let report = match value {
        Value::Array(_) => json!({ "schema": "feature-map/v2", "screens": value }),
        Value::Object(mut o) if !o.contains_key("schema") => {
            o.insert("schema".to_owned(), json!("feature-map/v2"));
            Value::Object(o)
        }
        other => other,
    };
    let salvaged = thrum_protocol::FeatureMapReport::salvage_file(&serde_json::to_vec(&report)?);
    match salvaged.report {
        Some(report) if salvaged.left_out.is_empty() => Ok(serde_json::to_vec_pretty(&report)?),
        _ => anyhow::bail!(
            "the feature map does not hold:\n- {}",
            salvaged.left_out.join("\n- ")
        ),
    }
}
