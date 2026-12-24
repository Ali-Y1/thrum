//! `/mcp`: the board as a remote MCP server, for a person's own agent (Claude Code, claude.ai)
//! with nothing installed. The client signs in by OAuth (`routes/oauth.rs`) and holds an `mcp`
//! session; every tool is calls of docs/api.md made with that session, through the board's own
//! router, so it sees, files and is refused exactly as its person would be in the app.
//!
//! - **The transport** is MCP's streamable HTTP without a stream: each `POST` carries JSON-RPC
//!   messages and its answer is JSON; a `POST` of notifications only is 202. The board keeps no
//!   MCP session: every call stands alone.
//! - **The tools** are in [`tools`]: the work a person does on items, staff's acts included.

mod tools;

use axum::Json;
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::AppState;
use crate::http::extract::{bearer, board_url};
use crate::identity::secrets::token_hash;
use tools::{Caller, Out};

/// The most a `POST /mcp` may carry: files travel in it as base64.
pub const BODY_LIMIT: usize = 8 * 1024 * 1024;

/// The protocol versions the board speaks, newest first; a client asking for another gets the
/// newest.
const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The answer to one JSON-RPC message, or `None` for a notification or a response.
async fn answer(caller: &Caller<'_>, message: &Value) -> Option<Value> {
    let id = message.get("id")?.clone();
    let Some(method) = message["method"].as_str() else {
        // A response to something the board never asks.
        return None;
    };
    let result = match method {
        "initialize" => {
            let asked = message["params"]["protocolVersion"].as_str();
            let version = PROTOCOLS
                .into_iter()
                .find(|v| Some(*v) == asked)
                .unwrap_or(PROTOCOLS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "thrum", "version": env!("CARGO_PKG_VERSION") },
                "instructions": tools::INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools::tools() }),
        "tools/call" => {
            let name = message["params"]["name"].as_str().unwrap_or_default();
            let args = &message["params"]["arguments"];
            match caller.call(name, args).await {
                Ok(Out::Json(value)) => {
                    json!({ "content": [{ "type": "text", "text": value.to_string() }] })
                }
                Ok(Out::Blocks(blocks)) => json!({ "content": blocks }),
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

/// 401 with where to sign in (RFC 9728 section 5.1).
fn sign_in_first(base: &str) -> Response {
    let challenge =
        format!("Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource\"");
    let mut response = crate::error::AppError::unauthenticated().into_response();
    if let Ok(value) = HeaderValue::from_str(&challenge) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

fn rpc_error(code: i64, message: &str) -> Response {
    let body =
        json!({ "jsonrpc": "2.0", "id": null, "error": { "code": code, "message": message } });
    (StatusCode::BAD_REQUEST, Json(body)).into_response()
}

/// `POST /mcp`: JSON-RPC messages from an MCP client holding an `mcp` session.
pub async fn post(State(state): State<AppState>, request: Request<Body>) -> Response {
    let (parts, body) = request.into_parts();
    let headers = parts.headers;
    let connect = parts
        .extensions
        .get::<ConnectInfo<std::net::SocketAddr>>()
        .cloned();
    let Ok(body) = axum::body::to_bytes(body, BODY_LIMIT).await else {
        return rpc_error(-32600, "the request is too large or was cut off");
    };
    let base = board_url(&headers, &state.config);
    // A page elsewhere must not drive it through a browser (DNS rebinding included).
    if let Some(origin) = headers.get(header::ORIGIN) {
        if origin.to_str().ok() != Some(base.as_str()) {
            let refused = crate::error::AppError::forbidden("this request came from another site");
            return refused.into_response();
        }
    }
    let Some(token) = bearer(&headers) else {
        return sign_in_first(&base);
    };
    let found = match state.db.acquire().await {
        Ok(mut conn) => {
            crate::oauth::session_kind(&mut conn, &state.config, &token_hash(token)).await
        }
        Err(e) => Err(e),
    };
    match found.map_err(crate::error::AppError::from) {
        Ok(Some(kind)) if kind == "mcp" => {}
        Ok(_) => return sign_in_first(&base),
        Err(e) => return e.into_response(),
    }
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return rpc_error(-32700, "not JSON");
    };
    let mut passed = HeaderMap::new();
    for name in [
        Some(header::USER_AGENT.as_str()),
        state.config.client_ip_header.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(value) = headers.get(name) {
            if let Ok(name) = header::HeaderName::from_bytes(name.as_bytes()) {
                passed.insert(name, value.clone());
            }
        }
    }
    let caller = Caller {
        state: &state,
        token,
        headers: passed,
        connect,
    };
    let answered = match &message {
        Value::Array(batch) => {
            let mut answers = Vec::new();
            for message in batch {
                answers.extend(answer(&caller, message).await);
            }
            (!answers.is_empty()).then_some(Value::Array(answers))
        }
        Value::Object(_) => answer(&caller, &message).await,
        _ => return rpc_error(-32600, "a JSON-RPC message is an object"),
    };
    match answered {
        Some(answered) => Json(answered).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// `GET /mcp` would open a stream of the server's own messages; the board sends none.
pub async fn no_stream() -> Response {
    let mut response = StatusCode::METHOD_NOT_ALLOWED.into_response();
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("POST"));
    response
}
