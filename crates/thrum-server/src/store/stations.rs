//! The queries behind `http/stations.rs`.

use uuid::Uuid;

pub async fn lesson_counts(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    station: &str,
) -> sqlx::Result<(i64, i64)> {
    sqlx::query_as(
        "SELECT count(*) FILTER (WHERE status = 'active'), count(*) FILTER (WHERE status = 'proposed') \
         FROM station_lessons WHERE org_id = $1 AND station = $2",
    )
    .bind(org_id)
    .bind(station)
    .fetch_one(conn)
    .await
}

pub async fn recent_runs(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    station: &str,
) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM artifacts WHERE org_id = $1 AND station = $2 \
         AND created_at > now() - interval '30 days'",
    )
    .bind(org_id)
    .bind(station)
    .fetch_one(conn)
    .await
}

pub async fn sent_back_counts(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    station: &str,
) -> sqlx::Result<(i64, i64)> {
    sqlx::query_as(
        "SELECT count(*) FILTER (WHERE e.created_at > now() - interval '30 days'), \
                count(*) FILTER (WHERE e.created_at <= now() - interval '30 days') \
         FROM events e JOIN items i ON i.id = e.item_id \
         WHERE i.org_id = $1 AND e.kind = 'sent_back' AND e.data ->> 'station' = $2 \
           AND e.data ->> 'feedback' IS NOT NULL AND e.created_at > now() - interval '60 days'",
    )
    .bind(org_id)
    .bind(station)
    .fetch_one(conn)
    .await
}
