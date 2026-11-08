//! Deciding a proposal.

use super::*;

/// The proposal `pid` of the caller's chat `chat`, locked.
pub(super) async fn proposal(
    conn: &mut PgConnection,
    chat: &ChatRow,
    pid: Uuid,
) -> AppResult<ProposalRow> {
    let sql = format!(
        "SELECT {PROPOSAL_COLUMNS} FROM chat_proposals WHERE id = $1 AND chat_id = $2 FOR UPDATE"
    );
    let row: Option<ProposalRow> = sqlx::query_as(&sql)
        .bind(pid)
        .bind(chat.id)
        .fetch_optional(conn)
        .await?;
    row.ok_or_else(|| AppError::not_found("proposal not found"))
}

/// 409 unless the proposal waits for its owner; one past its time is expired first.
pub(super) async fn open(
    conn: &mut PgConnection,
    row: &ProposalRow,
) -> AppResult<Result<(), AppError>> {
    if row.status != "proposed" {
        return Err(AppError::conflict(format!(
            "the proposal is {}, not proposed",
            row.status
        )));
    }
    if row.message_id.is_none() {
        return Err(AppError::conflict(
            "the proposal's turn has not answered yet",
        ));
    }
    if row.expires_at <= Utc::now() {
        sqlx::query(
            "UPDATE chat_proposals SET status = 'expired', decided_at = now() WHERE id = $1",
        )
        .bind(row.id)
        .execute(conn)
        .await?;
        return Ok(Err(AppError::conflict("the proposal expired")));
    }
    Ok(Ok(()))
}

pub(super) async fn fresh(conn: &mut PgConnection, id: Uuid) -> AppResult<ChatProposal> {
    let sql = format!("SELECT {PROPOSAL_COLUMNS} FROM chat_proposals WHERE id = $1");
    let row: ProposalRow = sqlx::query_as(&sql).bind(id).fetch_one(conn).await?;
    Ok(row.into())
}

/// What a confirmed proposal did: the item's key, a line for the chat, and the item to sort
/// when one was filed.
pub(super) struct Done {
    pub(super) key: String,
    pub(super) line: String,
    pub(super) filed: Option<Uuid>,
}

/// The owner confirms: the action runs now with their current access, through the same
/// functions its endpoint uses, in a savepoint of `conn`'s transaction. Its result (the key, or
/// the refusal) is recorded and written as a `board` line. The item it filed, to sort once
/// committed, is returned beside the proposal.
pub async fn confirm(
    conn: &mut PgConnection,
    access: &Access,
    chat: &ChatRow,
    file: &ChatFile,
    pid: Uuid,
) -> AppResult<Result<(ChatProposal, Option<Uuid>), AppError>> {
    let row = proposal(conn, chat, pid).await?;
    if let Err(e) = open(conn, &row).await? {
        return Ok(Err(e));
    }
    // The action reaches the chat's org only, whatever key it names.
    let mut access = access.clone();
    access.user.chat_org = Some(chat.org_id);
    let access = &access;
    let action: Result<ChatAction, _> = serde_json::from_value(row.action.0.clone());
    let outcome = match action {
        Err(e) => Err(AppError::internal(format!("a stored proposal: {e}"))),
        Ok(action) if !file.allowed(access.role).iter().any(|k| k == action.kind()) => {
            Err(AppError::forbidden(format!(
                "a {}'s chat may no longer propose {}",
                access.role.as_str(),
                action.kind()
            )))
        }
        Ok(action) => {
            let mut sp = conn.begin().await?;
            match run(&mut sp, access, &action).await {
                Ok(done) => {
                    sp.commit().await?;
                    Ok(done)
                }
                Err(e) => {
                    sp.rollback().await?;
                    Err(e)
                }
            }
        }
    };
    let filed = match &outcome {
        Ok(done) => {
            sqlx::query(
                "UPDATE chat_proposals SET status = 'confirmed', result = $2, item_key = $2, \
                 decided_at = now() WHERE id = $1",
            )
            .bind(row.id)
            .bind(&done.key)
            .execute(&mut *conn)
            .await?;
            board_line(conn, chat.id, &done.line).await?;
            done.filed
        }
        Err(e) => {
            let mut why = e.message.clone();
            if !e.details.is_empty() {
                why = format!("{why}: {}", e.details.join("; "));
            }
            sqlx::query(
                "UPDATE chat_proposals SET status = 'failed', result = $2, decided_at = now() \
                 WHERE id = $1",
            )
            .bind(row.id)
            .bind(&why)
            .execute(&mut *conn)
            .await?;
            board_line(conn, chat.id, &format!("Not done: {why}")).await?;
            None
        }
    };
    Ok(Ok((fresh(conn, row.id).await?, filed)))
}

/// Run `action` as `access`'s member, as its endpoint would.
pub(super) async fn run(
    conn: &mut PgConnection,
    access: &Access,
    action: &ChatAction,
) -> AppResult<Done> {
    let item = match action.item() {
        Some(key) => Some(
            by_hand::visible_item(conn, &access.user, key, true)
                .await?
                .1,
        ),
        None => None,
    };
    let item_key = item.as_ref().map(|i| i.key.clone()).unwrap_or_default();
    Ok(match (action, item) {
        (
            ChatAction::FileItem {
                project,
                item_kind,
                title,
                body,
            },
            _,
        ) => {
            let filed = by_hand::file_as(
                conn,
                access,
                None,
                Some(project),
                NewItem {
                    title: title.clone(),
                    body: body.clone(),
                    kind: *item_kind,
                    context: BTreeMap::new(),
                    files: Vec::new(),
                    follows_up: None,
                },
            )
            .await?;
            Done {
                line: format!("Filed {}: {}", filed.key, filed.title),
                key: filed.key,
                filed: Some(filed.id),
            }
        }
        (ChatAction::Say { body, .. }, Some(item)) => {
            by_hand::say_as(conn, access, item, body, &[]).await?;
            Done {
                line: format!("Wrote in {item_key}'s conversation."),
                key: item_key,
                filed: None,
            }
        }
        (ChatAction::Move { to, .. }, Some(item)) => {
            by_hand::move_as(conn, access, &item, to, None).await?;
            Done {
                line: format!("Moved {item_key} to {}.", to.trim()),
                key: item_key,
                filed: None,
            }
        }
        (ChatAction::Priority { priority, .. }, Some(item)) => {
            by_hand::priority_as(conn, access, &item, *priority, None).await?;
            Done {
                line: format!("Set {item_key}'s priority to {}.", priority.as_str()),
                key: item_key,
                filed: None,
            }
        }
        (ChatAction::Labels { add, remove, .. }, Some(item)) => {
            by_hand::labels_as(conn, access, &item, add, remove).await?;
            let change: Vec<String> = add
                .iter()
                .map(|l| format!("+{l}"))
                .chain(remove.iter().map(|l| format!("-{l}")))
                .collect();
            Done {
                line: format!("Changed {item_key}'s labels: {}.", change.join(" ")),
                key: item_key,
                filed: None,
            }
        }
        (ChatAction::FollowUp { title, body, .. }, Some(origin)) => {
            let filed = by_hand::follow_up_as(
                conn,
                access,
                &origin,
                title.clone(),
                body.clone(),
                BTreeMap::new(),
                Vec::new(),
            )
            .await?;
            Done {
                line: format!(
                    "Filed {}, a follow-up of {item_key}: {}",
                    filed.key, filed.title
                ),
                key: filed.key,
                filed: Some(filed.id),
            }
        }
        (_, None) => return Err(AppError::internal("an item action without its item")),
    })
}

/// The owner rejects the proposal: nothing runs.
pub async fn reject(
    conn: &mut PgConnection,
    chat: &ChatRow,
    pid: Uuid,
) -> AppResult<Result<ChatProposal, AppError>> {
    let row = proposal(conn, chat, pid).await?;
    if let Err(e) = open(conn, &row).await? {
        return Ok(Err(e));
    }
    sqlx::query("UPDATE chat_proposals SET status = 'rejected', decided_at = now() WHERE id = $1")
        .bind(row.id)
        .execute(&mut *conn)
        .await?;
    Ok(Ok(fresh(conn, row.id).await?))
}
