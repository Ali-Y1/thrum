//! Turns whose lease was lost.

use super::*;

/// One pass: a lost lease is retried once, then the turn ends with [`DID_NOT_ANSWER`]; a turn
/// nobody took in its `queue_seconds` ends with a line saying so; undecided proposals past
/// their time expire. How many turns ended.
pub async fn expire(state: &AppState) -> anyhow::Result<usize> {
    let mut tx = state.db.begin().await?;
    let sql = format!(
        "SELECT {TURN_COLUMNS} FROM chat_turns WHERE status = 'leased' AND lease_expires_at < now() \
         FOR UPDATE SKIP LOCKED"
    );
    let lost: Vec<TurnRow> = sqlx::query_as(&sql).fetch_all(&mut *tx).await?;
    let mut ended = 0;
    for turn in &lost {
        if turn.attempts < MAX_LEASES {
            sqlx::query(
                "UPDATE chat_turns SET status = 'queued', runner_id = NULL, token_hash = NULL, \
                   lease_expires_at = NULL, queued_at = clock_timestamp() WHERE id = $1",
            )
            .bind(turn.id)
            .execute(&mut *tx)
            .await?;
        } else {
            end(&mut tx, turn, &format!("{}.", capitalised(DID_NOT_ANSWER)))
                .await
                .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))?;
            ended += 1;
        }
    }
    let sql = format!(
        "SELECT {TURN_COLUMNS} FROM chat_turns WHERE status = 'queued' \
           AND queued_at + make_interval(secs => queue_seconds) < now() FOR UPDATE SKIP LOCKED"
    );
    let waited: Vec<TurnRow> = sqlx::query_as(&sql).fetch_all(&mut *tx).await?;
    for turn in &waited {
        let line = format!(
            "No runner took the turn within {} seconds: the assistant is offline. Send the \
             message again later.",
            turn.queue_seconds
        );
        end(&mut tx, turn, &line)
            .await
            .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))?;
        ended += 1;
    }
    sqlx::query(
        "UPDATE chat_proposals SET status = 'expired', decided_at = now() \
         WHERE status = 'proposed' AND expires_at < now()",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ended)
}

pub(super) fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

pub(super) async fn end(conn: &mut PgConnection, turn: &TurnRow, line: &str) -> AppResult<()> {
    sqlx::query(
        "UPDATE chat_turns SET status = 'expired', token_hash = NULL, lease_expires_at = NULL, \
           finished_at = now() WHERE id = $1",
    )
    .bind(turn.id)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE chat_proposals SET status = 'expired', decided_at = now() \
         WHERE turn_id = $1 AND status = 'proposed'",
    )
    .bind(turn.id)
    .execute(&mut *conn)
    .await?;
    board_line(conn, turn.chat_id, line).await?;
    Ok(())
}

/// The OpenRouter key Jev is asked with for the org, when the board holds one.
pub async fn key(state: &AppState, org_id: Uuid) -> Option<String> {
    vault::board_value(state, org_id, sort::KEY_NAME).await
}
