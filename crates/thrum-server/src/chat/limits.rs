//! A member's limits.

use super::*;

/// A person's chat limits as they apply: their own (staff set them) where set, the chat
/// file's otherwise. 0 is no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MemberLimits {
    pub max_messages_per_chat: i64,
    pub max_usd_micros_per_chat: i64,
    pub daily_usd_micros: i64,
    /// Whether staff set one of them for this person.
    #[serde(skip)]
    pub overridden: bool,
}

/// A member's own chat limits as stored: `None` is the chat file's default.
#[derive(Debug, Clone, Default, PartialEq, Eq, sqlx::FromRow)]
pub struct OwnLimits {
    pub max_messages_per_chat: Option<i32>,
    pub max_usd_micros_per_chat: Option<i64>,
    pub daily_usd_micros: Option<i64>,
    /// Who set them last, by name.
    pub updated_by: Option<String>,
    pub updated_at: Option<DateTime<Utc>>,
}

impl OwnLimits {
    /// These over `file`'s defaults.
    pub fn over(&self, file: &ChatFile) -> MemberLimits {
        MemberLimits {
            max_messages_per_chat: self
                .max_messages_per_chat
                .map_or(i64::from(file.limits.max_messages_per_chat), i64::from),
            max_usd_micros_per_chat: self
                .max_usd_micros_per_chat
                .unwrap_or(cap(file.limits.max_usd_micros_per_chat)),
            daily_usd_micros: self
                .daily_usd_micros
                .unwrap_or(cap(file.limits.daily_usd_micros_per_user)),
            overridden: self.max_messages_per_chat.is_some()
                || self.max_usd_micros_per_chat.is_some()
                || self.daily_usd_micros.is_some(),
        }
    }
}

/// What staff stored for `user_id` in the org; all `None` when nothing.
pub async fn own_limits(
    conn: &mut PgConnection,
    org_id: Uuid,
    user_id: Uuid,
) -> AppResult<OwnLimits> {
    let row: Option<OwnLimits> = sqlx::query_as(
        "SELECT l.max_messages_per_chat, l.max_usd_micros_per_chat, l.daily_usd_micros, \
                u.name AS updated_by, l.updated_at \
         FROM chat_member_limits l LEFT JOIN users u ON u.id = l.updated_by \
         WHERE l.org_id = $1 AND l.user_id = $2",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_optional(conn)
    .await?;
    Ok(row.unwrap_or_default())
}

/// The limits that apply to `user_id`'s chats in the org.
pub async fn member_limits(
    conn: &mut PgConnection,
    org_id: Uuid,
    user_id: Uuid,
    file: &ChatFile,
) -> AppResult<MemberLimits> {
    Ok(own_limits(conn, org_id, user_id).await?.over(file))
}

/// Staff's values for a member, as `PUT /orgs/{key}/members/{user_id}/chat-limits` takes them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetLimits {
    #[serde(default)]
    pub max_messages_per_chat: Option<i64>,
    #[serde(default)]
    pub max_usd_micros_per_chat: Option<i64>,
    #[serde(default)]
    pub daily_usd_micros: Option<i64>,
}

impl SetLimits {
    /// Every problem at once: a negative value, or more messages than a chat file may allow.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut p = Vec::new();
        for (name, value) in [
            ("max_messages_per_chat", self.max_messages_per_chat),
            ("max_usd_micros_per_chat", self.max_usd_micros_per_chat),
            ("daily_usd_micros", self.daily_usd_micros),
        ] {
            if value.is_some_and(|v| v < 0) {
                p.push(format!(
                    "{name} is negative: 0 is no limit, null the org's default"
                ));
            }
        }
        if self
            .max_messages_per_chat
            .is_some_and(|v| v > MAX_MESSAGES_PER_CHAT as i64)
        {
            p.push(format!(
                "max_messages_per_chat is above {MAX_MESSAGES_PER_CHAT}"
            ));
        }
        if p.is_empty() { Ok(()) } else { Err(p) }
    }
}

/// Store staff's values for `user_id` in the org (`by`: who); every problem is a 422.
pub async fn set_limits(
    conn: &mut PgConnection,
    org_id: Uuid,
    user_id: Uuid,
    limits: &SetLimits,
    by: Uuid,
) -> AppResult<()> {
    limits
        .validate()
        .map_err(|p| AppError::invalid("the chat limits were refused", p))?;
    sqlx::query(
        "INSERT INTO chat_member_limits (org_id, user_id, max_messages_per_chat, \
           max_usd_micros_per_chat, daily_usd_micros, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (org_id, user_id) DO UPDATE SET \
           max_messages_per_chat = EXCLUDED.max_messages_per_chat, \
           max_usd_micros_per_chat = EXCLUDED.max_usd_micros_per_chat, \
           daily_usd_micros = EXCLUDED.daily_usd_micros, \
           updated_by = EXCLUDED.updated_by, updated_at = now()",
    )
    .bind(org_id)
    .bind(user_id)
    .bind(
        limits
            .max_messages_per_chat
            .map(|v| i32::try_from(v).unwrap_or(i32::MAX)),
    )
    .bind(limits.max_usd_micros_per_chat)
    .bind(limits.daily_usd_micros)
    .bind(by)
    .execute(conn)
    .await?;
    Ok(())
}

/// Why `usage` may not grow under `limits`, when it may not: the chat's messages or its cost.
pub fn chat_full(limits: &MemberLimits, usage: &Usage) -> Option<String> {
    if limits.max_messages_per_chat > 0 && usage.person_messages >= limits.max_messages_per_chat {
        let n = limits.max_messages_per_chat;
        return Some(format!(
            "This chat reached its {n} message{}; start a new chat.",
            if n == 1 { "" } else { "s" }
        ));
    }
    if limits.max_usd_micros_per_chat > 0
        && usage.spent_usd_micros >= limits.max_usd_micros_per_chat
    {
        return Some(format!(
            "This chat spent ${} of its ${}; start a new chat.",
            dollars(usage.spent_usd_micros),
            dollars(limits.max_usd_micros_per_chat)
        ));
    }
    None
}

/// A new turn's dollar ceiling: the smallest positive of the file's per-turn value, what the
/// chat has left and what the person has left today; 0 (no ceiling) when none applies.
pub fn turn_ceiling(file: &ChatFile, limits: &MemberLimits, usage: &Usage, today: &Today) -> i64 {
    let mut ceilings = Vec::new();
    if file.limits.max_usd_micros_per_turn > 0 {
        ceilings.push(cap(file.limits.max_usd_micros_per_turn));
    }
    if limits.max_usd_micros_per_chat > 0 {
        ceilings.push(limits.max_usd_micros_per_chat - usage.spent_usd_micros);
    }
    if today.cap_usd_micros > 0 {
        ceilings.push(today.cap_usd_micros - today.spent_usd_micros);
    }
    // A cap already reached refuses the message before this; never hand out a ceiling below
    // a micro-dollar, which would read as none.
    ceilings.into_iter().min().map_or(0, |c| c.max(1))
}
