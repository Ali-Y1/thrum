//! A person's chats, and what the assistant's status says.

use super::*;

/// The caller's chats in the org, newest first.
pub async fn list(conn: &mut PgConnection, access: &Access) -> AppResult<Vec<ChatView>> {
    let sql = format!(
        "SELECT {CHAT_COLUMNS} FROM chats WHERE org_id = $1 AND user_id = $2 \
         ORDER BY updated_at DESC, created_at DESC, id"
    );
    let rows: Vec<ChatRow> = sqlx::query_as(&sql)
        .bind(access.org.id)
        .bind(access.user.id)
        .fetch_all(&mut *conn)
        .await?;
    let mut out = Vec::new();
    for c in &rows {
        out.push(view(conn, access, c).await?);
    }
    Ok(out)
}

/// A new chat; untitled (`None`, or a blank title) until the assistant names it.
pub async fn create(
    conn: &mut PgConnection,
    access: &Access,
    title: Option<&str>,
) -> AppResult<ChatRow> {
    let title = match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => Some(checked_title(t, MAX_TITLE_CHARS)?),
        None => None,
    };
    let sql = format!(
        "INSERT INTO chats (id, org_id, user_id, title) VALUES ($1, $2, $3, $4) \
         RETURNING {CHAT_COLUMNS}"
    );
    Ok(sqlx::query_as(&sql)
        .bind(Uuid::new_v4())
        .bind(access.org.id)
        .bind(access.user.id)
        .bind(title)
        .fetch_one(conn)
        .await?)
}

/// `title` trimmed, when it is 1 to `max` characters; 422 otherwise.
pub(super) fn checked_title(title: &str, max: usize) -> AppResult<String> {
    let t = title.trim();
    if t.is_empty() || t.chars().count() > max {
        return Err(AppError::invalid(
            format!("a chat's title is 1 to {max} characters"),
            Vec::new(),
        ));
    }
    Ok(t.to_owned())
}

pub async fn rename(conn: &mut PgConnection, chat: &ChatRow, title: &str) -> AppResult<ChatRow> {
    let title = checked_title(title, MAX_TITLE_CHARS)?;
    let sql = format!(
        "UPDATE chats SET title = $2, updated_at = now() WHERE id = $1 RETURNING {CHAT_COLUMNS}"
    );
    Ok(sqlx::query_as(&sql)
        .bind(chat.id)
        .bind(title)
        .fetch_one(conn)
        .await?)
}

pub async fn delete(conn: &mut PgConnection, chat: &ChatRow) -> AppResult<()> {
    sqlx::query("DELETE FROM chats WHERE id = $1")
        .bind(chat.id)
        .execute(conn)
        .await?;
    Ok(())
}

/// The caller's access to org `key` and its chat file, when the org has a chat and their role
/// one: 404 otherwise, so neither is revealed.
pub async fn chat_access(
    conn: &mut PgConnection,
    user: &UserRow,
    key: &str,
) -> AppResult<(Access, ChatFile)> {
    let access = db::access(conn, user, key).await?;
    let file = file(conn, access.org.id)
        .await?
        .filter(|f| f.has(access.role))
        .ok_or_else(|| AppError::not_found(format!("{key} has no chat")))?;
    Ok((access, file))
}

/// Chat `id`, when it is the caller's and they still have a chat in its org: 404 otherwise.
pub async fn owned(
    conn: &mut PgConnection,
    user: &UserRow,
    id: Uuid,
    lock: bool,
) -> AppResult<(Access, ChatRow, ChatFile)> {
    let missing = || AppError::not_found("chat not found");
    let sql = format!(
        "SELECT {CHAT_COLUMNS} FROM chats WHERE id = $1{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    let chat: ChatRow = sqlx::query_as(&sql)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .filter(|c: &ChatRow| c.user_id == user.id)
        .ok_or_else(missing)?;
    let org = db::org_by_id(conn, chat.org_id).await?;
    let (access, file) = chat_access(conn, user, &org.key)
        .await
        .map_err(|_| missing())?;
    Ok((access, chat, file))
}

/// The person's chat spend since 00:00 today in `timezone`, when that resets, and their daily
/// cap (`daily_usd_micros`: theirs as [`member_limits`] reads it).
pub async fn today(
    conn: &mut PgConnection,
    org_id: Uuid,
    user_id: Uuid,
    file: &ChatFile,
    daily_usd_micros: i64,
) -> AppResult<Today> {
    let (spent, resets_at, resets_local): (i64, DateTime<Utc>, String) = sqlx::query_as(
        "WITH day AS (SELECT date_trunc('day', now() AT TIME ZONE $3) AS start) \
         SELECT coalesce((SELECT sum(cost_usd_micros + jev_cost_usd_micros) FROM chat_turns \
                          WHERE org_id = $1 AND user_id = $2 \
                            AND created_at >= (SELECT start FROM day) AT TIME ZONE $3), 0)::bigint, \
                ((SELECT start FROM day) + interval '1 day') AT TIME ZONE $3, \
                to_char((SELECT start FROM day) + interval '1 day', 'YYYY-MM-DD HH24:MI')",
    )
    .bind(org_id)
    .bind(user_id)
    .bind(&file.limits.timezone)
    .fetch_one(conn)
    .await?;
    Ok(Today {
        spent_usd_micros: spent,
        cap_usd_micros: daily_usd_micros,
        resets_at,
        resets_local,
        timezone: file.limits.timezone.clone(),
    })
}

/// Why a message is refused now, when it is: the daily cap, or the org's monthly cap.
pub async fn capped(
    conn: &mut PgConnection,
    org: &OrgRow,
    today: &Today,
) -> AppResult<Option<String>> {
    if today.cap_usd_micros > 0 && today.spent_usd_micros >= today.cap_usd_micros {
        return Ok(Some(format!(
            "You reached today's chat limit (${} of ${}); it resets at {} {}.",
            dollars(today.spent_usd_micros),
            dollars(today.cap_usd_micros),
            today.resets_local,
            today.timezone
        )));
    }
    if org.monthly_cap_usd_micros > 0
        && db::month_spend(conn, org.id).await? >= org.monthly_cap_usd_micros
    {
        return Ok(Some(
            "The org reached its monthly spending cap: the chat is stopped until next month."
                .to_owned(),
        ));
    }
    Ok(None)
}

/// Dollars with two decimals; an amount under a cent with as many more (up to six) as it
/// needs, so a cap of a tenth of a cent does not read `0.00`.
pub(super) fn dollars(micros: i64) -> String {
    let micros = micros.max(0);
    if micros == 0 || micros >= 10_000 {
        return format!(
            "{}.{:02}",
            micros / 1_000_000,
            (micros % 1_000_000) / 10_000
        );
    }
    let mut fraction = format!("{micros:06}");
    while fraction.ends_with('0') {
        fraction.pop();
    }
    format!("0.{fraction}")
}

/// The chat's latest turn as [`assistant`] reads it: its status, whether its run failed, its
/// labels, whether it waited half its queue time, its model and effort.
pub(super) type LastTurn = (
    String,
    bool,
    Vec<String>,
    bool,
    Option<String>,
    Option<String>,
);

/// What the chat's assistant is doing. The model and effort a turn runs on are staff's, as a
/// message's are: a reporter's or tester's chat says only that it works.
pub async fn assistant(
    conn: &mut PgConnection,
    chat_id: Uuid,
    staff: bool,
) -> AppResult<AssistantStatus> {
    let last: Option<LastTurn> = sqlx::query_as(
        "SELECT status, error, runner_labels, \
                    queued_at < now() - make_interval(secs => queue_seconds / 2.0), model, effort \
             FROM chat_turns WHERE chat_id = $1 ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(chat_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((status, error, labels, waited, model, effort)) = last else {
        return Ok(AssistantStatus {
            state: "idle",
            detail: None,
        });
    };
    Ok(match status.as_str() {
        "queued" => {
            let online: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM runners r JOIN chats c ON c.org_id = r.org_id \
                 WHERE c.id = $1 AND NOT r.paused AND r.health_cause IS NULL \
                   AND r.labels @> $2::text[] \
                   AND r.chat_seen_at > now() - interval '60 seconds')",
            )
            .bind(chat_id)
            .bind(&labels)
            .fetch_one(&mut *conn)
            .await?;
            if waited && !online {
                AssistantStatus {
                    state: "offline",
                    detail: Some("no runner that takes chat turns is online".to_owned()),
                }
            } else {
                AssistantStatus {
                    state: "queued",
                    detail: Some("waiting for a runner".to_owned()),
                }
            }
        }
        "leased" => AssistantStatus {
            state: "working",
            detail: match (model, effort) {
                (Some(m), Some(e)) if staff => Some(format!("{m} at {e} effort")),
                _ => None,
            },
        },
        "done" if error => AssistantStatus {
            state: "failed",
            detail: Some("the last turn's run failed".to_owned()),
        },
        _ => AssistantStatus {
            state: "idle",
            detail: None,
        },
    })
}
