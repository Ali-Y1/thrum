//! Connections: the org's MCP servers a lease hands a run, beside the board's own
//! tools. The servers keep their `${NAME}`s; the runner fills them from the lease's values in
//! the run's MCP config (owner-only, removed with the run), allows exactly the tools the lease
//! names, and takes those values out of everything the run reports.
//!
//! One `${NAME}` is not a secret: `${THRUM_OUT_DIR}`, which a command's args and env
//! may name, is the run's own directory whose files are attached to its answer (a job's
//! `THRUM_OUT_DIR`; a chat turn's, a routine's or a check's working directory, whose files
//! nobody receives). A browser saves its screenshots there.

use std::fmt::Write as _;
use std::path::Path;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::client::SecretEnv;

/// The run's directory, the one `${NAME}` the runner fills itself.
pub const OUT_DIR: &str = "THRUM_OUT_DIR";

/// docs/api.md `Connections`. Read leniently: a board may add fields; an older one sends none.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Connections {
    #[serde(default)]
    pub servers: Map<String, Value>,
    /// As Claude Code names them: `mcp__grafana`, `mcp__grafana__query_loki_logs`.
    #[serde(default)]
    pub tools: Vec<String>,
    /// The secrets the servers name: the MCP config's only, never the agent's environment.
    #[serde(default)]
    pub env: SecretEnv,
    #[serde(default)]
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Note {
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tools: Vec<String>,
}

impl Connections {
    pub fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }

    /// The `mcpServers` entries of the run's config, every `${NAME}` filled (`${THRUM_OUT_DIR}`
    /// with `out_dir`); or the names the lease did not bring.
    pub fn filled(&self, out_dir: &Path) -> Result<Map<String, Value>, String> {
        let env = with_out_dir(&self.env, out_dir);
        let mut missing = Vec::new();
        let out: Map<String, Value> = self
            .servers
            .iter()
            .map(|(name, server)| (name.clone(), substitute(server, &env, &mut missing)))
            .collect();
        missing.sort();
        missing.dedup();
        if missing.is_empty() {
            Ok(out)
        } else {
            Err(format!(
                "the lease did not bring the secrets {}",
                missing.join(", ")
            ))
        }
    }

    /// A run's MCP config: `base` (the board's own server, when the run has it) and these, the
    /// run's files going to `out_dir`.
    pub fn config(&self, base: Option<Value>, out_dir: &Path) -> Result<Value, String> {
        let mut servers = base
            .and_then(|b| b.get("mcpServers").and_then(Value::as_object).cloned())
            .unwrap_or_default();
        servers.extend(self.filled(out_dir)?);
        Ok(json!({ "mcpServers": servers }))
    }

    /// The connections that save files into the run's directory (`${THRUM_OUT_DIR}`), by name.
    pub fn saving_files(&self) -> Vec<&str> {
        let mark = format!("${{{OUT_DIR}}}");
        self.servers
            .iter()
            .filter(|(_, server)| server.to_string().contains(&mark))
            .map(|(name, _)| name.as_str())
            .collect()
    }

    /// What the agent is told about them, for its prompt; nothing when there are none. A job
    /// passes its `THRUM_OUT_DIR` as `attached`: the agent is told where the connections that
    /// save files put them, so it names each file by its full path there.
    pub fn prompt(&self, attached: Option<&Path>) -> String {
        if self.notes.is_empty() {
            return String::new();
        }
        let mut p = String::from(
            "# Your connections\n\nThe org granted you these MCP servers. Use them to look at \
             the systems they reach when that helps your answer, and say what you found. Change \
             nothing in those systems unless your task asks for it.\n\n",
        );
        for n in &self.notes {
            let _ = write!(p, "- `{}`", n.name);
            if !n.title.is_empty() {
                let _ = write!(p, " ({})", n.title);
            }
            if !n.description.trim().is_empty() {
                let _ = write!(p, ": {}", n.description.trim());
            }
            if !n.tools.is_empty() {
                let _ = write!(p, " Tools: {}.", n.tools.join(", "));
            }
            p.push('\n');
        }
        p.push('\n');
        let saving = self.saving_files();
        if let (Some(dir), false) = (attached, saving.is_empty()) {
            let names: Vec<String> = saving.iter().map(|n| format!("`{n}`")).collect();
            let _ = write!(
                p,
                "{} {} files in this run's THRUM_OUT_DIR, `{dir}`, and every file there is \
                 attached to your answer. Give each file you save its full path there, such as \
                 `{dir}/01-invoice-saved.png`.\n\n",
                names.join(", "),
                if names.len() == 1 {
                    "saves its"
                } else {
                    "save their"
                },
                dir = dir.display(),
            );
        }
        p
    }
}

/// `env` with `${THRUM_OUT_DIR}` as `out_dir`. The board never delivers a secret of that name
/// (it is the board's own), so nothing is shadowed.
fn with_out_dir(env: &SecretEnv, out_dir: &Path) -> SecretEnv {
    let mut env = env.clone();
    env.0
        .insert(OUT_DIR.to_owned(), out_dir.display().to_string());
    env
}

/// Start the command of connection `server` (its `${NAME}`s filled from `env`, its
/// `${THRUM_OUT_DIR}` with `out_dir`) and ask it for its tools over MCP's stdio transport:
/// `initialize`, `notifications/initialized`, then `tools/list`, every page, within `timeout`.
/// The command is stopped afterwards.
pub async fn list_tools(
    server: &Value,
    env: &SecretEnv,
    out_dir: &Path,
    timeout: std::time::Duration,
) -> Result<Vec<Value>, String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut missing = Vec::new();
    let server = substitute(server, &with_out_dir(env, out_dir), &mut missing);
    if !missing.is_empty() {
        return Err(format!(
            "the lease did not bring the secrets {}",
            missing.join(", ")
        ));
    }
    let command = server["command"]
        .as_str()
        .filter(|c| !c.trim().is_empty())
        .ok_or("the connection has no command")?;
    let args: Vec<String> = server["args"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let mut cmd = tokio::process::Command::new(command);
    cmd.args(&args)
        .env_clear()
        .envs(std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(crate::agent::passed)))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    if let Some(vars) = server["env"].as_object() {
        for (k, v) in vars {
            if let Some(v) = v.as_str() {
                cmd.env(k, v);
            }
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not start {command}: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("no input to the command")?;
    let mut lines =
        BufReader::new(child.stdout.take().ok_or("no output from the command")?).lines();
    let talk = async {
        let mut send = async |message: Value| {
            stdin
                .write_all(format!("{message}\n").as_bytes())
                .await
                .map_err(|e| format!("the command stopped reading: {e}"))
        };
        // The answer to request `id`, past the server's own notifications and log lines.
        async fn answer(
            lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
            id: i64,
        ) -> Result<Value, String> {
            loop {
                let line = lines
                    .next_line()
                    .await
                    .map_err(|e| format!("the command's output: {e}"))?
                    .ok_or("the command ended before it answered")?;
                if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                    if v["id"].as_i64() == Some(id) {
                        return match v.get("error") {
                            Some(e) => Err(format!("the server refused: {e}")),
                            None => Ok(v["result"].clone()),
                        };
                    }
                }
            }
        }
        send(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": { "name": "thrum-runner", "version": env!("CARGO_PKG_VERSION") } } }),
        )
        .await?;
        answer(&mut lines, 1).await?;
        send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await?;
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for page in 0..10_i64 {
            let id = 2 + page;
            let mut params = json!({});
            if let Some(c) = &cursor {
                params["cursor"] = json!(c);
            }
            send(json!({ "jsonrpc": "2.0", "id": id, "method": "tools/list", "params": params }))
                .await?;
            let result = answer(&mut lines, id).await?;
            for t in result["tools"].as_array().cloned().unwrap_or_default() {
                if let Some(name) = t["name"].as_str() {
                    let description: String = t["description"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(500)
                        .collect();
                    tools.push(json!({ "name": name, "description": description }));
                }
            }
            cursor = result["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(tools)
    };
    let result = tokio::time::timeout(timeout, talk)
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "the command did not answer within {} s",
                timeout.as_secs()
            ))
        });
    let _ = child.kill().await;
    result
}

fn substitute(value: &Value, env: &SecretEnv, missing: &mut Vec<String>) -> Value {
    match value {
        Value::String(s) => Value::String(fill(s, env, missing)),
        Value::Array(list) => {
            Value::Array(list.iter().map(|v| substitute(v, env, missing)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), substitute(v, env, missing)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// `text` with each `${NAME}` the secret's value; a name the lease did not bring is named in
/// `missing`. A `${` left open stays as it is (the board refuses such a connection).
pub fn fill(text: &str, env: &SecretEnv, missing: &mut Vec<String>) -> String {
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
            None => missing.push(name.to_owned()),
        }
        rest = &rest[at + 3 + end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn grafana() -> Connections {
        serde_json::from_value(json!({
            "servers": { "grafana": { "type": "http", "url": "https://grafana.example/mcp",
                                      "headers": { "Authorization": "Bearer ${GRAFANA_TOKEN}" } } },
            "tools": ["mcp__grafana__query_loki_logs"],
            "env": { "GRAFANA_TOKEN": "glsa_1234" },
            "notes": [{ "name": "grafana", "title": "Grafana", "description": "Logs.",
                        "tools": ["query_loki_logs"] }]
        }))
        .unwrap()
    }

    #[test]
    fn the_config_joins_the_boards_server_and_fills_the_secrets() {
        let c = grafana();
        let base = json!({ "mcpServers": { "thrum": { "type": "stdio", "command": "runner" } } });
        let config = c.config(Some(base), Path::new("/work/job-1/out")).unwrap();
        let servers = config["mcpServers"].as_object().unwrap();
        assert_eq!(servers.keys().collect::<Vec<_>>(), ["grafana", "thrum"]);
        assert_eq!(
            servers["grafana"]["headers"]["Authorization"],
            "Bearer glsa_1234"
        );
        let mut empty = c.clone();
        empty.env = SecretEnv(BTreeMap::new());
        assert_eq!(
            empty.config(None, Path::new("/work/job-1/out")),
            Err("the lease did not bring the secrets GRAFANA_TOKEN".to_owned())
        );
        let mut missing = Vec::new();
        assert_eq!(fill("a ${B} c ${D", &c.env, &mut missing), "a  c ${D");
        assert_eq!(missing, ["B"]);
    }

    #[test]
    fn a_command_saves_into_the_runs_directory() {
        let mut c: Connections = serde_json::from_value(json!({
            "servers": { "browser": { "type": "stdio", "command": "npx",
                "args": ["-y", "@playwright/mcp@0.0.84", "--output-dir", "${THRUM_OUT_DIR}"],
                "env": { "SHOTS": "${THRUM_OUT_DIR}/shots", "KEY": "${STAGE_KEY}" } } },
            "tools": ["mcp__browser__browser_take_screenshot"],
            "env": { "STAGE_KEY": "k-1234" },
            "notes": [{ "name": "browser", "title": "Browser", "description": "Stage." }]
        }))
        .unwrap();
        let out = Path::new("/work/job-1/out");
        let config = c.config(None, out).unwrap();
        let browser = &config["mcpServers"]["browser"];
        assert_eq!(
            browser["args"],
            json!([
                "-y",
                "@playwright/mcp@0.0.84",
                "--output-dir",
                "/work/job-1/out"
            ])
        );
        assert_eq!(
            browser["env"],
            json!({ "SHOTS": "/work/job-1/out/shots", "KEY": "k-1234" })
        );
        assert!(
            !c.env.0.contains_key(OUT_DIR),
            "the directory is no secret: nothing redacts it"
        );
        assert_eq!(c.saving_files(), ["browser"]);
        let told = c.prompt(Some(out));
        assert!(
            told.ends_with(
                "`browser` saves its files in this run's THRUM_OUT_DIR, `/work/job-1/out`, and \
                 every file there is attached to your answer. Give each file you save its full \
                 path there, such as `/work/job-1/out/01-invoice-saved.png`.\n\n"
            ),
            "{told}"
        );
        assert!(
            !c.prompt(None).contains("THRUM_OUT_DIR"),
            "a chat attaches nothing"
        );
        c.servers.insert(
            "grafana".to_owned(),
            json!({ "type": "http", "url": "https://grafana.example/mcp" }),
        );
        assert_eq!(c.saving_files(), ["browser"]);
    }

    #[test]
    fn the_prompt_names_each_connection() {
        assert_eq!(
            grafana().prompt(Some(Path::new("/work/job-1/out"))),
            "# Your connections\n\nThe org granted you these MCP servers. Use them to look at \
             the systems they reach when that helps your answer, and say what you found. Change \
             nothing in those systems unless your task asks for it.\n\n- `grafana` (Grafana): \
             Logs. Tools: query_loki_logs.\n\n"
        );
        assert_eq!(Connections::default().prompt(None), "");
    }
}
