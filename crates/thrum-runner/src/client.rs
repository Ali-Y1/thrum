//! The runner side of the board's protocol (docs/api.md, "Runners").

use std::collections::BTreeMap;

use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use thrum_protocol::{Artifact, Job, Message};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct Board {
    base: String,
    token: String,
    http: reqwest::Client,
}

#[derive(Debug, Deserialize)]
pub struct Leased {
    pub job: Job,
    pub job_token: String,
    pub lease_seconds: i64,
    /// The org secrets the board gave this run; an older board sends none.
    #[serde(default)]
    pub env: SecretEnv,
    /// For a review job: GitHub App installation tokens that may write pull requests, by
    /// repository (`owner/name`), minted for this lease; none when the org's app is
    /// not installed there, or from an older board.
    #[serde(default)]
    pub github_tokens: GitHubTokens,
    /// The connections granted to the job's station kind; none from an older board.
    #[serde(default)]
    pub connections: crate::connections::Connections,
    /// Every value the run must not report: the agent's secrets and the connections'. Filled
    /// when the lease is read.
    #[serde(skip)]
    pub redact: SecretEnv,
}

/// What a lease handed out: a station's job, or a chat turn to a runner that asked
/// for those too.
#[derive(Debug)]
pub enum Lease {
    Job(Box<Leased>),
    Chat(Box<LeasedChat>),
    /// A board task, to a runner that asked for those too.
    Task(Box<LeasedTask>),
}

/// A board task leased instead of a job (docs/api.md, "Board tasks").
#[derive(Debug, Deserialize)]
pub struct LeasedTask {
    pub task: BoardTask,
    /// May only report on this task, until it ends.
    pub task_token: ChatToken,
    pub lease_seconds: i64,
    /// A routine's connections, a survey's (verify's), or the one a check asks for its tools; none
    /// for any other task, or from an older board.
    #[serde(default)]
    pub connections: crate::connections::Connections,
    /// A survey's secrets, those granted to verify, for the agent's environment.
    #[serde(default)]
    pub env: SecretEnv,
}

/// docs/api.md `BoardTask`. Read leniently: a board may add fields.
#[derive(Debug, Clone, Deserialize)]
pub struct BoardTask {
    pub id: Uuid,
    pub kind: String,
    pub org: String,
    pub model: String,
    pub effort: String,
    pub max_usd_micros: i64,
    pub payload: Value,
}

/// A chat turn leased instead of a job (docs/api.md, "A turn").
#[derive(Debug, Deserialize)]
pub struct LeasedChat {
    pub chat: ChatTurn,
    /// Acts as the chat's owner, read only, until the turn ends.
    pub chat_token: ChatToken,
    pub lease_seconds: i64,
    /// The connections granted to the chat of its owner's role.
    #[serde(default)]
    pub connections: crate::connections::Connections,
}

impl LeasedChat {
    /// The chat token and the connections' secrets: what [`SecretEnv::redact`] takes out of
    /// everything the turn sends back.
    pub fn secrets(&self) -> SecretEnv {
        let mut all = BTreeMap::from([("THRUM_TOKEN".to_owned(), self.chat_token.0.clone())]);
        all.extend(self.connections.env.0.clone());
        SecretEnv(all)
    }
}

/// The chat token. Its `Debug` hides it, so a logged lease never shows it.
#[derive(Clone, Deserialize)]
#[serde(transparent)]
pub struct ChatToken(pub String);

impl std::fmt::Debug for ChatToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[chat token]")
    }
}

/// docs/api.md `ChatTurn`. Read leniently: a board may add fields.
#[derive(Debug, Clone, Deserialize)]
pub struct ChatTurn {
    pub id: Uuid,
    pub chat_id: Uuid,
    pub org: String,
    pub owner: ChatOwner,
    pub message: ChatLine,
    #[serde(default)]
    pub history: Vec<ChatLine>,
    /// The Claude Code session this runner last used for the chat, when it was this runner.
    #[serde(default)]
    pub session: Option<String>,
    pub model: String,
    pub effort: String,
    pub max_usd_micros: i64,
    pub max_steps: i32,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub actions: Vec<String>,
    /// The board's public address; empty when it has none.
    #[serde(default)]
    pub board_url: String,
    /// Whether the chat has a title; absent from a board that does not say.
    #[serde(default)]
    pub titled: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChatOwner {
    pub name: String,
    pub role: String,
    #[serde(default)]
    pub space: Option<ChatSpace>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChatSpace {
    pub name: String,
}

/// docs/api.md `ChatMessage`, as far as the prompt reads it.
#[derive(Debug, Clone, Deserialize)]
pub struct ChatLine {
    pub id: i64,
    pub author: String,
    pub body: String,
    #[serde(default)]
    pub proposals: Vec<Value>,
}

/// The runner's answer to a chat turn (docs/api.md `POST /runner/chat-turns/{id}/reply`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ChatReply {
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub cost_usd_micros: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub error: bool,
    /// The chat's name, from the agent's first answer; the board keeps a title the chat has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Tokens by repository. Its `Debug` lists the repositories only.
#[derive(Clone, Default, Deserialize)]
#[serde(transparent)]
pub struct GitHubTokens(pub BTreeMap<String, String>);

impl std::fmt::Debug for GitHubTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl GitHubTokens {
    /// The token for `repository` (`owner/name`, any case).
    pub fn get(&self, repository: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(r, _)| r.eq_ignore_ascii_case(repository))
            .map(|(_, t)| t.as_str())
    }
}

/// Secrets as environment variables. Its `Debug` lists the names only, so a logged lease
/// never shows a value; [`SecretEnv::redact`] takes the values out of what the run reports.
#[derive(Clone, Default, Deserialize)]
#[serde(transparent)]
pub struct SecretEnv(pub BTreeMap<String, String>);

impl std::fmt::Debug for SecretEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl SecretEnv {
    /// `text` with every secret's value, in every form [`crate::redact::forms`] knows
    /// (as it is, base64, hex, URL-encoded, JSON-escaped), replaced by `[secret NAME]`.
    /// Values under 4 characters are left alone: they would mangle ordinary text and hide
    /// nothing.
    pub fn redact(&self, text: &str) -> String {
        if self.0.is_empty() {
            return text.to_owned();
        }
        crate::redact::text(&crate::redact::table(self.0.iter()), text)
    }

    /// A file as it may leave the run: text redacted; a binary file as it is, or refused
    /// with the reason when it holds a secret in any form, since replacing bytes in it would
    /// break it.
    pub fn screen(&self, name: &str, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
        if self.0.is_empty() {
            return Ok(bytes);
        }
        let table = crate::redact::table(self.0.iter());
        match std::str::from_utf8(&bytes) {
            Ok(text) => Ok(crate::redact::text(&table, text).into_bytes()),
            Err(_) => match crate::redact::found_in(&table, &bytes) {
                None => Ok(bytes),
                Some((secret, form)) => Err(format!(
                    "the file {name} holds the value of the secret {secret} ({}); a binary file \
                     cannot be redacted without breaking it, so it is not stored",
                    form.kind
                )),
            },
        }
    }

    /// Every string of `value`, redacted.
    pub fn redact_json(&self, value: &mut Value) {
        match value {
            Value::String(s) => *s = self.redact(s),
            Value::Array(items) => items.iter_mut().for_each(|v| self.redact_json(v)),
            Value::Object(fields) => fields.values_mut().for_each(|v| self.redact_json(v)),
            _ => {}
        }
    }
}

/// What the board said about a submitted artifact.
#[derive(Debug)]
pub enum Submitted {
    Accepted { flags: Vec<String> },
    Refused { details: Vec<String> },
}

impl Board {
    pub fn new(server: &str, token: &str) -> Board {
        Board {
            base: format!("{}/api/v1", server.trim_end_matches('/')),
            token: token.to_owned(),
            http: reqwest::Client::builder()
                .user_agent("thrum-runner")
                .build()
                .expect("a plain HTTP client builds"),
        }
    }

    /// The next job this runner may take (or exactly `only`), if there is one, waiting up to
    /// `wait` seconds for one to be queued. With `chat`, a chat turn may come instead; with `tasks`, a board task when there is nothing else, a
    /// routine's run among them with `routines`, and a feature map's survey; never while asking for
    /// one job. With `commands`, the runner may start a
    /// connection's command. It always says `flows`: it reads a job's feature map
    /// with its screens inside screens, their actions and its flows, and reports them
    /// (`feature-map/v2`).
    pub async fn lease(
        &self,
        only: Option<Uuid>,
        wait: u64,
        chat: bool,
        tasks: bool,
        routines: bool,
        commands: bool,
    ) -> anyhow::Result<Option<Lease>> {
        let mut body = json!({ "job_id": only, "wait": wait, "flows": true, "features": true });
        if commands {
            body["mcp_commands"] = json!(true);
        }
        if chat && only.is_none() {
            body["chat"] = json!(true);
        }
        if tasks && only.is_none() {
            body["tasks"] = json!(true);
            // A survey reaches stage as a verify job does, with verify's browser and secrets:
            // a runner that takes tasks takes it (its labels pick which runner).
            body["surveys"] = json!(true);
            // An upkeep too: it reads the repositories and drives the app as verify.
            body["upkeeps"] = json!(true);
            if routines {
                body["routines"] = json!(true);
            }
        }
        let res = self
            .http
            .post(format!("{}/runner/lease", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await?;
        match res.status() {
            StatusCode::NO_CONTENT => Ok(None),
            StatusCode::OK => {
                let leased: Value = res.json().await?;
                Ok(Some(if leased.get("chat").is_some() {
                    Lease::Chat(Box::new(serde_json::from_value(leased)?))
                } else if leased.get("task").is_some() {
                    Lease::Task(Box::new(serde_json::from_value(leased)?))
                } else {
                    let mut job: Leased = serde_json::from_value(leased)?;
                    let mut all = job.env.0.clone();
                    all.extend(job.connections.env.0.clone());
                    job.redact = SecretEnv(all);
                    Lease::Job(Box::new(job))
                }))
            }
            status => anyhow::bail!(
                "lease answered {status}: {}",
                res.text().await.unwrap_or_default()
            ),
        }
    }

    /// The task's runner is still at it.
    pub async fn task_heartbeat(&self, leased: &LeasedTask) -> anyhow::Result<()> {
        let res = self
            .http
            .post(format!(
                "{}/runner/tasks/{}/heartbeat",
                self.base, leased.task.id
            ))
            .bearer_auth(&leased.task_token.0)
            .send()
            .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "the task's heartbeat answered {}",
            res.status()
        );
        Ok(())
    }

    /// A `related_judge` task's verdicts so far (`[{ item, related }]`).
    pub async fn task_verdicts(&self, leased: &LeasedTask, verdicts: &Value) -> anyhow::Result<()> {
        let res = self
            .http
            .post(format!(
                "{}/runner/tasks/{}/verdicts",
                self.base, leased.task.id
            ))
            .bearer_auth(&leased.task_token.0)
            .json(&json!({ "verdicts": verdicts }))
            .send()
            .await?;
        let status = res.status();
        anyhow::ensure!(
            status.is_success(),
            "{status}: {}",
            res.text().await.unwrap_or_default()
        );
        Ok(())
    }

    /// A `connection_check` task's tools, once.
    pub async fn task_catalog(&self, leased: &LeasedTask, tools: &[Value]) -> anyhow::Result<()> {
        let res = self
            .http
            .post(format!(
                "{}/runner/tasks/{}/catalog",
                self.base, leased.task.id
            ))
            .bearer_auth(&leased.task_token.0)
            .json(&json!({ "tools": tools }))
            .send()
            .await?;
        let status = res.status();
        anyhow::ensure!(
            status.is_success(),
            "{status}: {}",
            res.text().await.unwrap_or_default()
        );
        Ok(())
    }

    /// A `routine` task's report, once: how many findings the board proposed.
    pub async fn task_report(&self, leased: &LeasedTask, report: &Value) -> anyhow::Result<u64> {
        let res = self
            .http
            .post(format!(
                "{}/runner/tasks/{}/report",
                self.base, leased.task.id
            ))
            .bearer_auth(&leased.task_token.0)
            .json(report)
            .send()
            .await?;
        let status = res.status();
        anyhow::ensure!(
            status.is_success(),
            "{status}: {}",
            res.text().await.unwrap_or_default()
        );
        let answered: Value = res.json().await?;
        Ok(answered["proposed"].as_u64().unwrap_or(0))
    }

    /// A picture a `feature_survey` task's report names. Screen it first.
    pub async fn task_file(
        &self,
        leased: &LeasedTask,
        name: &str,
        media_type: &str,
        bytes: Vec<u8>,
    ) -> anyhow::Result<()> {
        let res = self
            .http
            .post(format!(
                "{}/runner/tasks/{}/files",
                self.base, leased.task.id
            ))
            .query(&[("name", name), ("media_type", media_type)])
            .bearer_auth(&leased.task_token.0)
            .body(bytes)
            .send()
            .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "upload of {name} answered {}",
            res.status()
        );
        Ok(())
    }

    /// A `feature_survey` task's report, once: what merging it did.
    pub async fn task_map(&self, leased: &LeasedTask, report: &Value) -> anyhow::Result<Value> {
        let res = self
            .http
            .post(format!("{}/runner/tasks/{}/map", self.base, leased.task.id))
            .bearer_auth(&leased.task_token.0)
            .json(report)
            .send()
            .await?;
        let status = res.status();
        anyhow::ensure!(
            status.is_success(),
            "{status}: {}",
            res.text().await.unwrap_or_default()
        );
        Ok(res.json().await?)
    }

    /// An upkeep's report, once.
    pub async fn task_upkeep(&self, leased: &LeasedTask, report: &Value) -> anyhow::Result<Value> {
        let res = self
            .http
            .post(format!(
                "{}/runner/tasks/{}/upkeep",
                self.base, leased.task.id
            ))
            .bearer_auth(&leased.task_token.0)
            .json(report)
            .send()
            .await?;
        let status = res.status();
        anyhow::ensure!(
            status.is_success(),
            "{status}: {}",
            res.text().await.unwrap_or_default()
        );
        Ok(res.json().await?)
    }

    /// End the task: done, or failed with `error`; what it cost.
    pub async fn task_finish(
        &self,
        leased: &LeasedTask,
        error: Option<&str>,
        cost_usd_micros: u64,
    ) -> anyhow::Result<()> {
        let res = self
            .http
            .post(format!(
                "{}/runner/tasks/{}/finish",
                self.base, leased.task.id
            ))
            .bearer_auth(&leased.task_token.0)
            .json(&json!({ "error": error, "cost_usd_micros": cost_usd_micros }))
            .send()
            .await?;
        let status = res.status();
        anyhow::ensure!(
            status.is_success(),
            "the task's finish answered {status}: {}",
            res.text().await.unwrap_or_default()
        );
        Ok(())
    }

    /// The chat turn's runner is still at it.
    pub async fn chat_heartbeat(&self, leased: &LeasedChat) -> anyhow::Result<()> {
        let res = self
            .http
            .post(format!(
                "{}/runner/chat-turns/{}/heartbeat",
                self.base, leased.chat.id
            ))
            .bearer_auth(&leased.chat_token.0)
            .send()
            .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "the chat turn's heartbeat answered {}",
            res.status()
        );
        Ok(())
    }

    /// End the chat turn with its one reply, the chat token taken out of its body.
    pub async fn chat_reply(&self, leased: &LeasedChat, reply: &ChatReply) -> anyhow::Result<()> {
        let mut reply = reply.clone();
        reply.body = leased.secrets().redact(&reply.body);
        // A title that holds a secret is not sent at all: it names the chat in every list.
        reply.title = reply.title.filter(|t| leased.secrets().redact(t) == *t);
        let res = self
            .http
            .post(format!(
                "{}/runner/chat-turns/{}/reply",
                self.base, leased.chat.id
            ))
            .bearer_auth(&leased.chat_token.0)
            .json(&reply)
            .send()
            .await?;
        let status = res.status();
        anyhow::ensure!(
            status.is_success(),
            "the chat turn's reply answered {status}: {}",
            res.text().await.unwrap_or_default()
        );
        Ok(())
    }

    /// Tell the board whether this runner can work: `None` when it can, else why
    /// not and when it checks again. An older board, which has no such endpoint, is told
    /// nothing.
    pub async fn health(&self, unhealthy: Option<&crate::health::Unhealthy>) -> anyhow::Result<()> {
        let body = match unhealthy {
            None => json!({ "cause": null }),
            Some(u) => json!({
                "cause": u.cause, "detail": u.detail, "since": u.since,
                "next_check_at": u.next_check,
            }),
        };
        let res = self
            .http
            .put(format!("{}/runner/health", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await?;
        match res.status() {
            s if s.is_success() => Ok(()),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => Ok(()),
            s => anyhow::bail!(
                "health answered {s}: {}",
                res.text().await.unwrap_or_default()
            ),
        }
    }

    pub async fn heartbeat(&self, leased: &Leased) -> anyhow::Result<()> {
        let res = self
            .http
            .post(format!(
                "{}/runner/jobs/{}/heartbeat",
                self.base, leased.job.id
            ))
            .bearer_auth(&leased.job_token)
            .send()
            .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "heartbeat answered {}",
            res.status()
        );
        Ok(())
    }

    /// The item's messages after `after`, waiting up to `wait` seconds for one.
    pub async fn messages(
        &self,
        leased: &Leased,
        after: i64,
        wait: u64,
    ) -> anyhow::Result<Vec<Message>> {
        let res = self
            .http
            .get(format!(
                "{}/runner/jobs/{}/messages",
                self.base, leased.job.id
            ))
            .query(&[("after", after.to_string()), ("wait", wait.to_string())])
            .bearer_auth(&leased.job_token)
            .send()
            .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "reading the conversation answered {}",
            res.status()
        );
        #[derive(Deserialize)]
        struct Page {
            messages: Vec<Message>,
        }
        Ok(res.json::<Page>().await?.messages)
    }

    /// The `n`th file of conversation message `message_id`.
    pub async fn message_file(
        &self,
        leased: &Leased,
        message_id: i64,
        n: usize,
    ) -> anyhow::Result<Vec<u8>> {
        let res = self
            .http
            .get(format!(
                "{}/runner/jobs/{}/messages/{message_id}/files/{n}",
                self.base, leased.job.id
            ))
            .bearer_auth(&leased.job_token)
            .send()
            .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "fetching an attachment answered {}",
            res.status()
        );
        Ok(res.bytes().await?.to_vec())
    }

    /// Write in the item's conversation as the agent.
    pub async fn say(&self, leased: &Leased, body: &str) -> anyhow::Result<Message> {
        let res = self
            .http
            .post(format!(
                "{}/runner/jobs/{}/messages",
                self.base, leased.job.id
            ))
            .bearer_auth(&leased.job_token)
            .json(&json!({ "body": leased.redact.redact(body) }))
            .send()
            .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "writing in the conversation answered {}",
            res.status()
        );
        Ok(res.json().await?)
    }

    pub async fn artifact(&self, leased: &Leased, id: Uuid) -> anyhow::Result<Artifact> {
        let res = self
            .http
            .get(format!(
                "{}/runner/jobs/{}/artifacts/{id}",
                self.base, leased.job.id
            ))
            .bearer_auth(&leased.job_token)
            .send()
            .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "reading artifact {id} answered {}",
            res.status()
        );
        Ok(res.json().await?)
    }

    /// Upload one file for the job; the board answers with its digest. Screen it first
    /// ([`SecretEnv::screen`]): the artifact names the digest of what is uploaded.
    pub async fn upload(
        &self,
        leased: &Leased,
        name: &str,
        media_type: &str,
        bytes: Vec<u8>,
    ) -> anyhow::Result<Value> {
        let res = self
            .http
            .post(format!("{}/runner/jobs/{}/files", self.base, leased.job.id))
            .query(&[("name", name), ("media_type", media_type)])
            .bearer_auth(&leased.job_token)
            .body(bytes)
            .send()
            .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "upload of {name} answered {}",
            res.status()
        );
        Ok(res.json().await?)
    }

    /// Submit the run's one artifact, with the run's secret values taken out.
    pub async fn submit(&self, leased: &Leased, artifact: &Artifact) -> anyhow::Result<Submitted> {
        let mut artifact = serde_json::to_value(artifact)?;
        leased.redact.redact_json(&mut artifact);
        let res = self
            .http
            .post(format!(
                "{}/runner/jobs/{}/artifact",
                self.base, leased.job.id
            ))
            .bearer_auth(&leased.job_token)
            .json(&artifact)
            .send()
            .await?;
        let status = res.status();
        let body: Value = res.json().await.unwrap_or(Value::Null);
        let strings = |v: &Value| -> Vec<String> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        match status {
            StatusCode::OK => Ok(Submitted::Accepted {
                flags: strings(&body["flags"]),
            }),
            StatusCode::UNPROCESSABLE_ENTITY => Ok(Submitted::Refused {
                details: strings(&body["details"]),
            }),
            other => anyhow::bail!("submitting the artifact answered {other}: {body}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_values_longest_first_and_lists_names_only() {
        let env = SecretEnv(BTreeMap::from([
            ("STAGE_TOKEN".to_owned(), "tok-123456".to_owned()),
            ("PREFIX".to_owned(), "tok-12".to_owned()),
            ("SHORT".to_owned(), "ab".to_owned()),
        ]));
        assert_eq!(
            env.redact("curl -H 'Bearer tok-123456' and tok-12 ab"),
            "curl -H 'Bearer [secret STAGE_TOKEN]' and [secret PREFIX] ab"
        );
        let mut doc =
            json!({ "summary": "used tok-123456", "links": [{ "url": "x?t=tok-123456" }], "n": 1 });
        env.redact_json(&mut doc);
        assert_eq!(
            doc,
            json!({ "summary": "used [secret STAGE_TOKEN]", "links": [{ "url": "x?t=[secret STAGE_TOKEN]" }], "n": 1 })
        );
        assert_eq!(format!("{env:?}"), r#"{"PREFIX", "SHORT", "STAGE_TOKEN"}"#);
    }
}
