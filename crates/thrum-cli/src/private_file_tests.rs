use super::*;

#[test]
fn a_saved_sign_in_is_private_even_over_an_open_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("thrum-cli-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cli.json");
    std::fs::write(&path, "{}").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let config = Config {
        server: "https://board.example".to_owned(),
        token: "secret".to_owned(),
        email: "a@b.example".to_owned(),
        in_keyring: false,
        from_env: false,
    };
    config.save_to(&path).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[derive(Default)]
struct Memory(std::cell::RefCell<BTreeMap<String, String>>);

impl TokenStore for Memory {
    fn get(&self, server: &str) -> anyhow::Result<Option<String>> {
        Ok(self.0.borrow().get(server).cloned())
    }
    fn set(&self, server: &str, token: &str) -> anyhow::Result<()> {
        self.0
            .borrow_mut()
            .insert(server.to_owned(), token.to_owned());
        Ok(())
    }
    fn delete(&self, server: &str) -> anyhow::Result<()> {
        self.0.borrow_mut().remove(server);
        Ok(())
    }
}

/// A keyring that is not there: no Secret Service, a container, a server over SSH.
struct Absent;

impl TokenStore for Absent {
    fn get(&self, _: &str) -> anyhow::Result<Option<String>> {
        bail!("no keyring here")
    }
    fn set(&self, _: &str, _: &str) -> anyhow::Result<()> {
        bail!("no keyring here")
    }
    fn delete(&self, _: &str) -> anyhow::Result<()> {
        bail!("no keyring here")
    }
}

fn signed_in() -> Config {
    Config {
        server: "https://board.example".to_owned(),
        token: "the-device-token".to_owned(),
        email: "a@b.example".to_owned(),
        in_keyring: false,
        from_env: false,
    }
}

#[test]
fn a_token_goes_to_the_keyring_and_the_file_only_says_so() {
    let home = std::env::temp_dir().join(format!("thrumctl-home-{}", Uuid::new_v4()));
    let path = Config::path_from(None, &home);
    let keyring = Memory::default();
    let kept = signed_in().save_with(&path, Some(&keyring)).unwrap();
    assert!(matches!(kept, Kept::Keyring), "{kept:?}");
    let file = std::fs::read_to_string(&path).unwrap();
    assert!(!file.contains("the-device-token"), "{file}");
    assert!(file.contains("\"in_keyring\": true"), "{file}");

    let loaded = Config::load_from(None, &home, Some(&keyring)).unwrap();
    assert_eq!(loaded.token, "the-device-token");
    assert_eq!(loaded.email, "a@b.example");

    // Without the keyring the file alone signs nobody in.
    let err = Config::load_from(None, &home, None).unwrap_err();
    assert!(err.to_string().contains("THRUM_KEYRING=off"), "{err}");
    let err = Config::load_from(None, &home, Some(&Memory::default())).unwrap_err();
    assert!(err.to_string().contains("run `thrumctl login`"), "{err}");

    Config::forget_with(&path, "https://board.example", &keyring).unwrap();
    assert!(!path.exists());
    assert_eq!(keyring.get("https://board.example").unwrap(), None);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn without_a_keyring_the_token_stays_in_the_owner_only_file() {
    let home = std::env::temp_dir().join(format!("thrumctl-home-{}", Uuid::new_v4()));
    let path = Config::path_from(None, &home);
    let kept = signed_in().save_with(&path, Some(&Absent)).unwrap();
    assert!(
        matches!(&kept, Kept::File(Some(why)) if why.contains("no keyring")),
        "{kept:?}"
    );
    let loaded = Config::load_from(None, &home, Some(&Absent)).unwrap();
    assert_eq!(loaded.token, "the-device-token");
    assert!(matches!(
        signed_in().save_with(&path, None).unwrap(),
        Kept::File(None)
    ));
    // Forgetting works with no keyring to ask.
    Config::forget_with(&path, "https://board.example", &Absent).unwrap();
    assert!(!path.exists());
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn only_a_web_address_is_ever_opened_for_a_device_grant() {
    let ours = "https://board.example/#/device?code=BCDFGHJK";
    assert_eq!(
        device_page("https://board.example/", Some(ours), "BCDF-GHJK"),
        ours
    );
    for sent in [
        None,
        Some("file:///etc/passwd"),
        Some("javascript:alert(1)"),
    ] {
        assert_eq!(
            device_page("https://board.example/", sent, "BCDF-GHJK"),
            ours,
            "{sent:?}"
        );
    }
}
