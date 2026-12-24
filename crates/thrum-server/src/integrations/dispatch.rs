//! Starting GitHub Actions runs for queued jobs labelled `github`: the workflow
//! runs `thrum-runner --once --job <id>` with its runner token. The dispatch is sent with the
//! token the org names, else an installation token of the org's GitHub App.

use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::db::Dispatch;

pub async fn dispatch_pending(state: &AppState) -> anyhow::Result<()> {
    // A driven item's jobs wait for its driver's session.
    let sql = format!(
        "SELECT j.id, p.id, p.dispatch FROM jobs j JOIN orgs p ON p.id = j.org_id \
         WHERE j.status = 'queued' AND j.dispatched_at IS NULL AND 'github' = ANY (j.runner_labels) \
           AND (j.sort_hold_until IS NULL OR j.sort_hold_until < now()) \
           AND p.dispatch IS NOT NULL AND NOT {driven} \
         ORDER BY j.created_at LIMIT 20",
        driven = crate::drive::job_driven_sql("j"),
    );
    let due: Vec<(Uuid, Uuid, sqlx::types::Json<Dispatch>)> =
        sqlx::query_as(&sql).fetch_all(&state.db).await?;
    for (job_id, org_id, target) in due {
        match start(state, job_id, org_id, &target.0).await {
            Ok(()) => {
                sqlx::query("UPDATE jobs SET dispatched_at = now() WHERE id = $1")
                    .bind(job_id)
                    .execute(&state.db)
                    .await?;
            }
            Err(e) => {
                tracing::warn!(%job_id, error = %e, "workflow dispatch failed; retried next tick")
            }
        }
    }
    Ok(())
}

async fn start(
    state: &AppState,
    job_id: Uuid,
    org_id: Uuid,
    target: &Dispatch,
) -> anyhow::Result<()> {
    // The org's secret of that name, else the host's variable, else the org's
    // GitHub App installation on the repository's owner (the app then needs the
    // Actions permission).
    let token = match crate::vault::board_value(state, org_id, &target.token_env).await {
        Some(token) => token,
        None => {
            match crate::integrations::github_app::for_repository(state, org_id, &target.repo, &[])
                .await?
            {
                Some(credential) => credential.token().to_owned(),
                None => anyhow::bail!(
                    "{} is neither an org secret nor set on the board's host, and the org's GitHub \
                 App is not installed on {}",
                    target.token_env,
                    crate::integrations::github_app::owner_of(&target.repo)
                ),
            }
        }
    };
    let url = format!(
        "{}/repos/{}/actions/workflows/{}/dispatches",
        state.config.github_api.trim_end_matches('/'),
        target.repo,
        target.workflow
    );
    let response = state
        .http
        .post(url)
        .bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .json(&json!({ "ref": target.git_ref, "inputs": { "job_id": job_id.to_string() } }))
        .send()
        .await?;
    if !response.status().is_success() {
        anyhow::bail!("GitHub answered {}", response.status());
    }
    Ok(())
}
