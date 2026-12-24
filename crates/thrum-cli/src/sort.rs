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

/// What `thrumctl project set` changes; a setting left `None` keeps its value.
#[derive(Debug, Default, Clone)]
pub struct ProjectSettings {
    /// Staff approve its plans; off, a passing plan with no open decisions moves on to Spec
    /// by itself.
    pub approve_plans: Option<bool>,
    /// The board marks a passing build's draft pull requests ready for review.
    pub ready_after_build: Option<bool>,
    /// A failing review sends the item back to Build by itself.
    pub auto_fix: Option<bool>,
    /// A passing verification moves the item from Test to Ship.
    pub ship_on_verify: Option<bool>,
    /// The build's agent resolves a merge conflict outside the contract files.
    pub agent_resolves_conflicts: Option<bool>,
    /// The board merges the pull requests that need no person.
    pub merge_after_review: Option<bool>,
    /// Per repository, where its stage says what commit it runs; `None` removes it.
    pub doctor: Vec<(String, Option<Value>)>,
}

/// One `--doctor` value: `name=url#/pointer` (or `name=url`, the pointer `/git_sha`), or
/// `name=` to remove the repository's doctor.
pub fn parse_doctor(arg: &str) -> anyhow::Result<(String, Option<Value>)> {
    let (name, rest) = arg
        .split_once('=')
        .ok_or_else(|| anyhow::anyhow!("--doctor is `repository=url#/pointer`, not {arg:?}"))?;
    let name = name.trim();
    anyhow::ensure!(!name.is_empty(), "--doctor names no repository: {arg:?}");
    let rest = rest.trim();
    if rest.is_empty() {
        return Ok((name.to_owned(), None));
    }
    let (url, pointer) = match rest.split_once('#') {
        Some((url, pointer)) => (url, pointer),
        None => (rest, "/git_sha"),
    };
    anyhow::ensure!(
        url.starts_with("http://") || url.starts_with("https://"),
        "--doctor of {name}: {url:?} is not an http(s) address"
    );
    Ok((
        name.to_owned(),
        Some(json!({ "url": url, "pointer": pointer })),
    ))
}

/// Project `slug` of `org`, as the board lists it.
pub async fn project_show(api: &Api, org: &str, slug: &str) -> anyhow::Result<Value> {
    let list = api.get(&format!("/orgs/{org}/projects")).await?;
    list.as_array()
        .into_iter()
        .flatten()
        .find(|p| p["slug"] == slug)
        .cloned()
        .ok_or_else(|| {
            anyhow::anyhow!("{org} has no project {slug}: `thrumctl projects {org}` lists them")
        })
}

/// Change the `settings` given of project `slug` (staff); the project as it now is.
pub async fn project_set(
    api: &Api,
    org: &str,
    slug: &str,
    settings: &ProjectSettings,
) -> anyhow::Result<Value> {
    let mut body = serde_json::Map::new();
    for (name, value) in [
        ("approve_plans", settings.approve_plans),
        ("ready_after_build", settings.ready_after_build),
        ("auto_fix", settings.auto_fix),
        ("ship_on_verify", settings.ship_on_verify),
        (
            "agent_resolves_conflicts",
            settings.agent_resolves_conflicts,
        ),
        ("merge_after_review", settings.merge_after_review),
    ] {
        if let Some(value) = value {
            body.insert(name.to_owned(), json!(value));
        }
    }
    if !settings.doctor.is_empty() {
        let doctor: serde_json::Map<String, Value> = settings
            .doctor
            .iter()
            .map(|(name, s)| (name.clone(), s.clone().unwrap_or(Value::Null)))
            .collect();
        body.insert("doctor".to_owned(), Value::Object(doctor));
    }
    anyhow::ensure!(
        !body.is_empty(),
        "nothing to change: give --approve-plans, --ready-after-build, --auto-fix, \
         --ship-on-verify, --agent-resolves-conflicts or --merge-after-review, each true or \
         false, or --doctor"
    );
    api.patch(&format!("/orgs/{org}/projects/{slug}"), Value::Object(body))
        .await
}

// ---------------------------------------------------------------------------------------
// The workflow

/// The org's stored workflow, as `GET /orgs/{key}` gives it.
pub async fn workflow_show(api: &Api, org: &str) -> anyhow::Result<Value> {
    let detail = api.get(&format!("/orgs/{org}")).await?;
    detail
        .get("workflow")
        .filter(|w| w.is_object())
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("the board sent no workflow for {org}"))
}

/// One move: `plan → review: staff, with a reason`.
pub fn move_line(m: &Value) -> String {
    let names = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let mut line = format!(
        "{} → {}: {}",
        m["from"].as_str().unwrap_or("?"),
        m["to"].as_str().unwrap_or("?"),
        names(&m["moved_by"]).join(", ")
    );
    let requires = names(&m["requires"]);
    if !requires.is_empty() {
        let _ = write!(line, ", once the {} passed", requires.join(" and "));
    }
    if m["reason"].as_bool() == Some(true) {
        line.push_str(", with a reason");
    }
    line
}

/// A workflow: who files, each column's stations in order, then every move.
pub fn workflow_text(org: &str, w: &Value) -> String {
    let mut o = format!(
        "{org}'s workflow ({})\n",
        w["schema"].as_str().unwrap_or("?")
    );
    let filers: Vec<&str> = w["intake"]["filed_by"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let _ = writeln!(o, "Filed by: {}", filers.join(", "));
    o.push_str("Stations:\n");
    for state in COLUMNS {
        let steps: Vec<String> = w["stations"][state]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| {
                let station = s["station"].as_str().unwrap_or("?");
                match s["model"].as_str() {
                    Some(model) => format!("{station} ({model})"),
                    None => station.to_owned(),
                }
            })
            .collect();
        if !steps.is_empty() {
            let _ = writeln!(o, "- {state}: {}", steps.join(", "));
        }
    }
    o.push_str("Moves:\n");
    for m in w["moves"].as_array().into_iter().flatten() {
        let _ = writeln!(o, "- {}", move_line(m));
    }
    o
}

/// The moves of `standard` that `stored` lacks, by `from` and `to`, in the standard's order.
pub fn missing_standard_moves(stored: &Value, standard: &Value) -> Vec<Value> {
    let ends = |m: &Value| (m["from"].clone(), m["to"].clone());
    let have: Vec<(Value, Value)> = stored["moves"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ends)
        .collect();
    standard["moves"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| !have.contains(&ends(m)))
        .cloned()
        .collect()
}

/// Add to `org`'s stored workflow every move of the board's standard workflow it lacks (staff),
/// keeping everything else as it is: its stations, budgets, models and its own moves. The moves
/// added; none, and nothing is sent, when it lacks none.
pub async fn workflow_add_standard_moves(api: &Api, org: &str) -> anyhow::Result<Vec<Value>> {
    let mut stored = workflow_show(api, org).await?;
    let standard = api.get("/workflows/standard").await?;
    let missing = missing_standard_moves(&stored, &standard);
    if missing.is_empty() {
        return Ok(missing);
    }
    match stored["moves"].as_array_mut() {
        Some(moves) => moves.extend(missing.iter().cloned()),
        None => stored["moves"] = Value::Array(missing.clone()),
    }
    api.put(&format!("/orgs/{org}/workflow"), stored).await?;
    Ok(missing)
}

/// What `workflow add-standard-moves` did, one move per line.
pub fn added_moves_text(org: &str, added: &[Value]) -> String {
    if added.is_empty() {
        return format!(
            "{org}'s workflow has every move of the standard workflow; nothing changed.\n"
        );
    }
    let mut o = format!(
        "Added {} move{} to {org}'s workflow:\n",
        added.len(),
        if added.len() == 1 { "" } else { "s" }
    );
    for m in added {
        let _ = writeln!(o, "- {}", move_line(m));
    }
    o
}

// ---------------------------------------------------------------------------------------
// A step's budget (the runner stops a run at it)

/// What `thrumctl workflow budget` changes on a station's step; a half left `None` keeps its
/// value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BudgetChange {
    /// Micro-dollars; 0 is no dollar ceiling.
    pub usd_micros: Option<u64>,
    pub seconds: Option<u64>,
    pub tokens: Option<u64>,
}

impl BudgetChange {
    /// Nothing was named: the command only reads.
    pub fn is_empty(&self) -> bool {
        *self == BudgetChange::default()
    }
}

/// `--usd`: US dollars (`10`, `2.50`) as micro-dollars; 0 is no dollar ceiling.
pub fn parse_budget_usd(text: &str) -> Result<u64, String> {
    match parse_usd(text) {
        Ok(LimitValue::Set(micros)) => Ok(micros),
        _ => Err(format!(
            "{text:?} is not an amount of US dollars (e.g. 10 or 2.50; 0 is no dollar ceiling)"
        )),
    }
}

/// `--minutes`: whole minutes, at least 1.
pub fn parse_budget_minutes(text: &str) -> Result<u64, String> {
    match text.trim().parse::<u64>() {
        Ok(minutes) if minutes >= 1 && minutes.checked_mul(60).is_some() => Ok(minutes),
        _ => Err(format!(
            "{text:?} is not a whole number of minutes, at least 1"
        )),
    }
}

/// `--tokens`: a whole number, at least 1; `4_000_000` and `4,000,000` read as `4000000`.
pub fn parse_budget_tokens(text: &str) -> Result<u64, String> {
    let digits: String = text
        .trim()
        .chars()
        .filter(|c| !matches!(c, '_' | ','))
        .collect();
    match digits.parse::<u64>() {
        Ok(tokens) if tokens >= 1 => Ok(tokens),
        _ => Err(format!(
            "{text:?} is not a whole number of tokens, at least 1"
        )),
    }
}

/// A count in groups of three, as the apps print it: `4 000 000`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut o = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            o.push(' ');
        }
        o.push(c);
    }
    o
}

/// A step's budget (`{ tokens, seconds, usd_micros }`) on one line, in the order of the
/// command's options: `$3.00 · 30 min · 4 000 000 tokens`.
pub fn budget_text(budget: &Value) -> String {
    let n = |name: &str| budget[name].as_u64().unwrap_or(0);
    let dollars = match n("usd_micros") {
        0 => "no dollar ceiling".to_owned(),
        micros => usd_text(micros),
    };
    let time = match (n("seconds") / 60, n("seconds") % 60) {
        (minutes, 0) => format!("{minutes} min"),
        (0, seconds) => format!("{seconds} s"),
        (minutes, seconds) => format!("{minutes} min {seconds} s"),
    };
    format!("{dollars} · {time} · {} tokens", grouped(n("tokens")))
}

/// Every step of `workflow` in life-cycle order: its column, its place in it, the step.
fn steps(workflow: &Value) -> Vec<(&'static str, usize, &Value)> {
    COLUMNS
        .into_iter()
        .flat_map(|column| {
            workflow["stations"][column]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(move |(place, step)| (column, place, step))
        })
        .collect()
}

/// The column and place of `station`'s step in `workflow`, or an error that lists the stations
/// its columns run.
pub(super) fn step_of(
    org: &str,
    workflow: &Value,
    station: &str,
) -> anyhow::Result<(&'static str, usize)> {
    let all = steps(workflow);
    if let Some((column, place, _)) = all.iter().find(|(_, _, s)| s["station"] == station) {
        return Ok((column, *place));
    }
    let names: Vec<&str> = all
        .iter()
        .filter_map(|(_, _, s)| s["station"].as_str())
        .collect();
    bail!(
        "no column of {org}'s workflow runs a {station:?} station: its stations are {}",
        names.join(", ")
    )
}

/// The budget of every step, one per line in life-cycle order.
pub fn budgets_text(org: &str, workflow: &Value) -> String {
    let mut o = format!("{org}'s budgets, for one run of each station:\n");
    for (column, _, step) in steps(workflow) {
        let _ = writeln!(
            o,
            "- {} (in {column}): {}",
            step["station"].as_str().unwrap_or("?"),
            budget_text(&step["budget"])
        );
    }
    o
}

/// What `thrumctl workflow budget` did to one step.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetChanged {
    /// The column that runs the station.
    pub column: String,
    pub before: Value,
    /// As the board now holds it; `before` when what was named changes nothing (nothing is
    /// sent then).
    pub after: Value,
}

/// Change what `change` names of the budget of `station`'s step in `org`'s stored workflow
/// (staff), keeping everything else of the workflow as it is; an empty change only reads it. A
/// station no column runs is an error that lists the ones that do.
pub async fn workflow_budget(
    api: &Api,
    org: &str,
    station: &str,
    change: &BudgetChange,
) -> anyhow::Result<BudgetChanged> {
    let mut stored = workflow_show(api, org).await?;
    let station = station.trim().to_lowercase();
    let (column, place) = step_of(org, &stored, &station)?;
    let before = stored["stations"][column][place]["budget"].clone();
    let mut budget = before.clone();
    for (name, value) in [
        ("usd_micros", change.usd_micros),
        ("seconds", change.seconds),
        ("tokens", change.tokens),
    ] {
        if let Some(value) = value {
            budget[name] = json!(value);
        }
    }
    if budget == before {
        return Ok(BudgetChanged {
            column: column.to_owned(),
            after: before.clone(),
            before,
        });
    }
    stored["stations"][column][place]["budget"] = budget;
    let saved = api.put(&format!("/orgs/{org}/workflow"), stored).await?;
    Ok(BudgetChanged {
        column: column.to_owned(),
        before,
        after: saved["workflow"]["stations"][column][place]["budget"].clone(),
    })
}

/// What `workflow budget ORG STATION --…` did: the step's budget before and after.
pub fn budget_changed_text(org: &str, station: &str, changed: &BudgetChanged) -> String {
    let station = station.trim().to_lowercase();
    let at = format!("{org}'s {station} (in {})", changed.column);
    if changed.before == changed.after {
        return format!(
            "{at} already has that budget; nothing changed.\n- {}\n",
            budget_text(&changed.before)
        );
    }
    format!(
        "{at}, for one run:\n- before: {}\n- after: {}\n",
        budget_text(&changed.before),
        budget_text(&changed.after)
    )
}

/// A project's settings and repositories, one per line.
pub fn project_text(org: &str, p: &Value) -> String {
    let on = |key: &str| match p[key].as_bool() {
        Some(true) => "on",
        Some(false) => "off",
        None => "?",
    };
    let mut o = format!(
        "{org}/{}: {}\n",
        p["slug"].as_str().unwrap_or("?"),
        p["name"].as_str().unwrap_or("")
    );
    let rounds = p["auto_fix_max_rounds"].as_i64().unwrap_or(0);
    let rows = [
        (
            "approve plans",
            on("approve_plans"),
            "staff approve each plan; off, a plan that passes with no open decision moves on to \
             Spec by itself"
                .to_owned(),
        ),
        (
            "ready after build",
            on("ready_after_build"),
            "the board marks a passing build's draft pull requests ready for review".to_owned(),
        ),
        (
            "auto fix",
            on("auto_fix"),
            format!("a failing review sends the item back to Build, at most {rounds} rounds"),
        ),
        (
            "ship on verify",
            on("ship_on_verify"),
            "a passing verification moves the item to Ship".to_owned(),
        ),
        (
            "agent resolves conflicts",
            on("agent_resolves_conflicts"),
            "the build's agent resolves a merge conflict that touches no contract file; off, a \
             person resolves every one"
                .to_owned(),
        ),
        (
            "merge after review",
            on("merge_after_review"),
            "the board merges a pull request whose check and review passed on its head and that \
             touches no contract file; off, a person merges every one"
                .to_owned(),
        ),
    ];
    for (name, value, what) in rows {
        let _ = writeln!(o, "- {name}: {value} ({what})");
    }
    if let Some(doctor) = p["doctor"].as_object().filter(|d| !d.is_empty()) {
        for (name, d) in doctor {
            let _ = writeln!(
                o,
                "- doctor of {name}: {}#{} ({} runs it; verify waits for its deploy)",
                d["url"].as_str().unwrap_or("?"),
                d["pointer"].as_str().unwrap_or("?"),
                d["label"].as_str().unwrap_or("stage")
            );
        }
    }
    let repositories: Vec<&str> = p["repositories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["name"].as_str())
        .collect();
    let _ = writeln!(
        o,
        "- repositories: {}",
        if repositories.is_empty() {
            "none".to_owned()
        } else {
            repositories.join(", ")
        }
    );
    o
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
