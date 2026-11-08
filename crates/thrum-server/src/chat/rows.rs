//! Chats, turns, messages and proposals: their rows and views.

use super::*;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ChatRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub user_id: Uuid,
    /// `None` until the assistant names it or its owner renames it.
    pub title: Option<String>,
    pub runner_id: Option<Uuid>,
    pub session_id: Option<String>,
    pub session_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub(super) const CHAT_COLUMNS: &str =
    "id, org_id, user_id, title, runner_id, session_id, session_at, created_at, updated_at";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TurnRow {
    pub id: Uuid,
    pub chat_id: Uuid,
    pub org_id: Uuid,
    pub user_id: Uuid,
    pub message_id: i64,
    pub status: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub max_usd_micros: i64,
    pub max_steps: i32,
    pub runner_id: Option<Uuid>,
    pub attempts: i32,
    pub jev_cost_usd_micros: i64,
    pub queue_seconds: i32,
}

pub(super) const TURN_COLUMNS: &str = "id, chat_id, org_id, user_id, message_id, status, model, effort, \
     max_usd_micros, max_steps, runner_id, attempts, jev_cost_usd_micros, queue_seconds";

#[derive(Debug, Clone, sqlx::FromRow)]
pub(super) struct MessageRow {
    pub(super) id: i64,
    pub(super) author: String,
    pub(super) body: String,
    pub(super) created_at: DateTime<Utc>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) cost_usd_micros: Option<i64>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub(super) struct ProposalRow {
    pub(super) id: Uuid,
    pub(super) message_id: Option<i64>,
    pub(super) action: Json<Value>,
    pub(super) status: String,
    pub(super) result: Option<String>,
    pub(super) item_key: Option<String>,
    pub(super) item_title: Option<String>,
    pub(super) before: Option<Json<Value>>,
    pub(super) expires_at: DateTime<Utc>,
    pub(super) decided_at: Option<DateTime<Utc>>,
}

pub(super) const PROPOSAL_COLUMNS: &str =
    "id, message_id, action, status, result, item_key, item_title, before, expires_at, decided_at";

/// docs/api.md `ChatMessage`.
#[derive(Debug, Clone, Serialize)]
pub struct ChatMessage {
    pub id: i64,
    pub author: String,
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub cost_usd_micros: Option<i64>,
    pub proposals: Vec<ChatProposal>,
}

impl ChatMessage {
    /// The line as its chat's owner reads it: model, effort and cost are staff's only, as
    /// priority is (docs/api.md `ChatMessage`).
    pub fn for_owner(mut self, access: &Access) -> ChatMessage {
        if !access.is_staff() {
            self.model = None;
            self.effort = None;
            self.cost_usd_micros = None;
        }
        self
    }
}

/// docs/api.md `ChatProposal`.
#[derive(Debug, Clone, Serialize)]
pub struct ChatProposal {
    pub id: Uuid,
    pub action: Value,
    pub status: String,
    pub result: Option<String>,
    pub item: Option<String>,
    /// The item the action is on, as it was titled when proposed.
    pub item_title: Option<String>,
    /// For move, priority and labels: the item's value when proposed.
    pub before: Option<Value>,
    pub decided_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
}

impl From<ProposalRow> for ChatProposal {
    fn from(r: ProposalRow) -> ChatProposal {
        ChatProposal {
            id: r.id,
            action: r.action.0,
            status: r.status,
            result: r.result,
            item: r.item_key,
            item_title: r.item_title,
            before: r.before.map(|b| b.0),
            decided_at: r.decided_at,
            expires_at: r.expires_at,
        }
    }
}

/// docs/api.md `Chat`.
#[derive(Debug, Clone, Serialize)]
pub struct ChatView {
    pub id: Uuid,
    pub org: String,
    pub title: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_message: Option<ChatMessage>,
    /// How many messages its owner sent in it.
    pub person_messages: i64,
    /// What its turns cost, Jev's calls included.
    pub spent_usd_micros: i64,
}

/// docs/api.md `AssistantStatus`.
#[derive(Debug, Clone, Serialize)]
pub struct AssistantStatus {
    pub state: &'static str,
    pub detail: Option<String>,
}

/// A person's chat spend today (docs/api.md `GET /orgs/{key}/chats`).
#[derive(Debug, Clone, Serialize)]
pub struct Today {
    pub spent_usd_micros: i64,
    /// 0: no daily cap.
    pub cap_usd_micros: i64,
    pub resets_at: DateTime<Utc>,
    /// `resets_at` as the chat file's time zone writes it, for what the board tells a person.
    #[serde(skip)]
    pub resets_local: String,
    /// The chat file's time zone.
    #[serde(skip)]
    pub timezone: String,
}

pub(super) fn cap(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

/// The messages of `chat_id` after `after` (or only `only`), each with the proposals shown
/// under it, in order.
pub(super) async fn load(
    conn: &mut PgConnection,
    chat_id: Uuid,
    after: i64,
    only: Option<i64>,
) -> AppResult<Vec<ChatMessage>> {
    let rows: Vec<MessageRow> = sqlx::query_as(
        "SELECT id, author, body, created_at, model, effort, cost_usd_micros FROM chat_messages \
         WHERE chat_id = $1 AND id > $2 AND ($3::bigint IS NULL OR id = $3) ORDER BY id",
    )
    .bind(chat_id)
    .bind(after)
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    attach(conn, rows).await
}

pub(super) async fn attach(
    conn: &mut PgConnection,
    rows: Vec<MessageRow>,
) -> AppResult<Vec<ChatMessage>> {
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let sql = format!(
        "SELECT {PROPOSAL_COLUMNS} FROM chat_proposals WHERE message_id = ANY($1) \
         ORDER BY created_at, id"
    );
    let proposals: Vec<ProposalRow> = sqlx::query_as(&sql).bind(&ids).fetch_all(conn).await?;
    Ok(rows
        .into_iter()
        .map(|r| ChatMessage {
            proposals: proposals
                .iter()
                .filter(|p| p.message_id == Some(r.id))
                .cloned()
                .map(ChatProposal::from)
                .collect(),
            id: r.id,
            author: r.author,
            body: r.body,
            created_at: r.created_at,
            model: r.model,
            effort: r.effort,
            cost_usd_micros: r.cost_usd_micros,
        })
        .collect())
}

/// The chat's messages after `after`, in order, as its owner `access` reads them.
pub async fn after(
    conn: &mut PgConnection,
    access: &Access,
    chat_id: Uuid,
    after: i64,
) -> AppResult<Vec<ChatMessage>> {
    Ok(load(conn, chat_id, after, None)
        .await?
        .into_iter()
        .map(|m| m.for_owner(access))
        .collect())
}

pub(super) async fn one(conn: &mut PgConnection, chat_id: Uuid, id: i64) -> AppResult<ChatMessage> {
    load(conn, chat_id, 0, Some(id))
        .await?
        .pop()
        .ok_or_else(|| AppError::internal("a chat message vanished as it was written"))
}

/// Add a line to the chat; the chat is updated now.
pub(super) async fn write(
    conn: &mut PgConnection,
    chat_id: Uuid,
    author: &str,
    body: &str,
    model: Option<&str>,
    effort: Option<&str>,
    cost: Option<i64>,
) -> AppResult<i64> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO chat_messages (chat_id, author, body, model, effort, cost_usd_micros) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(chat_id)
    .bind(author)
    .bind(body)
    .bind(model)
    .bind(effort)
    .bind(cost)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query("UPDATE chats SET updated_at = now() WHERE id = $1")
        .bind(chat_id)
        .execute(conn)
        .await?;
    Ok(id)
}

/// A line of the board's own.
pub async fn board_line(conn: &mut PgConnection, chat_id: Uuid, body: &str) -> AppResult<i64> {
    write(conn, chat_id, "board", body, None, None, None).await
}

/// The chat as its owner `access` reads it.
pub async fn view(conn: &mut PgConnection, access: &Access, chat: &ChatRow) -> AppResult<ChatView> {
    let last: Option<MessageRow> = sqlx::query_as(
        "SELECT id, author, body, created_at, model, effort, cost_usd_micros FROM chat_messages \
         WHERE chat_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(chat.id)
    .fetch_optional(&mut *conn)
    .await?;
    let last_message = attach(conn, last.into_iter().collect())
        .await?
        .pop()
        .map(|m| m.for_owner(access));
    let used = usage(conn, chat.id).await?;
    Ok(ChatView {
        id: chat.id,
        org: access.org.key.clone(),
        title: chat.title.clone(),
        created_at: chat.created_at,
        updated_at: chat.updated_at,
        last_message,
        person_messages: used.person_messages,
        spent_usd_micros: used.spent_usd_micros,
    })
}

/// What one chat used: its owner's messages and its turns' cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub person_messages: i64,
    pub spent_usd_micros: i64,
}

/// The chat's person messages and the cost of its turns (each turn's run and its Jev call).
pub async fn usage(conn: &mut PgConnection, chat_id: Uuid) -> AppResult<Usage> {
    let (person_messages, spent_usd_micros): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM chat_messages WHERE chat_id = $1 AND author = 'person'), \
                coalesce((SELECT sum(cost_usd_micros + jev_cost_usd_micros) FROM chat_turns \
                          WHERE chat_id = $1), 0)::bigint",
    )
    .bind(chat_id)
    .fetch_one(conn)
    .await?;
    Ok(Usage {
        person_messages,
        spent_usd_micros,
    })
}
