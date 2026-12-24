//! The queries behind `http/projects.rs`.

use crate::db::{PROJECT_COLUMNS, ProjectRow};
use serde::Serialize;
use sqlx::postgres::PgQueryResult;
use uuid::Uuid;

const REPOSITORY_COLUMNS: &str = "r.id, r.name, r.url, r.github_full_name, p.slug AS project";

pub async fn repositories_of(
    conn: impl sqlx::PgExecutor<'_>,
    project_id: Uuid,
) -> sqlx::Result<Vec<RepositoryView>> {
    let sql = format!(
        "SELECT {REPOSITORY_COLUMNS} FROM repositories r JOIN projects p ON p.id = r.project_id \
         WHERE r.project_id = $1 ORDER BY r.name"
    );
    sqlx::query_as(&sql).bind(project_id).fetch_all(conn).await
}

pub async fn list(conn: impl sqlx::PgExecutor<'_>, org_id: Uuid) -> sqlx::Result<Vec<ProjectRow>> {
    let sql =
        format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE org_id = $1 ORDER BY name, slug");
    sqlx::query_as(&sql).bind(org_id).fetch_all(conn).await
}

pub async fn create(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
    slug: &str,
    name: &str,
) -> sqlx::Result<ProjectRow> {
    let sql = format!(
        "INSERT INTO projects (id, org_id, slug, name) VALUES ($1, $2, $3, $4) RETURNING {PROJECT_COLUMNS}"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(org_id)
        .bind(slug)
        .bind(name)
        .fetch_one(conn)
        .await
}

/// What a project's edit changes; `None` keeps the value it has.
#[derive(Debug, Default)]
pub struct ProjectChange<'a> {
    pub name: Option<&'a str>,
    pub slug: Option<&'a str>,
    pub ship_on_verify: Option<bool>,
    pub auto_fix: Option<bool>,
    pub auto_fix_max_rounds: Option<i32>,
    pub approve_plans: Option<bool>,
    pub ready_after_build: Option<bool>,
    pub agent_resolves_conflicts: Option<bool>,
    pub doctor: Option<sqlx::types::Json<crate::doctor::Settings>>,
    pub merge_after_review: Option<bool>,
}

pub async fn update(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    change: ProjectChange<'_>,
) -> sqlx::Result<ProjectRow> {
    let sql = format!(
        "UPDATE projects SET name = coalesce($2, name), slug = coalesce($3, slug), \
         ship_on_verify = coalesce($4, ship_on_verify), auto_fix = coalesce($5, auto_fix), \
         auto_fix_max_rounds = coalesce($6, auto_fix_max_rounds), \
         approve_plans = coalesce($7, approve_plans), \
         ready_after_build = coalesce($8, ready_after_build), \
         agent_resolves_conflicts = coalesce($9, agent_resolves_conflicts), \
         doctor = coalesce($10, doctor), \
         merge_after_review = coalesce($11, merge_after_review) \
         WHERE id = $1 RETURNING {PROJECT_COLUMNS}"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(change.name)
        .bind(change.slug)
        .bind(change.ship_on_verify)
        .bind(change.auto_fix)
        .bind(change.auto_fix_max_rounds)
        .bind(change.approve_plans)
        .bind(change.ready_after_build)
        .bind(change.agent_resolves_conflicts)
        .bind(change.doctor)
        .bind(change.merge_after_review)
        .fetch_one(conn)
        .await
}

/// The names of a project's repositories.
pub async fn repository_names(
    conn: impl sqlx::PgExecutor<'_>,
    project_id: Uuid,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT name FROM repositories WHERE project_id = $1")
        .bind(project_id)
        .fetch_all(conn)
        .await
}

pub async fn create_repository(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
    project_id: Uuid,
    name: &str,
    url: &str,
    github: Option<String>,
) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO repositories (id, org_id, project_id, name, url, github_full_name) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(id)
    .bind(org_id)
    .bind(project_id)
    .bind(name)
    .bind(url)
    .bind(github)
    .fetch_one(conn)
    .await
}

pub async fn repository_view(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<RepositoryView> {
    let sql = format!(
        "SELECT {REPOSITORY_COLUMNS} FROM repositories r JOIN projects p ON p.id = r.project_id \
         WHERE r.id = $1"
    );
    sqlx::query_as(&sql).bind(id).fetch_one(conn).await
}

pub async fn removal_counts(
    conn: impl sqlx::PgExecutor<'_>,
    project_id: Uuid,
    org_id: Uuid,
) -> sqlx::Result<(i64, i64, i64)> {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM items WHERE project_id = $1), \
                (SELECT count(*) FROM repositories WHERE project_id = $1), \
                (SELECT count(*) FROM projects WHERE org_id = $2)",
    )
    .bind(project_id)
    .bind(org_id)
    .fetch_one(conn)
    .await
}

pub async fn delete(
    conn: impl sqlx::PgExecutor<'_>,
    project_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(project_id)
        .execute(conn)
        .await
}

pub async fn repository_for_move(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
) -> sqlx::Result<Option<(String, Uuid)>> {
    sqlx::query_as(
        "SELECT name, project_id FROM repositories WHERE id = $1 AND org_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(org_id)
    .fetch_optional(conn)
    .await
}

pub async fn open_parts_using(
    conn: impl sqlx::PgExecutor<'_>,
    project_id: Uuid,
    repository: &str,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT key FROM items WHERE project_id = $1 AND part ->> 'repository' = $2 \
             AND state <> 'close' ORDER BY number",
    )
    .bind(project_id)
    .bind(repository)
    .fetch_all(conn)
    .await
}

pub async fn move_repository(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    project_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE repositories SET project_id = $2 WHERE id = $1")
        .bind(id)
        .bind(project_id)
        .execute(conn)
        .await
}

pub async fn repository_view_after_move(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<RepositoryView> {
    let sql = format!(
        "SELECT {REPOSITORY_COLUMNS} FROM repositories r JOIN projects p ON p.id = r.project_id \
         WHERE r.id = $1"
    );
    sqlx::query_as(&sql).bind(id).fetch_one(conn).await
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct RepositoryView {
    pub id: Uuid,
    pub name: String,
    pub url: String,
    pub github_full_name: Option<String>,
    /// The project's slug.
    pub project: String,
}
