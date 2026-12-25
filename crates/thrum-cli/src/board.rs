//! The board's columns as text.

use super::*;

/// An item key as people type it: `ac1`, `ac-1` and `AC-1` are all `AC-1`.
pub fn normalize_key(text: &str) -> String {
    let t = text.trim().to_uppercase();
    if t.contains('-') {
        return t;
    }
    match t.find(|c: char| c.is_ascii_digit()) {
        Some(at) if at > 0 => format!("{}-{}", &t[..at], &t[at..]),
        _ => t,
    }
}

pub(super) fn org_of(key: &str) -> &str {
    key.rsplit_once('-').map_or(key, |(p, _)| p)
}

pub(super) fn label(state: &str) -> String {
    let s = state.replace('_', " ");
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// What runs on an item, from its `jobs`; a queued job of an item `driven` from a person's
/// session waits for that session, not for a runner.
pub(super) fn working(jobs: &Value, driven: Option<&str>) -> Option<String> {
    let jobs = jobs.as_array()?;
    let job = jobs
        .iter()
        .find(|j| j["status"] == "leased")
        .or_else(|| jobs.first())?;
    let station = job["station"].as_str().unwrap_or("?");
    let by = job["by"].as_str();
    Some(if job["status"] == "leased" {
        match (job["claimed"].as_bool(), by) {
            (Some(true), Some(who)) => format!("{station} running in {who}'s Claude Code"),
            (_, Some(who)) => format!("{station} running on {who}"),
            _ => format!("{station} running"),
        }
    } else if let Some(who) = driven {
        format!("{station} waiting for {who}'s session")
    } else {
        format!("{station} waiting for a runner")
    })
}

/// What `board` asks the list for: search words, comma-separated priorities, labels
/// (all held) and kinds, and the order. Empty asks for everything in the board's order. `epic`
/// is applied here, to the list as it comes: `GET …/items?epic=` is staff only.
#[derive(Debug, Clone, Default)]
pub struct Find {
    pub q: Option<String>,
    pub priority: Option<String>,
    pub label: Option<String>,
    pub kind: Option<String>,
    pub sort: Option<String>,
    pub epic: EpicFilter,
    /// Every finished epic and every closed item, however long ago it closed.
    pub closed: bool,
}

impl Find {
    /// Whether it narrows the board to some of its items: an epic, words, a priority, a label
    /// or a kind. The org's own lines are left out then.
    fn narrows(&self) -> bool {
        self.epic != EpicFilter::All
            || [&self.q, &self.priority, &self.label, &self.kind]
                .iter()
                .any(|v| v.as_deref().is_some_and(|v| !v.trim().is_empty()))
    }

    /// `/orgs/{key}/items` with the filters as an encoded query.
    pub(super) fn items_path(&self, key: &str) -> String {
        let mut url = reqwest::Url::parse("http://board/").expect("a fixed URL");
        {
            let mut q = url.query_pairs_mut();
            for (name, value) in [
                ("q", &self.q),
                ("priority", &self.priority),
                ("label", &self.label),
                ("kind", &self.kind),
                ("sort", &self.sort),
            ] {
                if let Some(v) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                    q.append_pair(name, v);
                }
            }
        }
        match url.query().filter(|q| !q.is_empty()) {
            Some(query) => format!("/orgs/{key}/items?{query}"),
            None => format!("/orgs/{key}/items"),
        }
    }
}

/// Which items the board shows by epic: all of them, the items in no epic, or one
/// epic and its members.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum EpicFilter {
    #[default]
    All,
    /// `--epic none`: the items in no epic, and no epic cards.
    None,
    /// `--epic AC-25`: that epic's card and its members in their columns.
    One(String),
}

impl EpicFilter {
    /// `none` (any case), or an epic key as people type it.
    pub fn parse(text: &str) -> EpicFilter {
        if text.trim().eq_ignore_ascii_case("none") {
            EpicFilter::None
        } else {
            EpicFilter::One(normalize_key(text))
        }
    }
}

/// The board as text: every org you belong to (or one), its items by state. An item that
/// waits for you is marked `▶`; with `needs_you` only those are listed, under their
/// epic when they have one. `find` searches, filters and orders the list; its
/// `epic` names the org when none is given. Finished epics and items closed longer ago than
/// the org's `closed_days` are left out unless `find.closed`. A reader who flattened
/// the board sees no epic cards: every member stands in its column, tagged.
pub async fn board(
    api: &Api,
    org: Option<&str>,
    needs_you: bool,
    find: &Find,
) -> anyhow::Result<String> {
    let org = org.or(match &find.epic {
        EpicFilter::One(key) => Some(org_of(key)),
        _ => None,
    });
    let orgs = api.get("/orgs").await?;
    let flat = board_flat(api).await?;
    let mut out = String::new();
    for p in orgs.as_array().into_iter().flatten() {
        let key = p["key"].as_str().unwrap_or_default();
        if org.is_some_and(|want| !want.eq_ignore_ascii_case(key)) {
            continue;
        }
        let _ = writeln!(
            out,
            "# {key} {} ({})\n",
            p["name"].as_str().unwrap_or(""),
            p["role"].as_str().unwrap_or("")
        );
        // What needs staff outside the items comes first, on the whole board.
        if p["role"] == "staff" && !find.narrows() {
            let first = attention(api, key).await?;
            if !first.is_empty() {
                let _ = writeln!(out, "{first}");
            }
        }
        let items = api.get(&find.items_path(key)).await?;
        let items = items.as_array().cloned().unwrap_or_default();
        let hide = (!find.closed).then(|| Window {
            days: p["closed_days"].as_i64().unwrap_or(14),
            now: chrono::Utc::now(),
        });
        let view = View { hide, flat };
        out.push_str(&board_text(items, needs_you, &find.epic, &view));
    }
    if out.is_empty() {
        bail!("no such org, or you are not a member");
    }
    Ok(out)
}

/// Whether the caller flattened the board. A board from before it, which has no
/// `/me/board`, reads as not flat.
pub async fn board_flat(api: &Api) -> anyhow::Result<bool> {
    match api.get("/me/board").await {
        Ok(view) => Ok(view["flat"].as_bool().unwrap_or(false)),
        Err(e)
            if e.downcast_ref::<Refused>()
                .is_some_and(|r| r.status == reqwest::StatusCode::NOT_FOUND) =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// Set whether the caller flattens the board; what the board stored.
pub async fn set_board_flat(api: &Api, flat: bool) -> anyhow::Result<bool> {
    let view = api.put("/me/board", json!({ "flat": flat })).await?;
    Ok(view["flat"].as_bool().unwrap_or(flat))
}

/// The line `thrumctl view` prints.
pub fn board_view_text(flat: bool) -> &'static str {
    if flat {
        "Flat: every member stands in its column; reach an epic with --epic.\n"
    } else {
        "Epics: the epic cards first, each epic's members as you chose.\n"
    }
}

/// How the reader sees the board: what it leaves out, and whether it is flat.
#[derive(Debug, Clone, Copy, Default)]
pub struct View {
    pub hide: Option<Window>,
    pub flat: bool,
}

/// What the board leaves out of its Close column: items closed more than `days`
/// before `now`.
#[derive(Debug, Clone, Copy)]
pub struct Window {
    pub days: i64,
    pub now: chrono::DateTime<chrono::Utc>,
}

impl Window {
    /// An epic that is done or won't do, or an item that closed before the window; one closed
    /// at a time the board does not say reads as long ago.
    fn hides(&self, i: &Value) -> bool {
        if i["kind"] == "epic" {
            return matches!(i["state"].as_str(), Some("done" | "wont_do"));
        }
        if i["state"] != "close" {
            return false;
        }
        let closed = i["closed_at"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
        closed.is_none_or(|t| t < self.now - chrono::Duration::days(self.days))
    }
}

/// One org's items under its heading: the epics first, then the columns. A member of an epic
/// the reader keeps in the columns (the default) is a card of its column tagged with its epic;
/// a member of an epic they grouped is a row of its epic's card and not listed again. One epic chosen: its card, and its members in their columns untagged.
/// With `view.hide`, finished epics and old closed items are left out (the epic chosen stays),
/// and a finished epic's members stand in their columns; a last line says what was left out.
/// `view.flat` with every item: no epic cards, every member in its column, tagged.
pub(super) fn board_text(
    mut items: Vec<Value>,
    needs_you: bool,
    epic: &EpicFilter,
    view: &View,
) -> String {
    let hide = view.hide.as_ref();
    let flat = view.flat && *epic == EpicFilter::All;
    match epic {
        EpicFilter::All => {}
        EpicFilter::None => items.retain(|i| i["kind"] != "epic" && !i["epic"].is_object()),
        EpicFilter::One(key) => items.retain(|i| {
            (i["kind"] == "epic" && i["key"] == key.as_str()) || i["epic"]["key"] == key.as_str()
        }),
    }
    let (mut epics_hidden, mut closed_hidden) = (0, 0);
    if let Some(w) = hide {
        items.retain(|i| {
            let chosen =
                i["kind"] == "epic" && matches!(epic, EpicFilter::One(k) if i["key"] == k.as_str());
            if chosen || !w.hides(i) {
                return true;
            }
            if i["kind"] == "epic" {
                // A flat board shows no epic cards; leaving one out is no news.
                if !flat {
                    epics_hidden += 1;
                }
            } else {
                closed_hidden += 1;
            }
            false
        });
    }
    let hidden = hidden_line(epics_hidden, closed_hidden, hide.map_or(0, |w| w.days));
    if flat {
        items.retain(|i| i["kind"] != "epic");
    }
    if needs_you {
        // An epic waits for nobody itself: it stays for its members that wait for you.
        let wanted: Vec<Value> = items
            .iter()
            .filter(|i| i["needs_you"] == true)
            .map(|i| i["epic"]["key"].clone())
            .collect();
        items.retain(|i| {
            i["needs_you"] == true || (i["kind"] == "epic" && wanted.contains(&i["key"]))
        });
    }
    if items.is_empty() {
        let empty = match (needs_you, epic) {
            (true, _) => "Nothing waits for you.\n\n".to_owned(),
            (false, EpicFilter::One(key)) => format!("No items in {key}.\n\n"),
            (false, _) => "No items.\n\n".to_owned(),
        };
        return empty + &hidden;
    }
    let one = matches!(epic, EpicFilter::One(_));
    let mut out = String::new();
    let epics: Vec<&Value> = items.iter().filter(|i| i["kind"] == "epic").collect();
    let grouped = |i: &Value| {
        !one && i["epic"]["key"]
            .as_str()
            .is_some_and(|k| epics.iter().any(|e| e["key"] == k && !in_columns(e)))
    };
    if !epics.is_empty() {
        let _ = writeln!(out, "## Epics ({})", epics.len());
        for e in &epics {
            let _ = writeln!(out, "{}", epic_line(e));
            let mut members: Vec<&Value> = items
                .iter()
                .filter(|i| i["epic"]["key"] == e["key"])
                .collect();
            if one || in_columns(e) {
                match members.len() {
                    0 => {}
                    1 => out.push_str("  1 card in the columns\n"),
                    n => {
                        let _ = writeln!(out, "  {n} cards in the columns");
                    }
                }
            } else {
                members.sort_by_key(|m| column_index(m["state"].as_str().unwrap_or("?")));
                for m in members {
                    let _ = writeln!(out, "  {}", card_line(m, Place::Row));
                }
            }
        }
        out.push('\n');
    }
    let mut by_state: BTreeMap<usize, (String, Vec<&Value>)> = BTreeMap::new();
    for i in items.iter().filter(|i| i["kind"] != "epic" && !grouped(i)) {
        let s = i["state"].as_str().unwrap_or("?");
        by_state
            .entry(column_index(s))
            .or_insert_with(|| (s.to_owned(), Vec::new()))
            .1
            .push(i);
    }
    for (_, (state, list)) in by_state {
        let _ = writeln!(out, "## {} ({})", label(&state), list.len());
        for i in list {
            let place = if !one && i["epic"]["key"].is_string() {
                Place::Tagged
            } else {
                Place::Column
            };
            let _ = writeln!(out, "{}", card_line(i, place));
        }
        out.push('\n');
    }
    out + &hidden
}

/// What the board left out, as its last line; nothing when it left out nothing.
fn hidden_line(epics: usize, closed: usize, days: i64) -> String {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let what = match (epics, closed) {
        (0, 0) => return String::new(),
        (0, c) => plural(c, "item", "items") + &format!(" closed over {days} days ago"),
        (e, 0) => plural(e, "finished epic", "finished epics"),
        (e, c) => {
            plural(e, "finished epic", "finished epics")
                + " and "
                + &plural(c, "item", "items")
                + &format!(" closed over {days} days ago")
        }
    };
    format!("Not shown: {what}; --closed shows them.\n\n")
}

/// The reader's choice for an epic: its members stand in the columns until they
/// group it. A board that sends no choice (from an earlier version) reads as in the columns.
pub(super) fn in_columns(epic: &Value) -> bool {
    epic["in_columns"].as_bool().unwrap_or(true)
}

/// The seven columns, in order.
pub(super) const COLUMNS: [&str; 7] = ["plan", "spec", "build", "review", "test", "ship", "close"];

pub(super) fn column_index(state: &str) -> usize {
    COLUMNS
        .iter()
        .position(|c| *c == state)
        .unwrap_or(COLUMNS.len())
}

/// Where a card is printed: in its column, in its column tagged with its epic, or
/// as a row of its epic's card, where it says its column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Column,
    Tagged,
    Row,
}

/// One item's card on the board, with its parts as rows under it.
pub(super) fn card_line(i: &Value, place: Place) -> String {
    let tag = match (place, i["epic"]["key"].as_str()) {
        (Place::Tagged, Some(epic)) => format!(" [{epic}]"),
        _ => String::new(),
    };
    let mut line = format!(
        "- {}{}{tag} {} [{} · {}{}]{}",
        needs_you_mark(i),
        i["key"].as_str().unwrap_or("?"),
        i["title"].as_str().unwrap_or(""),
        i["kind"].as_str().unwrap_or(""),
        i["project"]["slug"].as_str().unwrap_or("?"),
        priority_mark(i),
        label_marks(i)
    );
    if place == Place::Row {
        let _ = write!(
            line,
            " · {}{}",
            label(i["state"].as_str().unwrap_or("?")),
            i["outcome"]
                .as_str()
                .map(|o| format!(" ({})", label(o)))
                .unwrap_or_default()
        );
    }
    if let Some(w) = working(&i["jobs"], i["driven"]["by"].as_str()) {
        let _ = write!(line, " · {w}");
    }
    if let Some(parent) = i["part_of"]["key"].as_str() {
        let _ = write!(line, " · part of {parent}");
    }
    if i["blocked"] == true {
        let _ = write!(line, " · waits for {}", waiting_for(&i["blocked_by"]));
    }
    if let Some(w) = waiting_text(&i["waiting"], i["needs_you"] == true) {
        let _ = write!(line, " · {w}");
    }
    let indent = if place == Place::Row { "    " } else { "  " };
    for row in part_rows(&i["parts"]) {
        let _ = write!(line, "\n{indent}- {row}");
    }
    line
}

/// An epic's card: its state and its progress.
pub(super) fn epic_line(e: &Value) -> String {
    format!(
        "- {} {} [epic · {}] · {} · {}",
        e["key"].as_str().unwrap_or("?"),
        e["title"].as_str().unwrap_or(""),
        e["project"]["slug"].as_str().unwrap_or("?"),
        label(e["state"].as_str().unwrap_or("?")),
        progress_text(&e["progress"])
    )
}

/// ` · urgent` inside a card's brackets; nothing for `normal`, or for a reader who is not
/// staff, who reads no priority.
pub(super) fn priority_mark(i: &Value) -> String {
    match i["priority"].as_str() {
        Some(p) if p != "normal" => format!(" · {p}"),
        _ => String::new(),
    }
}

/// ` #money #refunds` after a card's brackets.
pub(super) fn label_marks(i: &Value) -> String {
    i["labels"]
        .as_array()
        .map(|ls| {
            ls.iter()
                .filter_map(Value::as_str)
                .map(|l| format!(" #{l}"))
                .collect()
        })
        .unwrap_or_default()
}

/// `▶ ` before an item that waits for the reader.
pub(super) fn needs_you_mark(i: &Value) -> &'static str {
    if i["needs_you"] == true { "▶ " } else { "" }
}

/// An epic's progress as a sentence: `3 of 10 closed, 2 in Build, 1 held, 1 working, 1 needs
/// you`.
pub fn progress_text(p: &Value) -> String {
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let closed = n(&p["closed_done"]) + n(&p["closed_wont_do"]);
    let mut parts = vec![format!("{closed} of {} closed", n(&p["total"]))];
    for c in &COLUMNS[..6] {
        let count = n(&p["by_state"][*c]);
        if count > 0 {
            parts.push(format!("{count} in {}", label(c)));
        }
    }
    for (what, field) in [("held", "held"), ("working", "working")] {
        let count = n(&p[field]);
        if count > 0 {
            parts.push(format!("{count} {what}"));
        }
    }
    match n(&p["needs_you"]) {
        0 => {}
        1 => parts.push("1 needs you".to_owned()),
        count => parts.push(format!("{count} need you")),
    }
    parts.join(", ")
}

/// An epic as text: its state and progress, the moves staff may make, its goal,
/// its members with their waits, and its timeline of members added and removed.
pub(super) fn show_epic(item: &Value) -> String {
    let mut o = String::new();
    let _ = writeln!(
        o,
        "# {} {}\n",
        item["key"].as_str().unwrap_or("?"),
        item["title"].as_str().unwrap_or("")
    );
    let _ = writeln!(
        o,
        "- State: {} · epic · project: {} · space: {}\n- Progress: {}",
        label(item["state"].as_str().unwrap_or("?")),
        item["project"]["name"].as_str().unwrap_or(""),
        // No space: an internal epic, staff's alone.
        item["space"]["name"].as_str().unwrap_or("internal"),
        progress_text(&item["progress"])
    );
    let moves: Vec<String> = item["moves"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let to = m["to"].as_str().unwrap_or("?");
            if m["reason"] == true {
                format!("{to} (with a reason)")
            } else {
                to.to_owned()
            }
        })
        .collect();
    if !moves.is_empty() {
        let _ = writeln!(o, "- Moves you may make: {}", moves.join(", "));
    }
    let _ = writeln!(
        o,
        "\n## Goal\n\n{}\n",
        item["body"].as_str().unwrap_or("").trim()
    );
    let members: Vec<&Value> = item["members"].as_array().into_iter().flatten().collect();
    o.push_str("## Members\n\n");
    if members.is_empty() {
        o.push_str("None yet (`thrumctl epic add EPIC KEY…`).\n");
    }
    for m in members {
        let mut row = format!(
            "- {}{} {} [{}] · {}{}",
            needs_you_mark(m),
            m["key"].as_str().unwrap_or("?"),
            m["title"].as_str().unwrap_or(""),
            m["kind"].as_str().unwrap_or(""),
            label(m["state"].as_str().unwrap_or("?")),
            m["outcome"]
                .as_str()
                .map(|w| format!(" ({})", label(w)))
                .unwrap_or_default()
        );
        let waits: Vec<String> = m["waits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|w| {
                format!(
                    "{} to {}{}",
                    w["key"].as_str().unwrap_or("?"),
                    until_text(w["until"].as_str().unwrap_or("?")),
                    if w["reached"] == true { " (met)" } else { "" }
                )
            })
            .collect();
        if !waits.is_empty() {
            let _ = write!(row, " · waits for {}", waits.join(", "));
        }
        if let Some(n) = m["parts"].as_u64().filter(|n| *n > 0) {
            let _ = write!(row, " · {n} parts");
        }
        if let Some(w) = working(&m["jobs"], None)
            .or_else(|| waiting_text(&m["waiting"], m["needs_you"] == true))
        {
            let _ = write!(row, " · {w}");
        }
        let _ = writeln!(o, "{row}");
    }
    let history: Vec<String> = item["timeline"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let d = &e["data"];
            let who = e["actor"]["name"].as_str().unwrap_or("the board");
            let text = match e["kind"].as_str()? {
                "epic_added" => format!("{} added by {who}", d["member"].as_str()?),
                "epic_removed" => format!(
                    "{} removed by {who}: {}",
                    d["member"].as_str()?,
                    d["reason"].as_str().unwrap_or("")
                ),
                "epic_closed" => format!(
                    "closed as won't do by {who}: {}",
                    d["reason"].as_str().unwrap_or("")
                ),
                "epic_reopened" => match d["because"].as_str() {
                    Some(because) => format!("reopened by itself: {}", because.replace('_', " ")),
                    None => format!("reopened by {who}"),
                },
                _ => return None,
            };
            Some(format!("- {} {text}", e["at"].as_str().unwrap_or("?")))
        })
        .collect();
    if !history.is_empty() {
        let _ = writeln!(o, "\n## History\n\n{}", history.join("\n"));
    }
    o
}

/// What `item` follows up and the follow-ups filed from it, and how to file one
/// when it may be followed up.
pub(super) fn follow_up_lines(item: &Value) -> String {
    let at = |i: &Value| {
        let mut s = label(i["state"].as_str().unwrap_or("?"));
        if let Some(o) = i["outcome"].as_str() {
            let _ = write!(s, ", {}", label(o));
        }
        if let Some(v) = i["released_version"].as_str() {
            let _ = write!(s, ", released in {v}");
        }
        s
    };
    let mut o = String::new();
    let origin = &item["follows_up"];
    if let Some(key) = origin["key"].as_str() {
        let _ = writeln!(
            o,
            "- Follows up: {key} {} ({})",
            origin["title"].as_str().unwrap_or(""),
            at(origin)
        );
    }
    let follow_ups: Vec<String> = item["follow_ups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| format!("{} ({})", f["key"].as_str().unwrap_or("?"), at(f)))
        .collect();
    if !follow_ups.is_empty() {
        let _ = writeln!(o, "- Follow-ups: {}", follow_ups.join(", "));
    }
    if item["can_follow_up"] == true {
        let _ = writeln!(
            o,
            "- A problem with it since it shipped: thrumctl followup {} \"TITLE\" --body-file F",
            item["key"].as_str().unwrap_or("KEY")
        );
    }
    // Duplicates.
    let original = &item["duplicate_of"];
    if original.is_object() {
        match original["key"].as_str() {
            Some(key) => {
                let _ = writeln!(
                    o,
                    "- Duplicate of: {key} {} ({})",
                    original["title"].as_str().unwrap_or(""),
                    at(original)
                );
            }
            None => {
                let _ = writeln!(
                    o,
                    "- Duplicate of an item you cannot see ({})",
                    at(original)
                );
            }
        }
    }
    let also: Vec<String> = item["duplicates"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| {
            let mut by = d["reporter"].as_str().unwrap_or("staff").to_owned();
            if let Some(space) = d["space"].as_str() {
                let _ = write!(by, ", {space}");
            }
            format!("{} ({by})", d["key"].as_str().unwrap_or("?"))
        })
        .collect();
    if !also.is_empty() {
        let _ = writeln!(o, "- Also reported by {}: {}", also.len(), also.join("; "));
    }
    o
}
