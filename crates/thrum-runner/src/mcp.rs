//! `thrum-runner mcp`: the board's tools for a station's agent, as an MCP server on
//! standard input and output. Claude Code starts it from the job's MCP config; it calls the
//! board with the job's own token, so every answer is limited to what that job may see.
//!
//! A board chat turn gets the same server with the chat token instead: its search
//! and read go to the person's own endpoints (`GET /orgs/{key}/search`, `GET /items/{key}`),
//! which answer as the chat's owner, so the chat finds what its owner may see. It has no
//! [`DECISIONS`]: those are staff's, and a job's endpoint.
//!
//! - **The protocol** is MCP's JSON-RPC 2.0, one message per line: `initialize`, `ping`,
//!   `tools/list` and `tools/call`; notifications get no answer. Written out here rather than
//!   through a library: three tools need little, and the runner stays one small binary.
//! - **The tools**: [`SEARCH`] (items like a text, by meaning, words and identifiers),
//!   [`READ`] (an item's report and its latest triage, plan, spec and close) and [`DECISIONS`]
//!   (what staff answered), each one board call.

use std::future::Future;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub const SEARCH: &str = "search_items";
pub const READ: &str = "read_item";
pub const DECISIONS: &str = "list_decisions";
/// The MCP server's name in the job's config: Claude Code names its tools `mcp__thrum__…`.
pub const SERVER: &str = "thrum";
/// The protocol version answered when the client asks for none.
const PROTOCOL: &str = "2025-06-18";

/// The tools' names as Claude Code allows them.
pub fn allowed_tools() -> Vec<String> {
    thrum_protocol::BOARD_TOOLS
        .iter()
        .map(|t| (*t).to_owned())
        .collect()
}

/// A chat turn's tools as Claude Code names them: the search and the read.
pub const CHAT_TOOLS: [&str; 2] = ["mcp__thrum__search_items", "mcp__thrum__read_item"];

/// Whom the tools answer for: one job, through its own endpoints, or a chat turn's owner in
/// one org, through the person's endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    Job(String),
    Chat(String),
}

/// What `tools/list` answers for `reach`.
pub fn tools(reach: &Reach) -> Value {
    let (who, read) = match reach {
        Reach::Job(_) => (
            "this job may see. Use it when the related items you were given do not answer \
             your question.",
            "Read an item by its key: its report, and the summaries and bodies of its latest \
             passing triage, plan, spec and close. Only items this job may see.",
        ),
        Reach::Chat(_) => (
            "the person may see, best first. Search with the words of the problem as the \
             person put it: it finds an item that says the same in other words.",
            "Read an item by its key, as the person sees it: its state, its report, its \
             stations and its conversation. Only items the person may see.",
        ),
    };
    let mut listed = vec![
        json!({
            "name": SEARCH,
            "description": format!("Search this org's items like a text you write (a problem, \
                a fix, an identifier such as OPS-645 or TI123456), by meaning and by words. Only \
                the items {who}"),
            "inputSchema": {
                "type": "object",
                "properties": { "query": { "type": "string", "description": "What to look for." } },
                "required": ["query"],
            },
        }),
        json!({
            "name": READ,
            "description": read,
            "inputSchema": {
                "type": "object",
                "properties": { "key": { "type": "string", "description": "The item's key, e.g. AC-12." } },
                "required": ["key"],
            },
        }),
    ];
    if let Reach::Job(_) = reach {
        listed.push(json!({
            "name": DECISIONS,
            "description": "The decisions staff answered on the items this job may see, newest \
                first: the question and the answer. Optionally only those mentioning a word.",
            "inputSchema": {
                "type": "object",
                "properties": { "query": { "type": "string", "description": "A word to look for." } },
            },
        }));
    }
    Value::Array(listed)
}

/// The answer to one message, or `None` for a notification. `listed` is what `tools/list`
/// answers; `call` runs a tool by its name and arguments: the text it answers, or why it failed.
pub async fn answer<F, Fut>(message: &Value, listed: &Value, call: F) -> Option<Value>
where
    F: FnOnce(String, Value) -> Fut,
    Fut: Future<Output = Result<String, String>>,
{
    let id = message.get("id")?.clone();
    let method = message["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOL),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": listed }),
        "tools/call" => {
            let name = message["params"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let args = message["params"]["arguments"].clone();
            match call(name, args).await {
                Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
                Err(cause) => {
                    json!({ "content": [{ "type": "text", "text": cause }], "isError": true })
                }
            }
        }
        other => {
            return Some(json!({
                "jsonrpc": "2.0", "id": id,
                "error": { "code": -32601, "message": format!("no method {other}") },
            }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// The board, as one job or one chat turn reaches it.
#[derive(Debug, Clone)]
pub struct ToolBoard {
    /// The board's API root, `…/api/v1`.
    api: String,
    reach: Reach,
    token: String,
    http: reqwest::Client,
}

/// The variables a chat turn's MCP config sets; a job's are `THRUM_JOB_ID` and
/// `THRUM_JOB_TOKEN`. Both name the board with `THRUM_SERVER`.
pub const CHAT_ORG_VAR: &str = "THRUM_CHAT_ORG";
pub const CHAT_TOKEN_VAR: &str = "THRUM_CHAT_TOKEN";

impl ToolBoard {
    pub fn new(server: &str, reach: Reach, token: &str) -> ToolBoard {
        ToolBoard {
            api: format!("{}/api/v1", server.trim_end_matches('/')),
            reach,
            token: token.to_owned(),
            http: reqwest::Client::builder()
                .user_agent("thrum-runner mcp")
                .build()
                .expect("a plain HTTP client builds"),
        }
    }

    /// From the variables the runner set in the job's or the chat turn's MCP config.
    pub fn from_env() -> anyhow::Result<ToolBoard> {
        let var = |name: &str| {
            std::env::var(name)
                .map_err(|_| anyhow::anyhow!("{name} is not set for thrum's MCP server"))
        };
        let server = var("THRUM_SERVER")?;
        if std::env::var_os(CHAT_TOKEN_VAR).is_some() {
            return Ok(ToolBoard::new(
                &server,
                Reach::Chat(var(CHAT_ORG_VAR)?),
                &var(CHAT_TOKEN_VAR)?,
            ));
        }
        Ok(ToolBoard::new(
            &server,
            Reach::Job(var("THRUM_JOB_ID")?),
            &var("THRUM_JOB_TOKEN")?,
        ))
    }

    /// The board call tool `name` makes with `args`: its URL and query, or why there is none.
    pub fn request(
        &self,
        name: &str,
        args: &Value,
    ) -> Result<(String, Vec<(String, String)>), String> {
        let text = |key: &str| args[key].as_str().map(str::trim).filter(|s| !s.is_empty());
        let api = &self.api;
        let at = match &self.reach {
            Reach::Job(job) => format!("{api}/runner/jobs/{job}"),
            Reach::Chat(_) => api.clone(),
        };
        match (name, &self.reach) {
            (SEARCH, reach) => {
                let query = text("query").ok_or("search_items needs a query")?;
                let path = match reach {
                    Reach::Job(_) => format!("{at}/search"),
                    Reach::Chat(org) => format!("{at}/orgs/{}/search", urlencoding_key(org)),
                };
                Ok((path, vec![("q".to_owned(), query.to_owned())]))
            }
            (READ, _) => {
                let key = text("key").ok_or("read_item needs a key")?;
                Ok((format!("{at}/items/{}", urlencoding_key(key)), Vec::new()))
            }
            (DECISIONS, Reach::Job(_)) => Ok((
                format!("{at}/decisions"),
                text("query")
                    .map(|q| vec![("q".to_owned(), q.to_owned())])
                    .unwrap_or_default(),
            )),
            (other, _) => Err(format!("no tool {other}")),
        }
    }

    /// Run tool `name` with `args`: one board call, its answer as text.
    pub async fn call(&self, name: &str, args: &Value) -> Result<String, String> {
        let (url, query) = self.request(name, args)?;
        let mut request = self.http.get(url);
        if !query.is_empty() {
            request = request.query(&query);
        }
        let response = request
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| format!("the board could not be reached: {}", e.without_url()))?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            let said: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            return Err(format!(
                "the board answered {status}: {}",
                said["message"].as_str().unwrap_or(&body)
            ));
        }
        let value: Value = serde_json::from_str(&body).unwrap_or(Value::String(body));
        Ok(serde_json::to_string_pretty(&value).unwrap_or_default())
    }

    pub fn reach(&self) -> &Reach {
        &self.reach
    }
}

/// An item key as a path segment: letters, digits, `-` and `.` pass, anything else is refused
/// by the board as an unknown item.
fn urlencoding_key(key: &str) -> String {
    key.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.')
        .collect()
}

/// Serve the board's tools on standard input and output until the input ends.
pub async fn serve(board: ToolBoard) -> anyhow::Result<()> {
    let listed = tools(board.reach());
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(message) => {
                let board = board.clone();
                answer(&message, &listed, |name, args| async move {
                    board.call(&name, &args).await
                })
                .await
            }
            Err(e) => Some(json!({
                "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": format!("not JSON: {e}") },
            })),
        };
        if let Some(reply) = reply {
            out.write_all(format!("{reply}\n").as_bytes()).await?;
            out.flush().await?;
        }
    }
    Ok(())
}

/// The job's MCP config for Claude Code: this runner's own binary as the `thrum` server, with
/// the board, the job and its token in its environment.
pub fn config(runner: &str, server: &str, job: &str, token: &str) -> Value {
    server_config(
        runner,
        json!({ "THRUM_SERVER": server, "THRUM_JOB_ID": job, "THRUM_JOB_TOKEN": token }),
    )
}

/// A chat turn's MCP config: the same server, with the board, the chat's org and the
/// chat token in its environment.
pub fn chat_config(runner: &str, server: &str, org: &str, token: &str) -> Value {
    server_config(
        runner,
        json!({ "THRUM_SERVER": server, CHAT_ORG_VAR: org, CHAT_TOKEN_VAR: token }),
    )
}

fn server_config(runner: &str, env: Value) -> Value {
    json!({
        "mcpServers": {
            SERVER: { "type": "stdio", "command": runner, "args": ["mcp"], "env": env }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn reply(message: Value) -> Option<Value> {
        answer(
            &message,
            &tools(&Reach::Job("j".to_owned())),
            |name, args| async move {
                match name.as_str() {
                    SEARCH => Ok(format!("found {}", args["query"].as_str().unwrap_or("?"))),
                    _ => Err(format!("no tool {name}")),
                }
            },
        )
        .await
    }

    #[tokio::test]
    async fn it_speaks_mcp() {
        let init = reply(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                                 "params": { "protocolVersion": "2025-03-26" } }))
        .await
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "thrum");
        assert!(init["result"]["capabilities"]["tools"].is_object());
        // A notification gets no answer.
        assert!(
            reply(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
                .await
                .is_none()
        );
        let list = reply(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
            .await
            .unwrap();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, [SEARCH, READ, DECISIONS]);
        let called = reply(json!({ "jsonrpc": "2.0", "id": "a", "method": "tools/call",
            "params": { "name": SEARCH, "arguments": { "query": "print" } } }))
        .await
        .unwrap();
        assert_eq!(called["id"], "a");
        assert_eq!(called["result"]["content"][0]["text"], "found print");
        assert!(called["result"].get("isError").is_none());
        let failed = reply(json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "drop_table", "arguments": {} } }))
        .await
        .unwrap();
        assert_eq!(failed["result"]["isError"], true);
        let unknown = reply(json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" }))
            .await
            .unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
    }

    #[test]
    fn the_config_starts_this_runner_with_the_jobs_token() {
        let c = config("/usr/bin/thrum-runner", "https://board", "j-1", "t-1");
        let s = &c["mcpServers"]["thrum"];
        assert_eq!(s["command"], "/usr/bin/thrum-runner");
        assert_eq!(s["args"], json!(["mcp"]));
        assert_eq!(s["env"]["THRUM_JOB_TOKEN"], "t-1");
        assert_eq!(
            allowed_tools(),
            [
                "mcp__thrum__search_items",
                "mcp__thrum__read_item",
                "mcp__thrum__list_decisions"
            ]
        );
        assert_eq!(urlencoding_key("AC-1.2/../x"), "AC-1.2..x");
    }

    fn names(listed: &Value) -> Vec<String> {
        listed
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_chat_turn_searches_and_reads_through_the_persons_endpoints() {
        let c = chat_config("/usr/bin/thrum-runner", "https://board", "AC", "chat-t");
        let s = &c["mcpServers"]["thrum"];
        assert_eq!(s["args"], json!(["mcp"]));
        assert_eq!(
            s["env"],
            json!({ "THRUM_SERVER": "https://board", "THRUM_CHAT_ORG": "AC", "THRUM_CHAT_TOKEN": "chat-t" })
        );
        assert_eq!(
            names(&tools(&Reach::Chat("AC".to_owned()))),
            [SEARCH, READ],
            "no decisions: staff's, and a job's endpoint"
        );
        assert_eq!(
            names(&tools(&Reach::Job("j".to_owned()))),
            [SEARCH, READ, DECISIONS]
        );
        assert_eq!(
            CHAT_TOOLS.map(|t| t.strip_prefix("mcp__thrum__").unwrap()),
            [SEARCH, READ]
        );

        let chat = ToolBoard::new("https://board/", Reach::Chat("AC".to_owned()), "chat-t");
        assert_eq!(
            chat.request(SEARCH, &json!({ "query": " refunds are late " })),
            Ok((
                "https://board/api/v1/orgs/AC/search".to_owned(),
                vec![("q".to_owned(), "refunds are late".to_owned())]
            ))
        );
        assert_eq!(
            chat.request(READ, &json!({ "key": "AC-12" })),
            Ok(("https://board/api/v1/items/AC-12".to_owned(), Vec::new()))
        );
        assert_eq!(
            chat.request(DECISIONS, &json!({})),
            Err("no tool list_decisions".to_owned())
        );
        assert_eq!(
            chat.request(SEARCH, &json!({})),
            Err("search_items needs a query".to_owned())
        );
        let job = ToolBoard::new("https://board", Reach::Job("j-1".to_owned()), "t");
        assert_eq!(
            job.request(SEARCH, &json!({ "query": "x" })).unwrap().0,
            "https://board/api/v1/runner/jobs/j-1/search"
        );
        assert_eq!(
            job.request(READ, &json!({ "key": "AC-1" })).unwrap().0,
            "https://board/api/v1/runner/jobs/j-1/items/AC-1"
        );
        assert_eq!(
            job.request(DECISIONS, &json!({ "query": "layout" })),
            Ok((
                "https://board/api/v1/runner/jobs/j-1/decisions".to_owned(),
                vec![("q".to_owned(), "layout".to_owned())]
            ))
        );
    }
}
