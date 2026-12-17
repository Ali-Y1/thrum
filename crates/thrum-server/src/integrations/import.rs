//! A one-time import of Jira issues (plan step 7): each open issue becomes an item in the
//! state its Jira status means, with a link back and its key kept in the context. Imported
//! items are history: no station runs on them, and importing twice adds no item.
//!
//! The open pull requests of the project's repositories whose title carries the Jira key, as
//! the board's GitHub sync last read them, are linked to the item: work started
//! under Jira is on the item from the start. Importing again links the ones opened since.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::{Outcome as Ending, Standing, State};
use thrum_protocol::{ItemKind, LinkKind};
use uuid::Uuid;

use crate::board::engine;
use crate::board::marks::Priority;
use crate::db::{OrgRow, ProjectRow, text_of};
use crate::error::{AppError, AppResult};

/// One issue as Jira's REST API returns it (`/rest/api/3/search`), the fields thrum reads.
#[derive(Debug, Clone, Deserialize)]
pub struct JiraIssue {
    pub key: String,
    pub fields: JiraFields,
}

#[derive(Debug, Clone, Deserialize)]
pub struct JiraFields {
    pub summary: String,
    #[serde(default)]
    pub description: Option<Value>,
    #[serde(default)]
    pub issuetype: Option<Named>,
    pub status: JiraStatus,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub priority: Option<Named>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Named {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct JiraStatus {
    pub name: String,
    #[serde(default, rename = "statusCategory")]
    pub category: Option<StatusCategory>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StatusCategory {
    /// `new`, `indeterminate` or `done`.
    pub key: String,
}

/// A search result (`{"issues": [...]}`) or a bare array of issues.
pub fn parse_issues(text: &str) -> Result<Vec<JiraIssue>, String> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Doc {
        Search { issues: Vec<JiraIssue> },
        List(Vec<JiraIssue>),
    }
    match serde_json::from_str::<Doc>(text) {
        Ok(Doc::Search { issues } | Doc::List(issues)) => Ok(issues),
        Err(e) => Err(format!("not a Jira search result or list of issues: {e}")),
    }
}

/// Where a Jira status puts an item, or `None` for a finished issue that is not imported.
/// Common status names first, then the status category every Jira workflow sets.
pub fn state_of(status: &JiraStatus, include_done: bool) -> Option<Standing> {
    let by_name = match status.name.trim().to_lowercase().as_str() {
        // Known or not, nobody planned it here yet: the plan is what comes next.
        "triage" | "to do" | "tech tasks" | "backlog" | "selected for development" => {
            Some(Standing::open(State::Plan))
        }
        "in progress" => Some(Standing::open(State::Build)),
        "in review" | "code review" => Some(Standing::open(State::Review)),
        "dev done" => Some(Standing::open(State::Test)),
        "closed" | "won't do" | "rejected" | "duplicate" => {
            return include_done.then_some(Standing::closed(Ending::WontDo));
        }
        "done" | "fixed" | "production" | "released" => {
            return include_done.then_some(Standing::closed(Ending::Done));
        }
        _ => None,
    };
    by_name.or_else(|| match status.category.as_ref().map(|c| c.key.as_str()) {
        Some("indeterminate") => Some(Standing::open(State::Build)),
        Some("done") => include_done.then_some(Standing::closed(Ending::Done)),
        _ => Some(Standing::open(State::Plan)),
    })
}

pub fn kind_of(issue_type: Option<&Named>) -> ItemKind {
    match issue_type.map(|t| t.name.to_lowercase()).as_deref() {
        Some("bug") => ItemKind::Bug,
        Some("story" | "feature" | "epic" | "new feature" | "improvement") => ItemKind::Feature,
        _ => ItemKind::Task,
    }
}

/// Jira's rich text (Atlassian Document Format) as Markdown, or a plain string as is.
pub fn markdown_of(description: Option<&Value>) -> String {
    match description {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(doc) => {
            let mut out = String::new();
            blocks(doc, &mut out, 0);
            out.trim().to_owned()
        }
    }
}

fn children(node: &Value) -> &[Value] {
    node.get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn blocks(node: &Value, out: &mut String, depth: usize) {
    for child in children(node) {
        block(child, out, depth);
    }
}

fn block(node: &Value, out: &mut String, depth: usize) {
    let kind = node.get("type").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "paragraph" => {
            out.push_str(&inline(node));
            out.push_str("\n\n");
        }
        "heading" => {
            let level = node["attrs"]["level"].as_u64().unwrap_or(2).clamp(1, 6);
            out.push_str(&"#".repeat(usize::try_from(level).unwrap_or(2)));
            out.push(' ');
            out.push_str(&inline(node));
            out.push_str("\n\n");
        }
        "bulletList" | "orderedList" => {
            for (i, item) in children(node).iter().enumerate() {
                let marker = if kind == "orderedList" {
                    format!("{}. ", i + 1)
                } else {
                    "- ".to_owned()
                };
                let mut inner = String::new();
                blocks(item, &mut inner, depth + 1);
                let indent = "  ".repeat(depth);
                for (n, line) in inner
                    .trim_end()
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .enumerate()
                {
                    let lead = if n == 0 { marker.as_str() } else { "  " };
                    out.push_str(&format!("{indent}{lead}{}\n", line.trim_start()));
                }
            }
            out.push('\n');
        }
        "codeBlock" => {
            let lang = node["attrs"]["language"].as_str().unwrap_or_default();
            out.push_str(&format!("```{lang}\n{}\n```\n\n", inline(node)));
        }
        "blockquote" => {
            let mut inner = String::new();
            blocks(node, &mut inner, depth);
            for line in inner.trim_end().lines() {
                out.push_str(&format!("> {line}\n"));
            }
            out.push('\n');
        }
        "rule" => out.push_str("---\n\n"),
        "mediaSingle" | "mediaGroup" | "media" => out.push_str("[attachment in Jira]\n\n"),
        _ => {
            if children(node).is_empty() {
                let text = inline(node);
                if !text.is_empty() {
                    out.push_str(&text);
                    out.push_str("\n\n");
                }
            } else {
                blocks(node, out, depth);
            }
        }
    }
}

fn inline(node: &Value) -> String {
    let mut out = String::new();
    for child in children(node) {
        match child
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "text" => {
                let text = child["text"].as_str().unwrap_or_default();
                let marks: Vec<&str> = child["marks"]
                    .as_array()
                    .map(|m| m.iter().filter_map(|m| m["type"].as_str()).collect())
                    .unwrap_or_default();
                let href = child["marks"]
                    .as_array()
                    .and_then(|m| m.iter().find(|m| m["type"] == "link"))
                    .and_then(|m| m["attrs"]["href"].as_str());
                let mut t = text.to_owned();
                if marks.contains(&"code") {
                    t = format!("`{t}`");
                }
                if marks.contains(&"strong") {
                    t = format!("**{t}**");
                }
                if let Some(href) = href {
                    t = format!("[{t}]({href})");
                }
                out.push_str(&t);
            }
            "hardBreak" => out.push('\n'),
            "mention" => {
                let name = child["attrs"]["text"].as_str().unwrap_or("someone");
                out.push_str(name);
            }
            "inlineCard" | "blockCard" => {
                out.push_str(child["attrs"]["url"].as_str().unwrap_or_default());
            }
            "emoji" => out.push_str(child["attrs"]["text"].as_str().unwrap_or_default()),
            _ => out.push_str(&inline(child)),
        }
    }
    out
}

/// What an import did, per issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Imported {
        jira: String,
        key: String,
        state: State,
        /// The pull requests linked, by URL.
        pull_requests: Vec<String>,
    },
    AlreadyThere {
        jira: String,
        key: String,
        /// The pull requests linked this time, by URL.
        pull_requests: Vec<String>,
    },
    Skipped {
        jira: String,
        status: String,
    },
}

/// Import `issues` into `project` of `org`, for `space_id` (`None`: internal items). With
/// `dry_run`, nothing is written and the outcomes say what would happen (`key` is then empty
/// for new items).
#[allow(clippy::too_many_arguments)]
pub async fn run(
    conn: &mut PgConnection,
    org: &OrgRow,
    project: &ProjectRow,
    space_id: Option<Uuid>,
    jira_url: &str,
    issues: &[JiraIssue],
    include_done: bool,
    dry_run: bool,
) -> AppResult<Vec<Outcome>> {
    let base = jira_url.trim_end_matches('/');
    let mut outcomes = Vec::new();
    for issue in issues {
        let existing: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT id, key FROM items WHERE org_id = $1 AND context ->> 'jira_key' = $2",
        )
        .bind(org.id)
        .bind(&issue.key)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some((id, key)) = existing {
            let found = pull_requests(conn, org, project, &issue.key).await?;
            let pull_requests = if dry_run {
                unlinked(conn, id, found).await?
            } else {
                link_pull_requests(conn, id, &found).await?
            };
            outcomes.push(Outcome::AlreadyThere {
                jira: issue.key.clone(),
                key,
                pull_requests,
            });
            continue;
        }
        let Some(at) = state_of(&issue.fields.status, include_done) else {
            outcomes.push(Outcome::Skipped {
                jira: issue.key.clone(),
                status: issue.fields.status.name.clone(),
            });
            continue;
        };
        let found = pull_requests(conn, org, project, &issue.key).await?;
        if dry_run {
            outcomes.push(Outcome::Imported {
                jira: issue.key.clone(),
                key: String::new(),
                state: at.state,
                pull_requests: found.into_iter().map(|(url, _)| url).collect(),
            });
            continue;
        }
        let url = format!("{base}/browse/{}", issue.key);
        let (id, key) = insert(conn, org, project, space_id, issue, at, &url).await?;
        let pull_requests = link_pull_requests(conn, id, &found).await?;
        outcomes.push(Outcome::Imported {
            jira: issue.key.clone(),
            key,
            state: at.state,
            pull_requests,
        });
    }
    Ok(outcomes)
}

/// Whether `key` looks like a Jira key (`OPS-685`), safe to put in a pattern.
fn is_jira_key(key: &str) -> bool {
    let Some((project, number)) = key.split_once('-') else {
        return false;
    };
    project.starts_with(|c: char| c.is_ascii_uppercase())
        && project
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
}

/// The open pull requests of `project`'s repositories whose title carries `jira` as a whole
/// key, as the board's GitHub sync read them: URL and title, by repository and number.
async fn pull_requests(
    conn: &mut PgConnection,
    org: &OrgRow,
    project: &ProjectRow,
    jira: &str,
) -> AppResult<Vec<(String, String)>> {
    if !is_jira_key(jira) {
        return Ok(Vec::new());
    }
    let found = sqlx::query_as(
        "SELECT p.url, p.title FROM forge_pull_requests p \
         JOIN repositories r ON r.github_full_name = p.repository AND r.project_id = $2 \
         WHERE p.org_id = $1 AND p.state = 'open' AND p.title ~* $3 \
         ORDER BY p.repository, p.number",
    )
    .bind(org.id)
    .bind(project.id)
    .bind(format!("(^|[^[:alnum:]]){jira}($|[^[:alnum:]])"))
    .fetch_all(&mut *conn)
    .await?;
    Ok(found)
}

/// Of `found`, the URLs the item does not link yet.
async fn unlinked(
    conn: &mut PgConnection,
    item_id: Uuid,
    found: Vec<(String, String)>,
) -> AppResult<Vec<String>> {
    let linked: Vec<String> =
        sqlx::query_scalar("SELECT url FROM item_links WHERE item_id = $1 AND kind = $2")
            .bind(item_id)
            .bind(text_of(LinkKind::PullRequest))
            .fetch_all(&mut *conn)
            .await?;
    Ok(found
        .into_iter()
        .map(|(url, _)| url)
        .filter(|url| !linked.contains(url))
        .collect())
}

/// Link `found` to the item; returns the URLs it did not link before.
async fn link_pull_requests(
    conn: &mut PgConnection,
    item_id: Uuid,
    found: &[(String, String)],
) -> AppResult<Vec<String>> {
    let mut linked = Vec::new();
    for (url, title) in found {
        let added = sqlx::query(
            "INSERT INTO item_links (item_id, kind, url, title) VALUES ($1, $2, $3, $4) \
             ON CONFLICT (item_id, kind, url) DO NOTHING",
        )
        .bind(item_id)
        .bind(text_of(LinkKind::PullRequest))
        .bind(url)
        .bind(title)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        if added > 0 {
            linked.push(url.clone());
        }
    }
    Ok(linked)
}

async fn insert(
    conn: &mut PgConnection,
    org: &OrgRow,
    project: &ProjectRow,
    space_id: Option<Uuid>,
    issue: &JiraIssue,
    at: Standing,
    url: &str,
) -> AppResult<(Uuid, String)> {
    if issue.fields.summary.trim().is_empty() {
        return Err(AppError::invalid(
            format!("{} has no summary", issue.key),
            Vec::new(),
        ));
    }
    let number: i64 = sqlx::query_scalar(
        "UPDATE orgs SET next_number = next_number + 1 WHERE id = $1 RETURNING next_number - 1",
    )
    .bind(org.id)
    .fetch_one(&mut *conn)
    .await?;
    let id = Uuid::new_v4();
    let key = format!("{}-{number}", org.key);
    let context = BTreeMap::from([
        ("jira_key".to_owned(), issue.key.clone()),
        ("jira_status".to_owned(), issue.fields.status.name.clone()),
    ]);
    let mut labels = issue.fields.labels.clone();
    labels.push("jira".to_owned());
    labels.sort();
    labels.dedup();
    sqlx::query(
        "INSERT INTO items (id, org_id, number, key, project_id, space_id, kind, title, body, state, outcome, labels, context, priority) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(id)
    .bind(org.id)
    .bind(number)
    .bind(&key)
    .bind(project.id)
    .bind(space_id)
    .bind(text_of(kind_of(issue.fields.issuetype.as_ref())))
    .bind(issue.fields.summary.trim())
    .bind(markdown_of(issue.fields.description.as_ref()))
    .bind(at.state.as_str())
    .bind(at.outcome.map(Ending::as_str))
    .bind(&labels)
    .bind(Json(&context))
    .bind(
        issue
            .fields
            .priority
            .as_ref()
            .map_or(Priority::Normal, |p| Priority::from_jira(&p.name))
            .as_str(),
    )
    .execute(&mut *conn)
    .await?;
    engine::link(conn, id, LinkKind::Item, url, Some(&issue.key)).await?;
    engine::system_event(
        conn,
        id,
        "imported",
        json!({ "source": "jira", "key": issue.key, "status": issue.fields.status.name, "url": url, "state": at.state, "outcome": at.outcome }),
    )
    .await?;
    Ok((id, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(name: &str, category: &str) -> JiraStatus {
        JiraStatus {
            name: name.to_owned(),
            category: Some(StatusCategory {
                key: category.to_owned(),
            }),
        }
    }

    #[test]
    fn statuses_map_to_states() {
        let open = |s| Some(Standing::open(s));
        let cases = [
            ("Triage", "indeterminate", open(State::Plan)),
            ("To Do", "new", open(State::Plan)),
            ("tech tasks", "new", open(State::Plan)),
            ("In Progress", "indeterminate", open(State::Build)),
            ("In Review", "indeterminate", open(State::Review)),
            ("DEV Done", "indeterminate", open(State::Test)),
            ("Fixed", "done", None),
            ("Closed", "done", None),
            ("Waiting for client", "indeterminate", open(State::Build)),
            ("Parked", "new", open(State::Plan)),
            ("Shipped", "done", None),
        ];
        for (name, category, want) in cases {
            assert_eq!(state_of(&status(name, category), false), want, "{name}");
        }
        assert_eq!(
            state_of(&status("Fixed", "done"), true),
            Some(Standing::closed(Ending::Done))
        );
        assert_eq!(
            state_of(&status("Closed", "done"), true),
            Some(Standing::closed(Ending::WontDo))
        );
        assert_eq!(
            state_of(&status("Shipped", "done"), true),
            Some(Standing::closed(Ending::Done))
        );
    }

    #[test]
    fn only_jira_keys_go_in_a_pattern() {
        for (key, want) in [
            ("OPS-685", true),
            ("FIN2-1", true),
            ("A_B-12", true),
            ("ops-685", false),
            ("OPS-", false),
            ("OPS-6x", false),
            ("OPS.*-1", false),
            ("-1", false),
            ("OPS", false),
        ] {
            assert_eq!(is_jira_key(key), want, "{key}");
        }
    }

    #[test]
    fn issue_types_map_to_kinds() {
        let named = |n: &str| Named { name: n.to_owned() };
        assert_eq!(kind_of(Some(&named("Bug"))), ItemKind::Bug);
        assert_eq!(kind_of(Some(&named("Story"))), ItemKind::Feature);
        assert_eq!(kind_of(Some(&named("Epic"))), ItemKind::Feature);
        assert_eq!(kind_of(Some(&named("Task"))), ItemKind::Task);
        assert_eq!(kind_of(Some(&named("Subtask"))), ItemKind::Task);
        assert_eq!(kind_of(None), ItemKind::Task);
    }

    #[test]
    fn rich_text_becomes_markdown() {
        let doc = json!({ "type": "doc", "version": 1, "content": [
            { "type": "heading", "attrs": { "level": 3 }, "content": [{ "type": "text", "text": "Steps" }] },
            { "type": "paragraph", "content": [
                { "type": "text", "text": "Open the " },
                { "type": "text", "text": "statement", "marks": [{ "type": "strong" }] },
                { "type": "text", "text": " page", "marks": [{ "type": "link", "attrs": { "href": "https://x.example" } }] },
                { "type": "hardBreak" },
                { "type": "mention", "attrs": { "text": "@Ali" } },
            ]},
            { "type": "orderedList", "content": [
                { "type": "listItem", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "one" }] }] },
                { "type": "listItem", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "two", "marks": [{ "type": "code" }] }] }] },
            ]},
            { "type": "codeBlock", "attrs": { "language": "sql" }, "content": [{ "type": "text", "text": "SELECT 1" }] },
            { "type": "mediaSingle", "content": [{ "type": "media" }] },
        ]});
        assert_eq!(
            markdown_of(Some(&doc)),
            "### Steps\n\nOpen the **statement**[ page](https://x.example)\n@Ali\n\n1. one\n2. `two`\n\n```sql\nSELECT 1\n```\n\n[attachment in Jira]"
        );
        assert_eq!(markdown_of(Some(&json!("  plain  "))), "plain");
        assert_eq!(markdown_of(None), "");
    }

    #[test]
    fn search_results_and_lists_parse() {
        let one = r#"{"key":"OPS-1","fields":{"summary":"S","status":{"name":"To Do"}}}"#;
        assert_eq!(
            parse_issues(&format!(r#"{{"issues":[{one}],"total":1}}"#))
                .unwrap()
                .len(),
            1
        );
        assert_eq!(parse_issues(&format!("[{one},{one}]")).unwrap().len(), 2);
        assert!(parse_issues("{}").is_err());
    }
}
