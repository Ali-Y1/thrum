//! A person's message, and the model chosen for it.

use super::*;

/// What [`post`] leaves for after its transaction: Jev's question.
pub struct Queued {
    pub message: ChatMessage,
    pub jev: Option<Ask>,
}

/// Jev's question about one turn.
pub struct Ask {
    pub(super) turn_id: Uuid,
    pub(super) key: String,
    pub(super) file: ChatFile,
    pub(super) state: Value,
}

/// A person writes in their chat: refused (422, and a `board` line, both committed) at a cap,
/// 409 while a turn runs; otherwise stored with a queued turn. `key`: the org's OpenRouter key,
/// read before the transaction; without it the turn runs on the file's default at once.
pub async fn post(
    conn: &mut PgConnection,
    access: &Access,
    chat: &ChatRow,
    file: &ChatFile,
    body: &str,
    key: Option<String>,
) -> AppResult<Result<Queued, AppError>> {
    let body = body.trim();
    if body.is_empty() || body.chars().count() > MAX_BODY_CHARS {
        return Err(AppError::invalid(
            format!("a message is 1 to {MAX_BODY_CHARS} characters"),
            Vec::new(),
        ));
    }
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM chat_turns WHERE chat_id = $1 AND status IN ('queued', 'leased'))",
    )
    .bind(chat.id)
    .fetch_one(&mut *conn)
    .await?;
    if open {
        return Err(AppError::conflict("a turn is already running"));
    }
    let limits = member_limits(conn, access.org.id, access.user.id, file).await?;
    let today = today(
        conn,
        access.org.id,
        access.user.id,
        file,
        limits.daily_usd_micros,
    )
    .await?;
    if let Some(why) = capped(conn, &access.org, &today).await? {
        board_line(conn, chat.id, &why).await?;
        return Ok(Err(AppError::invalid(why, Vec::new())));
    }
    let used = usage(conn, chat.id).await?;
    if let Some(why) = chat_full(&limits, &used) {
        board_line(conn, chat.id, &why).await?;
        return Ok(Err(AppError::invalid(why, Vec::new())));
    }
    let ceiling = turn_ceiling(file, &limits, &used, &today);
    let history: Vec<MessageRow> = sqlx::query_as(
        "SELECT id, author, body, created_at, model, effort, cost_usd_micros FROM chat_messages \
         WHERE chat_id = $1 ORDER BY id DESC LIMIT 200",
    )
    .bind(chat.id)
    .fetch_all(&mut *conn)
    .await?;
    let id = write(conn, chat.id, "person", body, None, None, None).await?;
    let turn_id = Uuid::new_v4();
    let asks = key.is_some();
    let (model, effort) = if asks {
        (None, None)
    } else {
        (
            Some(file.default.model.as_str()),
            Some(file.default.effort.as_str()),
        )
    };
    sqlx::query(
        "INSERT INTO chat_turns (id, chat_id, org_id, user_id, message_id, model, effort, \
           jev_until, max_usd_micros, max_steps, runner_labels, queue_seconds) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, \
           CASE WHEN $8 THEN clock_timestamp() + make_interval(secs => $9) END, $10, $11, $12, $13)",
    )
    .bind(turn_id)
    .bind(chat.id)
    .bind(access.org.id)
    .bind(access.user.id)
    .bind(id)
    .bind(model)
    .bind(effort)
    .bind(asks)
    .bind(file.jev.timeout_seconds as f64)
    .bind(ceiling)
    .bind(i32::try_from(file.limits.max_steps_per_turn).unwrap_or(i32::MAX))
    .bind(&file.runner_labels)
    .bind(i32::try_from(file.queue_seconds).unwrap_or(i32::MAX))
    .execute(&mut *conn)
    .await?;
    let conversation: String = history
        .iter()
        .rev()
        .map(|m| format!("{}: {}\n", m.author, m.body.trim()))
        .collect();
    let mut state = json!({ "message": body });
    if !conversation.is_empty() {
        state["conversation"] = json!(sort::tail(&conversation, HISTORY_CHARS));
    }
    Ok(Ok(Queued {
        message: one(conn, chat.id, id).await?,
        jev: key.map(|key| Ask {
            turn_id,
            key,
            file: file.clone(),
            state,
        }),
    }))
}

/// Ask Jev which tier `ask`'s turn needs and set it; the file's default when Jev does not
/// answer in time. Runs outside any transaction; its cost counts in the turn's.
pub async fn choose(state: &AppState, ask: Ask) {
    let file = &ask.file;
    let criteria: Vec<&str> = file.tiers.iter().map(|t| t.criteria.as_str()).collect();
    let questions: serde_json::Map<String, Value> = [(
        COMPLEXITY.to_owned(),
        json!({
            "type": "score",
            "instructions": file.jev.instructions.as_deref().unwrap_or(DEFAULT_JEV_INSTRUCTIONS),
            "criteria": criteria,
        }),
    )]
    .into_iter()
    .collect();
    let timeout = Duration::from_secs(file.jev.timeout_seconds);
    let asked = tokio::time::timeout(
        timeout,
        sort::ask_within(
            state,
            &ask.key,
            &file.jev.model,
            &ask.state,
            &questions,
            timeout,
        ),
    )
    .await
    .unwrap_or_else(|_| {
        Err(format!(
            "OpenRouter did not answer within {} s",
            timeout.as_secs()
        ))
    });
    let (choice, cost) = match &asked {
        Ok(r) => (
            r.score(COMPLEXITY, file.tiers.len())
                .map(|(i, _)| &file.tiers[i])
                .map(|t| (t.model.as_str(), t.effort.as_str())),
            r.usd_micros(),
        ),
        Err(cause) => {
            tracing::warn!(turn = %ask.turn_id, %cause, "the chat's Jev call failed");
            (None, 0)
        }
    };
    let (model, effort) =
        choice.unwrap_or((file.default.model.as_str(), file.default.effort.as_str()));
    let set = sqlx::query(
        "UPDATE chat_turns SET jev_cost_usd_micros = jev_cost_usd_micros + $4, \
           model = CASE WHEN model IS NULL THEN $2 ELSE model END, \
           effort = CASE WHEN model IS NULL THEN $3 ELSE effort END \
         WHERE id = $1",
    )
    .bind(ask.turn_id)
    .bind(model)
    .bind(effort)
    .bind(cap(cost))
    .execute(&state.db)
    .await;
    if let Err(e) = set {
        tracing::warn!(turn = %ask.turn_id, error = %e, "setting a chat turn's model failed");
    }
}
