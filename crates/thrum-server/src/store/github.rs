//! The queries behind `http/github.rs`.

use crate::db::UserRow;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::postgres::PgQueryResult;
use uuid::Uuid;

pub async fn installations(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
) -> sqlx::Result<Vec<InstallationView>> {
    sqlx::query_as(
        "SELECT g.installation_id, g.account_login, g.account_type, g.repository_selection, \
                g.repositories, g.suspended_at, u.name AS connected_by, g.connected_at \
         FROM github_installations g LEFT JOIN users u ON u.id = g.connected_by \
         WHERE g.org_id = $1 ORDER BY lower(g.account_login)",
    )
    .bind(org_id)
    .fetch_all(conn)
    .await
}

pub async fn repositories(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
) -> sqlx::Result<Vec<RepositoryView>> {
    sqlx::query_as(
        "SELECT r.id, r.name, p.slug AS project, r.github_full_name, s.synced_at, \
                r.sync_error AS error, r.sync_error_at AS error_at \
         FROM repositories r JOIN projects p ON p.id = r.project_id \
         LEFT JOIN forge_syncs s ON s.org_id = r.org_id AND s.repository = r.github_full_name \
         WHERE r.org_id = $1 AND r.github_full_name IS NOT NULL ORDER BY p.slug, r.name",
    )
    .bind(org_id)
    .fetch_all(conn)
    .await
}

pub async fn disconnect(
    conn: impl sqlx::PgExecutor<'_>,
    installation_id: i64,
    org_id: Uuid,
) -> sqlx::Result<Option<(String, String)>> {
    sqlx::query_as(
        "DELETE FROM github_installations WHERE installation_id = $1 AND org_id = $2 \
         RETURNING account_login, account_type",
    )
    .bind(installation_id)
    .bind(org_id)
    .fetch_optional(conn)
    .await
}

pub async fn user_row(conn: impl sqlx::PgExecutor<'_>, id: Uuid) -> sqlx::Result<Option<UserRow>> {
    sqlx::query_as("SELECT id, email, name, password_hash, is_admin FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(conn)
        .await
}

pub async fn installed_elsewhere(
    conn: impl sqlx::PgExecutor<'_>,
    installation_id: i64,
    org_id: Uuid,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(
        "SELECT org_id FROM github_installations WHERE installation_id = $1 AND org_id <> $2",
    )
    .bind(installation_id)
    .bind(org_id)
    .fetch_optional(conn)
    .await
}

pub async fn replace_account(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    login: &str,
    installation_id: i64,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "DELETE FROM github_installations \
             WHERE org_id = $1 AND lower(account_login) = lower($2) AND installation_id <> $3",
    )
    .bind(org_id)
    .bind(login)
    .bind(installation_id)
    .execute(conn)
    .await
}

pub async fn save_installation(
    conn: impl sqlx::PgExecutor<'_>,
    installation_id: i64,
    org_id: Uuid,
    login: &str,
    account_type: &str,
    selection: &str,
    repositories: &[String],
    suspended_at: Option<DateTime<Utc>>,
    connected_by: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "INSERT INTO github_installations (installation_id, org_id, account_login, account_type, \
                repository_selection, repositories, suspended_at, connected_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
             ON CONFLICT (installation_id) DO UPDATE SET account_login = EXCLUDED.account_login, \
                account_type = EXCLUDED.account_type, \
                repository_selection = EXCLUDED.repository_selection, \
                repositories = EXCLUDED.repositories, suspended_at = EXCLUDED.suspended_at, \
                connected_by = EXCLUDED.connected_by, connected_at = now(), updated_at = now()",
    )
    .bind(installation_id)
    .bind(org_id)
    .bind(login)
    .bind(account_type)
    .bind(selection)
    .bind(repositories)
    .bind(suspended_at)
    .bind(connected_by)
    .execute(conn)
    .await
}

pub async fn delete_installation(
    conn: impl sqlx::PgExecutor<'_>,
    installation_id: i64,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("DELETE FROM github_installations WHERE installation_id = $1")
        .bind(installation_id)
        .execute(conn)
        .await
}

pub async fn suspend(
    conn: impl sqlx::PgExecutor<'_>,
    installation_id: i64,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "UPDATE github_installations SET suspended_at = now(), updated_at = now() \
                 WHERE installation_id = $1",
    )
    .bind(installation_id)
    .execute(conn)
    .await
}

pub async fn unsuspend(
    conn: impl sqlx::PgExecutor<'_>,
    installation_id: i64,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "UPDATE github_installations SET suspended_at = NULL, updated_at = now() \
                 WHERE installation_id = $1",
    )
    .bind(installation_id)
    .execute(conn)
    .await
}

pub async fn update_repositories(
    conn: impl sqlx::PgExecutor<'_>,
    installation_id: i64,
    selection: Option<&str>,
    added: &[String],
    removed: &[String],
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
                "UPDATE github_installations SET \
                    repository_selection = coalesce($2, repository_selection), \
                    repositories = ARRAY(SELECT DISTINCT r FROM unnest(repositories || $3::text[]) r \
                                         WHERE lower(r) <> ALL ($4) ORDER BY r), \
                    updated_at = now() \
                 WHERE installation_id = $1",
            )
    .bind(installation_id)
    .bind(selection)
    .bind(added)
    .bind(removed)
            .execute(conn)
            .await
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct InstallationView {
    pub installation_id: i64,
    pub account_login: String,
    pub account_type: String,
    pub repository_selection: String,
    pub repositories: Vec<String>,
    pub suspended_at: Option<DateTime<Utc>>,
    pub connected_by: Option<String>,
    pub connected_at: DateTime<Utc>,
    #[sqlx(skip)]
    pub uninstall_url: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct RepositoryView {
    pub id: Uuid,
    pub name: String,
    pub project: String,
    pub github_full_name: String,
    /// `app`, `token`, or `None`: what the board reads it with.
    #[sqlx(skip)]
    pub via: Option<&'static str>,
    pub synced_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
    pub error_at: Option<DateTime<Utc>>,
}
