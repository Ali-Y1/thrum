//! Connections: an org's MCP servers, saved once and granted to the agents that may
//! use them: station kinds, the board chat by role, and routines, which name them.
//!
//! - **One server each**, reached over HTTP or started as a command on the runner. Any of its
//!   values may name an org secret marked for connections as `${NAME}`; a credential-looking
//!   header or variable must (a token never sits in a connection in clear).
//! - **Delivered with the lease**, never in the job or the task the board stores: the servers a
//!   run gets, the tools it may call, and the secrets their `${NAME}`s need, opened at lease
//!   time. A command's server reaches only a runner that may start commands (`--mcp-commands`).
//! - **Checked**: the board asks an HTTP server for its tools itself; a command's check is a
//!   board task for a runner that may start commands. What it found is the connection's tool
//!   catalog, which the apps offer when staff pick tools.
//! - **Files**: a command may name `${THRUM_OUT_DIR}`, the directory whose files the
//!   runner attaches to the run's answer, so a browser saves its screenshots there. It is the
//!   run's, filled in by the runner, never a secret.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::StationKind;
use uuid::Uuid;

use crate::db::{OrgRow, Role, RunnerRow};
use crate::error::{AppError, AppResult};
use crate::vault::{self, By, Env};
use crate::{AppState, automation::board_tasks};

/// The name no connection may take: the board's own tools'.
pub const BOARD_SERVER: &str = "thrum";
/// The one `${NAME}` a command may name that is not a secret: the directory whose
/// files are attached to the run's answer, filled in by the runner for each run.
pub const OUT_DIR: &str = "THRUM_OUT_DIR";
/// The longest an HTTP check waits for each answer.
const CHECK_SECONDS: u64 = 15;
/// How long a command's check may wait for a runner.
const CHECK_QUEUE_SECONDS: i32 = 600;

// ---------------------------------------------------------------------------------------
// The body

/// docs/api.md `ConnectionBody`: a connection as staff write it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionBody {
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// The preset it was made from (`grafana`, `github`, `sentry`, …), for the apps; none: by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// Disabled, no run gets it.
    #[serde(default = "d_true")]
    pub enabled: bool,
    pub server: Server,
    #[serde(default)]
    pub grants: Grants,
}

fn d_true() -> bool {
    true
}

/// One MCP server. A value may name a secret as `${NAME}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Server {
    /// A server reached over HTTP (MCP's streamable HTTP).
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
    /// A command the runner's host starts.
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
}

impl Server {
    /// Every text of it that may name a secret.
    pub fn texts(&self) -> Vec<&str> {
        match self {
            Server::Stdio { command, args, env } => std::iter::once(command.as_str())
                .chain(args.iter().map(String::as_str))
                .chain(env.values().map(String::as_str))
                .collect(),
            Server::Http { url, headers } => std::iter::once(url.as_str())
                .chain(headers.values().map(String::as_str))
                .collect(),
        }
    }

    pub fn is_command(&self) -> bool {
        matches!(self, Server::Stdio { .. })
    }

    /// The secrets it names, sorted; a command's `${THRUM_OUT_DIR}` is the run's, not one.
    pub fn secrets(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for text in self.texts() {
            secret_refs(text, &mut names);
        }
        if self.is_command() {
            names.remove(OUT_DIR);
        }
        names.into_iter().collect()
    }
}

/// Who may use a connection besides the routines that name it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grants {
    /// Station kinds whose jobs get it.
    #[serde(default)]
    pub stations: Vec<StationGrant>,
    /// The board chat of these roles; none: no chat gets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatGrant>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationGrant {
    pub station: StationKind,
    /// The tools it may call; none: every tool.
    #[serde(default)]
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatGrant {
    pub roles: Vec<Role>,
    #[serde(default)]
    pub tools: Vec<String>,
}

/// The names of `${NAME}` in `text`, and whether every one is closed.
pub fn secret_refs(text: &str, names: &mut BTreeSet<String>) -> bool {
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        let after = &rest[at + 2..];
        match after.find('}') {
            Some(end) => {
                names.insert(after[..end].to_owned());
                rest = &after[end + 1..];
            }
            None => return false,
        }
    }
    true
}

pub fn is_env_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// Every problem with a connection's name.
pub fn name_problems(name: &str) -> Vec<String> {
    let ok = (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && name != BOARD_SERVER;
    if ok {
        Vec::new()
    } else {
        vec![format!(
            "{name:?}: a connection's name is lower-case letters, digits and -, at most 32, not \
             {BOARD_SERVER}"
        )]
    }
}

/// A tool's name as an MCP server gives it.
fn is_tool_name(tool: &str) -> bool {
    (1..=128).contains(&tool.len())
        && tool
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}

/// Whether a header or variable named `key` holds a credential: its value must name a secret.
fn holds_credential(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    [
        "authorization",
        "token",
        "secret",
        "password",
        "api-key",
        "api_key",
        "apikey",
        "cookie",
    ]
    .iter()
    .any(|w| k.contains(w))
}

/// Every problem with the tools `tools` of connection `connection`, labelled `what`. Each is
/// the tool's name as its server gives it: the board makes Claude Code's
/// `mcp__<connection>__<tool>` of it, so a name written that way would be prefixed twice and
/// every call of the run denied.
pub fn tool_problems(what: &str, connection: &str, tools: &[String], out: &mut Vec<String>) {
    for t in tools {
        let tool = t.trim();
        if let Some(rest) = tool.strip_prefix("mcp__") {
            out.push(match rest.split_once("__") {
                Some((server, bare)) if server == connection => format!(
                    "{what}: {t:?} is Claude Code's name of the tool: write the server's, \
                     {bare:?}"
                ),
                Some((server, _)) => format!(
                    "{what}: {t:?} is Claude Code's name of a tool of {server}, not of \
                     {connection}: grant it, by the server's name of it, under {server}"
                ),
                None => format!(
                    "{what}: {t:?} is Claude Code's name of every tool of {rest}: leave tools \
                     empty instead"
                ),
            });
        } else if !is_tool_name(tool) {
            out.push(format!("{what}: {t:?} is not a tool's name"));
        }
    }
}

/// Each tool of `tools`, labelled `what`, that is none of those connection `connection`'s last
/// check found (`catalog`). The names [`tool_problems`] refuses are not repeated.
pub fn unknown_tools(
    what: &str,
    connection: &str,
    tools: &[String],
    catalog: &[Tool],
    out: &mut Vec<String>,
) {
    for t in tools {
        let tool = t.trim();
        if is_tool_name(tool)
            && !tool.starts_with("mcp__")
            && !catalog.iter().any(|c| c.name == tool)
        {
            out.push(format!(
                "{what}: {tool} is none of the {} tools {connection}'s last check found",
                catalog.len()
            ));
        }
    }
}

impl ConnectionBody {
    /// Every problem the body of connection `name` has on its own, at once, in a stable order
    /// (the secrets and the catalog are checked against the board by [`save`]).
    pub fn problems(&self, name: &str) -> Vec<String> {
        let mut out = Vec::new();
        if self.title.trim().is_empty() {
            out.push("title is empty".to_owned());
        } else if self.title.chars().count() > 100 {
            out.push("title is longer than 100 characters".to_owned());
        }
        if self.description.chars().count() > 2_000 {
            out.push("description is longer than 2000 characters".to_owned());
        }
        match &self.server {
            Server::Http { url, headers } => {
                if !(url.starts_with("https://") || url.starts_with("http://")) {
                    out.push(format!("url {url:?} is not http or https"));
                }
                for (key, value) in headers {
                    if key.trim().is_empty() || key.contains(char::is_whitespace) {
                        out.push(format!("header {key:?} is not a header's name"));
                    } else if holds_credential(key) && !value.contains("${") {
                        out.push(format!(
                            "header {key} holds a credential: set it as an org secret marked for \
                             connections and write ${{NAME}}"
                        ));
                    }
                }
            }
            Server::Stdio { command, env, .. } => {
                if command.trim().is_empty() {
                    out.push("command is empty".to_owned());
                }
                for (key, value) in env {
                    if !is_env_name(key) {
                        out.push(format!("env {key:?} is not an environment variable"));
                    } else if holds_credential(key) && !value.contains("${") {
                        out.push(format!(
                            "env {key} holds a credential: set it as an org secret marked for \
                             connections and write ${{NAME}}"
                        ));
                    }
                }
            }
        }
        let mut names = BTreeSet::new();
        if self
            .server
            .texts()
            .iter()
            .any(|t| !secret_refs(t, &mut names))
        {
            out.push("a ${ is not closed with }".to_owned());
        }
        for secret in names {
            if secret == OUT_DIR {
                if !self.server.is_command() {
                    out.push(format!(
                        "${{{OUT_DIR}}} is a directory on the runner: only a command may name it"
                    ));
                }
            } else if !is_env_name(&secret) {
                out.push(format!(
                    "${{{secret}}} is not a secret's name (capitals, digits and _)"
                ));
            } else if vault::is_board_own(&secret) {
                out.push(format!(
                    "{secret} is the board's own and reaches no connection"
                ));
            }
        }
        let mut seen = BTreeSet::new();
        for g in &self.grants.stations {
            if !seen.insert(g.station) {
                out.push(format!("grants: {} is named twice", g.station.as_str()));
            }
            tool_problems(
                &format!("grants.{}", g.station.as_str()),
                name,
                &g.tools,
                &mut out,
            );
        }
        if let Some(chat) = &self.grants.chat {
            if chat.roles.is_empty() {
                out.push("grants.chat names no role: leave chat out instead".to_owned());
            }
            tool_problems("grants.chat", name, &chat.tools, &mut out);
        }
        out
    }

    /// Each granted tool of connection `name` that is none of `catalog`'s.
    pub fn unknown_tools(&self, name: &str, catalog: &[Tool]) -> Vec<String> {
        let mut out = Vec::new();
        for g in &self.grants.stations {
            unknown_tools(
                &format!("grants.{}", g.station.as_str()),
                name,
                &g.tools,
                catalog,
                &mut out,
            );
        }
        if let Some(chat) = &self.grants.chat {
            unknown_tools("grants.chat", name, &chat.tools, catalog, &mut out);
        }
        out
    }
}

/// Claude Code's names of the tools of connection `name`: every tool, or `tools`.
pub fn allowed(name: &str, tools: &[String]) -> Vec<String> {
    if tools.is_empty() {
        vec![format!("mcp__{name}")]
    } else {
        tools
            .iter()
            .map(|t| format!("mcp__{name}__{}", t.trim()))
            .collect()
    }
}

// ---------------------------------------------------------------------------------------
// Stored

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ConnectionRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub name: String,
    pub body: Json<ConnectionBody>,
    pub tools: Option<Json<Vec<Tool>>>,
    pub health: String,
    pub health_message: Option<String>,
    pub checked_at: Option<DateTime<Utc>>,
    pub check_task_id: Option<Uuid>,
    pub updated_by: Option<Uuid>,
    pub updated_at: DateTime<Utc>,
}

const COLUMNS: &str = "id, org_id, name, body, tools, health, health_message, checked_at, \
    check_task_id, updated_by, updated_at";

/// A tool a server offers, as its check found it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

pub async fn by_name(
    conn: &mut PgConnection,
    org_id: Uuid,
    name: &str,
    lock: bool,
) -> AppResult<ConnectionRow> {
    let row: Option<ConnectionRow> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM connections WHERE org_id = $1 AND name = $2{}",
        if lock { " FOR UPDATE" } else { "" }
    ))
    .bind(org_id)
    .bind(name)
    .fetch_optional(conn)
    .await?;
    row.ok_or_else(|| AppError::not_found(format!("connection {name} not found")))
}

pub async fn all(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Vec<ConnectionRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM connections WHERE org_id = $1 ORDER BY name"
    ))
    .bind(org_id)
    .fetch_all(conn)
    .await?)
}

/// The org's connections by name, each with the tools its last check found (none until it is
/// checked), for a routine's check.
pub async fn catalogs(
    conn: &mut PgConnection,
    org_id: Uuid,
) -> AppResult<BTreeMap<String, Option<Vec<Tool>>>> {
    let rows: Vec<(String, Option<Json<Vec<Tool>>>)> =
        sqlx::query_as("SELECT name, tools FROM connections WHERE org_id = $1 ORDER BY name")
            .bind(org_id)
            .fetch_all(conn)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(name, tools)| (name, tools.map(|t| t.0)))
        .collect())
}

/// The org's secrets marked for connections, by name (a project's or the org's).
async fn marked(conn: &mut PgConnection, org_id: Uuid, names: &[String]) -> AppResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT name FROM secrets WHERE org_id = $1 AND connections AND name = ANY($2)",
    )
    .bind(org_id)
    .bind(names)
    .fetch_all(conn)
    .await?)
}

/// Create or replace connection `name` of `org`, every problem at once (422). Its check is
/// forgotten when its server changed.
pub async fn save(
    conn: &mut PgConnection,
    org: &OrgRow,
    name: &str,
    body: ConnectionBody,
    user_id: Uuid,
) -> AppResult<ConnectionRow> {
    let mut problems = name_problems(name);
    problems.extend(body.problems(name));
    type Stored = (Json<ConnectionBody>, Option<Json<Vec<Tool>>>);
    let before: Option<Stored> =
        sqlx::query_as("SELECT body, tools FROM connections WHERE org_id = $1 AND name = $2")
            .bind(org.id)
            .bind(name)
            .fetch_optional(&mut *conn)
            .await?;
    let changed = before
        .as_ref()
        .is_none_or(|(b, _)| b.0.server != body.server);
    let secrets = body.server.secrets();
    let usable: Vec<String> = secrets
        .iter()
        .filter(|n| is_env_name(n) && !vault::is_board_own(n))
        .cloned()
        .collect();
    let set = marked(conn, org.id, &usable).await?;
    for n in usable.iter().filter(|n| !set.contains(n)) {
        problems.push(format!(
            "secret {n} is not set for connections (Secrets: mark it \"Connections may name it\", \
             or thrumctl secret set {} {n} --connections)",
            org.key
        ));
    }
    // A changed server's catalog is forgotten below: its grants wait for the next check.
    if let Some((_, Some(catalog))) = before.as_ref().filter(|_| !changed) {
        problems.extend(body.unknown_tools(name, &catalog.0));
    }
    if !problems.is_empty() {
        return Err(AppError::invalid("the connection is refused", problems));
    }
    let row: ConnectionRow = sqlx::query_as(&format!(
        "INSERT INTO connections (id, org_id, name, body, created_by, updated_by) \
           VALUES ($1, $2, $3, $4, $5, $5) \
         ON CONFLICT (org_id, name) DO UPDATE SET body = EXCLUDED.body, \
           updated_by = EXCLUDED.updated_by, updated_at = now(), \
           tools = CASE WHEN $6 THEN NULL ELSE connections.tools END, \
           health = CASE WHEN $6 THEN 'unknown' ELSE connections.health END, \
           health_message = CASE WHEN $6 THEN NULL ELSE connections.health_message END, \
           checked_at = CASE WHEN $6 THEN NULL ELSE connections.checked_at END \
         RETURNING {COLUMNS}"
    ))
    .bind(Uuid::new_v4())
    .bind(org.id)
    .bind(name)
    .bind(Json(&body))
    .bind(user_id)
    .bind(changed)
    .fetch_one(&mut *conn)
    .await?;
    vault::org_event(
        conn,
        org.id,
        "connection_saved",
        By::Staff(user_id),
        json!({ "connection": name, "enabled": body.enabled, "secrets": secrets }),
    )
    .await?;
    Ok(row)
}

/// Delete connection `name`; refused (409) while a routine names it.
pub async fn delete(
    conn: &mut PgConnection,
    org: &OrgRow,
    name: &str,
    user_id: Uuid,
) -> AppResult<()> {
    let row = by_name(conn, org.id, name, true).await?;
    let users = routines_naming(conn, org.id, name).await?;
    if !users.is_empty() {
        return Err(AppError::conflict(format!(
            "{name} is used by the routines {}: take it out of them first",
            users.join(", ")
        )));
    }
    sqlx::query("DELETE FROM connections WHERE id = $1")
        .bind(row.id)
        .execute(&mut *conn)
        .await?;
    vault::org_event(
        conn,
        org.id,
        "connection_deleted",
        By::Staff(user_id),
        json!({ "connection": name }),
    )
    .await
}

/// The routines of the org that name connection `name`.
pub async fn routines_naming(
    conn: &mut PgConnection,
    org_id: Uuid,
    name: &str,
) -> AppResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT name FROM routines WHERE org_id = $1 AND EXISTS (SELECT 1 FROM \
           jsonb_array_elements(coalesce(body->'connections', '[]'::jsonb)) c \
           WHERE c->>'connection' = $2) ORDER BY name",
    )
    .bind(org_id)
    .bind(name)
    .fetch_all(conn)
    .await?)
}

// ---------------------------------------------------------------------------------------
// Delivery

/// Who a run's connections are for.
#[derive(Debug, Clone, Copy)]
pub enum Target<'a> {
    /// A station's job.
    Station(StationKind),
    /// A board chat turn of a person with this role.
    Chat(Role),
    /// A routine's run: the connections it names, each with its tools.
    Routine(&'a [crate::automation::routines::RoutineConnection]),
}

/// docs/api.md `Connections`: what a lease hands a run. The servers keep their `${NAME}`s; the
/// runner fills them from `env` in the run's MCP config, and takes those values out of what the
/// run reports. Never part of a job or task the board stores.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Delivery {
    /// By name, as Claude Code's `mcpServers` takes them.
    pub servers: Map<String, Value>,
    /// The tools the run may call, as Claude Code names them.
    pub tools: Vec<String>,
    /// The secrets the servers name, for the MCP config only.
    pub env: Env,
    /// What each connection is, for the agent's prompt.
    pub notes: Vec<Note>,
    /// The connections left out, each with why (a routine's run fails on any).
    #[serde(skip)]
    pub withheld: Vec<String>,
}

impl Delivery {
    pub fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Note {
    pub name: String,
    pub title: String,
    pub description: String,
    pub tools: Vec<String>,
}

/// Who a delivery goes to.
#[derive(Clone, Copy)]
pub enum Receiver<'a> {
    Runner(&'a RunnerRow),
    /// A person's session that runs a station on their machine: it gets no secret
    /// staff did not let sessions have.
    Session(Uuid),
}

/// The connections `target` gets on `receiver` in org `org_id` (secrets of `project_id`
/// shadow the org's): enabled ones granted to it, a command's only when the receiver may start
/// commands, each with the secrets it names opened. A connection that cannot go (disabled,
/// missing, a command, a secret held back) is left out and named in `withheld`. Each delivery
/// of secrets is an org event.
#[allow(clippy::too_many_arguments)]
pub async fn deliver(
    conn: &mut PgConnection,
    keys: vault::Keys<'_>,
    org_id: Uuid,
    project_id: Option<Uuid>,
    target: Target<'_>,
    receiver: Receiver<'_>,
    commands: bool,
) -> AppResult<Delivery> {
    let person = matches!(receiver, Receiver::Session(_));
    let rows = all(conn, org_id).await?;
    let mut picked: Vec<(ConnectionRow, Vec<String>)> = Vec::new();
    let mut withheld = Vec::new();
    match target {
        Target::Routine(named) => {
            for c in named {
                match rows.iter().find(|r| r.name == c.connection) {
                    Some(r) if r.body.0.enabled => picked.push((r.clone(), c.tools.clone())),
                    Some(_) => withheld.push(format!("{} is disabled", c.connection)),
                    None => withheld.push(format!("{} is not a connection", c.connection)),
                }
            }
        }
        Target::Station(kind) => {
            for r in rows.iter().filter(|r| r.body.0.enabled) {
                if let Some(g) = r.body.0.grants.stations.iter().find(|g| g.station == kind) {
                    picked.push((r.clone(), g.tools.clone()));
                }
            }
        }
        Target::Chat(role) => {
            for r in rows.iter().filter(|r| r.body.0.enabled) {
                if let Some(g) = r
                    .body
                    .0
                    .grants
                    .chat
                    .as_ref()
                    .filter(|g| g.roles.contains(&role))
                {
                    picked.push((r.clone(), g.tools.clone()));
                }
            }
        }
    }
    let mut out = Delivery::default();
    for (row, tools) in picked {
        let body = &row.body.0;
        if body.server.is_command() && !commands {
            withheld.push(format!(
                "{} starts a command, and this runner may not (--mcp-commands)",
                row.name
            ));
            continue;
        }
        let names = body.server.secrets();
        let (env, missing) =
            vault::open_names(conn, keys, org_id, project_id, &names, person).await?;
        if !missing.is_empty() {
            withheld.push(format!(
                "{} needs the secrets {} (missing, not marked for connections{}, or sealed with \
                 another key)",
                row.name,
                missing.join(", "),
                if person { " and sessions" } else { "" }
            ));
            continue;
        }
        out.env.0.extend(env.0);
        out.servers
            .insert(row.name.clone(), server_value(&body.server)?);
        let allowed = allowed(&row.name, &tools);
        out.tools.extend(allowed.iter().cloned());
        out.notes.push(Note {
            name: row.name.clone(),
            title: body.title.clone(),
            description: body.description.clone(),
            tools: if tools.is_empty() {
                Vec::new()
            } else {
                tools.clone()
            },
        });
    }
    if !out.servers.is_empty() {
        let to = match target {
            Target::Station(k) => json!({ "station": k.as_str() }),
            Target::Chat(r) => json!({ "chat": r.as_str() }),
            Target::Routine(_) => json!({ "routine": true }),
        };
        let (by, receiver) = match receiver {
            Receiver::Runner(r) => (By::Board, json!({ "runner": r.name })),
            Receiver::Session(user) => (By::Staff(user), json!({ "session": user })),
        };
        vault::org_event(
            conn,
            org_id,
            "connections_delivered",
            by,
            json!({ "to": receiver, "for": to,
                    "connections": out.servers.keys().collect::<Vec<_>>(),
                    "secrets": out.env.0.keys().collect::<Vec<_>>() }),
        )
        .await?;
    }
    if !withheld.is_empty() {
        tracing::warn!(?withheld, "connections left out of a run");
    }
    out.withheld = withheld;
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// Checks

/// Check connection `row` now: an HTTP server is asked for its tools by the board itself; a
/// command's check is queued for a runner that may start commands.
pub async fn check(state: &AppState, org_id: Uuid, name: &str) -> AppResult<ConnectionRow> {
    let row = {
        let mut conn = state.db.acquire().await?;
        by_name(&mut conn, org_id, name, false).await?
    };
    match &row.body.0.server {
        Server::Http { url, headers } => {
            let names = row.body.0.server.secrets();
            let (env, missing) = {
                let mut conn = state.db.acquire().await?;
                vault::open_names(
                    &mut conn,
                    vault::Keys::of(&state.config),
                    org_id,
                    None,
                    &names,
                    false,
                )
                .await?
            };
            let result = if missing.is_empty() {
                let url = fill(url, &env);
                let headers: BTreeMap<String, String> = headers
                    .iter()
                    .map(|(k, v)| (k.clone(), fill(v, &env)))
                    .collect();
                list_tools(&state.http, &url, &headers).await
            } else {
                Err(format!(
                    "the secrets {} cannot be opened",
                    missing.join(", ")
                ))
            };
            let mut conn = state.db.acquire().await?;
            record(&mut conn, row.id, result.map_err(|e| redact(&e, &env))).await?;
            by_name(&mut conn, org_id, name, false).await
        }
        Server::Stdio { .. } => {
            let mut tx = state.db.begin().await?;
            let task = board_tasks::NewTask {
                org_id,
                kind: board_tasks::Kind::ConnectionCheck,
                payload: json!({ "connection": row.name, "server": row.body.0.server }),
                model: String::new(),
                effort: String::new(),
                max_usd_micros: 0,
                runner_labels: Vec::new(),
                queue_seconds: CHECK_QUEUE_SECONDS,
                needs_commands: true,
            };
            let id = board_tasks::queue(&mut tx, &task).await?;
            sqlx::query(
                "UPDATE connections SET health = 'checking', check_task_id = $2, \
                   health_message = 'waiting for a runner that may start commands' WHERE id = $1",
            )
            .bind(row.id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
            let row = by_name(&mut tx, org_id, name, false).await?;
            tx.commit().await?;
            Ok(row)
        }
    }
}

/// Runner leased check task `task`: the connection's server with its secrets. `None` when it
/// cannot go (the connection is gone or was checked again, a secret is held back); the task is
/// failed with why, and the connection's check with it.
pub async fn check_leased(
    conn: &mut PgConnection,
    keys: vault::Keys<'_>,
    task: &board_tasks::Task,
) -> AppResult<Option<Delivery>> {
    let row: Option<ConnectionRow> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM connections WHERE check_task_id = $1 FOR UPDATE"
    ))
    .bind(task.id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else {
        board_tasks::finish(
            conn,
            task.id,
            Some("its connection was deleted or checked again"),
            0,
        )
        .await?;
        return Ok(None);
    };
    let server = &row.body.0.server;
    let (env, missing) =
        vault::open_names(conn, keys, row.org_id, None, &server.secrets(), false).await?;
    if !missing.is_empty() {
        let cause = format!("the secrets {} cannot be opened", missing.join(", "));
        board_tasks::finish(conn, task.id, Some(&cause), 0).await?;
        record(conn, row.id, Err(cause)).await?;
        return Ok(None);
    }
    sqlx::query("UPDATE connections SET health_message = 'a runner is checking' WHERE id = $1")
        .bind(row.id)
        .execute(&mut *conn)
        .await?;
    let mut servers = Map::new();
    servers.insert(row.name.clone(), server_value(server)?);
    Ok(Some(Delivery {
        servers,
        tools: Vec::new(),
        env,
        notes: Vec::new(),
        withheld: Vec::new(),
    }))
}

/// A server as Claude Code's `mcpServers` takes it.
fn server_value(server: &Server) -> AppResult<Value> {
    serde_json::to_value(server).map_err(|e| AppError::internal(format!("a server: {e}")))
}

/// Keep what a check found: the tools, or why it failed.
pub async fn record(
    conn: &mut PgConnection,
    id: Uuid,
    result: Result<Vec<Tool>, String>,
) -> AppResult<()> {
    match result {
        Ok(tools) => {
            sqlx::query(
                "UPDATE connections SET tools = $2, health = 'ok', health_message = $3, \
                   checked_at = now(), check_task_id = NULL WHERE id = $1",
            )
            .bind(id)
            .bind(Json(&tools))
            .bind(format!("{} tools", tools.len()))
            .execute(conn)
            .await?;
        }
        Err(why) => {
            sqlx::query(
                "UPDATE connections SET health = 'failed', health_message = $2, \
                   checked_at = now(), check_task_id = NULL WHERE id = $1",
            )
            .bind(id)
            .bind(why.chars().take(500).collect::<String>())
            .execute(conn)
            .await?;
        }
    }
    Ok(())
}

/// A command's check reported, or its task ended without one.
pub async fn task_report(
    conn: &mut PgConnection,
    task: &board_tasks::TaskRow,
    tools: Vec<Tool>,
) -> AppResult<usize> {
    if task.kind != board_tasks::Kind::ConnectionCheck.as_str() {
        return Err(AppError::conflict("this task takes no catalog"));
    }
    let id: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM connections WHERE check_task_id = $1")
            .bind(task.id)
            .fetch_optional(&mut *conn)
            .await?;
    let id =
        id.ok_or_else(|| AppError::not_found("its connection was deleted or checked again"))?;
    let n = tools.len();
    record(conn, id, Ok(tools)).await?;
    Ok(n)
}

/// The checks whose task ended without a catalog fail with its cause.
pub async fn settle(conn: &mut PgConnection) -> AppResult<()> {
    sqlx::query(
        "UPDATE connections c SET health = 'failed', checked_at = now(), check_task_id = NULL, \
           health_message = coalesce(t.cause, 'the check ended without a catalog') \
         FROM board_tasks t WHERE t.id = c.check_task_id AND c.health = 'checking' \
           AND t.status IN ('done', 'failed', 'expired')",
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// `text` with each `${NAME}` the value in `env` (left as it is when there is none).
pub fn fill(text: &str, env: &Env) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        let Some(end) = rest[at + 2..].find('}') else {
            break;
        };
        let name = &rest[at + 2..at + 2 + end];
        out.push_str(&rest[..at]);
        match env.0.get(name) {
            Some(v) => out.push_str(v),
            None => out.push_str(&rest[at..at + 3 + end]),
        }
        rest = &rest[at + 3 + end..];
    }
    out.push_str(rest);
    out
}

fn redact(text: &str, env: &Env) -> String {
    env.0
        .iter()
        .filter(|(_, v)| v.len() >= 4)
        .fold(text.to_owned(), |t, (k, v)| {
            t.replace(v.as_str(), &format!("[secret {k}]"))
        })
}

/// Ask an MCP server over streamable HTTP for its tools: `initialize`, then `tools/list` (every
/// page) in the session it opened.
pub async fn list_tools(
    http: &reqwest::Client,
    url: &str,
    headers: &BTreeMap<String, String>,
) -> Result<Vec<Tool>, String> {
    let mut session: Option<String> = None;
    let init = rpc(
        http,
        url,
        headers,
        &mut session,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": { "name": "thrum", "version": env!("CARGO_PKG_VERSION") } } }),
    )
    .await?;
    if init.get("error").is_some() {
        return Err(format!("initialize was refused: {}", init["error"]));
    }
    // The client says it is ready; a server may answer it with nothing.
    let _ = rpc(
        http,
        url,
        headers,
        &mut session,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    for page in 0..10 {
        let mut params = json!({});
        if let Some(c) = &cursor {
            params["cursor"] = json!(c);
        }
        let answer = rpc(
            http,
            url,
            headers,
            &mut session,
            json!({ "jsonrpc": "2.0", "id": 2 + page, "method": "tools/list", "params": params }),
        )
        .await?;
        if let Some(e) = answer.get("error") {
            return Err(format!("tools/list was refused: {e}"));
        }
        let result = &answer["result"];
        for t in result["tools"].as_array().cloned().unwrap_or_default() {
            if let Some(name) = t["name"].as_str() {
                tools.push(Tool {
                    name: name.to_owned(),
                    description: t["description"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(500)
                        .collect(),
                });
            }
        }
        cursor = result["nextCursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok(tools)
}

/// One JSON-RPC message to `url`; the answer, read as JSON or as the first message of an event
/// stream. A notification's empty answer is `null`.
async fn rpc(
    http: &reqwest::Client,
    url: &str,
    headers: &BTreeMap<String, String>,
    session: &mut Option<String>,
    message: Value,
) -> Result<Value, String> {
    let mut req = http
        .post(url)
        .timeout(std::time::Duration::from_secs(CHECK_SECONDS))
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .json(&message);
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if let Some(s) = session.as_deref() {
        req = req.header("Mcp-Session-Id", s);
    }
    let res = req
        .send()
        .await
        .map_err(|e| format!("the server did not answer: {e}"))?;
    if let Some(s) = res
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
    {
        *session = Some(s.to_owned());
    }
    let status = res.status();
    let streamed = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.starts_with("text/event-stream"));
    let text = res
        .text()
        .await
        .map_err(|e| format!("the answer did not arrive: {e}"))?;
    if !status.is_success() {
        let start: String = text.chars().take(200).collect();
        return Err(format!("the server answered {status}: {start}"));
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    // A server that streams without saying so is read as a stream too.
    let streamed = streamed
        || text.trim_start().starts_with("event:")
        || text.trim_start().starts_with("data:");
    let body = if streamed {
        text.lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .map(str::trim)
            .find(|d| d.starts_with('{'))
            .ok_or_else(|| "the event stream held no message".to_owned())?
            .to_owned()
    } else {
        text
    };
    serde_json::from_str(&body).map_err(|e| format!("the answer is not JSON-RPC: {e}"))
}

// ---------------------------------------------------------------------------------------
// Views

/// docs/api.md `Connection`.
#[derive(Debug, Serialize)]
pub struct ConnectionView {
    pub name: String,
    pub title: String,
    pub description: String,
    pub template: Option<String>,
    pub enabled: bool,
    /// `http` or `stdio`.
    pub kind: &'static str,
    pub body: ConnectionBody,
    pub secrets: Vec<String>,
    pub health: String,
    pub health_message: Option<String>,
    pub checked_at: Option<DateTime<Utc>>,
    /// The tools its last check found; none until it is checked.
    pub tools: Option<Vec<Tool>>,
    /// The routines that name it.
    pub routines: Vec<String>,
    pub updated_by: Option<String>,
    pub updated_at: DateTime<Utc>,
}

pub async fn view(conn: &mut PgConnection, row: &ConnectionRow) -> AppResult<ConnectionView> {
    let body = row.body.0.clone();
    let updated_by: Option<String> = match row.updated_by {
        Some(id) => {
            sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?
        }
        None => None,
    };
    Ok(ConnectionView {
        name: row.name.clone(),
        title: body.title.clone(),
        description: body.description.clone(),
        template: body.template.clone(),
        enabled: body.enabled,
        kind: if body.server.is_command() {
            "stdio"
        } else {
            "http"
        },
        secrets: body.server.secrets(),
        routines: routines_naming(conn, row.org_id, &row.name).await?,
        body,
        health: row.health.clone(),
        health_message: row.health_message.clone(),
        checked_at: row.checked_at,
        tools: row.tools.as_ref().map(|t| t.0.clone()),
        updated_by,
        updated_at: row.updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> ConnectionBody {
        serde_json::from_value(json!({
            "title": "Grafana",
            "template": "grafana",
            "server": { "type": "http", "url": "https://grafana.example/mcp",
                        "headers": { "Authorization": "Bearer ${GRAFANA_TOKEN}" } },
            "grants": { "stations": [{ "station": "triage", "tools": ["query_loki_logs"] }],
                        "chat": { "roles": ["staff"] } }
        }))
        .unwrap()
    }

    #[test]
    fn a_body_reads_and_names_its_secrets() {
        let b = body();
        assert!(
            b.problems("grafana").is_empty(),
            "{:?}",
            b.problems("grafana")
        );
        assert!(b.enabled);
        assert_eq!(b.server.secrets(), ["GRAFANA_TOKEN"]);
        assert_eq!(
            allowed("grafana", &b.grants.stations[0].tools),
            ["mcp__grafana__query_loki_logs"]
        );
        assert_eq!(allowed("grafana", &[]), ["mcp__grafana"]);
        assert!(
            serde_json::from_value::<ConnectionBody>(json!({
                "title": "x", "server": { "type": "http", "url": "https://x" }, "servers": {}
            }))
            .is_err()
        );
    }

    #[test]
    fn every_problem_is_named_at_once() {
        let b: ConnectionBody = serde_json::from_value(json!({
            "title": "",
            "server": { "type": "stdio", "command": " ",
                        "env": { "API_TOKEN": "abc123", "lower": "x", "URL": "${THRUM_X} ${bad" } },
            "grants": { "stations": [{ "station": "build" }, { "station": "build", "tools": ["a b"] }],
                        "chat": { "roles": [] } }
        }))
        .unwrap();
        assert_eq!(
            b.problems("local-db"),
            vec![
                "title is empty",
                "command is empty",
                "env API_TOKEN holds a credential: set it as an org secret marked for \
                 connections and write ${NAME}",
                "env \"lower\" is not an environment variable",
                "a ${ is not closed with }",
                "THRUM_X is the board's own and reaches no connection",
                "grants: build is named twice",
                "grants.build: \"a b\" is not a tool's name",
                "grants.chat names no role: leave chat out instead",
            ]
        );
        assert_eq!(name_problems("thrum").len(), 1);
        assert!(name_problems("grafana-prod").is_empty());
    }

    #[test]
    fn a_command_names_the_runs_directory_and_no_server_does() {
        let browser: ConnectionBody = serde_json::from_value(json!({
            "title": "Browser",
            "server": { "type": "stdio", "command": "npx",
                        "args": ["-y", "@playwright/mcp@0.0.84", "--output-dir", "${THRUM_OUT_DIR}"],
                        "env": { "STAGE_KEY": "${STAGE_KEY}" } },
            "grants": { "stations": [{ "station": "verify", "tools": ["browser_navigate"] }] }
        }))
        .unwrap();
        assert_eq!(browser.problems("browser"), Vec::<String>::new());
        assert_eq!(browser.server.secrets(), ["STAGE_KEY"]);
        let http: ConnectionBody = serde_json::from_value(json!({
            "title": "Upload",
            "server": { "type": "http", "url": "https://x.example/mcp?dir=${THRUM_OUT_DIR}" }
        }))
        .unwrap();
        assert_eq!(
            http.problems("upload"),
            vec!["${THRUM_OUT_DIR} is a directory on the runner: only a command may name it"]
        );
    }

    #[test]
    fn tools_are_the_servers_names_and_its_catalogs() {
        let mut b = body();
        b.grants.stations[0].tools = vec![
            "mcp__grafana__query_loki_logs".to_owned(),
            "mcp__sentry__list_issues".to_owned(),
            "mcp__grafana".to_owned(),
            "query_loki_logs".to_owned(),
            "query_loki_log".to_owned(),
        ];
        b.grants.chat = Some(ChatGrant {
            roles: vec![Role::Staff],
            tools: vec!["search_dashboards".to_owned(), "a b".to_owned()],
        });
        assert_eq!(
            b.problems("grafana"),
            vec![
                "grants.triage: \"mcp__grafana__query_loki_logs\" is Claude Code's name of the \
                 tool: write the server's, \"query_loki_logs\"",
                "grants.triage: \"mcp__sentry__list_issues\" is Claude Code's name of a tool of \
                 sentry, not of grafana: grant it, by the server's name of it, under sentry",
                "grants.triage: \"mcp__grafana\" is Claude Code's name of every tool of grafana: \
                 leave tools empty instead",
                "grants.chat: \"a b\" is not a tool's name",
            ]
        );
        let catalog = [
            Tool {
                name: "query_loki_logs".to_owned(),
                description: String::new(),
            },
            Tool {
                name: "search_dashboards".to_owned(),
                description: String::new(),
            },
        ];
        assert_eq!(
            b.unknown_tools("grafana", &catalog),
            vec!["grants.triage: query_loki_log is none of the 2 tools grafana's last check found"],
            "the names problems refuses are not repeated"
        );
        assert!(body().unknown_tools("grafana", &catalog).is_empty());
    }

    #[test]
    fn values_are_filled_and_taken_out_again() {
        let env = Env(BTreeMap::from([(
            "GRAFANA_TOKEN".to_owned(),
            "glsa_1234".to_owned(),
        )]));
        assert_eq!(
            fill("Bearer ${GRAFANA_TOKEN} ${OTHER}", &env),
            "Bearer glsa_1234 ${OTHER}"
        );
        assert_eq!(
            redact("401 for glsa_1234", &env),
            "401 for [secret GRAFANA_TOKEN]"
        );
    }
}
