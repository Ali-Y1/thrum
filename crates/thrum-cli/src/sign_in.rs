//! Signing in, by password, factor or device.

use super::*;

/// Sign in and keep the session token.
pub async fn login(server: &str, email: &str, password: &str) -> anyhow::Result<Config> {
    login_with_factor(server, email, password, |_| {
        bail!("this account has a second factor: run `thrumctl login` in a terminal")
    })
    .await
}

/// The board's answer to a sign-in step, or what went wrong in its own words.
pub(super) async fn sign_in_step(res: reqwest::Response) -> anyhow::Result<Value> {
    let status = res.status();
    let body: Value = res.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        return Ok(body);
    }
    match body["message"].as_str() {
        Some(message) => bail!("{message}"),
        None => bail!("signing in answered {status}"),
    }
}

/// Signs in; on an account with a second factor, `ask` gets the ways the board accepts and
/// answers with a code from an authenticator, or a recovery code. A passkey needs a browser,
/// so this never offers one.
pub async fn login_with_factor(
    server: &str,
    email: &str,
    password: &str,
    ask: impl FnOnce(&[String]) -> anyhow::Result<String>,
) -> anyhow::Result<Config> {
    let http = reqwest::Client::new();
    let base = server.trim_end_matches('/');
    let res = http
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .with_context(|| format!("cannot reach {server}"))?;
    let mut body = sign_in_step(res).await?;
    if body["mfa_required"] == true {
        let methods: Vec<String> = body["methods"]
            .as_array()
            .map(|m| {
                m.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .filter(|m| m != "passkey")
                    .collect()
            })
            .unwrap_or_default();
        if methods.is_empty() {
            bail!("this account signs in with a passkey only: use the app in a browser");
        }
        let code = ask(&methods)?;
        let res = http
            .post(format!("{base}/api/v1/auth/mfa"))
            .json(&json!({ "ticket": body["ticket"], "code": code.trim() }))
            .send()
            .await
            .with_context(|| format!("cannot reach {server}"))?;
        body = sign_in_step(res).await?;
    }
    let token = body["token"]
        .as_str()
        .context("the board sent no token")?
        .to_owned();
    Ok(Config {
        server: server.trim_end_matches('/').to_owned(),
        token,
        email: email.to_owned(),
        in_keyring: false,
        from_env: false,
    })
}

/// What a terminal shows its person while a device grant waits.
#[derive(Debug, Clone)]
pub struct DevicePrompt {
    /// `BCDF-GHJK`: what the person compares in the app.
    pub user_code: String,
    /// The app's page for this request.
    pub url: String,
    pub expires_in: u64,
}

/// The app's address for a grant: the board's own when it sends one over HTTP(S), else made
/// from the address thrumctl was given. Never anything else: it may be opened in a browser.
pub(super) fn device_page(server: &str, sent: Option<&str>, code: &str) -> String {
    match sent {
        Some(url) if url.starts_with("https://") || url.starts_with("http://") => url.to_owned(),
        _ => format!(
            "{}/#/device?code={}",
            server.trim_end_matches('/'),
            code.replace('-', "")
        ),
    }
}

/// Signs in with a device grant: asks the board for one, hands `show` the code and the page for
/// the person to approve it in the app, and waits for their answer.
pub async fn device_login(
    server: &str,
    name: &str,
    show: impl FnOnce(&DevicePrompt),
) -> anyhow::Result<Config> {
    let http = reqwest::Client::builder()
        .user_agent("thrumctl")
        .build()
        .expect("a plain HTTP client builds");
    let base = server.trim_end_matches('/');
    let res = http
        .post(format!("{base}/api/v1/auth/device"))
        .json(&json!({ "name": name }))
        .send()
        .await
        .with_context(|| format!("cannot reach {server}"))?;
    let grant = sign_in_step(res).await?;
    let device_code = grant["device_code"]
        .as_str()
        .context("the board sent no device code")?
        .to_owned();
    let user_code = grant["user_code"]
        .as_str()
        .context("the board sent no user code")?;
    let mut interval = grant["interval"].as_u64().unwrap_or(5).max(1);
    let expires_in = grant["expires_in"].as_u64().unwrap_or(600);
    show(&DevicePrompt {
        user_code: user_code.to_owned(),
        url: device_page(base, grant["verification_uri_complete"].as_str(), user_code),
        expires_in,
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(expires_in);
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
        if std::time::Instant::now() > deadline {
            bail!("nobody approved the request in time: run `thrumctl login` again");
        }
        let res = http
            .post(format!("{base}/api/v1/auth/device/token"))
            .json(&json!({ "device_code": device_code }))
            .send()
            .await
            .with_context(|| format!("cannot reach {server}"))?;
        let status = res.status();
        let body: Value = res.json().await.unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(Config {
                server: base.to_owned(),
                token: body["token"]
                    .as_str()
                    .context("the board sent no token")?
                    .to_owned(),
                email: body["user"]["email"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                in_keyring: false,
                from_env: false,
            });
        }
        match body["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => interval += 5,
            _ => match body["message"].as_str() {
                Some(message) => bail!("{message}"),
                None => bail!("signing in answered {status}"),
            },
        }
    }
}

/// Ends this sign-in's session on the board. One already ended is no error.
pub async fn logout(config: &Config) -> anyhow::Result<()> {
    let res = reqwest::Client::new()
        .post(format!(
            "{}/api/v1/auth/logout",
            config.server.trim_end_matches('/')
        ))
        .bearer_auth(&config.token)
        .send()
        .await
        .with_context(|| format!("cannot reach {}", config.server))?;
    if !res.status().is_success() && res.status() != reqwest::StatusCode::UNAUTHORIZED {
        bail!("signing out answered {}", res.status());
    }
    Ok(())
}
