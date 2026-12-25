//! Leasing a turn to a runner, and its reply.

use super::*;

/// docs/api.md `ChatTurn`.
#[derive(Debug, Clone, Serialize)]
pub struct ChatTurn {
    pub id: Uuid,
    pub chat_id: Uuid,
    pub org: String,
    pub owner: Owner,
    pub message: ChatMessage,
    pub history: Vec<ChatMessage>,
    pub session: Option<String>,
    pub model: String,
    pub effort: String,
    pub max_usd_micros: i64,
    pub max_steps: i32,
    pub tools: Vec<String>,
    pub instructions: String,
    pub actions: Vec<String>,
    pub board_url: String,
    /// Whether the chat has a title, so the runner asks the assistant for one until it has.
    pub titled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Owner {
    pub name: String,
    pub role: Role,
    pub space: Option<SpaceRow>,
}

/// Whether the oldest turn `runner` may take goes before its next job: unless an urgent or
/// high job was queued before it (docs/api.md, "Leased like a job"). `false` when no turn
/// waits.
pub async fn turn_goes_first(conn: &mut PgConnection, runner: &RunnerRow) -> AppResult<bool> {
    let oldest: Option<DateTime<Utc>> = sqlx::query_scalar(&format!(
        "SELECT min(created_at) FROM chat_turns WHERE {LEASABLE}"
    ))
    .bind(runner.org_id)
    .bind(&runner.labels)
    .fetch_one(&mut *conn)
    .await?;
    let Some(oldest) = oldest else {
        return Ok(false);
    };
    let urgent: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs \
         WHERE org_id = $1 AND status = 'queued' AND runner_labels <@ $2::text[] \
           AND (sort_hold_until IS NULL OR sort_hold_until < now()) AND created_at < $3 \
           AND (SELECT priority_rank(coalesce(p.priority, i.priority)) FROM items i \
                LEFT JOIN items p ON p.id = i.parent_id WHERE i.id = jobs.item_id) <= 1 \
           AND NOT EXISTS (SELECT 1 FROM items i WHERE i.id = jobs.item_id AND i.kind = 'epic'))",
    )
    .bind(runner.org_id)
    .bind(&runner.labels)
    .bind(oldest)
    .fetch_one(conn)
    .await?;
    Ok(!urgent)
}

/// A queued turn of org `$1` a runner labelled `$2` may take: Jev answered, or had its time.
pub(super) const LEASABLE: &str = "org_id = $1 AND status = 'queued' AND runner_labels <@ $2::text[] \
     AND (model IS NOT NULL OR jev_until IS NULL OR jev_until < now())";

/// The runner asked for chat turns: it counts as online for the chat.
pub async fn seen(conn: &mut PgConnection, runner: &RunnerRow) -> AppResult<()> {
    sqlx::query("UPDATE runners SET last_seen_at = now(), chat_seen_at = now() WHERE id = $1")
        .bind(runner.id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Hand the oldest turn `runner` may take to it, with a fresh chat token. A turn whose owner
/// has no chat any more is refused with a `board` line instead, and the next one is looked at.
pub async fn lease_turn(
    conn: &mut PgConnection,
    runner: &RunnerRow,
    lease_seconds: i64,
    board_url: &str,
) -> AppResult<Option<(ChatTurn, String)>> {
    // As the runner stands now, not as its token was read: a long-poll may have begun before it
    // was paused or said it cannot work. A runner that cannot work takes no turn, as it takes no
    // job.
    let able: bool =
        sqlx::query_scalar("SELECT NOT paused AND health_cause IS NULL FROM runners WHERE id = $1")
            .bind(runner.id)
            .fetch_one(&mut *conn)
            .await?;
    if !able {
        return Ok(None);
    }
    loop {
        let sql = format!(
            "SELECT {TURN_COLUMNS} FROM chat_turns WHERE {LEASABLE} \
             ORDER BY created_at, id LIMIT 1 FOR UPDATE SKIP LOCKED"
        );
        let turn: Option<TurnRow> = sqlx::query_as(&sql)
            .bind(runner.org_id)
            .bind(&runner.labels)
            .fetch_optional(&mut *conn)
            .await?;
        let Some(turn) = turn else {
            return Ok(None);
        };
        let chat_sql = format!("SELECT {CHAT_COLUMNS} FROM chats WHERE id = $1");
        let chat: ChatRow = sqlx::query_as(&chat_sql)
            .bind(turn.chat_id)
            .fetch_one(&mut *conn)
            .await?;
        let owner: UserRow = sqlx::query_as(
            "SELECT id, email, name, password_hash, is_admin FROM users WHERE id = $1",
        )
        .bind(chat.user_id)
        .fetch_one(&mut *conn)
        .await?;
        let org = db::org_by_id(conn, turn.org_id).await?;
        let standing = match chat_access(conn, &owner, &org.key).await {
            Ok(found) => Some(found),
            Err(e) if e.kind == crate::error::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let Some((access, file)) = standing else {
            sqlx::query(
                "UPDATE chat_turns SET status = 'refused', finished_at = now() WHERE id = $1",
            )
            .bind(turn.id)
            .execute(&mut *conn)
            .await?;
            board_line(
                conn,
                chat.id,
                "The turn was not run: you no longer have a chat in this org.",
            )
            .await?;
            continue;
        };
        let token = crate::identity::secrets::new_token();
        let (model, effort): (String, String) = sqlx::query_as(
            "UPDATE chat_turns SET status = 'leased', runner_id = $2, token_hash = $3, \
               lease_expires_at = now() + make_interval(secs => $4), attempts = attempts + 1, \
               model = coalesce(model, $5), effort = coalesce(effort, $6) \
             WHERE id = $1 RETURNING model, effort",
        )
        .bind(turn.id)
        .bind(runner.id)
        .bind(crate::identity::secrets::token_hash(&token))
        .bind(lease_seconds as f64)
        .bind(&file.default.model)
        .bind(&file.default.effort)
        .fetch_one(&mut *conn)
        .await?;
        let message = one(conn, chat.id, turn.message_id).await?;
        let rows: Vec<MessageRow> = sqlx::query_as(
            "SELECT id, author, body, created_at, model, effort, cost_usd_micros FROM chat_messages \
             WHERE chat_id = $1 AND id < $2 ORDER BY id DESC LIMIT $3",
        )
        .bind(chat.id)
        .bind(turn.message_id)
        .bind(i64::from(file.history_messages))
        .fetch_all(&mut *conn)
        .await?;
        let history = attach(conn, rows.into_iter().rev().collect()).await?;
        let fresh = chrono::Duration::seconds(i64::try_from(file.idle_seconds).unwrap_or(0));
        let session = chat
            .session_id
            .clone()
            .filter(|_| chat.runner_id == Some(runner.id))
            .filter(|_| chat.session_at.is_some_and(|at| at > Utc::now() - fresh));
        let space = match access.space_id {
            Some(id) => Some(db::space(conn, id).await?),
            None => None,
        };
        let turn = ChatTurn {
            id: turn.id,
            chat_id: chat.id,
            org: org.key.clone(),
            owner: Owner {
                name: owner.name.clone(),
                role: access.role,
                space,
            },
            message,
            history,
            session,
            model,
            effort,
            max_usd_micros: turn.max_usd_micros,
            max_steps: turn.max_steps,
            tools: file.tools.clone(),
            instructions: file.instructions.clone().unwrap_or_default(),
            actions: file.allowed(access.role),
            board_url: board_url.to_owned(),
            titled: chat.title.is_some(),
        };
        return Ok(Some((turn, token)));
    }
}

/// The leased turn `id` whose chat token the caller holds, before its lease ends; locked when
/// `lock`. Anything else is 401.
pub async fn leased_turn(
    conn: &mut PgConnection,
    id: Uuid,
    token: &str,
    lock: bool,
) -> AppResult<TurnRow> {
    let sql = format!(
        "SELECT {TURN_COLUMNS} FROM chat_turns WHERE id = $1 AND token_hash = $2 \
         AND status = 'leased' AND lease_expires_at > now(){}",
        if lock { " FOR UPDATE" } else { "" }
    );
    let turn: Option<TurnRow> = sqlx::query_as(&sql)
        .bind(id)
        .bind(crate::identity::secrets::token_hash(token))
        .fetch_optional(conn)
        .await?;
    turn.ok_or_else(AppError::unauthenticated)
}

/// The turn's runner is still at it.
pub async fn heartbeat(
    conn: &mut PgConnection,
    turn: &TurnRow,
    lease_seconds: i64,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE chat_turns SET lease_expires_at = now() + make_interval(secs => $2) WHERE id = $1",
    )
    .bind(turn.id)
    .bind(lease_seconds as f64)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE runners SET last_seen_at = now(), chat_seen_at = now() WHERE id = $1")
        .bind(turn.runner_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// The owner of `turn` as the board sees them now, and their chat file: the access a chat
/// token acts with (`chat_org` set, so it reaches the chat's org only).
pub(super) async fn owner_access(
    conn: &mut PgConnection,
    turn: &TurnRow,
) -> AppResult<(Access, ChatFile)> {
    let mut owner: UserRow =
        sqlx::query_as("SELECT id, email, name, password_hash, is_admin FROM users WHERE id = $1")
            .bind(turn.user_id)
            .fetch_one(&mut *conn)
            .await?;
    owner.chat_org = Some(turn.org_id);
    let org = db::org_by_id(conn, turn.org_id).await?;
    chat_access(conn, &owner, &org.key).await
}

/// The agent proposes `action` in its turn: 422 with the reason when the owner's role may not
/// propose it, it is malformed, or names what the owner cannot see.
pub async fn propose(
    conn: &mut PgConnection,
    turn: &TurnRow,
    action: Value,
) -> AppResult<ChatProposal> {
    let action: ChatAction = serde_json::from_value(action)
        .map_err(|e| AppError::invalid("the action is malformed", vec![e.to_string()]))?;
    let (access, file) = owner_access(conn, turn).await?;
    let allowed = file.allowed(access.role);
    if !allowed.iter().any(|k| k == action.kind()) {
        return Err(AppError::invalid(
            format!(
                "a {}'s chat may not propose {}; it may propose {}",
                access.role.as_str(),
                action.kind(),
                if allowed.is_empty() {
                    "nothing".to_owned()
                } else {
                    allowed.join(", ")
                }
            ),
            Vec::new(),
        ));
    }
    let problems = action.shape();
    if !problems.is_empty() {
        return Err(AppError::invalid(
            format!("the {} proposal is malformed", action.kind()),
            problems,
        ));
    }
    let (item_title, before) = match action.item() {
        Some(key) => match by_hand::visible_item(conn, &access.user, key, false).await {
            Ok((_, item)) => {
                let before = before(conn, &access, &action, &item).await?;
                (Some(item.title), before)
            }
            Err(_) => {
                return Err(AppError::invalid(
                    format!("there is no item {key} the owner of this chat can see"),
                    Vec::new(),
                ));
            }
        },
        None => (None, None),
    };
    if let ChatAction::FileItem { project, .. } = &action {
        db::project_by_slug(conn, access.org.id, project)
            .await
            .map_err(|_| {
                AppError::invalid(
                    format!("there is no project {project:?} in {}", access.org.key),
                    Vec::new(),
                )
            })?;
    }
    let sql = format!(
        "INSERT INTO chat_proposals (id, chat_id, turn_id, action, item_title, before, \
           expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, now() + make_interval(secs => $7)) \
         RETURNING {PROPOSAL_COLUMNS}"
    );
    let row: ProposalRow = sqlx::query_as(&sql)
        .bind(Uuid::new_v4())
        .bind(turn.chat_id)
        .bind(turn.id)
        .bind(Json(&action))
        .bind(item_title)
        .bind(before.map(Json))
        .bind(file.proposal_seconds as f64)
        .fetch_one(conn)
        .await?;
    Ok(row.into())
}

/// What `action` changes on `item` before it does, as the owner `access` reads the item
/// (docs/api.md `ChatProposal.before`): its column for a move, its priority (a part's is its
/// parent's) and its labels (staff's only); `None` for the other kinds.
pub(super) async fn before(
    conn: &mut PgConnection,
    access: &Access,
    action: &ChatAction,
    item: &ItemRow,
) -> AppResult<Option<Value>> {
    Ok(match action {
        ChatAction::Move { .. } => item.state.as_ref().map(|s| json!({ "state": s })),
        ChatAction::Priority { .. } => {
            let priority = match (&item.parent_id, &item.part) {
                (Some(parent), Some(_)) => db::item_by_id(conn, *parent, false).await?.priority,
                _ => item.priority.clone(),
            };
            Some(json!({ "priority": priority }))
        }
        ChatAction::Labels { .. } => {
            let labels = if access.is_staff() {
                item.labels.clone()
            } else {
                Vec::new()
            };
            Some(json!({ "labels": labels }))
        }
        ChatAction::FileItem { .. } | ChatAction::Say { .. } | ChatAction::FollowUp { .. } => None,
    })
}

/// The runner's answer to a turn (docs/api.md `POST /runner/chat-turns/{id}/reply`).
#[derive(Debug, Deserialize)]
pub struct Reply {
    pub body: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub cost_usd_micros: Option<u64>,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub error: bool,
    /// The chat's name from the agent's first answer; set only while the chat has none.
    #[serde(default)]
    pub title: Option<String>,
}

/// The turn ends with the assistant's line; its proposals show under it and its token dies.
/// Its `title` names the chat when it has no title yet; an owner's rename is kept.
pub async fn reply(
    conn: &mut PgConnection,
    turn: &TurnRow,
    reply: &Reply,
) -> AppResult<ChatMessage> {
    let body = reply.body.trim();
    if body.is_empty() || body.chars().count() > MAX_BODY_CHARS {
        return Err(AppError::invalid(
            format!("a reply is 1 to {MAX_BODY_CHARS} characters"),
            Vec::new(),
        ));
    }
    let title = match reply.title.as_deref() {
        Some(t) => Some(checked_title(t, MAX_REPLY_TITLE_CHARS)?),
        None => None,
    };
    let cost = cap(reply.cost_usd_micros.unwrap_or(0));
    let model = reply
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .or(turn.model.as_deref());
    let id = write(
        conn,
        turn.chat_id,
        "assistant",
        body,
        model,
        turn.effort.as_deref(),
        Some(cost.saturating_add(turn.jev_cost_usd_micros)),
    )
    .await?;
    sqlx::query(
        "UPDATE chat_turns SET status = 'done', token_hash = NULL, finished_at = now(), \
           reply_id = $2, error = $3, cost_usd_micros = $4 WHERE id = $1",
    )
    .bind(turn.id)
    .bind(id)
    .bind(reply.error)
    .bind(cost)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE chat_proposals SET message_id = $2 WHERE turn_id = $1 AND message_id IS NULL",
    )
    .bind(turn.id)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    let session = reply
        .session
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    sqlx::query(
        "UPDATE chats SET runner_id = CASE WHEN $3::text IS NULL THEN NULL ELSE $2 END, \
           session_id = $3, session_at = CASE WHEN $3::text IS NULL THEN NULL ELSE now() END \
         WHERE id = $1",
    )
    .bind(turn.chat_id)
    .bind(turn.runner_id)
    .bind(session)
    .execute(&mut *conn)
    .await?;
    if let Some(title) = title {
        sqlx::query("UPDATE chats SET title = $2 WHERE id = $1 AND title IS NULL")
            .bind(turn.chat_id)
            .bind(title)
            .execute(&mut *conn)
            .await?;
    }
    one(conn, turn.chat_id, id).await
}
