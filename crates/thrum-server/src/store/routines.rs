//! The queries behind `http/routines.rs`.

use crate::automation::routines;
use uuid::Uuid;

pub async fn finding_row(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<routines::FindingRow> {
    sqlx::query_as(&format!(
        "SELECT {} FROM routine_findings WHERE id = $1",
        routines::FINDING_COLUMNS
    ))
    .bind(id)
    .fetch_one(conn)
    .await
}
