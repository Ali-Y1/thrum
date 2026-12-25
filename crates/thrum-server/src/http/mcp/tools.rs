//! The tools `/mcp` lists, and each as calls of docs/api.md made as the caller. They are the work a
//! person does on items, as the app and `thrumctl` do it:
//!
//! - **Reading**, for everyone: [`LIST_ORGS`], [`SEARCH`], [`LIST_ITEMS`], [`READ`],
//!   [`READ_ARTIFACT`], [`READ_FILE`], [`RELATED`], [`DECISIONS`].
//! - **Filing and talking**, for whom the workflow lets: [`CREATE`], [`COMMENT`], [`FOLLOW_UP`],
//!   with files.
//! - **Staff's acts on an item**: approving, moving, sending back, running and skipping
//!   stations, answering decisions, triage (priority, labels, space, project, duplicate),
//!   contract, epics, blockers, parts, thinking and the sort. Each is the person's own,
//!   recorded as theirs; the client is told to make one only when its person asks.
//!
//! Not here, by decision: claiming and answering a station's job
//! (its job token and the org secrets in its `env` would enter the agent's context, so they stay
//! in `thrumctl claim`, which writes them to files), the org's settings (workflow, stations,
//! lessons, context, secrets, connections, routines, sort and chat files, tuning: the app's
//! forms and `thrumctl`), the board chat (the client is a chat already) and the account.

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, header};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use tower::ServiceExt;

use crate::AppState;
use crate::http::extract::ViaMcp;

pub const LIST_ORGS: &str = "list_orgs";
pub const SEARCH: &str = "search_items";
pub const LIST_ITEMS: &str = "list_items";
pub const READ: &str = "read_item";
pub const READ_ARTIFACT: &str = "read_artifact";
pub const READ_FILE: &str = "read_file";
pub const RELATED: &str = "related_items";
pub const DECISIONS: &str = "list_decisions";
pub const CREATE: &str = "create_item";
pub const COMMENT: &str = "comment";
pub const FOLLOW_UP: &str = "file_follow_up";
pub const APPROVE: &str = "approve";
pub const MOVE: &str = "move_item";
pub const SEND_BACK: &str = "send_back";
pub const RUN: &str = "run_station";
pub const SKIP: &str = "skip_station";
pub const DECIDE: &str = "answer_decision";
pub const PRIORITY: &str = "set_priority";
pub const LABELS: &str = "change_labels";
pub const SPACE: &str = "set_space";
pub const PROJECT: &str = "set_project";
pub const DUPLICATE: &str = "mark_duplicate";
pub const CONTRACT: &str = "edit_contract";
pub const EPIC: &str = "set_epic";
pub const LEAVE_EPIC: &str = "remove_from_epic";
pub const BLOCK: &str = "block";
pub const UNBLOCK: &str = "unblock";
pub const SPLIT: &str = "split_item";
pub const THINKING: &str = "set_thinking";
pub const SORT: &str = "sort_item";

/// What the client is told once, at `initialize`.
pub const INSTRUCTIONS: &str = "thrum is the team's task board. Items (bugs, features, tasks, \
    and epics over them) move through Plan, Spec, Build, Review, Test, Ship and Close; a \
    station (triage, plan, spec, build, review, ...) runs on each move and writes an artifact. \
    Search before you file: search_items finds an item that says the same in other words, and a \
    comment on it is better than a duplicate. Keys look like AC-12. You act as the person who \
    connected you, and see only what they may see. The tools marked staff only are the person's \
    own decisions, recorded as theirs: call one only when the person asked for it in this \
    conversation, never on your own judgment, and show them what they decide on first \
    (read_item; read_artifact for a plan or a spec). list_items with waiting_for_me lists what \
    waits for the person.";

/// What a tool's arguments may hold for an org: its key.
const ORG: &str = "The org's key, e.g. AC. Needed only when the person belongs to more than one.";
const KEY: &str = "The item's key, e.g. AC-12.";
const STATION: &str = "A station: triage, plan, spec, build, check, review, verify, release or \
    close; read_item's column_stations lists those of its column.";
const REASON: &str = "Why, in the person's words; kept on the timeline.";
/// What the tools that act for staff add to their description.
const PERSON_ONLY: &str = " Staff only, and only when the person asks for it: it is their \
    decision, recorded as theirs.";

/// The most files a call may carry, as a message takes.
const MAX_FILES: usize = 10;

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

fn key_only() -> Value {
    schema(
        json!({ "key": { "type": "string", "description": KEY } }),
        &["key"],
    )
}

fn files_schema() -> Value {
    json!({
        "type": "array",
        "maxItems": MAX_FILES,
        "description": "Files to attach: pictures (png, jpeg, gif, webp), PDF or plain text, \
            each as base64; together at most about 5 MB in one call.",
        "items": {
            "type": "object",
            "properties": {
                "name": { "type": "string", "description": "e.g. screenshot.png" },
                "data": { "type": "string", "description": "The bytes, base64." },
                "media_type": { "type": "string", "description": "Left out: by the name's \
                    extension." },
            },
            "required": ["name", "data"],
        },
    })
}

fn tool(name: &str, description: &str, input: Value, reads: bool) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input,
        "annotations": { "readOnlyHint": reads },
    })
}

/// A tool that acts for staff: its description ends with [`PERSON_ONLY`].
fn staff_tool(name: &str, description: &str, input: Value) -> Value {
    tool(name, &format!("{description}{PERSON_ONLY}"), input, false)
}

/// What `tools/list` answers.
pub fn tools() -> Value {
    json!([
        tool(
            LIST_ORGS,
            "The orgs the person belongs to, with their role in each, each org's \
            projects (by slug) and, for staff, its spaces (by name).",
            schema(json!({}), &[]),
            true
        ),
        tool(
            SEARCH,
            "Search an org's items like a text you write (a problem, a fix, an \
            identifier such as AC-12), by meaning and by words, best first. Do this before \
            filing an item.",
            schema(
                json!({
                    "query": { "type": "string", "description": "What to look for." },
                    "org": { "type": "string", "description": ORG },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20 },
                }),
                &["query"]
            ),
            true
        ),
        tool(
            LIST_ITEMS,
            "An org's items with filters, for staff most urgent first, else newest \
            first.",
            schema(
                json!({
                    "org": { "type": "string", "description": ORG },
                    "waiting_for_me": { "type": "boolean", "description": "Only what waits for the \
                        person: an approval, a decision, a test, an answer." },
                    "state": { "type": "string", "description": "A column: plan, spec, build, \
                        review, test, ship or close." },
                    "project": { "type": "string", "description": "A project's slug." },
                    "epic": { "type": "string", "description": "An epic's key: its members; none: \
                        the items in no epic." },
                    "kind": { "type": "string", "enum": ["bug", "feature", "task", "epic"] },
                    "label": { "type": "string", "description": "Comma-separated; all of them." },
                    "priority": { "type": "string", "description": "Comma-separated; any of them." },
                    "q": { "type": "string", "description": "Words, each in the key, title or body." },
                    "sort": { "type": "string", "enum": ["priority", "newest", "oldest", "updated",
                        "key"] },
                }),
                &[]
            ),
            true
        ),
        tool(
            READ,
            "Read an item by its key: its state, report, contract, stations (each \
            latest artifact's summary and id), the moves the person may make, decisions, \
            timeline and conversation.",
            key_only(),
            true
        ),
        tool(
            READ_ARTIFACT,
            "Read what a station's run wrote in full (a plan, a spec, a review \
            and its findings), by an artifact_id read_item lists under stations.",
            schema(
                json!({
                    "id": { "type": "string", "description": "The artifact's id." },
                }),
                &["id"]
            ),
            true
        ),
        tool(
            READ_FILE,
            "Look at a file: one of a message in an item's conversation (key, \
            message, n), or one of an artifact (artifact, name). Pictures come back as images.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "message": { "type": "integer", "description": "The message's id." },
                    "n": { "type": "integer", "minimum": 0, "description": "Which of its files, \
                        from 0." },
                    "artifact": { "type": "string", "description": "An artifact's id." },
                    "name": { "type": "string", "description": "The artifact file's name." },
                }),
                &[]
            ),
            true
        ),
        tool(
            RELATED,
            "The items like this one, as its stations get them, best first. Staff \
            only.",
            key_only(),
            true
        ),
        tool(
            DECISIONS,
            "What the org's stations ask staff to choose, newest first, with their \
            item. Staff only.",
            schema(
                json!({
                    "org": { "type": "string", "description": ORG },
                    "status": { "type": "string", "enum": ["open", "answered", "dropped"],
                        "description": "open when left out." },
                }),
                &[]
            ),
            true
        ),
        tool(
            CREATE,
            "File a new item on the board; its intake starts as when filed in the app. \
            Search first. An epic is a goal over items of one project (its body says what done \
            means). space, priority and labels are for staff only; a reporter's item is their \
            space's.",
            schema(
                json!({
                    "org": { "type": "string", "description": ORG },
                    "kind": { "type": "string", "enum": ["bug", "feature", "task", "epic"] },
                    "title": { "type": "string" },
                    "body": { "type": "string", "description": "What happens, what should, how to \
                        see it; Markdown." },
                    "project": { "type": "string", "description": "A project's slug; needed when \
                        the org has more than one." },
                    "space": { "type": "string", "description": "The space it is filed for, by \
                        name; internal or left out: an internal item." },
                    "priority": { "type": "string", "enum": ["urgent", "high", "normal", "low"] },
                    "labels": { "type": "array", "items": { "type": "string" } },
                    "context": { "type": "object", "additionalProperties": { "type": "string" },
                        "description": "Facts as name and value, e.g. {\"version\": \"1.4.2\"}." },
                    "files": files_schema(),
                }),
                &["kind", "title", "body"]
            ),
            false
        ),
        tool(
            COMMENT,
            "Write in an item's conversation, as the person, with files.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "body": { "type": "string", "description": "Markdown, at most 8,000 characters." },
                    "files": files_schema(),
                }),
                &["key"]
            ),
            false
        ),
        tool(
            FOLLOW_UP,
            "Report a problem with an item that shipped or closed as done: a new bug \
            that follows it up, in its project and space.",
            schema(
                json!({
                    "key": { "type": "string", "description": "The shipped item's key." },
                    "title": { "type": "string" },
                    "body": { "type": "string" },
                    "context": { "type": "object", "additionalProperties": { "type": "string" } },
                    "files": files_schema(),
                }),
                &["key", "title"]
            ),
            false
        ),
        staff_tool(
            APPROVE,
            "Approve what the item waits for, its plan or its spec: the next \
            station starts. Refused while the plan or spec has not passed or a decision it asked \
            is open.",
            key_only()
        ),
        staff_tool(
            MOVE,
            "Move an item to another column, as read_item's moves allow: accept a \
            review or a test, fail a test back, ship, close as done or as won't do, go back; an \
            epic closes as won't do or opens again. A move whose reason is true needs one; it \
            becomes the next station's feedback.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "to": { "type": "string", "description": "plan, spec, build, review, test, \
                        ship or close; for an epic close or open." },
                    "reason": { "type": "string", "description": REASON },
                }),
                &["key", "to"]
            )
        ),
        staff_tool(
            SEND_BACK,
            "Send a station's output back with what should change: it runs \
            again with that feedback.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "station": { "type": "string", "description": STATION },
                    "feedback": { "type": "string", "description": "What should change." },
                }),
                &["key", "station", "feedback"]
            )
        ),
        staff_tool(
            RUN,
            "Run a station of the item's column again where it stands, with no \
            feedback.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "station": { "type": "string", "description": STATION },
                }),
                &["key", "station"]
            )
        ),
        staff_tool(
            SKIP,
            "Skip a station that holds the item (it did not pass, or expired): the \
            column's next station starts.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "station": { "type": "string", "description": STATION },
                    "reason": { "type": "string", "description": REASON },
                }),
                &["key", "station", "reason"]
            )
        ),
        staff_tool(
            DECIDE,
            "Answer a decision a station asked on the item (read_item and \
            list_decisions list them): the option the person chose, or their own answer when the \
            decision allows one. The last open one of a held run runs its station again.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "decision": { "type": "string", "description": "The decision's key (e.g. \
                        adr-1) or the start of its id." },
                    "choice": { "type": "integer", "minimum": 1, "description": "The option, \
                        counted from 1 in the order listed." },
                    "other": { "type": "string", "description": "The person's own answer, instead \
                        of choice." },
                    "note": { "type": "string", "description": "Why, in the person's words." },
                    "lesson": { "type": "boolean", "description": "Propose it as a lesson for \
                        future items; only when the person wants that." },
                }),
                &["key", "decision"]
            )
        ),
        staff_tool(
            PRIORITY,
            "Set how soon an item is worked on: the board lists it in that \
            order and runners take its jobs in that order.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "priority": { "type": "string", "enum": ["urgent", "high", "normal", "low"] },
                    "reason": { "type": "string", "description": REASON },
                }),
                &["key", "priority"]
            )
        ),
        staff_tool(
            LABELS,
            "Add and remove an item's labels in one change.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "add": { "type": "array", "items": { "type": "string" } },
                    "remove": { "type": "array", "items": { "type": "string" } },
                }),
                &["key"]
            )
        ),
        staff_tool(
            SPACE,
            "Move an item (with its parts) to a space, whose reporters and testers \
            then see it, or make it internal.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "space": { "type": "string", "description": "The space's name, or internal." },
                    "reason": { "type": "string", "description": REASON },
                }),
                &["key", "space"]
            )
        ),
        staff_tool(
            PROJECT,
            "Move an item (with its parts) to another project of the org; \
            refused while a station runs on it.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "project": { "type": "string", "description": "The project's slug." },
                }),
                &["key", "project"]
            )
        ),
        staff_tool(
            DUPLICATE,
            "Rule an item a duplicate of another, as triage does: an open one \
            closes as won't do with the link; one closed as done follows the original up.",
            schema(
                json!({
                    "key": { "type": "string", "description": "The duplicate's key." },
                    "of": { "type": "string", "description": "The original's key." },
                }),
                &["key", "of"]
            )
        ),
        staff_tool(
            CONTRACT,
            "Replace what an item's contract says: its directive (what should \
            be true afterwards, what is out of scope), context (where it happens, with pointers) \
            or verification (how a tester proves it). A field left out keeps its text.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "directive": { "type": "string" },
                    "context": { "type": "string" },
                    "verification": { "type": "string" },
                }),
                &["key"]
            )
        ),
        staff_tool(
            EPIC,
            "Put an item in an epic; one in another epic moves only with a \
            reason.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "epic": { "type": "string", "description": "The epic's key." },
                    "reason": { "type": "string", "description": REASON },
                }),
                &["key", "epic"]
            )
        ),
        staff_tool(
            LEAVE_EPIC,
            "Take an item out of its epic.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "reason": { "type": "string", "description": REASON },
                }),
                &["key", "reason"]
            )
        ),
        staff_tool(
            BLOCK,
            "Make an item's build wait until another item gets somewhere, or a \
            part stack on another part of the same item.",
            schema(
                json!({
                    "key": { "type": "string", "description": "The item that waits." },
                    "blocker": { "type": "string", "description": "The item it waits for." },
                    "until": { "type": "string", "enum": ["stack", "merged", "verified", "released"],
                        "description": "stack: two parts of one item, it builds on the other's \
                        branch once that build passed." },
                }),
                &["key", "blocker", "until"]
            )
        ),
        staff_tool(
            UNBLOCK,
            "Drop the link that holds an item's build for another.",
            schema(
                json!({
                    "key": { "type": "string", "description": "The item that waits." },
                    "blocker": { "type": "string", "description": "The item it waits for." },
                    "reason": { "type": "string", "description": REASON },
                }),
                &["key", "blocker", "reason"]
            )
        ),
        staff_tool(
            SPLIT,
            "Split an item in Build into parts by hand (at least two the first \
            time), or add parts to one already split. The parts are keyed AC-11.1, AC-11.2 on.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "parts": { "type": "array", "items": {
                        "type": "object",
                        "properties": {
                            "title": { "type": "string" },
                            "repository": { "type": "string", "description": "owner/name, one of \
                                the project's." },
                            "tasks": { "type": "string", "description": "What this part does, \
                                Markdown." },
                            "after": { "type": "array", "description": "The parts it waits for, by \
                                number from 1: a bare number waits for its merge, or {part, wait: \
                                stack|merged}." },
                            "pull_request": { "type": "string", "description": "A pull request the \
                                item links that this part takes over." },
                        },
                        "required": ["title", "repository", "tasks"],
                    } },
                }),
                &["key", "parts"]
            )
        ),
        staff_tool(
            THINKING,
            "Choose the model and effort a station runs with on this item, not \
            capped by its step. null clears a half: the step's own, or what an artifact asked, \
            applies again.",
            schema(
                json!({
                    "key": { "type": "string", "description": KEY },
                    "station": { "type": "string", "description": STATION },
                    "model": { "type": ["string", "null"], "description": "haiku, sonnet, opus or a \
                        full model name." },
                    "effort": { "type": ["string", "null"], "enum": ["low", "medium", "high",
                        "xhigh", "max", null] },
                }),
                &["key", "station"]
            )
        ),
        staff_tool(
            SORT,
            "Sort the item now with the org's sort file: its type and module \
            labels, its priority after triage, and the model and effort of its reasoning \
            stations; what staff set by hand stays.",
            key_only()
        ),
    ])
}

/// A key or slug as a path segment: what a key holds passes, anything else is dropped and the
/// board finds nothing.
fn segment(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
        .collect()
}

/// The org a key belongs to: what comes before its dash.
fn org_of(key: &str) -> Result<String, String> {
    key.split_once('-')
        .map(|(org, _)| segment(org))
        .filter(|org| !org.is_empty())
        .ok_or_else(|| format!("{key:?} is not an item key like AC-12"))
}

/// `pairs` as a query string.
fn encoded(pairs: &[(&str, String)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args[key].as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn needs(args: &Value, tool: &str, key: &str) -> Result<String, String> {
    text(args, key)
        .map(str::to_owned)
        .ok_or_else(|| format!("{tool} needs {key}"))
}

/// The item key a tool names, as a path segment.
fn key_of(args: &Value, tool: &str) -> Result<String, String> {
    Ok(segment(&needs(args, tool, "key")?.to_uppercase()))
}

/// `args[field]` into `body` when given, as it is.
fn pass(body: &mut Map<String, Value>, args: &Value, fields: &[&str]) {
    for field in fields {
        if !args[*field].is_null() {
            body.insert((*field).to_owned(), args[*field].clone());
        }
    }
}

/// `reason` into `body` when given.
fn with_reason(mut body: Value, args: &Value) -> Value {
    if let Some(reason) = text(args, "reason") {
        body["reason"] = json!(reason);
    }
    body
}

/// The media type the board takes for `name`, by its extension.
fn media_type_of(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        _ => return None,
    })
}

/// A file a tool carries: its name, media type and bytes.
struct Upload {
    name: String,
    media_type: String,
    bytes: Vec<u8>,
}

/// The files of `args`, decoded; every problem at once.
fn uploads(args: &Value) -> Result<Vec<Upload>, String> {
    let Some(files) = args["files"].as_array() else {
        return match args["files"] {
            Value::Null => Ok(Vec::new()),
            _ => Err("files is a list".to_owned()),
        };
    };
    if files.len() > MAX_FILES {
        return Err(format!("at most {MAX_FILES} files"));
    }
    let mut problems = Vec::new();
    let mut found = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let Some(name) = text(file, "name") else {
            problems.push(format!("file {}: a name is needed", i + 1));
            continue;
        };
        let media_type = match text(file, "media_type").or_else(|| media_type_of(name)) {
            Some(m) => m.to_owned(),
            None => {
                problems.push(format!(
                    "{name}: pictures, PDFs and plain text can be attached; give media_type"
                ));
                continue;
            }
        };
        match file["data"].as_str().map(|d| STANDARD.decode(d.trim())) {
            Some(Ok(bytes)) if !bytes.is_empty() => found.push(Upload {
                name: name.to_owned(),
                media_type,
                bytes,
            }),
            Some(Ok(_)) => problems.push(format!("{name}: it is empty")),
            _ => problems.push(format!("{name}: data is not base64")),
        }
    }
    if problems.is_empty() {
        Ok(found)
    } else {
        Err(problems.join("\n"))
    }
}

/// What a tool answers: JSON, or content blocks of its own (a picture).
pub enum Out {
    Json(Value),
    Blocks(Vec<Value>),
}

impl From<Value> for Out {
    fn from(value: Value) -> Out {
        Out::Json(value)
    }
}

/// What the board answered a call: its status, media type and bytes.
struct Answered {
    status: axum::http::StatusCode,
    media_type: String,
    bytes: axum::body::Bytes,
}

/// The most a file the board serves may weigh, read back whole.
const READ_LIMIT: usize = 24 * 1024 * 1024;

/// One call of the board's API as the caller.
pub struct Caller<'a> {
    pub state: &'a AppState,
    pub token: &'a str,
    /// What the outer request said of where it came from, passed on so the board's records and
    /// throttles see the client, not itself.
    pub headers: HeaderMap,
    pub connect: Option<ConnectInfo<std::net::SocketAddr>>,
}

impl Caller<'_> {
    /// `method` on `path` (below `/api/v1`) with `body` of `media_type`, as the caller.
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Body,
        media_type: Option<&str>,
    ) -> Result<Answered, String> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token))
            .extension(ViaMcp);
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        if let Some(connect) = self.connect {
            request = request.extension(connect);
        }
        if let Some(media_type) = media_type {
            request = request.header(header::CONTENT_TYPE, media_type);
        }
        let request = request
            .body(body)
            .map_err(|e| format!("the request could not be made: {e}"))?;
        let response = super::super::router(self.state.clone())
            .oneshot(request)
            .await
            .unwrap_or_else(|never| match never {});
        let status = response.status();
        let media_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        let bytes = axum::body::to_bytes(response.into_body(), READ_LIMIT)
            .await
            .map_err(|e| format!("the board's answer could not be read: {e}"))?;
        if status.is_success() {
            return Ok(Answered {
                status,
                media_type,
                bytes,
            });
        }
        let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let mut said = format!(
            "the board answered {}: {}",
            status.as_u16(),
            value["message"].as_str().unwrap_or("no reason given")
        );
        for detail in value["details"].as_array().into_iter().flatten() {
            if let Some(detail) = detail.as_str() {
                said.push_str(&format!("\n- {detail}"));
            }
        }
        Err(said)
    }

    /// `method` on `path` with a JSON `body`: the JSON answer (`null` for none).
    async fn api(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let answered = match body {
            Some(body) => {
                let body = Body::from(body.to_string());
                self.send(method, path, body, Some("application/json"))
                    .await?
            }
            None => self.send(method, path, Body::empty(), None).await?,
        };
        if answered.status == axum::http::StatusCode::NO_CONTENT || answered.bytes.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&answered.bytes).unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> Result<Value, String> {
        self.api(Method::GET, path, None).await
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value, String> {
        self.api(Method::POST, path, Some(body)).await
    }

    async fn put(&self, path: &str, body: Value) -> Result<Value, String> {
        self.api(Method::PUT, path, Some(body)).await
    }

    /// Uploads the files of `args` to `org`, as the caller: their `FileRef`s, in order.
    async fn upload(&self, org: &str, args: &Value) -> Result<Vec<Value>, String> {
        let mut refs = Vec::new();
        for file in uploads(args)? {
            let query = encoded(&[("name", file.name.clone()), ("media_type", file.media_type)]);
            let answered = self
                .send(
                    Method::POST,
                    &format!("/orgs/{org}/files?{query}"),
                    Body::from(file.bytes),
                    Some("application/octet-stream"),
                )
                .await
                .map_err(|e| format!("{}: {e}", file.name))?;
            refs.push(serde_json::from_slice(&answered.bytes).unwrap_or(Value::Null));
        }
        Ok(refs)
    }

    /// The file at `path`, as a content block: a picture as an image, text as text, anything
    /// else (a PDF) as an embedded resource.
    async fn file(&self, path: &str, uri: String) -> Result<Out, String> {
        let answered = self.send(Method::GET, path, Body::empty(), None).await?;
        let media_type = answered
            .media_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let block = if media_type.starts_with("image/") {
            json!({ "type": "image", "data": STANDARD.encode(&answered.bytes),
                    "mimeType": media_type })
        } else if media_type.starts_with("text/") || media_type == "application/json" {
            json!({ "type": "text", "text": String::from_utf8_lossy(&answered.bytes) })
        } else {
            json!({ "type": "resource", "resource": { "uri": uri, "mimeType": media_type,
                    "blob": STANDARD.encode(&answered.bytes) } })
        };
        Ok(Out::Blocks(vec![block]))
    }

    /// The org a tool names, or the caller's only one.
    async fn org(&self, args: &Value) -> Result<String, String> {
        if let Some(org) = text(args, "org") {
            return Ok(segment(&org.to_uppercase()));
        }
        let orgs = self.get("/orgs").await?;
        let keys: Vec<&str> = orgs
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| o["key"].as_str())
            .collect();
        match keys.as_slice() {
            [only] => Ok(segment(only)),
            [] => Err("the person belongs to no org".to_owned()),
            many => Err(format!(
                "the person belongs to several orgs ({}): say which with org",
                many.join(", ")
            )),
        }
    }

    /// The id of `org`'s space called `name` (any case); `internal` is none.
    async fn space(&self, org: &str, name: &str) -> Result<Option<String>, String> {
        if name.eq_ignore_ascii_case("internal") {
            return Ok(None);
        }
        let spaces = self.get(&format!("/orgs/{org}/spaces")).await?;
        let all: Vec<&Value> = spaces.as_array().into_iter().flatten().collect();
        let found = all.iter().find(|s| {
            s["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        });
        match found {
            Some(s) => Ok(s["id"].as_str().map(str::to_owned)),
            None => {
                let names: Vec<&str> = all.iter().filter_map(|s| s["name"].as_str()).collect();
                Err(format!(
                    "{org} has no space {name:?}; its spaces: {}",
                    if names.is_empty() {
                        "none".to_owned()
                    } else {
                        names.join(", ")
                    }
                ))
            }
        }
    }

    /// Runs tool `name` with `args`.
    pub async fn call(&self, name: &str, args: &Value) -> Result<Out, String> {
        let out = match name {
            LIST_ORGS => {
                let mut orgs = self.get("/orgs").await?;
                for org in orgs.as_array_mut().into_iter().flatten() {
                    let key = segment(org["key"].as_str().unwrap_or_default());
                    let projects = self.get(&format!("/orgs/{key}/projects")).await?;
                    let projects: Vec<Value> = projects
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|p| json!({ "slug": p["slug"], "name": p["name"] }))
                        .collect();
                    org["projects"] = Value::Array(projects);
                    if org["role"] == "staff" {
                        let spaces = self.get(&format!("/orgs/{key}/spaces")).await?;
                        let names: Vec<Value> = spaces
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|s| s["name"].clone())
                            .collect();
                        org["spaces"] = Value::Array(names);
                    }
                }
                orgs
            }
            SEARCH => {
                let query = needs(args, name, "query")?;
                let org = self.org(args).await?;
                let mut pairs = vec![("q", query)];
                if let Some(limit) = args["limit"].as_u64() {
                    pairs.push(("limit", limit.to_string()));
                }
                self.get(&format!("/orgs/{org}/search?{}", encoded(&pairs)))
                    .await?
            }
            LIST_ITEMS => {
                let org = self.org(args).await?;
                let pairs: Vec<(&str, String)> = [
                    "state", "project", "epic", "kind", "label", "priority", "q", "sort",
                ]
                .into_iter()
                .filter_map(|filter| text(args, filter).map(|v| (filter, v.to_owned())))
                .collect();
                let mut items = self
                    .get(&format!("/orgs/{org}/items?{}", encoded(&pairs)))
                    .await?;
                if args["waiting_for_me"] == true {
                    if let Some(all) = items.as_array_mut() {
                        all.retain(|i| i["needs_you"] == true);
                    }
                }
                items
            }
            READ => {
                let key = key_of(args, name)?;
                let mut item = self.get(&format!("/items/{key}")).await?;
                let said = self.get(&format!("/items/{key}/messages")).await?;
                item["conversation"] = said["messages"].clone();
                item
            }
            READ_ARTIFACT => {
                let id = needs(args, name, "id")?;
                self.get(&format!("/artifacts/{}", segment(&id))).await?
            }
            READ_FILE => {
                if let Some(artifact) = text(args, "artifact") {
                    let file = needs(args, name, "name")?;
                    let path = format!(
                        "/artifacts/{}/files/{}",
                        segment(artifact),
                        url::form_urlencoded::byte_serialize(file.as_bytes()).collect::<String>()
                    );
                    let uri = format!("thrum://artifacts/{}/{file}", segment(artifact));
                    return self.file(&path, uri).await;
                }
                let key = key_of(args, name)?;
                let (Some(message), Some(n)) = (args["message"].as_i64(), args["n"].as_u64())
                else {
                    return Err(format!(
                        "{name} needs key, message and n, or artifact and name"
                    ));
                };
                let uri = format!("thrum://items/{key}/messages/{message}/{n}");
                return self
                    .file(&format!("/items/{key}/messages/{message}/files/{n}"), uri)
                    .await;
            }
            RELATED => {
                let key = key_of(args, name)?;
                self.get(&format!("/items/{key}/related")).await?
            }
            DECISIONS => {
                let org = self.org(args).await?;
                let status = text(args, "status").unwrap_or("open").to_owned();
                self.get(&format!(
                    "/orgs/{org}/decisions?{}",
                    encoded(&[("status", status)])
                ))
                .await?
            }
            CREATE => {
                let org = self.org(args).await?;
                let mut body = Map::new();
                for field in ["kind", "title", "body"] {
                    body.insert(field.to_owned(), json!(needs(args, name, field)?));
                }
                for field in ["project", "priority"] {
                    if let Some(value) = text(args, field) {
                        body.insert(field.to_owned(), json!(value));
                    }
                }
                pass(&mut body, args, &["labels", "context"]);
                if let Some(space) = text(args, "space") {
                    body.insert("space_id".to_owned(), json!(self.space(&org, space).await?));
                }
                let files = self.upload(&org, args).await?;
                if !files.is_empty() {
                    body.insert("files".to_owned(), json!(files));
                }
                self.post(&format!("/orgs/{org}/items"), Value::Object(body))
                    .await?
            }
            COMMENT => {
                let key = key_of(args, name)?;
                let mut body = Map::new();
                if let Some(said) = text(args, "body") {
                    body.insert("body".to_owned(), json!(said));
                }
                if body.is_empty() && args["files"].is_null() {
                    return Err(format!("{name} needs body or files"));
                }
                let files = self.upload(&org_of(&key)?, args).await?;
                if !files.is_empty() {
                    body.insert("files".to_owned(), json!(files));
                }
                self.post(&format!("/items/{key}/messages"), Value::Object(body))
                    .await?
            }
            FOLLOW_UP => {
                let key = key_of(args, name)?;
                let mut body = Map::new();
                body.insert("title".to_owned(), json!(needs(args, name, "title")?));
                if let Some(said) = text(args, "body") {
                    body.insert("body".to_owned(), json!(said));
                }
                pass(&mut body, args, &["context"]);
                let files = self.upload(&org_of(&key)?, args).await?;
                if !files.is_empty() {
                    body.insert("files".to_owned(), json!(files));
                }
                self.post(&format!("/items/{key}/follow-ups"), Value::Object(body))
                    .await?
            }
            APPROVE => {
                let key = key_of(args, name)?;
                let item = self.get(&format!("/items/{key}")).await?;
                let to = approval(&item, &key)?;
                self.post(&format!("/items/{key}/moves"), json!({ "to": to }))
                    .await?
            }
            MOVE => {
                let key = key_of(args, name)?;
                let body = json!({ "to": needs(args, name, "to")?.to_lowercase() });
                self.post(&format!("/items/{key}/moves"), with_reason(body, args))
                    .await?
            }
            SEND_BACK | RUN => {
                let key = key_of(args, name)?;
                let mut body = json!({ "station": needs(args, name, "station")?.to_lowercase() });
                if name == SEND_BACK {
                    body["feedback"] = json!(needs(args, name, "feedback")?);
                }
                self.post(&format!("/items/{key}/rerun"), body).await?
            }
            SKIP => {
                let key = key_of(args, name)?;
                let body = json!({
                    "station": needs(args, name, "station")?.to_lowercase(),
                    "reason": needs(args, name, "reason")?,
                });
                self.post(&format!("/items/{key}/skip"), body).await?
            }
            DECIDE => {
                let key = key_of(args, name)?;
                let asked = needs(args, name, "decision")?;
                let body = decision_answer(args)?;
                let item = self.get(&format!("/items/{key}")).await?;
                let id = decision_id(&item, &key, &asked)?;
                self.post(&format!("/items/{key}/decisions/{id}/answer"), body)
                    .await?
            }
            PRIORITY => {
                let key = key_of(args, name)?;
                let body = json!({ "priority": needs(args, name, "priority")?.to_lowercase() });
                self.put(&format!("/items/{key}/priority"), with_reason(body, args))
                    .await?
            }
            LABELS => {
                let key = key_of(args, name)?;
                let mut body = Map::new();
                pass(&mut body, args, &["add", "remove"]);
                if body.is_empty() {
                    return Err(format!("{name} needs add or remove"));
                }
                self.post(&format!("/items/{key}/labels"), Value::Object(body))
                    .await?
            }
            SPACE => {
                let key = key_of(args, name)?;
                let space = needs(args, name, "space")?;
                let id = self.space(&org_of(&key)?, &space).await?;
                let body = json!({ "space_id": id });
                self.put(&format!("/items/{key}/space"), with_reason(body, args))
                    .await?
            }
            PROJECT => {
                let key = key_of(args, name)?;
                let body = json!({ "project": needs(args, name, "project")? });
                self.api(Method::PATCH, &format!("/items/{key}"), Some(body))
                    .await?
            }
            DUPLICATE => {
                let key = key_of(args, name)?;
                let of = needs(args, name, "of")?.to_uppercase();
                self.put(&format!("/items/{key}/duplicate-of"), json!({ "of": of }))
                    .await?
            }
            CONTRACT => {
                let key = key_of(args, name)?;
                let item = self.get(&format!("/items/{key}")).await?;
                let body = contract(&item["contract"], args, &key)?;
                self.put(&format!("/items/{key}/contract"), body).await?
            }
            EPIC => {
                let key = key_of(args, name)?;
                let body = json!({ "epic": needs(args, name, "epic")?.to_uppercase() });
                self.put(&format!("/items/{key}/epic"), with_reason(body, args))
                    .await?
            }
            LEAVE_EPIC => {
                let key = key_of(args, name)?;
                let body = json!({ "reason": needs(args, name, "reason")? });
                self.api(Method::DELETE, &format!("/items/{key}/epic"), Some(body))
                    .await?
            }
            BLOCK => {
                let key = key_of(args, name)?;
                let body = json!({
                    "blocker": needs(args, name, "blocker")?.to_uppercase(),
                    "until": needs(args, name, "until")?.to_lowercase(),
                });
                self.post(&format!("/items/{key}/blockers"), body).await?
            }
            UNBLOCK => {
                let key = key_of(args, name)?;
                let body = json!({
                    "blocker": needs(args, name, "blocker")?.to_uppercase(),
                    "reason": needs(args, name, "reason")?,
                });
                self.post(&format!("/items/{key}/unblock"), body).await?
            }
            SPLIT => {
                let key = key_of(args, name)?;
                if !args["parts"].is_array() {
                    return Err(format!("{name} needs parts, a list"));
                }
                self.post(
                    &format!("/items/{key}/parts"),
                    json!({ "parts": args["parts"] }),
                )
                .await?
            }
            THINKING => {
                let key = key_of(args, name)?;
                let mut body = Map::new();
                body.insert(
                    "station".to_owned(),
                    json!(needs(args, name, "station")?.to_lowercase()),
                );
                // Left out keeps a half; null clears it.
                for field in ["model", "effort"] {
                    if let Some(value) = args.get(field) {
                        body.insert(field.to_owned(), value.clone());
                    }
                }
                if body.len() == 1 {
                    return Err(format!("{name} needs model or effort (null clears one)"));
                }
                self.put(&format!("/items/{key}/thinking"), Value::Object(body))
                    .await?
            }
            SORT => {
                let key = key_of(args, name)?;
                self.post(&format!("/items/{key}/sort"), json!({})).await?
            }
            other => return Err(format!("no tool {other}")),
        };
        Ok(out.into())
    }
}

/// The column approving `item` moves it to: the move that requires a passed plan or spec.
fn approval(item: &Value, key: &str) -> Result<String, String> {
    let waits = item["moves"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| m["requires"].as_array().is_some_and(|r| !r.is_empty()));
    let Some(m) = waits else {
        return Err(format!(
            "{key} waits for no approval in {}",
            item["state"].as_str().unwrap_or("its column")
        ));
    };
    if m["ready"] != true {
        return Err(format!(
            "the {} of {key} has not passed yet: send it back or wait for it",
            m["requires"][0].as_str().unwrap_or("station")
        ));
    }
    Ok(m["to"].as_str().unwrap_or_default().to_owned())
}

/// The id of `item`'s decision named `asked`: its key or the start of its id, an open one first
/// when several match.
fn decision_id(item: &Value, key: &str, asked: &str) -> Result<String, String> {
    let found: Vec<&Value> = item["decisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["key"] == asked || d["id"].as_str().is_some_and(|u| u.starts_with(asked)))
        .collect();
    let open: Vec<&Value> = found
        .iter()
        .copied()
        .filter(|d| d["status"] == "open")
        .collect();
    let one = match (found.as_slice(), open.as_slice()) {
        ([], _) => return Err(format!("{key} has no decision {asked:?}")),
        ([one], _) | (_, [one]) => one,
        _ => {
            return Err(format!(
                "more than one decision of {key} matches {asked:?}: give more of its id"
            ));
        }
    };
    Ok(segment(one["id"].as_str().unwrap_or_default()))
}

/// What `answer_decision`'s arguments ask the board: exactly one of `choice` (from 1) and
/// `other`, with `note` and `lesson` when given.
fn decision_answer(args: &Value) -> Result<Value, String> {
    let mut body = match (args["choice"].as_u64(), text(args, "other")) {
        (Some(0), _) => return Err("choice counts from 1".to_owned()),
        (Some(n), None) => json!({ "choice": n - 1 }),
        (None, Some(other)) => json!({ "other": other }),
        _ => return Err("answer_decision needs exactly one of choice and other".to_owned()),
    };
    if let Some(note) = text(args, "note") {
        body["note"] = json!(note);
    }
    if args["lesson"] == true {
        body["lesson"] = json!(true);
    }
    Ok(body)
}

/// The contract `edit_contract` asks for: each field given, else the one `current` holds; an item
/// with no contract yet needs all three.
fn contract(current: &Value, args: &Value, key: &str) -> Result<Value, String> {
    let fields = ["directive", "context", "verification"];
    if fields.iter().all(|f| text(args, f).is_none()) {
        return Err(format!(
            "{CONTRACT} needs directive, context or verification"
        ));
    }
    let mut body = Map::new();
    let mut missing = Vec::new();
    for field in fields {
        match text(args, field).or_else(|| current[field].as_str()) {
            Some(value) => {
                body.insert(field.to_owned(), json!(value));
            }
            None => missing.push(field),
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "{key} has no contract yet: give {} too",
            missing.join(" and ")
        ));
    }
    Ok(Value::Object(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        tools()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn every_tool_has_a_name_a_description_an_object_schema_and_a_hint() {
        let listed = tools();
        for t in listed.as_array().unwrap() {
            assert!(
                t["description"].as_str().is_some_and(|d| d.len() > 20),
                "{t}"
            );
            assert_eq!(t["inputSchema"]["type"], "object", "{t}");
            let reads = t["annotations"]["readOnlyHint"].as_bool().expect("a hint");
            let staff = t["description"].as_str().unwrap().ends_with(PERSON_ONLY);
            assert!(!(reads && staff), "{t}");
            for required in t["inputSchema"]["required"].as_array().unwrap() {
                let field = required.as_str().unwrap();
                assert!(
                    t["inputSchema"]["properties"].get(field).is_some(),
                    "{field} of {t}"
                );
            }
        }
        let mut unique = names();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names().len());
    }

    #[test]
    fn a_segment_keeps_only_what_a_key_holds() {
        assert_eq!(segment("AC-1.2/../x?y"), "AC-1.2..xy");
        assert_eq!(segment("my_project"), "my_project");
        assert_eq!(org_of("AC-12.1"), Ok("AC".to_owned()));
        assert!(org_of("12").is_err());
    }

    #[test]
    fn approving_takes_the_move_that_requires_a_passed_station() {
        let item = json!({ "state": "plan", "moves": [
            { "to": "close", "requires": [], "ready": true },
            { "to": "spec", "requires": ["plan"], "ready": true },
        ]});
        assert_eq!(approval(&item, "AC-1"), Ok("spec".to_owned()));
        let early = json!({ "state": "spec", "moves": [
            { "to": "build", "requires": ["spec"], "ready": false },
        ]});
        assert_eq!(
            approval(&early, "AC-1"),
            Err("the spec of AC-1 has not passed yet: send it back or wait for it".to_owned())
        );
        let none = json!({ "state": "build", "moves": [] });
        assert_eq!(
            approval(&none, "AC-1"),
            Err("AC-1 waits for no approval in build".to_owned())
        );
    }

    #[test]
    fn a_decision_is_named_by_its_key_or_the_start_of_its_id() {
        let item = json!({ "decisions": [
            { "id": "aaaa-1", "key": "adr-1", "status": "answered" },
            { "id": "aaab-2", "key": "adr-1", "status": "open" },
            { "id": "aaac-3", "key": "adr-2", "status": "open" },
        ]});
        // Of several that match, the one open is meant.
        assert_eq!(decision_id(&item, "AC-1", "adr-1"), Ok("aaab-2".to_owned()));
        assert_eq!(decision_id(&item, "AC-1", "aaac"), Ok("aaac-3".to_owned()));
        assert_eq!(decision_id(&item, "AC-1", "aaaa"), Ok("aaaa-1".to_owned()));
        assert_eq!(
            decision_id(&item, "AC-1", "aaa"),
            Err("more than one decision of AC-1 matches \"aaa\": give more of its id".to_owned())
        );
        assert!(decision_id(&item, "AC-1", "adr-9").is_err());
    }

    #[test]
    fn an_answer_is_one_choice_from_one_or_an_answer_of_ones_own() {
        assert_eq!(
            decision_answer(&json!({ "choice": 2, "note": " why ", "lesson": true })),
            Ok(json!({ "choice": 1, "note": "why", "lesson": true }))
        );
        assert_eq!(
            decision_answer(&json!({ "other": "neither" })),
            Ok(json!({ "other": "neither" }))
        );
        assert!(decision_answer(&json!({ "choice": 0 })).is_err());
        assert!(decision_answer(&json!({ "choice": 1, "other": "x" })).is_err());
        assert!(decision_answer(&json!({})).is_err());
    }

    #[test]
    fn a_contract_keeps_what_is_not_given_and_a_first_one_needs_all() {
        let current = json!({ "directive": "d", "context": "c", "verification": "v" });
        assert_eq!(
            contract(&current, &json!({ "context": "new" }), "AC-1"),
            Ok(json!({ "directive": "d", "context": "new", "verification": "v" }))
        );
        assert_eq!(
            contract(&Value::Null, &json!({ "directive": "d" }), "AC-1"),
            Err("AC-1 has no contract yet: give context and verification too".to_owned())
        );
        assert!(contract(&current, &json!({}), "AC-1").is_err());
    }

    #[test]
    fn files_are_decoded_and_every_problem_is_said_at_once() {
        let ok = uploads(&json!({ "files": [
            { "name": "shot.PNG", "data": STANDARD.encode(b"png") },
            { "name": "notes", "media_type": "text/plain", "data": STANDARD.encode(b"hi") },
        ]}))
        .unwrap();
        assert_eq!(ok[0].media_type, "image/png");
        assert_eq!(ok[1].bytes, b"hi");
        let refused = uploads(&json!({ "files": [
            { "name": "a.exe", "data": "AA==" },
            { "name": "b.png", "data": "not base64!" },
            { "data": "AA==" },
        ]}))
        .err()
        .unwrap();
        assert_eq!(
            refused,
            "a.exe: pictures, PDFs and plain text can be attached; give media_type\n\
             b.png: data is not base64\nfile 3: a name is needed"
        );
        assert!(uploads(&json!({})).unwrap().is_empty());
    }
}
