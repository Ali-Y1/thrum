use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;

/// The service's settings, read from the environment by the binary.
#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub bind: SocketAddr,
    /// Where uploaded artifact files are kept, by digest.
    pub files_dir: PathBuf,
    /// A built web app to serve at `/`, when set.
    pub app_dir: Option<PathBuf>,
    /// Origins allowed to call the API from a browser (the app in development).
    pub cors_origins: Vec<String>,
    /// GitHub's API, overridable for tests.
    pub github_api: String,
    /// OpenRouter's Decisions API, where the sort asks Jev; overridable for tests.
    pub openrouter_api: String,
    /// OpenRouter's chat completions, where a sort tuning run drafts; overridable
    /// for tests.
    pub openrouter_chat_api: String,
    /// GitHub's website: where the app is installed and people sign in;
    /// overridable for tests.
    pub github_web: String,
    /// How long a runner holds a job without a heartbeat.
    pub lease_seconds: i64,
    /// Leases a job may lose before it expires.
    pub max_attempts: i32,
    /// How long a triage conversation's runner waits for a person's next message before it
    /// ends the run and the item waits in Needs info, for an org that sets no
    /// `triage_idle_seconds` of its own: the board's default.
    pub chat_idle_seconds: u64,
    /// How many days a closed item stays on the board, for an org that sets no `closed_days`
    /// of its own: the board's default, 1 to 365.
    pub board_closed_days: u32,
    /// Values looked up before the process environment (tests set secrets here).
    pub vars: HashMap<String, String>,
    /// Where people reach the app, e.g. `https://thrum.example`; handoff answers link to it.
    pub public_url: Option<String>,
    /// The longest a session lives, however busy, in hours.
    pub session_max_hours: i32,
    /// How long a session lives unused, in minutes.
    pub session_idle_minutes: i32,
    /// The longest a terminal's device session lives, however busy, in days.
    pub device_max_days: i32,
    /// How long a device session lives unused, in days.
    pub device_idle_days: i32,
    /// How long a phone session lives unused, in days: each refresh starts it again.
    pub phone_idle_days: i32,
    /// The longest a phone session lives, however busy, in days.
    pub phone_max_days: i32,
    /// Whether staff and admins must have a second factor before anything else
    /// (`THRUM_REQUIRE_MFA=staff`).
    pub require_staff_mfa: bool,
    /// The header the reverse proxy puts the caller's address in; without one, the socket's.
    pub client_ip_header: Option<String>,
    /// The Pwned Passwords range API a new password is checked against; `None` skips it.
    pub pwned_passwords_url: Option<String>,
    /// The master key org secrets are sealed with (`THRUM_SECRETS_KEY`); without it
    /// the board keeps no secrets and the secrets API answers 409.
    pub secrets_key: Option<crate::vault::SecretsKey>,
    /// The key a rotation replaces (`THRUM_SECRETS_KEY_PREVIOUS`): what it sealed still
    /// opens until a rekey seals it again under `secrets_key`.
    pub secrets_key_previous: Option<crate::vault::SecretsKey>,
}

impl Config {
    /// What the settings cannot mean together; found at start, not by a person stuck later.
    fn check(self) -> anyhow::Result<Config> {
        anyhow::ensure!(
            !self.require_staff_mfa || self.secrets_key.is_some() || self.public_url.is_some(),
            "THRUM_REQUIRE_MFA needs THRUM_SECRETS_KEY or THRUM_PUBLIC_URL: without them there \
             is no second factor to set up, and staff would be locked out"
        );
        anyhow::ensure!(
            1 <= self.phone_idle_days && self.phone_idle_days <= self.phone_max_days,
            "THRUM_PHONE_IDLE_DAYS is {} and THRUM_PHONE_MAX_DAYS {}: a phone session needs at \
             least a day unused, and no more than its whole life",
            self.phone_idle_days,
            self.phone_max_days
        );
        anyhow::ensure!(
            (1..=365).contains(&self.board_closed_days),
            "THRUM_BOARD_CLOSED_DAYS is {}: a window of 1 to 365 days",
            self.board_closed_days
        );
        Ok(self)
    }

    pub fn from_env() -> anyhow::Result<Config> {
        let var = thrum_protocol::env::var;
        Ok(Config {
            database_url: var("THRUM_DATABASE_URL")
                .or_else(|| var("DATABASE_URL"))
                .ok_or_else(|| anyhow::anyhow!("THRUM_DATABASE_URL is not set"))?,
            bind: var("THRUM_BIND")
                .unwrap_or_else(|| "127.0.0.1:8080".to_owned())
                .parse()?,
            files_dir: var("THRUM_FILES_DIR")
                .unwrap_or_else(|| ".dev/files".to_owned())
                .into(),
            app_dir: var("THRUM_APP_DIR").map(PathBuf::from),
            cors_origins: var("THRUM_CORS_ORIGINS")
                .map(|v| v.split(',').map(|s| s.trim().to_owned()).collect())
                .unwrap_or_default(),
            github_api: var("THRUM_GITHUB_API")
                .unwrap_or_else(|| "https://api.github.com".to_owned()),
            openrouter_api: var("THRUM_OPENROUTER_API")
                .unwrap_or_else(|| crate::triage::sort::DECISIONS_API.to_owned()),
            openrouter_chat_api: var("THRUM_OPENROUTER_CHAT_API")
                .unwrap_or_else(|| crate::triage::tuning::CHAT_API.to_owned()),
            github_web: var("THRUM_GITHUB_WEB")
                .map(|u| u.trim_end_matches('/').to_owned())
                .unwrap_or_else(|| "https://github.com".to_owned()),
            lease_seconds: 120,
            max_attempts: 3,
            chat_idle_seconds: var("THRUM_CHAT_IDLE_SECONDS")
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or(600),
            board_closed_days: var("THRUM_BOARD_CLOSED_DAYS")
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or(14),
            vars: HashMap::new(),
            public_url: var("THRUM_PUBLIC_URL").map(|u| u.trim_end_matches('/').to_owned()),
            session_max_hours: var("THRUM_SESSION_MAX_HOURS")
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or(24),
            session_idle_minutes: var("THRUM_SESSION_IDLE_MINUTES")
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or(60),
            device_max_days: var("THRUM_DEVICE_MAX_DAYS")
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or(90),
            device_idle_days: var("THRUM_DEVICE_IDLE_DAYS")
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or(14),
            phone_idle_days: var("THRUM_PHONE_IDLE_DAYS")
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or(90),
            phone_max_days: var("THRUM_PHONE_MAX_DAYS")
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or(365),
            require_staff_mfa: var("THRUM_REQUIRE_MFA").as_deref() == Some("staff"),
            client_ip_header: var("THRUM_CLIENT_IP_HEADER"),
            pwned_passwords_url: match var("THRUM_PWNED_PASSWORDS_URL").as_deref() {
                Some("off") => None,
                Some(url) => Some(url.trim_end_matches('/').to_owned()),
                None => Some("https://api.pwnedpasswords.com".to_owned()),
            },
            secrets_key: var(crate::vault::KEY_ENV)
                .map(|k| crate::vault::SecretsKey::parse(&k))
                .transpose()?,
            secrets_key_previous: var(crate::vault::PREVIOUS_KEY_ENV)
                .map(|k| crate::vault::SecretsKey::parse(&k))
                .transpose()?,
        })
        .and_then(|c| {
            anyhow::ensure!(
                c.secrets_key_previous.is_none() || c.secrets_key.is_some(),
                "{} is set without {}: a rotation needs the new key beside the old one",
                crate::vault::PREVIOUS_KEY_ENV,
                crate::vault::KEY_ENV
            );
            Ok(c)
        })
        .and_then(Config::check)
    }

    /// Settings for tests: everything local, files in `files_dir`.
    pub fn for_tests(files_dir: PathBuf) -> Config {
        Config {
            database_url: String::new(),
            bind: "127.0.0.1:0".parse().expect("a literal address"),
            files_dir,
            app_dir: None,
            cors_origins: Vec::new(),
            github_api: "https://api.github.com".to_owned(),
            openrouter_api: crate::triage::sort::DECISIONS_API.to_owned(),
            openrouter_chat_api: crate::triage::tuning::CHAT_API.to_owned(),
            github_web: "https://github.com".to_owned(),
            lease_seconds: 120,
            max_attempts: 3,
            chat_idle_seconds: 600,
            board_closed_days: 14,
            vars: HashMap::new(),
            public_url: None,
            session_max_hours: 24,
            session_idle_minutes: 60,
            device_max_days: 90,
            device_idle_days: 14,
            phone_idle_days: 90,
            phone_max_days: 365,
            require_staff_mfa: false,
            client_ip_header: None,
            pwned_passwords_url: None,
            secrets_key: None,
            secrets_key_previous: None,
        }
    }

    /// A secret named in the configuration (`token_env`): from `vars`, else the environment.
    pub fn var(&self, name: &str) -> Option<String> {
        // The master keys are read once, at start; no setting may name them.
        if name == crate::vault::KEY_ENV || name == crate::vault::PREVIOUS_KEY_ENV {
            return None;
        }
        self.vars
            .get(name)
            .filter(|v| !v.is_empty())
            .cloned()
            .or_else(|| thrum_protocol::env::var(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_mfa_needs_a_factor_to_offer() {
        let mut config = Config::for_tests("/nowhere".into());
        config.require_staff_mfa = true;
        assert!(config.clone().check().is_err());
        config.public_url = Some("https://board.example".to_owned());
        assert!(config.check().is_ok());
    }

    #[test]
    fn a_phone_session_idles_within_its_whole_life() {
        let mut config = Config::for_tests("/nowhere".into());
        assert!(config.clone().check().is_ok());
        config.phone_idle_days = 400;
        assert!(config.clone().check().is_err());
        config.phone_idle_days = 0;
        assert!(config.check().is_err());
    }
}
