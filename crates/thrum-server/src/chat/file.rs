//! The chat file: what an org's chat may do, and its checks.

use super::*;

pub(super) fn all_roles() -> Vec<Role> {
    vec![Role::Staff, Role::Reporter, Role::Tester]
}

pub(super) fn default_actions() -> BTreeMap<Role, Vec<String>> {
    // A follow-up is anyone's who sees the shipped item and may file.
    let plain = vec![
        "file_item".to_owned(),
        "say".to_owned(),
        "follow_up".to_owned(),
    ];
    BTreeMap::from([
        (Role::Reporter, plain.clone()),
        (Role::Tester, plain),
        (
            Role::Staff,
            ACTION_KINDS.iter().map(|k| (*k).to_owned()).collect(),
        ),
    ])
}

pub(super) fn d_history() -> u32 {
    40
}
pub(super) fn d_idle() -> u64 {
    600
}
pub(super) fn d_queue() -> u64 {
    120
}
pub(super) fn d_proposal() -> u64 {
    86_400
}
/// The board's search and read as the runner's MCP tools, then `thrumctl` for the rest and for
/// proposing ("Search by meaning").
pub(super) fn d_tools() -> Vec<String> {
    [
        "mcp__thrum__search_items",
        "mcp__thrum__read_item",
        "Bash(thrumctl:*)",
    ]
    .map(str::to_owned)
    .to_vec()
}
pub(super) fn d_jev_model() -> String {
    sort::DEFAULT_MODEL.to_owned()
}
pub(super) fn d_jev_timeout() -> u64 {
    20
}
/// 0: a turn has no dollar ceiling of its own; the chat's and the day's still apply.
pub(super) fn d_turn_usd() -> u64 {
    0
}
pub(super) fn d_chat_messages() -> u32 {
    30
}
pub(super) fn d_chat_usd() -> u64 {
    2_000_000
}
pub(super) fn d_steps() -> u32 {
    20
}
pub(super) fn d_daily() -> u64 {
    2_000_000
}
pub(super) fn d_timezone() -> String {
    "UTC".to_owned()
}

/// An org's chat file (docs/api.md, "The chat file").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatFile {
    /// Who has a chat.
    #[serde(default = "all_roles")]
    pub roles: Vec<Role>,
    /// The org's own words for the assistant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Every model a turn may run on, with its price.
    pub models: BTreeMap<String, ModelPrice>,
    /// No model may cost more: "low cost" is checked when the file is saved.
    pub max_price_per_mtok: MaxPrice,
    /// What a turn runs on when Jev does not answer.
    pub default: ModelChoice,
    #[serde(default)]
    pub jev: JevSettings,
    /// The complexity scale, simplest first.
    pub tiers: Vec<Tier>,
    /// The actions each role's chat may propose.
    #[serde(default = "default_actions")]
    pub actions: BTreeMap<Role, Vec<String>>,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default = "d_history")]
    pub history_messages: u32,
    #[serde(default = "d_idle")]
    pub idle_seconds: u64,
    #[serde(default = "d_queue")]
    pub queue_seconds: u64,
    #[serde(default = "d_proposal")]
    pub proposal_seconds: u64,
    /// The labels a runner needs to take chat turns.
    #[serde(default)]
    pub runner_labels: Vec<String>,
    /// Claude Code's allowed tools for a turn.
    #[serde(default = "d_tools")]
    pub tools: Vec<String>,
    #[serde(default)]
    pub search: SearchSettings,
}

/// How a person's search, and so their chat's, finds items ("Search by meaning").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchSettings {
    /// The similarity a question must reach with an item to find it by meaning. A question is
    /// shorter than an item, so it scores lower than two items do: the board's item floor
    /// (`THRUM_EMBEDDINGS_MIN_SIMILARITY`, 0.70) found nothing on 2026-10-29, where the right
    /// items scored 0.50 to 0.53 and the wrong ones 0.30 to 0.33.
    #[serde(default = "d_search_floor")]
    pub min_similarity: f64,
    /// Whether items holding every word of the question are added after the matches by
    /// meaning, so a word or a name the meaning misses is still found.
    #[serde(default = "d_true")]
    pub every_word: bool,
}

impl Default for SearchSettings {
    fn default() -> SearchSettings {
        SearchSettings {
            min_similarity: d_search_floor(),
            every_word: true,
        }
    }
}

pub(super) fn d_search_floor() -> f64 {
    0.40
}

pub(super) fn d_true() -> bool {
    true
}

/// US dollars per million tokens, as decimal strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPrice {
    pub input_per_mtok: String,
    pub output_per_mtok: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaxPrice {
    pub input: String,
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelChoice {
    pub model: String,
    pub effort: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JevSettings {
    #[serde(default = "d_jev_model")]
    pub model: String,
    #[serde(default = "d_jev_timeout")]
    pub timeout_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

impl Default for JevSettings {
    fn default() -> JevSettings {
        JevSettings {
            model: d_jev_model(),
            timeout_seconds: d_jev_timeout(),
            instructions: None,
        }
    }
}

/// One step of the complexity scale and what a turn there runs on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tier {
    /// Kebab-case.
    pub complexity: String,
    /// When this step applies, as Jev reads it.
    pub criteria: String,
    pub model: String,
    pub effort: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// 0: a turn has no ceiling of its own.
    #[serde(default = "d_turn_usd")]
    pub max_usd_micros_per_turn: u64,
    #[serde(default = "d_steps")]
    pub max_steps_per_turn: u32,
    /// How many messages a person may send in one chat; 0: no limit. A member's own value
    /// (`chat_member_limits`) beats it.
    #[serde(default = "d_chat_messages")]
    pub max_messages_per_chat: u32,
    /// What one chat may cost in all; 0: no limit. A member's own value beats it.
    #[serde(default = "d_chat_usd")]
    pub max_usd_micros_per_chat: u64,
    /// 0: no daily cap. A member's own value beats it.
    #[serde(default = "d_daily")]
    pub daily_usd_micros_per_user: u64,
    /// IANA; the day of the daily cap starts at 00:00 here.
    #[serde(default = "d_timezone")]
    pub timezone: String,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_usd_micros_per_turn: d_turn_usd(),
            max_steps_per_turn: d_steps(),
            max_messages_per_chat: d_chat_messages(),
            max_usd_micros_per_chat: d_chat_usd(),
            daily_usd_micros_per_user: d_daily(),
            timezone: d_timezone(),
        }
    }
}

pub(super) fn kebab(s: &str) -> bool {
    !s.is_empty()
        && s.split('-').all(|w| {
            !w.is_empty()
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

pub(super) fn in_range(p: &mut Vec<String>, name: &str, value: u64, low: u64, high: u64) {
    if !(low..=high).contains(&value) {
        p.push(format!("{name} {value} is not between {low} and {high}"));
    }
}

impl ChatFile {
    /// [`ChatFile::validate_zone`] for a file whose time zone is known.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        self.validate_zone(true)
    }

    /// Every problem with the file, in order: who chats, the instructions, the models and their
    /// prices, the default, Jev, the tiers, the actions, the limits (`zone_known`: whether
    /// the database knows `limits.timezone`), then the rest.
    pub fn validate_zone(&self, zone_known: bool) -> Result<(), Vec<String>> {
        let mut p = Vec::new();
        if self.roles.is_empty() {
            p.push("roles is empty: list who has a chat".to_owned());
        }
        let mut seen = BTreeSet::new();
        for r in &self.roles {
            if !seen.insert(*r) {
                p.push(format!("roles: {} is listed twice", r.as_str()));
            }
        }
        if self
            .instructions
            .as_deref()
            .is_some_and(|i| i.chars().count() > MAX_BODY_CHARS)
        {
            p.push(format!(
                "instructions are longer than {MAX_BODY_CHARS} characters"
            ));
        }
        if self.models.is_empty() || self.models.len() > 12 {
            p.push(format!("{} models; between 1 and 12", self.models.len()));
        }
        let max_in = sort::usd_micros(&self.max_price_per_mtok.input);
        let max_out = sort::usd_micros(&self.max_price_per_mtok.output);
        for (name, price) in &self.models {
            let at = format!("models.{name}");
            if name.trim().is_empty() || name.trim() != name {
                p.push(format!("{at}: a model's name is blank or padded"));
            }
            for (field, text, max, side) in [
                ("input_per_mtok", &price.input_per_mtok, max_in, "input"),
                ("output_per_mtok", &price.output_per_mtok, max_out, "output"),
            ] {
                match sort::usd_micros(text) {
                    None => p.push(format!(
                        "{at}: {field} {text:?} is not a decimal of US dollars"
                    )),
                    Some(v) if max.is_some_and(|m| v > m) => p.push(format!(
                        "{at}: {field} {text} is above max_price_per_mtok.{side} {}",
                        if side == "input" {
                            &self.max_price_per_mtok.input
                        } else {
                            &self.max_price_per_mtok.output
                        }
                    )),
                    Some(_) => {}
                }
            }
        }
        for (field, value, parsed) in [
            ("input", &self.max_price_per_mtok.input, max_in),
            ("output", &self.max_price_per_mtok.output, max_out),
        ] {
            if parsed.is_none() {
                p.push(format!(
                    "max_price_per_mtok.{field} {value:?} is not a decimal of US dollars"
                ));
            }
        }
        self.choice_problems(&mut p, "default", &self.default.model, &self.default.effort);
        if self.jev.model.trim().is_empty() {
            p.push("jev.model is blank".to_owned());
        }
        in_range(
            &mut p,
            "jev.timeout_seconds",
            self.jev.timeout_seconds,
            1,
            60,
        );
        if !(self.search.min_similarity > 0.0 && self.search.min_similarity <= 1.0) {
            p.push(format!(
                "search.min_similarity {} is not above 0 and at most 1",
                self.search.min_similarity
            ));
        }
        if self
            .jev
            .instructions
            .as_deref()
            .is_some_and(|i| i.trim().is_empty())
        {
            p.push("jev.instructions are blank".to_owned());
        }
        if self.tiers.is_empty() || self.tiers.len() > 8 {
            p.push(format!("{} tiers; between 1 and 8", self.tiers.len()));
        }
        let mut names = BTreeSet::new();
        for (i, t) in self.tiers.iter().enumerate() {
            let at = format!("tiers[{i}]");
            if !kebab(&t.complexity) {
                p.push(format!(
                    "{at}: complexity {:?} is not kebab-case",
                    t.complexity
                ));
            } else if !names.insert(t.complexity.as_str()) {
                p.push(format!(
                    "{at}: the complexity {:?} is listed twice",
                    t.complexity
                ));
            }
            if t.criteria.trim().is_empty() {
                p.push(format!("{at}: criteria are blank"));
            }
            self.choice_problems(&mut p, &at, &t.model, &t.effort);
        }
        for (role, kinds) in &self.actions {
            let at = format!("actions.{}", role.as_str());
            let mut own = BTreeSet::new();
            for k in kinds {
                if !ACTION_KINDS.contains(&k.as_str()) {
                    p.push(format!(
                        "{at}: {k:?} is no action; one of {}",
                        ACTION_KINDS.join(", ")
                    ));
                } else if *role != Role::Staff && STAFF_ONLY.contains(&k.as_str()) {
                    p.push(format!(
                        "{at}: {k} is staff's only: a {} could not do it by hand",
                        role.as_str()
                    ));
                }
                if !own.insert(k.as_str()) {
                    p.push(format!("{at}: {k:?} is listed twice"));
                }
            }
        }
        in_range(
            &mut p,
            "limits.max_steps_per_turn",
            u64::from(self.limits.max_steps_per_turn),
            1,
            100,
        );
        in_range(
            &mut p,
            "limits.max_messages_per_chat",
            u64::from(self.limits.max_messages_per_chat),
            0,
            MAX_MESSAGES_PER_CHAT,
        );
        let tz = &self.limits.timezone;
        if tz.trim().is_empty() || tz.trim() != tz || !zone_known {
            p.push(format!("limits.timezone {tz:?} is not an IANA time zone"));
        }
        in_range(
            &mut p,
            "history_messages",
            u64::from(self.history_messages),
            1,
            200,
        );
        in_range(&mut p, "idle_seconds", self.idle_seconds, 60, 86_400);
        in_range(&mut p, "queue_seconds", self.queue_seconds, 10, 3_600);
        in_range(
            &mut p,
            "proposal_seconds",
            self.proposal_seconds,
            60,
            604_800,
        );
        if self.runner_labels.iter().any(|l| l.trim().is_empty()) {
            p.push("runner_labels: a label is blank".to_owned());
        }
        if self.tools.iter().any(|t| t.trim().is_empty()) {
            p.push("tools: a tool is blank".to_owned());
        }
        if p.is_empty() { Ok(()) } else { Err(p) }
    }

    pub(super) fn choice_problems(&self, p: &mut Vec<String>, at: &str, model: &str, effort: &str) {
        if !self.models.contains_key(model) {
            p.push(format!("{at}: the model {model:?} is not in models"));
        }
        if !EFFORTS.contains(&effort) {
            p.push(format!(
                "{at}: effort {effort:?} is not low, medium, high or max"
            ));
        }
    }

    /// Whether `role` has a chat.
    pub fn has(&self, role: Role) -> bool {
        self.roles.contains(&role)
    }

    /// The actions `role`'s chat may propose: what the file lists for it, never one the role
    /// could not take by hand.
    pub fn allowed(&self, role: Role) -> Vec<String> {
        self.actions
            .get(&role)
            .map(|kinds| {
                kinds
                    .iter()
                    .filter(|k| ACTION_KINDS.contains(&k.as_str()))
                    .filter(|k| role == Role::Staff || !STAFF_ONLY.contains(&k.as_str()))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The org's chat file as saved: its version, and `None` where staff removed it.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Saved {
    pub version: i32,
    pub body: Option<Json<ChatFile>>,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<String>,
}

/// The org's latest chat file, when it ever had one.
pub async fn latest(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Option<Saved>> {
    Ok(sqlx::query_as(
        "SELECT d.version, d.body, d.created_at, u.name AS created_by FROM chat_definitions d \
         LEFT JOIN users u ON u.id = d.created_by WHERE d.org_id = $1 \
         ORDER BY d.version DESC LIMIT 1",
    )
    .bind(org_id)
    .fetch_optional(conn)
    .await?)
}

/// The file the org chats with; `None` when it has no chat.
pub async fn file(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Option<ChatFile>> {
    Ok(latest(conn, org_id)
        .await?
        .and_then(|s| s.body.map(|Json(b)| b)))
}

/// Save a new version of the org's chat file; `None` removes it. Every problem is a 422.
pub async fn save(
    conn: &mut PgConnection,
    org_id: Uuid,
    body: Option<&ChatFile>,
    by: Uuid,
) -> AppResult<()> {
    if let Some(b) = body {
        let known: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_timezone_names WHERE name = $1)")
                .bind(&b.limits.timezone)
                .fetch_one(&mut *conn)
                .await?;
        b.validate_zone(known)
            .map_err(|p| AppError::invalid("the chat file was refused", p))?;
    }
    sqlx::query(
        "INSERT INTO chat_definitions (org_id, version, body, created_by) \
         SELECT $1, coalesce(max(version), 0) + 1, $2, $3 FROM chat_definitions WHERE org_id = $1",
    )
    .bind(org_id)
    .bind(body.map(Json))
    .bind(by)
    .execute(conn)
    .await?;
    Ok(())
}
