//! The chat file and a member's limits.

use super::*;

/// The org's chat file, as `GET /orgs/{key}/chat` answers; `None` when it has none.
pub async fn chat_show(api: &Api, org: &str) -> anyhow::Result<Option<Value>> {
    match api.get(&format!("/orgs/{org}/chat")).await {
        Ok(view) => Ok(Some(view)),
        Err(e) if refused_with(&e, reqwest::StatusCode::NOT_FOUND) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Replace the org's chat file; `null` removes it, and the org has no chat.
pub async fn chat_set(api: &Api, org: &str, file: Value) -> anyhow::Result<Value> {
    api.put(&format!("/orgs/{org}/chat"), file).await
}

/// The chat file as text: its version and author, whether Jev picks the tiers, the file.
pub fn chat_text(org: &str, view: Option<&Value>) -> String {
    let Some(view) = view else {
        return format!("{org} has no chat file: its members have no chat.\n");
    };
    let key = if view["key"] == true {
        "the board holds THRUM_OPENROUTER_KEY: Jev picks each turn's tier"
    } else {
        "the board holds no THRUM_OPENROUTER_KEY: every turn runs on the file's default"
    };
    format!(
        "{org} chat file, version {} by {} ({key}):\n\n{}\n",
        view["version"],
        view["created_by"].as_str().unwrap_or("?"),
        serde_json::to_string_pretty(&view["file"]).unwrap_or_default()
    )
}

/// One of a member's chat limits as `thrumctl chat limits` sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitValue {
    /// The chat file's default (`null`).
    Default,
    /// A value; 0 is no limit.
    Set(u64),
}

impl LimitValue {
    pub(super) fn json(self) -> Value {
        match self {
            LimitValue::Default => Value::Null,
            LimitValue::Set(v) => json!(v),
        }
    }
}

/// `--messages`: a count, or `default`.
pub fn parse_count(text: &str) -> Result<LimitValue, String> {
    let t = text.trim();
    if t.eq_ignore_ascii_case("default") {
        return Ok(LimitValue::Default);
    }
    t.parse()
        .map(LimitValue::Set)
        .map_err(|_| format!("{text:?} is not a whole number, nor `default`"))
}

/// `--chat-usd`, `--daily-usd`: US dollars (`2`, `2.50`, `0.005`, at most six decimals) as
/// micro-dollars without a float, or `default`.
pub fn parse_usd(text: &str) -> Result<LimitValue, String> {
    let t = text.trim().trim_start_matches('$');
    if t.eq_ignore_ascii_case("default") {
        return Ok(LimitValue::Default);
    }
    let bad = || format!("{text:?} is not an amount of US dollars (e.g. 2.50), nor `default`");
    let (whole, frac) = t.split_once('.').unwrap_or((t, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() && frac.is_empty() || !digits(whole) || !digits(frac) || frac.len() > 6 {
        return Err(bad());
    }
    let whole: u64 = if whole.is_empty() {
        0
    } else {
        whole.parse().map_err(|_| bad())?
    };
    let frac: u64 = format!("{frac:0<6}").parse().map_err(|_| bad())?;
    whole
        .checked_mul(1_000_000)
        .and_then(|w| w.checked_add(frac))
        .map(LimitValue::Set)
        .ok_or_else(bad)
}

/// What `thrumctl chat limits` changes; nothing given only shows them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LimitsChange {
    pub messages: Option<LimitValue>,
    pub chat_usd: Option<LimitValue>,
    pub daily_usd: Option<LimitValue>,
    /// Every one back to the chat file's default.
    pub reset: bool,
}

impl LimitsChange {
    pub(super) fn changes(&self) -> bool {
        self.reset || self.messages.is_some() || self.chat_usd.is_some() || self.daily_usd.is_some()
    }
}

/// The user id of `who` (an email, or a user id) among org `org`'s members.
pub async fn member_id(api: &Api, org: &str, who: &str) -> anyhow::Result<String> {
    let who = who.trim();
    let members = api.get(&format!("/orgs/{org}/members")).await?;
    members
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| {
            let user = &m["user"];
            user["id"].as_str() == Some(who)
                || user["email"]
                    .as_str()
                    .is_some_and(|e| e.eq_ignore_ascii_case(who))
        })
        .and_then(|m| m["user"]["id"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("{who} is not a member of {org}"))
}

/// A member's chat limits, after `change` when it changes any: what is not given
/// keeps its value. Staff only.
pub async fn chat_limits(
    api: &Api,
    org: &str,
    who: &str,
    change: LimitsChange,
) -> anyhow::Result<Value> {
    let id = member_id(api, org, who).await?;
    let path = format!("/orgs/{org}/members/{id}/chat-limits");
    let now = api.get(&path).await?;
    if !change.changes() {
        return Ok(now);
    }
    let keep = |field: &str, given: Option<LimitValue>| {
        if change.reset {
            Value::Null
        } else {
            given.map_or_else(|| now[field].clone(), LimitValue::json)
        }
    };
    api.put(
        &path,
        json!({
            "max_messages_per_chat": keep("max_messages_per_chat", change.messages),
            "max_usd_micros_per_chat": keep("max_usd_micros_per_chat", change.chat_usd),
            "daily_usd_micros": keep("daily_usd_micros", change.daily_usd),
        }),
    )
    .await
}

/// Micro-dollars as `$2.50`; under a cent with the digits it needs.
pub(super) fn usd_text(micros: u64) -> String {
    let (whole, frac) = (micros / 1_000_000, micros % 1_000_000);
    if frac % 10_000 == 0 {
        return format!("${whole}.{:02}", frac / 10_000);
    }
    let frac = format!("{frac:06}");
    format!("${whole}.{}", frac.trim_end_matches('0'))
}

/// A member's chat limits as text: each value, and whether it is theirs or the org's.
pub fn chat_limits_text(org: &str, who: &str, v: &Value) -> String {
    let mut o = format!("{who}'s chat limits in {org}:\n");
    let rows = [
        ("max_messages_per_chat", "messages per chat", false),
        ("max_usd_micros_per_chat", "cost per chat", true),
        ("daily_usd_micros", "cost per day", true),
    ];
    for (field, name, money) in rows {
        let value = match v["effective"][field].as_u64() {
            Some(0) => "no limit".to_owned(),
            Some(n) if money => usd_text(n),
            Some(n) => n.to_string(),
            None => "?".to_owned(),
        };
        let whose = if v[field].is_null() {
            "the org's default"
        } else {
            "set for them"
        };
        let _ = writeln!(o, "- {name}: {value} ({whose})");
    }
    if let Some(by) = v["updated_by"].as_str() {
        let at = v["updated_at"].as_str().unwrap_or("?");
        let _ = writeln!(o, "Last set by {by} at {}.", at.get(..16).unwrap_or(at));
    }
    o
}

/// Propose `action` in chat turn `turn`, as its agent does with the chat token. The
/// token is taken out of the action first: it never belongs in what the person reads.
pub async fn chat_propose(api: &Api, turn: Uuid, mut action: Value) -> anyhow::Result<Value> {
    SecretEnv(BTreeMap::from([(TOKEN_ENV.to_owned(), api.token.clone())])).redact_json(&mut action);
    api.post(&format!("/runner/chat-turns/{turn}/proposals"), action)
        .await
        .map_err(|e| anyhow::anyhow!("the board refused the proposal: {e}"))
}

/// A proposal as the agent reads it back.
pub fn proposal_text(p: &Value) -> String {
    let a = &p["action"];
    let mut what = a["kind"].as_str().unwrap_or("?").to_owned();
    if let Some(item) = a["item"].as_str() {
        let _ = write!(what, " on {item}");
    }
    if let Some(title) = a["title"].as_str() {
        let _ = write!(what, " \"{title}\"");
    }
    format!(
        "Proposed {what} (proposal {}). It is done only once the person confirms it under your \
         answer, before {}; say so.\n",
        p["id"].as_str().unwrap_or("?"),
        p["expires_at"].as_str().unwrap_or("it expires")
    )
}
