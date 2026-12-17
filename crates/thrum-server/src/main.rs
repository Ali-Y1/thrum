//! `thrum serve | migrate | create-user | reset-password | disable-mfa | disable-user | enable-user | revoke-admin | unlock | import-jira`.

use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use sqlx::postgres::PgPoolOptions;
use thrum_server::{AppState, Config, MIGRATOR, background, router};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(name = "thrum", about = "The thrum board service")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Apply migrations, then serve the API (and the app, with THRUM_APP_DIR).
    Serve,
    /// Apply migrations and exit.
    Migrate,
    /// Create a user; the password is read from standard input.
    CreateUser {
        #[arg(long)]
        email: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        admin: bool,
    },
    /// Seal every org's secrets again under THRUM_SECRETS_KEY, after a rotation that set the
    /// old key as THRUM_SECRETS_KEY_PREVIOUS; one transaction per org.
    RekeySecrets,
    /// Set a user's password from standard input, ending their sessions and any lockout.
    ResetPassword {
        #[arg(long)]
        email: String,
    },
    /// Remove a user's second factors, ending their sessions: for someone who lost them all.
    DisableMfa {
        #[arg(long)]
        email: String,
    },
    /// Take someone off the board for good: no sign-in, org, session or job.
    DisableUser {
        #[arg(long)]
        email: String,
    },
    /// Undo disable-user; they belong to no org until staff add them.
    EnableUser {
        #[arg(long)]
        email: String,
    },
    /// Take away someone's admin rights, ending their sessions.
    RevokeAdmin {
        #[arg(long)]
        email: String,
    },
    /// Let an address sign in again after too many failures, of a password or a second factor.
    Unlock {
        #[arg(long)]
        email: String,
    },
    /// Import open Jira issues (a saved search result) into an org, once.
    ImportJira {
        /// The org key, e.g. AC.
        #[arg(long)]
        org: String,
        /// The project the items are about, by slug; optional when the org has one.
        #[arg(long)]
        project: Option<String>,
        /// The space the items belong to, created when missing; without one they are
        /// internal.
        #[arg(long)]
        space: Option<String>,
        /// A JSON file: Jira's search result, or a list of issues.
        #[arg(long)]
        file: PathBuf,
        /// The Jira site, for the links back, e.g. https://example.atlassian.net.
        #[arg(long)]
        jira_url: String,
        /// Also import finished issues (as released or closed).
        #[arg(long)]
        include_done: bool,
        /// Print what would happen; write nothing.
        #[arg(long)]
        dry_run: bool,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let cli = Cli::parse();
    let config = Config::from_env()?;
    let pool = PgPoolOptions::new()
        .max_connections(20)
        .connect(&config.database_url)
        .await
        .context("connecting to the database")?;
    MIGRATOR.run(&pool).await.context("migrating")?;
    match cli.command {
        Command::Migrate => Ok(()),
        Command::CreateUser { email, name, admin } => {
            let mut password = String::new();
            std::io::stdin().read_to_string(&mut password)?;
            let password = password.trim_end_matches(['\n', '\r']);
            let problems = thrum_server::identity::passwords::problems(password, &email, &name);
            anyhow::ensure!(problems.is_empty(), "{}", problems.join("; "));
            let mut conn = pool.acquire().await?;
            let id =
                thrum_server::http::create_user(&mut conn, &email, &name, Some(password), admin)
                    .await
                    .map_err(|e| anyhow::anyhow!("{}", e.message))?;
            println!("created user {id}");
            Ok(())
        }
        Command::ResetPassword { email } => {
            let mut password = String::new();
            std::io::stdin().read_to_string(&mut password)?;
            let password = password.trim_end_matches(['\n', '\r']);
            let (id, name): (uuid::Uuid, String) =
                sqlx::query_as("SELECT id, name FROM users WHERE lower(email) = $1")
                    .bind(email.trim().to_lowercase())
                    .fetch_optional(&pool)
                    .await?
                    .context("no user has that email")?;
            let problems = thrum_server::identity::passwords::problems(password, &email, &name);
            anyhow::ensure!(problems.is_empty(), "{}", problems.join("; "));
            let hash = thrum_server::identity::secrets::hash_password(password)?;
            let mut tx = pool.begin().await?;
            sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
                .bind(id)
                .bind(hash)
                .execute(&mut *tx)
                .await?;
            sign_out_everywhere(&mut tx, id, "password_reset").await?;
            sqlx::query("DELETE FROM login_throttle WHERE key = $1")
                .bind(thrum_server::identity::throttle::account_key(&email))
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            println!("password set; their sessions ended");
            Ok(())
        }
        Command::DisableMfa { email } => {
            let id = user_id(&pool, &email).await?;
            let mut tx = pool.begin().await?;
            for table in ["user_totp", "passkeys", "recovery_codes"] {
                sqlx::query(&format!("DELETE FROM {table} WHERE user_id = $1"))
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            sign_out_everywhere(&mut tx, id, "factors_reset").await?;
            sqlx::query("DELETE FROM login_throttle WHERE key = $1")
                .bind(thrum_server::identity::throttle::second_factor_key(id))
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            println!("second factors removed; their sessions ended");
            Ok(())
        }
        Command::DisableUser { email } => {
            let id = user_id(&pool, &email).await?;
            let mut tx = pool.begin().await?;
            thrum_server::identity::auth::disable_user(&mut tx, &config, id)
                .await
                .map_err(|e| anyhow::anyhow!("{}", e.message))?;
            tx.commit().await?;
            println!("{email} can no longer sign in; memberships, sessions and jobs are gone");
            Ok(())
        }
        Command::EnableUser { email } => {
            let id = user_id(&pool, &email).await?;
            sqlx::query("UPDATE users SET disabled_at = NULL WHERE id = $1")
                .bind(id)
                .execute(&pool)
                .await?;
            println!("{email} can sign in again; they belong to no org until staff add them");
            Ok(())
        }
        Command::RevokeAdmin { email } => {
            let id = user_id(&pool, &email).await?;
            let mut tx = pool.begin().await?;
            sqlx::query("UPDATE users SET is_admin = false WHERE id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            sign_out_everywhere(&mut tx, id, "admin_revoked").await?;
            tx.commit().await?;
            println!("{email} is no longer an admin; their sessions ended");
            Ok(())
        }
        Command::Unlock { email } => {
            let mut keys = vec![thrum_server::identity::throttle::account_key(&email)];
            if let Ok(id) = user_id(&pool, &email).await {
                keys.push(thrum_server::identity::throttle::second_factor_key(id));
            }
            sqlx::query("DELETE FROM login_throttle WHERE key = ANY($1)")
                .bind(&keys)
                .execute(&pool)
                .await?;
            println!("{email} may sign in again");
            Ok(())
        }
        Command::RekeySecrets => {
            let keys = thrum_server::vault::Keys::of(&config);
            let orgs: Vec<(uuid::Uuid, String)> =
                sqlx::query_as("SELECT id, key FROM orgs ORDER BY key")
                    .fetch_all(&pool)
                    .await?;
            let mut left = 0;
            for (id, key) in orgs {
                let mut tx = pool.begin().await?;
                let done =
                    thrum_server::vault::rekey(&mut tx, keys, id, thrum_server::vault::By::Board)
                        .await
                        .map_err(|e| anyhow::anyhow!("{key}: {}", e.message))?;
                tx.commit().await?;
                left += done.unreadable.len();
                println!(
                    "{key}: {} sealed again, {} already under the current key{}",
                    done.rekeyed.len(),
                    done.skipped,
                    if done.unreadable.is_empty() {
                        String::new()
                    } else {
                        format!(
                            ", {} under a key the board does not have: {}",
                            done.unreadable.len(),
                            done.unreadable.join(", ")
                        )
                    }
                );
            }
            let mut tx = pool.begin().await?;
            let (sealed_again, unreadable) = thrum_server::identity::mfa::rekey(&mut tx, keys)
                .await
                .map_err(|e| anyhow::anyhow!("{}", e.message))?;
            tx.commit().await?;
            left += unreadable;
            println!(
                "second factors: {sealed_again} sealed again, {unreadable} under a key the board does not have"
            );
            if left == 0 {
                println!(
                    "Every secret is under the current key; {} can be removed.",
                    thrum_server::vault::PREVIOUS_KEY_ENV
                );
            }
            Ok(())
        }
        Command::ImportJira {
            org,
            project,
            space: space_name,
            file,
            jira_url,
            include_done,
            dry_run,
        } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            let issues = thrum_server::integrations::import::parse_issues(&text)
                .map_err(anyhow::Error::msg)?;
            let mut tx = pool.begin().await?;
            let org = thrum_server::db::org_by_key(&mut tx, &org)
                .await
                .map_err(|e| anyhow::anyhow!("{}", e.message))?
                .ok_or_else(|| anyhow::anyhow!("no org {org}"))?;
            let project = thrum_server::db::project_for_filing(&mut tx, org.id, project.as_deref())
                .await
                .map_err(|e| anyhow::anyhow!("{}", e.message))?;
            let space = match space_name {
                None => None,
                Some(space_name) => {
                    let found: Option<uuid::Uuid> =
                        sqlx::query_scalar("SELECT id FROM spaces WHERE org_id = $1 AND name = $2")
                            .bind(org.id)
                            .bind(&space_name)
                            .fetch_optional(&mut *tx)
                            .await?;
                    Some(match found {
                        Some(id) => id,
                        None => {
                            sqlx::query_scalar(
                                "INSERT INTO spaces (id, org_id, name) VALUES ($1, $2, $3) RETURNING id",
                            )
                            .bind(uuid::Uuid::new_v4())
                            .bind(org.id)
                            .bind(&space_name)
                            .fetch_one(&mut *tx)
                            .await?
                        }
                    })
                }
            };
            let outcomes = thrum_server::integrations::import::run(
                &mut tx,
                &org,
                &project,
                space,
                &jira_url,
                &issues,
                include_done,
                dry_run,
            )
            .await
            .map_err(|e| anyhow::anyhow!("{}: {:?}", e.message, e.details))?;
            let (mut imported, mut there, mut skipped) = (0, 0, 0);
            for outcome in &outcomes {
                use thrum_server::integrations::import::Outcome::*;
                match outcome {
                    Imported {
                        jira,
                        key,
                        state,
                        pull_requests,
                    } => {
                        imported += 1;
                        println!(
                            "{jira:<12} -> {:<8} {state}{}",
                            if key.is_empty() { "(new)" } else { key },
                            linking(pull_requests)
                        );
                    }
                    AlreadyThere {
                        jira,
                        key,
                        pull_requests,
                    } => {
                        there += 1;
                        println!("{jira:<12} already {key}{}", linking(pull_requests));
                    }
                    Skipped { jira, status } => {
                        skipped += 1;
                        println!("{jira:<12} skipped ({status})");
                    }
                }
            }
            if dry_run {
                tx.rollback().await?;
                println!(
                    "dry run: {imported} would be imported, {there} already there, {skipped} skipped"
                );
            } else {
                tx.commit().await?;
                println!("{imported} imported, {there} already there, {skipped} skipped");
            }
            Ok(())
        }
        Command::Serve => {
            tokio::fs::create_dir_all(&config.files_dir).await?;
            let bind = config.bind;
            let state = AppState::new(pool, config);
            thrum_server::notices::listen(&state).await?;
            background(state.clone(), Duration::from_secs(10));
            let listener = tokio::net::TcpListener::bind(bind).await?;
            tracing::info!(%bind, "thrum is serving");
            thrum_server::identity::secrets::warm_up();
            axum::serve(
                listener,
                router(state).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await?;
            Ok(())
        }
    }
}

async fn user_id(pool: &sqlx::PgPool, email: &str) -> anyhow::Result<uuid::Uuid> {
    sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = $1")
        .bind(email.trim().to_lowercase())
        .fetch_optional(pool)
        .await?
        .context("no user has that email")
}

/// Ends all of a user's sessions and records why, for a change made on the host.
async fn sign_out_everywhere(
    conn: &mut sqlx::PgConnection,
    id: uuid::Uuid,
    kind: &str,
) -> anyhow::Result<()> {
    let client = thrum_server::identity::auth::Client::default();
    thrum_server::identity::auth::end_sessions(conn, id, None)
        .await
        .map_err(|e| anyhow::anyhow!("{}", e.message))?;
    thrum_server::identity::auth::record(conn, id, kind, &client)
        .await
        .map_err(|e| anyhow::anyhow!("{}", e.message))
}

/// The pull requests an import links, for its line: ` + https://…/pull/239`.
fn linking(urls: &[String]) -> String {
    urls.iter().map(|u| format!(" + {u}")).collect()
}
