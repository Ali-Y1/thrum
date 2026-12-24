//! The board's HTTP API, as this tool calls it.

use super::*;

/// The board's API as a signed-in person.
#[derive(Debug, Clone)]
pub struct Api {
    pub(super) base: String,
    pub(super) token: String,
    pub(super) http: reqwest::Client,
    /// The token came from `THRUM_TOKEN`: a refusal does not say to sign in again.
    pub(super) from_env: bool,
}

/// The board refused a request: its status, and the text `thrumctl` prints for it.
#[derive(Debug)]
pub struct Refused {
    pub status: reqwest::StatusCode,
    pub text: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Refused {}

/// Whether `e` is the board answering `status`.
pub fn refused_with(e: &anyhow::Error, status: reqwest::StatusCode) -> bool {
    e.downcast_ref::<Refused>()
        .is_some_and(|r| r.status == status)
}

impl Api {
    pub fn new(server: &str, token: &str) -> Api {
        Api {
            base: format!("{}/api/v1", server.trim_end_matches('/')),
            token: token.to_owned(),
            http: reqwest::Client::builder()
                .user_agent("thrumctl")
                .build()
                .expect("a plain HTTP client builds"),
            from_env: false,
        }
    }

    pub fn from(config: &Config) -> Api {
        Api {
            from_env: config.from_env,
            ..Api::new(&config.server, &config.token)
        }
    }

    pub(super) async fn send(&self, req: reqwest::RequestBuilder) -> anyhow::Result<Value> {
        let res = req.bearer_auth(&self.token).send().await?;
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        self.answer(status, text)
    }

    /// The bytes at `path` and their media type: a file the board serves.
    pub async fn get_bytes(&self, path: &str) -> anyhow::Result<(Vec<u8>, String)> {
        let res = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await?;
        let status = res.status();
        if !status.is_success() {
            let text = res.text().await.unwrap_or_default();
            self.answer(status, text)?;
            bail!("{status}");
        }
        let media_type = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        Ok((res.bytes().await?.to_vec(), media_type))
    }

    /// What the board answered with `status` and `text`: its JSON, or what it refused.
    fn answer(&self, status: reqwest::StatusCode, text: String) -> anyhow::Result<Value> {
        let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            let message = body["message"].as_str().unwrap_or(&text).to_owned();
            let details: Vec<String> = body["details"]
                .as_array()
                .map(|d| {
                    d.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let text = if status == reqwest::StatusCode::UNAUTHORIZED && self.from_env {
                format!("the board refused the token in THRUM_TOKEN ({message})")
            } else if status == reqwest::StatusCode::UNAUTHORIZED {
                format!("the board signed you out ({message}): run `thrumctl login` again")
            } else if details.is_empty() {
                format!("{status}: {message}")
            } else {
                format!("{status}: {message}\n- {}", details.join("\n- "))
            };
            return Err(Refused { status, text }.into());
        }
        Ok(body)
    }

    pub async fn get(&self, path: &str) -> anyhow::Result<Value> {
        self.send(self.http.get(format!("{}{path}", self.base)))
            .await
    }

    pub async fn post(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.send(self.http.post(format!("{}{path}", self.base)).json(&body))
            .await
    }

    pub async fn put(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.send(self.http.put(format!("{}{path}", self.base)).json(&body))
            .await
    }

    pub async fn patch(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.send(self.http.patch(format!("{}{path}", self.base)).json(&body))
            .await
    }

    pub async fn delete(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.send(self.http.delete(format!("{}{path}", self.base)).json(&body))
            .await
    }

    /// Upload a file to the org; the reference a message names.
    pub async fn upload(&self, org: &str, file: &Path) -> anyhow::Result<Value> {
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .context("a file needs a name")?
            .to_owned();
        let media_type = media_type_of(&name)
            .with_context(|| format!("{name}: pictures, PDFs and plain text can be attached"))?;
        let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
        self.send(
            self.http
                .post(format!("{}/orgs/{org}/files", self.base))
                .query(&[("name", name.as_str()), ("media_type", media_type)])
                .body(bytes),
        )
        .await
    }
}

/// The media type the board takes for `name`, by its extension.
pub fn media_type_of(name: &str) -> Option<&'static str> {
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
