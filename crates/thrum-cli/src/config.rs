//! Where the board is and the token that reaches it.

use super::*;

/// Where `thrumctl` keeps the board's address and the session token.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub server: String,
    /// Empty in the file when the token is in the keyring.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    pub email: String,
    /// The token is in the system keyring under the board's address, not in the file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_keyring: bool,
    /// Read from `THRUM_URL` and `THRUM_TOKEN`, not from a sign-in: a chat turn's agent. Never saved.
    #[serde(skip)]
    pub from_env: bool,
}

/// The variables a sign-in may come from instead of the file, read under their `CAIRN_*`
/// names too: what the runner gives a chat turn's agent.
pub(super) const URL_ENV: &str = "THRUM_URL";
pub(super) const TOKEN_ENV: &str = "THRUM_TOKEN";

/// The variable naming the file, read under its `CAIRN_*` name too.
pub(super) const CONFIG_ENV: &str = "THRUM_CONFIG";

/// `off` keeps the token in the file even where a keyring answers.
pub(super) const KEYRING_ENV: &str = "THRUM_KEYRING";

/// Where a sign-in's token is kept when not in the file: the system keyring, or in tests a map.
pub trait TokenStore {
    fn get(&self, server: &str) -> anyhow::Result<Option<String>>;
    fn set(&self, server: &str, token: &str) -> anyhow::Result<()>;
    fn delete(&self, server: &str) -> anyhow::Result<()>;
}

/// The operating system's keyring: the Secret Service on Linux, the Keychain on macOS, the
/// Credential Manager on Windows, under the service `thrum` and the board's address.
pub struct SystemKeyring;

pub(super) const KEYRING_SERVICE: &str = "thrum";

impl TokenStore for SystemKeyring {
    fn get(&self, server: &str) -> anyhow::Result<Option<String>> {
        match keyring::Entry::new(KEYRING_SERVICE, server)?.get_password() {
            Ok(token) => Ok(Some(token)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn set(&self, server: &str, token: &str) -> anyhow::Result<()> {
        keyring::Entry::new(KEYRING_SERVICE, server)?.set_password(token)?;
        // Some stores accept a write they cannot give back (a mock, a locked collection): only a
        // token read back counts as kept.
        match self.get(server)? {
            Some(back) if back == token => Ok(()),
            _ => bail!("the keyring did not keep the token"),
        }
    }

    fn delete(&self, server: &str) -> anyhow::Result<()> {
        match keyring::Entry::new(KEYRING_SERVICE, server)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// The keyring to use, unless `THRUM_KEYRING=off`.
pub(super) fn system_keyring() -> Option<SystemKeyring> {
    (thrum_protocol::env::var(KEYRING_ENV).as_deref() != Some("off")).then_some(SystemKeyring)
}

/// Where [`Config::save`] put the token.
#[derive(Debug)]
pub enum Kept {
    Keyring,
    /// In the owner-only file; the reason the keyring was not used, if one was tried.
    File(Option<String>),
}

impl Config {
    /// `$THRUM_CONFIG`, else `~/.config/thrum/cli.json`.
    pub fn path() -> PathBuf {
        Config::path_from(thrum_protocol::env::var(CONFIG_ENV), &home())
    }

    pub(super) fn path_from(chosen: Option<String>, home: &Path) -> PathBuf {
        chosen
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config/thrum/cli.json"))
    }

    /// The sign-in. Without one and without `$THRUM_CONFIG`, the one `cairnctl` kept in
    /// `~/.config/cairn/cli.json` before the rename is copied to the new place.
    ///
    /// `THRUM_TOKEN` (with `THRUM_URL`) wins over both: thrumctl then acts with that token, as a
    /// chat turn's agent does with its chat's.
    pub fn load() -> anyhow::Result<Config> {
        if let Some(config) = Config::from_env(
            thrum_protocol::env::var(URL_ENV),
            thrum_protocol::env::var(TOKEN_ENV),
        )? {
            return Ok(config);
        }
        let store = system_keyring();
        Config::load_from(
            thrum_protocol::env::var(CONFIG_ENV),
            &home(),
            store.as_ref().map(|s| s as &dyn TokenStore),
        )
    }

    /// The sign-in `THRUM_URL` and `THRUM_TOKEN` give; none without a token.
    pub fn from_env(url: Option<String>, token: Option<String>) -> anyhow::Result<Option<Config>> {
        let Some(token) = token.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()) else {
            return Ok(None);
        };
        let server = url
            .map(|u| u.trim().trim_end_matches('/').to_owned())
            .filter(|u| !u.is_empty())
            .context("THRUM_TOKEN is set but THRUM_URL is not: set the board's address with it")?;
        Ok(Some(Config {
            server,
            token,
            email: String::new(),
            in_keyring: false,
            from_env: true,
        }))
    }

    pub(super) fn load_from(
        chosen: Option<String>,
        home: &Path,
        store: Option<&dyn TokenStore>,
    ) -> anyhow::Result<Config> {
        let path = Config::path_from(chosen.clone(), home);
        let legacy = home.join(".config/cairn/cli.json");
        if chosen.is_none() && !path.exists() && legacy.exists() {
            let config: Config = serde_json::from_str(&std::fs::read_to_string(&legacy)?)?;
            config.save_to(&path)?;
            eprintln!(
                "note: copied the sign-in from {} to {} (cairn is now thrum); remove \
                 the old file once nothing runs cairnctl",
                legacy.display(),
                path.display()
            );
            return Ok(config);
        }
        let text = std::fs::read_to_string(&path).with_context(|| {
            format!(
                "not signed in ({} is missing): run `thrumctl login`",
                path.display()
            )
        })?;
        let mut config: Config = serde_json::from_str(&text)?;
        if config.in_keyring {
            let store = store.context(
                "the sign-in's token is in the keyring, and THRUM_KEYRING=off: run `thrumctl login`",
            )?;
            config.token = store
                .get(&config.server)
                .context("cannot read the keyring")?
                .context("the keyring holds no token for this board: run `thrumctl login`")?;
        }
        Ok(config)
    }

    /// Keeps the sign-in: the token in the keyring where one answers, else in the owner-only
    /// file.
    pub fn save(&self) -> anyhow::Result<(PathBuf, Kept)> {
        let path = Config::path();
        let store = system_keyring();
        let kept = self.save_with(&path, store.as_ref().map(|s| s as &dyn TokenStore))?;
        Ok((path, kept))
    }

    pub(super) fn save_with(
        &self,
        path: &Path,
        store: Option<&dyn TokenStore>,
    ) -> anyhow::Result<Kept> {
        let failed = match store.map(|s| s.set(&self.server, &self.token)) {
            Some(Ok(())) => {
                let file = Config {
                    token: String::new(),
                    in_keyring: true,
                    ..self.clone()
                };
                file.save_to(path)?;
                return Ok(Kept::Keyring);
            }
            Some(Err(e)) => Some(format!("{e:#}")),
            None => None,
        };
        Config {
            in_keyring: false,
            ..self.clone()
        }
        .save_to(path)?;
        Ok(Kept::File(failed))
    }

    /// Forgets the sign-in on this machine: the keyring's token and the file.
    pub fn forget(&self) -> anyhow::Result<()> {
        if let Some(store) = system_keyring() {
            Config::forget_with(&Config::path(), &self.server, &store)
        } else {
            Config::remove_file(&Config::path())
        }
    }

    pub(super) fn forget_with(
        path: &Path,
        server: &str,
        store: &dyn TokenStore,
    ) -> anyhow::Result<()> {
        // A keyring that is not there holds nothing to remove.
        let _ = store.delete(server);
        Config::remove_file(path)
    }

    pub(super) fn remove_file(path: &Path) -> anyhow::Result<()> {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub(super) fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        replace_private(path, &serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
}

pub(super) fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".to_owned()))
}
