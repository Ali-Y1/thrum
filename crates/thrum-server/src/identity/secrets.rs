//! Tokens, passwords and signatures.

use std::sync::{Arc, LazyLock};

use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use argon2::{Algorithm, Argon2, Params, Version};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::error::{AppError, AppResult};
use crate::identity::passwords::normalized;

/// Argon2id at 64 MiB, three passes, one lane.
const ARGON2_MEMORY_KIB: u32 = 65_536;
const ARGON2_PASSES: u32 = 3;
const ARGON2_LANES: u32 = 1;

/// Hashes that may run at once; each holds [`ARGON2_MEMORY_KIB`], and the board's container
/// has 512 MiB.
static HASHING: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(3)));

fn argon2() -> Argon2<'static> {
    let params = Params::new(ARGON2_MEMORY_KIB, ARGON2_PASSES, ARGON2_LANES, None)
        .expect("constant Argon2 parameters are valid");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// A fresh random token: 32 bytes, hex. Shown once; only its hash is stored.
pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    hex::encode(bytes)
}

/// What the database keeps of a token.
pub fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub fn hash_password(password: &str) -> anyhow::Result<String> {
    let mut salt = [0u8; 16];
    rand::fill(&mut salt);
    let hash = argon2()
        .hash_password_with_salt(normalized(password).as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("hash: {e}"))?;
    Ok(hash.to_string())
}

/// Checks `password` with the settings stored in `stored`, so older hashes keep working. A
/// password hashed before normalization matches as it was typed.
pub fn verify_password(password: &str, stored: &str) -> bool {
    let Ok(hash) = PasswordHash::new(stored) else {
        return false;
    };
    let nfc = normalized(password);
    let matches = |text: &str| argon2().verify_password(text.as_bytes(), &hash).is_ok();
    matches(&nfc) || (nfc != password && matches(password))
}

/// Whether `stored` was made with weaker settings than today's, and should be redone while
/// the password is at hand.
pub fn needs_rehash(stored: &str) -> bool {
    let Ok(hash) = PasswordHash::new(stored) else {
        return true;
    };
    let Ok(params) = Params::try_from(&hash) else {
        return true;
    };
    hash.algorithm.as_str() != Algorithm::Argon2id.ident().as_str()
        || params.m_cost() != ARGON2_MEMORY_KIB
        || params.t_cost() != ARGON2_PASSES
        || params.p_cost() != ARGON2_LANES
}

/// What a sign-in with no account behind it checks, so it costs what a real one does.
static NO_SUCH_HASH: LazyLock<String> =
    LazyLock::new(|| hash_password("no account has this").expect("hashing a constant"));

/// Runs a password hash off the async workers, a few at a time.
async fn hashing<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> AppResult<T> {
    let turn = Arc::clone(&HASHING)
        .acquire_owned()
        .await
        .map_err(AppError::internal)?;
    // The turn lives with the work, not with the request: a caller who hangs up leaves the hash
    // running and its memory held, and must not free a place for the next one.
    tokio::task::spawn_blocking(move || {
        let _turn = turn;
        work()
    })
    .await
    .map_err(AppError::internal)
}

/// [`hash_password`], for request handlers.
pub async fn hash_password_off_thread(password: &str) -> AppResult<String> {
    let password = password.to_owned();
    hashing(move || hash_password(&password))
        .await?
        .map_err(AppError::internal)
}

/// [`verify_password`] for request handlers. With nothing `stored`, it does the same work and
/// answers false, so an account that does not exist takes as long as one that does.
pub async fn check_password(password: &str, stored: Option<&str>) -> AppResult<bool> {
    let password = password.to_owned();
    let stored = stored.map(str::to_owned);
    hashing(move || match stored {
        Some(stored) => {
            let matches = verify_password(&password, &stored);
            // A hash at older, cheaper settings must not refuse faster than no account does.
            if !matches && needs_rehash(&stored) {
                verify_password(&password, &NO_SUCH_HASH);
            }
            matches
        }
        None => {
            verify_password(&password, &NO_SUCH_HASH);
            false
        }
    })
    .await
}

/// Makes the hash [`check_password`] uses for no account, so the first such sign-in after a
/// start is not slower than the rest.
pub fn warm_up() {
    LazyLock::force(&NO_SUCH_HASH);
}

/// Checks a `sha256=<hex>` signature of `body` made with `secret`, in constant time.
/// The form GitHub uses for webhooks, and products for handoffs.
pub fn signature_matches(secret: &str, body: &[u8], header: Option<&str>) -> bool {
    let Some(hex_sig) = header.and_then(|h| h.strip_prefix("sha256=")) else {
        return false;
    };
    let Ok(sig) = hex::decode(hex_sig) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&sig).is_ok()
}

/// The `sha256=<hex>` signature of `body` with `secret`.
pub fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key");
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_round_trip() {
        let hash = hash_password("welcome").unwrap();
        assert!(verify_password("welcome", &hash));
        assert!(!verify_password("Welcome", &hash));
        assert!(!verify_password("welcome", "not a hash"));
    }

    #[test]
    fn a_hash_at_old_settings_still_verifies_and_asks_to_be_redone() {
        let old = Argon2::default();
        let hash = old
            .hash_password_with_salt(b"old password", &[7u8; 16])
            .unwrap()
            .to_string();
        assert!(verify_password("old password", &hash));
        assert!(needs_rehash(&hash));
        assert!(!needs_rehash(&hash_password("old password").unwrap()));
    }

    #[test]
    fn a_hash_made_before_argon2_0_6_still_verifies() {
        // hash_password("caf\u{e9} au lait") with argon2 0.5.3 and a salt of sixteen 42s.
        let stored = "$argon2id$v=19$m=65536,t=3,p=1$KioqKioqKioqKioqKioqKg$\
                      1uW4Wuu4mMMFKrQqYxpg/cOHrHxQiDhc5iXM71gjSqA";
        assert!(verify_password("caf\u{e9} au lait", stored));
        assert!(!verify_password("cafe au lait", stored));
        assert!(!needs_rehash(stored));
    }

    #[test]
    fn two_spellings_of_a_password_verify_alike() {
        let hash = hash_password("caf\u{e9} au lait").unwrap();
        assert!(verify_password("cafe\u{301} au lait", &hash));
    }

    #[test]
    fn a_password_hashed_before_normalization_still_verifies() {
        let hash = argon2()
            .hash_password_with_salt("cafe\u{301}".as_bytes(), &[9u8; 16])
            .unwrap()
            .to_string();
        assert!(verify_password("cafe\u{301}", &hash));
    }

    #[tokio::test]
    async fn no_account_fails_after_the_same_work() {
        assert!(!check_password("anything", None).await.unwrap());
        let hash = hash_password("anything").unwrap();
        assert!(check_password("anything", Some(&hash)).await.unwrap());
    }

    #[tokio::test]
    async fn a_caller_who_hangs_up_does_not_free_a_place_for_the_next_hash() {
        let (started, wait_for_start) = std::sync::mpsc::channel();
        let (finish, wait_to_finish) = std::sync::mpsc::channel::<()>();
        let request = tokio::spawn(hashing(move || {
            started.send(()).unwrap();
            let _ = wait_to_finish.recv();
        }));
        tokio::task::spawn_blocking(move || wait_for_start.recv().unwrap())
            .await
            .unwrap();
        request.abort();
        let _ = request.await;
        // The work still runs, so it still holds its place. Other tests can only take more.
        assert!(HASHING.available_permits() < 3);
        finish.send(()).unwrap();
    }

    #[test]
    fn signatures() {
        let sig = sign("s3cret", b"{}");
        assert!(signature_matches("s3cret", b"{}", Some(&sig)));
        assert!(!signature_matches("other", b"{}", Some(&sig)));
        assert!(!signature_matches("s3cret", b"{ }", Some(&sig)));
        assert!(!signature_matches("s3cret", b"{}", None));
        assert!(!signature_matches("s3cret", b"{}", Some("sha1=abc")));
    }

    #[test]
    fn tokens_are_distinct_and_hashed() {
        let (a, b) = (new_token(), new_token());
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
        assert_eq!(token_hash(&a), token_hash(&a));
        assert_ne!(token_hash(&a), a);
    }
}
