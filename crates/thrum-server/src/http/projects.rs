//! Projects: the products inside an org, each with one or more repositories.

use crate::store::{self, projects::RepositoryView};
use axum::Json;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::AppState;
use crate::db::{self, ProjectRow};
use crate::error::{AppError, AppResult};
use crate::identity::auth::Session;
use crate::integrations::forge::{github_name_of, is_owner_and_name};

#[derive(Debug, Serialize)]
pub struct ProjectView {
    slug: String,
    name: String,
    /// A passing verification moves its items from Test to Ship.
    ship_on_verify: bool,
    /// A failing review sends its items back to Build by itself.
    auto_fix: bool,
    /// How many times, before staff take over.
    auto_fix_max_rounds: i32,
    /// Staff approve its plans; off, a passing plan with no open decisions moves its item to
    /// Spec by itself.
    approve_plans: bool,
    /// The board marks a passing build's draft pull requests ready for review.
    ready_after_build: bool,
    /// The build's agent resolves a merge conflict that touches no contract file.
    agent_resolves_conflicts: bool,
    /// The board merges the pull requests that need no person.
    merge_after_review: bool,
    /// Where each repository's stage says what commit it runs; staff's only.
    #[serde(skip_serializing_if = "Option::is_none")]
    doctor: Option<crate::doctor::Settings>,
    repositories: Vec<RepositoryView>,
}

async fn view(conn: &mut sqlx::PgConnection, project: ProjectRow) -> AppResult<ProjectView> {
    let repositories = store::projects::repositories_of(conn, project.id).await?;
    Ok(ProjectView {
        slug: project.slug,
        name: project.name,
        ship_on_verify: project.ship_on_verify,
        auto_fix: project.auto_fix,
        auto_fix_max_rounds: project.auto_fix_max_rounds,
        approve_plans: project.approve_plans,
        ready_after_build: project.ready_after_build,
        agent_resolves_conflicts: project.agent_resolves_conflicts,
        merge_after_review: project.merge_after_review,
        doctor: Some(project.doctor.0),
        repositories,
    })
}

/// A project slug: lowercase letters, digits and inner dashes, at most 40 characters.
fn is_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 40
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub async fn list(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<ProjectView>>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    let rows: Vec<ProjectRow> = store::projects::list(&mut *conn, access.org.id).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let mut v = view(&mut conn, row).await?;
        if !access.is_staff() {
            v.doctor = None;
        }
        out.push(v);
    }
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct NewProject {
    slug: String,
    name: String,
}

pub async fn create(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<NewProject>,
) -> AppResult<Json<ProjectView>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let slug = body.slug.trim();
    let mut problems = Vec::new();
    if !is_slug(slug) {
        problems.push(format!(
            "slug {slug:?} is not lowercase kebab-case of at most 40 characters"
        ));
    }
    if body.name.trim().is_empty() {
        problems.push("a project needs a name".to_owned());
    }
    if !problems.is_empty() {
        return Err(AppError::invalid("the project was refused", problems));
    }
    let row: ProjectRow = store::projects::create(
        &mut *conn,
        Uuid::new_v4(),
        access.org.id,
        slug,
        body.name.trim(),
    )
    .await?;
    Ok(Json(view(&mut conn, row).await?))
}

#[derive(Debug, Deserialize)]
pub struct PatchProject {
    name: Option<String>,
    /// A new slug; the project's items and repositories stay with it.
    slug: Option<String>,
    /// Whether a passing verification ships its items.
    ship_on_verify: Option<bool>,
    /// Whether a failing review sends its items back to Build by itself.
    auto_fix: Option<bool>,
    /// How many times, from 1 to [`MAX_AUTO_FIX_ROUNDS`].
    auto_fix_max_rounds: Option<i32>,
    /// Whether staff approve its plans, or a passing plan with no open decisions moves on by
    /// itself.
    approve_plans: Option<bool>,
    /// Whether the board marks a passing build's draft pull requests ready.
    ready_after_build: Option<bool>,
    /// Whether the build's agent resolves a merge conflict outside the contract files.
    agent_resolves_conflicts: Option<bool>,
    /// Whether the board merges the pull requests whose check and review passed on their head
    /// and that touch no contract file.
    merge_after_review: Option<bool>,
    /// Per repository name, where its stage says what commit it runs; `null` removes one.
    doctor: Option<std::collections::BTreeMap<String, Option<crate::doctor::Setting>>>,
}

/// The most rounds of the fix loop a project allows.
pub const MAX_AUTO_FIX_ROUNDS: i32 = 10;

pub async fn rename(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
    Json(body): Json<PatchProject>,
) -> AppResult<Json<ProjectView>> {
    // One transaction: the saved views that name the old slug follow it.
    let mut conn = state.db.begin().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let name = body.name.as_deref().map(str::trim);
    let new_slug = body.slug.as_deref().map(str::trim);
    let mut problems = Vec::new();
    if name.is_some_and(str::is_empty) {
        problems.push("a project needs a name".to_owned());
    }
    if let Some(s) = new_slug.filter(|s| !is_slug(s)) {
        problems.push(format!(
            "slug {s:?} is not lowercase kebab-case of at most 40 characters"
        ));
    }
    if let Some(n) = body
        .auto_fix_max_rounds
        .filter(|n| !(1..=MAX_AUTO_FIX_ROUNDS).contains(n))
    {
        problems.push(format!(
            "auto_fix_max_rounds is {n}; between 1 and {MAX_AUTO_FIX_ROUNDS}"
        ));
    }
    if name.is_none()
        && new_slug.is_none()
        && body.ship_on_verify.is_none()
        && body.auto_fix.is_none()
        && body.auto_fix_max_rounds.is_none()
        && body.approve_plans.is_none()
        && body.ready_after_build.is_none()
        && body.agent_resolves_conflicts.is_none()
        && body.merge_after_review.is_none()
        && body.doctor.is_none()
    {
        problems.push(
            "name a new name, slug, ship_on_verify, auto_fix, auto_fix_max_rounds, \
             approve_plans, ready_after_build, agent_resolves_conflicts, merge_after_review \
             or doctor"
                .to_owned(),
        );
    }
    if !problems.is_empty() {
        return Err(AppError::invalid("the project was refused", problems));
    }
    let project = db::project_by_slug(&mut conn, access.org.id, &slug).await?;
    let doctor = match body.doctor {
        Some(patch) => {
            let names = store::projects::repository_names(&mut *conn, project.id).await?;
            let problems = crate::doctor::check_patch(&patch, &names);
            if !problems.is_empty() {
                return Err(AppError::invalid("the project was refused", problems));
            }
            Some(sqlx::types::Json(crate::doctor::patched(
                project.doctor.0.clone(),
                patch,
            )))
        }
        None => None,
    };
    let change = store::projects::ProjectChange {
        name,
        slug: new_slug,
        ship_on_verify: body.ship_on_verify,
        auto_fix: body.auto_fix,
        auto_fix_max_rounds: body.auto_fix_max_rounds,
        approve_plans: body.approve_plans,
        ready_after_build: body.ready_after_build,
        agent_resolves_conflicts: body.agent_resolves_conflicts,
        doctor,
        merge_after_review: body.merge_after_review,
    };
    let row: ProjectRow = store::projects::update(&mut *conn, project.id, change).await?;
    if row.slug != project.slug {
        crate::saved_views::project_renamed(&mut conn, access.org.id, &project.slug, &row.slug)
            .await?;
    }
    let shown = view(&mut conn, row).await?;
    conn.commit().await?;
    Ok(Json(shown))
}

pub async fn repositories(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
) -> AppResult<Json<Vec<RepositoryView>>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let project = db::project_by_slug(&mut conn, access.org.id, &slug).await?;
    Ok(Json(view(&mut conn, project).await?.repositories))
}

#[derive(Debug, Deserialize)]
pub struct NewRepository {
    name: String,
    url: String,
    github_full_name: Option<String>,
}

pub async fn add_repository(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
    Json(body): Json<NewRepository>,
) -> AppResult<Json<RepositoryView>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let project = db::project_by_slug(&mut conn, access.org.id, &slug).await?;
    let Ok(url) = url::Url::parse(body.url.trim()) else {
        return Err(AppError::invalid(
            "a repository needs a name and a URL",
            Vec::new(),
        ));
    };
    if body.name.trim().is_empty() {
        return Err(AppError::invalid(
            "a repository needs a name and a URL",
            Vec::new(),
        ));
    }
    let github = match body.github_full_name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => Some(name.to_owned()),
        _ => github_name_of(&url),
    };
    if github.as_deref().is_some_and(|g| !is_owner_and_name(g)) {
        return Err(AppError::invalid(
            "github_full_name must be owner/name",
            Vec::new(),
        ));
    }
    // Names stay unique in the org, so a part or a link names one without its project.
    let id: Uuid = store::projects::create_repository(
        &mut *conn,
        Uuid::new_v4(),
        access.org.id,
        project.id,
        body.name.trim(),
        body.url.trim(),
        github,
    )
    .await?;
    Ok(Json(
        store::projects::repository_view(&mut *conn, id).await?,
    ))
}

/// Remove a project that holds nothing; never the org's last one.
pub async fn delete(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
) -> AppResult<axum::http::StatusCode> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    let project = db::project_by_slug(&mut tx, access.org.id, &slug).await?;
    let (items, repositories, projects): (i64, i64, i64) =
        store::projects::removal_counts(&mut *tx, project.id, access.org.id).await?;
    if projects <= 1 {
        return Err(AppError::conflict(
            "an org keeps at least one project, so items can be filed",
        ));
    }
    if items > 0 || repositories > 0 {
        return Err(AppError::conflict(format!(
            "{slug} still holds {items} item(s) and {repositories} repository(ies): move them first"
        )));
    }
    store::projects::delete(&mut *tx, project.id).await?;
    crate::saved_views::forget(&mut tx, access.org.id, "project", &slug).await?;
    tx.commit().await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct MoveRepository {
    /// The project to move it to, by slug.
    project: String,
}

/// Move a repository to another project of the org; refused while an open item
/// of its current project has a part that names it.
pub async fn move_repository(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
    Json(body): Json<MoveRepository>,
) -> AppResult<Json<RepositoryView>> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    let current: Option<(String, Uuid)> =
        store::projects::repository_for_move(&mut *tx, id, access.org.id).await?;
    let (name, from) = current.ok_or_else(|| AppError::not_found("no such repository"))?;
    let target = db::project_by_slug(&mut tx, access.org.id, body.project.trim()).await?;
    if target.id != from {
        let using: Vec<String> = store::projects::open_parts_using(&mut *tx, from, &name).await?;
        if !using.is_empty() {
            return Err(AppError::conflict(format!(
                "open parts build in {name}: {}; finish or move their items first",
                using.join(", ")
            )));
        }
        store::projects::move_repository(&mut *tx, id, target.id).await?;
    }
    let view: RepositoryView = store::projects::repository_view_after_move(&mut *tx, id).await?;
    tx.commit().await?;
    Ok(Json(view))
}

#[cfg(test)]
mod tests {
    use super::is_slug;

    #[test]
    fn slugs_are_lowercase_kebab_case() {
        for ok in ["gym", "my-ledger", "v2", "a1-b2-c3"] {
            assert!(is_slug(ok), "{ok}");
        }
        for bad in [
            "",
            "Gym",
            "-gym",
            "gym-",
            "gym--app",
            "gym app",
            "gym_app",
            &"a".repeat(41),
        ] {
            assert!(!is_slug(bad), "{bad}");
        }
    }
}
