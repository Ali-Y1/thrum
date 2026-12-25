//! One item as text.

use super::*;

/// What an item waits for in its column, as the card says it to the reader: what
/// waits for them (`needs_you`), or who it waits for. A link that holds it is said
/// by [`waiting_for`].
pub(super) fn waiting_text(waiting: &Value, needs_you: bool) -> Option<String> {
    let station = waiting["station"].as_str().unwrap_or("station");
    let text = match (waiting["kind"].as_str()?, needs_you) {
        ("reporter", true) => "waits for your answer".to_owned(),
        ("reporter", false) => "waits for the reporter".to_owned(),
        ("held", mine) => format!(
            "held by the {station} ({}){}",
            waiting["verdict"].as_str().unwrap_or("?"),
            if mine { "" } else { ", waits for staff" }
        ),
        ("approval", true) => format!("the {station} waits for your approval"),
        ("approval", false) => format!("the {station} waits for staff's approval"),
        ("tester", true) => "waits for your test".to_owned(),
        ("tester", false) => "waits for a tester".to_owned(),
        // The board merges it, or says why it leaves the merge to staff.
        ("merge", _) if waiting["board"]["merges"] == true => format!(
            "the board merges this when {}",
            waiting["board"]["because"]
                .as_str()
                .unwrap_or("it qualifies")
        ),
        ("merge", mine) => {
            let mut text = if mine {
                "waits for you to merge".to_owned()
            } else {
                "waits for staff to merge".to_owned()
            };
            if let Some(why) = waiting["board"]["because"].as_str() {
                let _ = write!(text, ": {why}");
            }
            // The CI jobs that failed again after the board reran them once.
            let failed: Vec<&str> = waiting["ci_failed"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if !failed.is_empty() {
                let _ = write!(text, "; CI failed again: {}", failed.join(", "));
            }
            text
        }
        _ => return None,
    };
    Some(text)
}

/// A cause a runner reports, in words.
fn cause_text(cause: &str) -> &str {
    match cause {
        "agent_sign_in" => "Claude Code could not sign in",
        "disk_full" => "its disk is full",
        "repository_access" => "it could not reach a repository",
        "model_provider" => "the model provider was overloaded or unreachable",
        other => other,
    }
}

/// Why queued jobs find no runner, in words.
fn stranded_text(why: &str) -> &str {
    match why {
        "unhealthy" => "their runners cannot work",
        "paused" => "their runners are paused",
        "offline" => "no runner with their labels is online",
        "no_runner" => "no runner carries their labels",
        other => other,
    }
}

/// What the board needs from staff outside its items (`GET /orgs/{key}/attention`),
/// one `▶` line each: a runner that cannot work, with what fixes it, and the queued jobs no
/// runner may take, by why. Empty when nothing needs them.
pub fn attention_text(attention: &Value) -> String {
    let mut o = String::new();
    for r in attention["runners"].as_array().into_iter().flatten() {
        let h = &r["health"];
        let since = h["since"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| {
                format!(
                    " since {}",
                    t.with_timezone(&chrono::Utc).format("%Y-%m-%d %H:%M UTC")
                )
            })
            .unwrap_or_default();
        let _ = writeln!(
            o,
            "▶ runner {} cannot work{since}: {}. {}",
            r["name"].as_str().unwrap_or("?"),
            cause_text(h["cause"].as_str().unwrap_or("?")),
            h["fix"].as_str().unwrap_or("").trim()
        );
    }
    let mut by_why: Vec<(&str, Vec<String>)> = Vec::new();
    for w in attention["waiting"].as_array().into_iter().flatten() {
        let why = w["why"].as_str().unwrap_or("?");
        let job = format!(
            "{} {}",
            w["item"]["key"].as_str().unwrap_or("?"),
            w["station"].as_str().unwrap_or("?")
        );
        match by_why.iter_mut().find(|(k, _)| *k == why) {
            Some((_, jobs)) => jobs.push(job),
            None => by_why.push((why, vec![job])),
        }
    }
    for (why, jobs) in by_why {
        let _ = writeln!(
            o,
            "▶ {} job{} wait{} with no runner that may take {} ({}): {}",
            jobs.len(),
            if jobs.len() == 1 { "" } else { "s" },
            if jobs.len() == 1 { "s" } else { "" },
            if jobs.len() == 1 { "it" } else { "them" },
            stranded_text(why),
            jobs.join(", ")
        );
    }
    o
}

/// The org's attention list for staff; nothing for others, and from a board that has none.
pub(super) async fn attention(api: &Api, key: &str) -> anyhow::Result<String> {
    match api.get(&format!("/orgs/{key}/attention")).await {
        Ok(a) => Ok(attention_text(&a)),
        Err(e)
            if e.downcast_ref::<Refused>().is_some_and(|r| {
                matches!(
                    r.status,
                    reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::FORBIDDEN
                )
            }) =>
        {
            Ok(String::new())
        }
        Err(e) => Err(e),
    }
}

/// The links that still hold an item: `AC-2 to be merged`, `AC-1.1 to pass its build`.
pub(super) fn waiting_for(blocked_by: &Value) -> String {
    blocked_by
        .as_array()
        .into_iter()
        .flatten()
        .filter(|w| w["reached"] != true)
        .map(|w| {
            format!(
                "{} to {}",
                w["key"].as_str().unwrap_or("?"),
                until_text(w["until"].as_str().unwrap_or("?"))
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Who made a link and why, after its line: ` · set by the plan station: reason`,
/// ` · set by Sam`; nothing for a link the board made at a split.
fn wait_set_by(wait: &Value) -> String {
    let by = &wait["set_by"];
    let who = match (
        by["kind"].as_str(),
        by["station"].as_str(),
        by["name"].as_str(),
    ) {
        (Some("agent"), Some(station), _) => format!("the {station} station"),
        (Some("agent"), None, _) => "a station".to_owned(),
        (Some(_), _, Some(name)) => name.to_owned(),
        (Some(kind), _, None) => kind.to_owned(),
        (None, ..) => return String::new(),
    };
    match wait["reason"].as_str().filter(|r| !r.trim().is_empty()) {
        Some(reason) => format!(" · set by {who}: {}", reason.trim()),
        None => format!(" · set by {who}"),
    }
}

/// What a link waits for, after "to": `be merged`, or for a stack `pass its build`.
pub(super) fn until_text(until: &str) -> String {
    match until {
        "stack" => "pass its build (it stacks on it)".to_owned(),
        other => format!("be {other}"),
    }
}

/// A split item's parts (`PartRow`s), one line each, in number order:
/// `AC-11.1 [api 1/2] title · Build · <pull request> · waits for … · behind · build running`.
pub fn part_rows(parts: &Value) -> Vec<String> {
    let mut rows: Vec<&Value> = parts.as_array().into_iter().flatten().collect();
    rows.sort_by_key(|p| p["number"].as_u64().unwrap_or(0));
    rows.into_iter().map(part_row).collect()
}

pub(super) fn part_row(p: &Value) -> String {
    let repository = p["repository"].as_str().unwrap_or("?");
    let place = match (p["stack"]["index"].as_u64(), p["stack"]["size"].as_u64()) {
        (Some(i), Some(n)) => format!("[{repository} {i}/{n}]"),
        _ => format!("[{repository}]"),
    };
    let mut row = format!(
        "{} {place} {} · {}{}",
        p["key"].as_str().unwrap_or("?"),
        p["title"].as_str().unwrap_or(""),
        label(p["state"].as_str().unwrap_or("?")),
        p["outcome"]
            .as_str()
            .map(|o| format!(" ({})", label(o)))
            .unwrap_or_default()
    );
    if let Some(url) = p["pull_request"]["url"].as_str() {
        let _ = write!(row, " · {url}");
    }
    let waits: Vec<String> = p["waits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|w| w["reached"] != true)
        .map(|w| {
            format!(
                "{} ({})",
                w["key"].as_str().unwrap_or("?"),
                w["until"].as_str().unwrap_or("?")
            )
        })
        .collect();
    if !waits.is_empty() {
        let _ = write!(row, " · waits for {}", waits.join(", "));
    }
    if p["behind"] == true {
        let _ = write!(row, " · behind");
    }
    if let Some(w) =
        working(&p["jobs"], None).or_else(|| waiting_text(&p["waiting"], p["needs_you"] == true))
    {
        let _ = write!(row, " · {w}");
    }
    row
}

/// Each station's thinking on an item (staff only): what its next run gets, and who chose.
pub(super) fn thinking_lines(thinking: &Value) -> Vec<String> {
    thinking
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            format!(
                "- {}: {} · {} (chosen by {}{})",
                t["station"].as_str().unwrap_or("?"),
                t["model"].as_str().unwrap_or("the step's model"),
                t["effort"].as_str().unwrap_or("the step's effort"),
                t["chosen_by"].as_str().unwrap_or("?"),
                if t["capped"] == true {
                    ", capped at the step"
                } else {
                    ""
                }
            )
        })
        .collect()
}

/// One item as text: state, contract, stations, what you may do, the conversation.
pub async fn show(api: &Api, key: &str) -> anyhow::Result<String> {
    let item = api.get(&format!("/items/{key}")).await?;
    if item["kind"] == "epic" {
        return Ok(show_epic(&item));
    }
    let said = api.get(&format!("/items/{key}/messages")).await?;
    let mut o = String::new();
    let _ = writeln!(
        o,
        "# {} {}\n",
        item["key"].as_str().unwrap_or(key),
        item["title"].as_str().unwrap_or("")
    );
    let _ = writeln!(
        o,
        "- State: {}{}{}\n- Kind: {} · project: {} · space: {}",
        label(item["state"].as_str().unwrap_or("?")),
        item["outcome"]
            .as_str()
            .map(|w| format!(" ({})", label(w)))
            .unwrap_or_default(),
        working(&item["jobs"], item["driven"]["by"].as_str())
            .or_else(|| waiting_text(&item["waiting"], item["needs_you"] == true))
            .map(|w| format!(" · {w}"))
            .unwrap_or_default(),
        item["kind"].as_str().unwrap_or(""),
        item["project"]["name"].as_str().unwrap_or(""),
        // No space: an internal item.
        item["space"]["name"].as_str().unwrap_or("internal")
    );
    if let Some(p) = item["priority"].as_str() {
        let _ = writeln!(o, "- Priority: {p}{}", label_marks(&item));
    }
    if let Some(by) = item["driven"]["by"].as_str() {
        let _ = writeln!(
            o,
            "- Driven from {by}'s session until {}: no runner takes its jobs",
            item["driven"]["until"].as_str().unwrap_or("?")
        );
    }
    if let Some(epic) = item["epic"]["key"].as_str() {
        let _ = writeln!(
            o,
            "- Epic: {epic} {}",
            item["epic"]["title"].as_str().unwrap_or("")
        );
    }
    o.push_str(&follow_up_lines(&item));
    let moves: Vec<String> = item["moves"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let to = m["to"].as_str().unwrap_or("?");
            let to = if m["reason"] == true {
                format!("{to} (with a reason)")
            } else {
                to.to_owned()
            };
            let to = to.as_str();
            let req = m["requires"].as_array().filter(|r| !r.is_empty());
            match req {
                Some(r) => format!(
                    "{to} (approves the {}{})",
                    r.iter()
                        .filter_map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    if m["ready"] == true {
                        ""
                    } else {
                        ", not ready"
                    }
                ),
                None => to.to_owned(),
            }
        })
        .collect();
    if !moves.is_empty() {
        let _ = writeln!(o, "- Moves you may make: {}", moves.join(", "));
    }
    let reruns: Vec<&str> = item["reruns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str())
        .collect();
    if !reruns.is_empty() {
        let _ = writeln!(o, "- Stations you may run here: {}", reruns.join(", "));
    }
    let column: Vec<&str> = item["column_stations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str())
        .collect();
    if !column.is_empty() {
        let _ = writeln!(o, "- This column runs, in order: {}", column.join(" → "));
    }
    if item["part_of"].is_object() {
        let part = &item["part_of"];
        let repository = part["repository"].as_str().unwrap_or("?");
        let _ = writeln!(
            o,
            "- Part {} of {} ({}), in {repository}{}",
            part["number"].as_u64().unwrap_or(0),
            part["key"].as_str().unwrap_or("?"),
            part["title"].as_str().unwrap_or(""),
            match (
                part["stack"]["index"].as_u64(),
                part["stack"]["size"].as_u64()
            ) {
                (Some(i), Some(n)) => format!(", [{repository} {i}/{n}]"),
                _ => String::new(),
            }
        );
        let _ = writeln!(
            o,
            "- Branch {}{}{}",
            item["branch"].as_str().unwrap_or("?"),
            part["base"]
                .as_str()
                .map(|b| format!(", built on {b} (its pull request targets it)"))
                .unwrap_or_default(),
            if part["behind"] == true {
                " · behind: the part below got new commits; its next build merges them in"
            } else {
                ""
            }
        );
    }
    for w in item["blocked_by"].as_array().into_iter().flatten() {
        let _ = writeln!(
            o,
            "- Waits for {} to {}: it is {}{}{}{}",
            w["key"].as_str().unwrap_or("?"),
            until_text(w["until"].as_str().unwrap_or("?")),
            label(w["state"].as_str().unwrap_or("?")),
            if w["reached"] == true { " (met)" } else { "" },
            // A part waits for what its item waits for.
            w["via"]
                .as_str()
                .map(|via| format!(" · through {via}"))
                .unwrap_or_default(),
            wait_set_by(w)
        );
    }
    let rows = part_rows(&item["parts"]);
    if !rows.is_empty() {
        o.push_str(
            "\n## Parts\n\nIts work is in its parts; it follows them. A stack is merged bottom \
             up, with merge commits.\n\n",
        );
        for row in rows {
            let _ = writeln!(o, "- {row}");
        }
    }
    let decisions: Vec<&Value> = item["decisions"].as_array().into_iter().flatten().collect();
    if !decisions.is_empty() {
        o.push_str(
            "\n## Decisions\n\nWhat its stations asked staff to choose (`thrumctl decide KEY ID \
             --choice N`).\n\n",
        );
        for d in decisions {
            let _ = writeln!(o, "- {}", decision_line(d));
        }
    }
    let thinking = thinking_lines(&item["thinking"]);
    if !thinking.is_empty() {
        o.push_str(
            "\n## Thinking\n\nWhat each station's next run gets (`thrumctl think` to choose).\n\n",
        );
        for line in thinking {
            let _ = writeln!(o, "{line}");
        }
    }
    let _ = writeln!(
        o,
        "\n## Report\n\n{}\n",
        item["body"].as_str().unwrap_or("").trim()
    );
    if let Some(c) = item["contract"].as_object() {
        for part in ["directive", "context", "verification"] {
            let _ = writeln!(
                o,
                "## {}\n\n{}\n",
                label(part),
                c.get(part).and_then(|v| v.as_str()).unwrap_or("").trim()
            );
        }
    }
    for s in item["stations"].as_array().into_iter().flatten() {
        let _ = writeln!(
            o,
            "## Latest {}: {}{} (in full: thrumctl artifact {key} {})\n\n{}\n",
            s["station"].as_str().unwrap_or("?"),
            s["verdict"].as_str().unwrap_or("?"),
            if s["approved"] == true {
                ", approved"
            } else {
                ""
            },
            s["station"].as_str().unwrap_or("?"),
            s["summary"].as_str().unwrap_or("").trim()
        );
    }
    for l in item["links"].as_array().into_iter().flatten() {
        let _ = writeln!(
            o,
            "- Link {}: {}",
            l["kind"].as_str().unwrap_or("?"),
            l["url"].as_str().unwrap_or("?")
        );
    }
    let messages = said["messages"].as_array().cloned().unwrap_or_default();
    if !messages.is_empty() {
        o.push_str("\n## Conversation\n\n");
        for m in messages {
            let who = if m["from"] == "agent" {
                "Assistant".to_owned()
            } else {
                format!(
                    "{} ({})",
                    m["name"].as_str().unwrap_or("?"),
                    m["from"].as_str().unwrap_or("?")
                )
            };
            let _ = writeln!(o, "**{who}:** {}", m["body"].as_str().unwrap_or("").trim());
            for (n, f) in m["files"].as_array().into_iter().flatten().enumerate() {
                let _ = writeln!(
                    o,
                    "- attached {} ({}): thrumctl download {key} {} {n}",
                    f["name"].as_str().unwrap_or("?"),
                    f["media_type"].as_str().unwrap_or("?"),
                    m["id"]
                );
            }
            o.push('\n');
        }
    }
    Ok(o)
}

/// One decision (docs/api.md `Decision`) as a line: its station, its key and short id, the
/// question, the options numbered from 1 with the recommended one marked, and where it stands.
pub fn decision_line(d: &Value) -> String {
    let id = d["id"].as_str().unwrap_or("?");
    let mut options: Vec<String> = d["options"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, o)| {
            format!(
                "{}. {}{}",
                i + 1,
                o["label"].as_str().unwrap_or("?"),
                if o["recommended"] == true {
                    " (recommended)"
                } else {
                    ""
                }
            )
        })
        .collect();
    if d["other"] == true {
        options.push("or your own".to_owned());
    }
    let status = d["status"].as_str().unwrap_or("?");
    // The board settles it unless staff answer first.
    let settles = d["settles_at"]
        .as_str()
        .filter(|_| status == "open")
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| {
            format!(
                " (the board takes the recommended option at {} unless you answer)",
                t.with_timezone(&chrono::Utc).format("%Y-%m-%d %H:%M UTC")
            )
        })
        .unwrap_or_default();
    let mut line = format!(
        "{} [{} · {}] {} — {} · {}{}{settles}",
        d["station"].as_str().unwrap_or("?"),
        d["key"].as_str().unwrap_or("?"),
        &id[..id.len().min(8)],
        d["question"].as_str().unwrap_or("").trim(),
        options.join(" · "),
        status,
        if d["blocking"] == true && status == "open" {
            " (holds the item)"
        } else {
            ""
        }
    );
    let answer = &d["answer"];
    if answer.is_object() {
        let chosen = match answer["choice"].as_u64() {
            Some(c) => d["options"][c as usize]["label"]
                .as_str()
                .unwrap_or("?")
                .to_owned(),
            None => answer["other"].as_str().unwrap_or("?").to_owned(),
        };
        let _ = write!(line, ": {chosen}");
        if let Some(note) = answer["note"].as_str() {
            let _ = write!(line, " ({note})");
        }
        if let Some(by) = answer["by"]["name"].as_str() {
            let _ = write!(line, ", by {by}");
        } else if answer["settled"] == true {
            line.push_str(", settled by the board");
        }
    }
    line
}
