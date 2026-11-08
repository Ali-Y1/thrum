//! What a new password must be (NIST SP 800-63B-4 section 3.1.1.2): long, not on a
//! blocklist, and nothing else. No composition rules and no rotation, which the standard
//! forbids; a password is compared whole, never by substring.

use std::time::Duration;

use sha1::{Digest, Sha1};
use unicode_normalization::UnicodeNormalization;

use crate::AppState;
use crate::error::{AppError, AppResult};

/// The standard's minimum for a password that is the only factor. MFA is optional here, so
/// this applies to everyone.
pub const MIN_CHARS: usize = 15;
/// Well over the 64 the standard asks to allow; it bounds what is hashed.
pub const MAX_CHARS: usize = 256;

/// Common passwords that reach [`MIN_CHARS`], lowercase. The long tail is the job of the
/// breach corpus ([`breached`]); these are refused even when it cannot be reached.
const COMMON: &[&str] = &[
    "administrator123",
    "changemechangeme",
    "correcthorsebatterystaple",
    "correct horse battery staple",
    "letmeinletmeinletmein",
    "passwordpassword",
    "passwordpassword1",
    "password12345678",
    "password123456789",
    "qwertyuiopasdfghjkl",
    "qwertyuiopasdfghjklzxcvbnm",
    "welcomewelcomewelcome",
    "thrumthrumthrum",
];

/// The form a password is hashed in: NFC, so the same text typed on two devices matches.
pub fn normalized(password: &str) -> String {
    password.nfc().collect()
}

/// Every reason `password` is refused, in a stable order. `email` and `name` are the account's:
/// a password that only repeats them is expected, so the blocklist covers it.
pub fn problems(password: &str, email: &str, name: &str) -> Vec<String> {
    let password = normalized(password);
    let chars = password.chars().count();
    let mut out = Vec::new();
    if chars < MIN_CHARS {
        out.push(format!("a password needs at least {MIN_CHARS} characters"));
    }
    if chars > MAX_CHARS {
        out.push(format!(
            "a password can have at most {MAX_CHARS} characters"
        ));
    }
    if chars >= MIN_CHARS && expected(&password, email, name) {
        out.push("that password is too common or too easy to guess".to_owned());
    }
    out
}

/// Whether the whole password is one a guesser tries first.
fn expected(password: &str, email: &str, name: &str) -> bool {
    let lower = password.to_lowercase();
    if COMMON.contains(&lower.as_str()) || repeats(&lower) || runs(&lower) {
        return true;
    }
    let local = email.split('@').next().unwrap_or_default();
    [email, local, name, "thrum", "cairn"]
        .iter()
        .map(|word| word.trim().to_lowercase())
        .filter(|word| !word.is_empty())
        .any(|word| lower == word || repeated_word(&lower, &word))
}

/// `aaaaaaaa`, `abcabcabc`: one short unit over and over.
fn repeats(password: &str) -> bool {
    let chars: Vec<char> = password.chars().collect();
    (1..=chars.len() / 2).any(|unit| {
        chars.len().is_multiple_of(unit) && chars.iter().zip(&chars[unit..]).all(|(a, b)| a == b)
    })
}

fn repeated_word(password: &str, word: &str) -> bool {
    !word.is_empty()
        && password.len().is_multiple_of(word.len())
        && password.len() > word.len()
        && password
            .as_bytes()
            .chunks(word.len())
            .all(|c| c == word.as_bytes())
}

/// `12345678901234567`, `abcdefghijklmnop`, and the same backwards: each character one step
/// from the last.
fn runs(password: &str) -> bool {
    let codes: Vec<i64> = password.chars().map(|c| i64::from(u32::from(c))).collect();
    let steps = |by: i64| {
        codes
            .windows(2)
            .all(|w| w[1] - w[0] == by || (w[1] - w[0]).abs() == 9)
    };
    steps(1) || steps(-1)
}

/// Refuses `password` with every problem, the breach corpus included. For anything that sets a
/// password through the API.
pub async fn check(state: &AppState, password: &str, email: &str, name: &str) -> AppResult<()> {
    let mut details = problems(password, email, name);
    if details.is_empty() && breached(state, password).await {
        details.push("that password appeared in a data breach".to_owned());
    }
    if details.is_empty() {
        return Ok(());
    }
    Err(AppError::invalid("choose a different password", details))
}

/// Whether `password` is in the Pwned Passwords corpus. Only the first five characters of its
/// SHA-1 leave the board (k-anonymity), and padding hides the size of the answer. An outage
/// never stops someone choosing a password: it counts as not found, and is logged.
pub async fn breached(state: &AppState, password: &str) -> bool {
    let Some(base) = &state.config.pwned_passwords_url else {
        return false;
    };
    let digest = hex::encode_upper(Sha1::digest(normalized(password).as_bytes()));
    let (prefix, suffix) = digest.split_at(5);
    let answer = state
        .http
        .get(format!("{base}/range/{prefix}"))
        .header("Add-Padding", "true")
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status);
    let body = match answer {
        Ok(res) => res.text().await,
        Err(e) => Err(e),
    };
    match body {
        Ok(body) => in_range(&body, suffix),
        Err(e) => {
            tracing::warn!(error = %e, "the breached-password check failed");
            false
        }
    }
}

/// Finds `suffix` in a range answer, `SUFFIX:COUNT` per line; a padded line counts 0.
fn in_range(body: &str, suffix: &str) -> bool {
    body.lines()
        .filter_map(|line| line.trim().split_once(':'))
        .any(|(s, count)| {
            s.eq_ignore_ascii_case(suffix) && count.trim().parse::<u64>().is_ok_and(|n| n > 0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMAIL: &str = "ana.costa@acme.example";

    #[test]
    fn length_is_counted_in_code_points() {
        assert_eq!(
            problems("short", EMAIL, "Ana"),
            ["a password needs at least 15 characters"]
        );
        assert!(problems("river stone lamp 9", EMAIL, "Ana").is_empty());
        // Fifteen emoji are fifteen characters, not sixty; fourteen are too few.
        let emoji = "🦀🌊".repeat(8);
        assert!(problems(&emoji[..60], EMAIL, "Ana").is_empty());
        assert_eq!(problems(&emoji[..56], EMAIL, "Ana").len(), 1);
        assert_eq!(
            problems(&"mountain river ".repeat(20), EMAIL, "Ana"),
            [
                "a password can have at most 256 characters",
                "that password is too common or too easy to guess"
            ]
        );
    }

    #[test]
    fn no_composition_rules() {
        assert!(problems("all lowercase words here", EMAIL, "Ana").is_empty());
    }

    #[test]
    fn expected_passwords_are_refused_whole() {
        for bad in [
            "passwordpassword",
            "PasswordPassword",
            "aaaaaaaaaaaaaaaa",
            "abcabcabcabcabcabc",
            "1234567890123456",
            "9876543210987654",
            "abcdefghijklmnop",
            "ana.costa@acme.example",
            "ana.costaana.costa",
            "thrumthrumthrum",
        ] {
            assert_eq!(
                problems(bad, EMAIL, "Ana"),
                ["that password is too common or too easy to guess"],
                "{bad}"
            );
        }
        // A blocklist word inside a longer password is fine: the comparison is whole.
        assert!(problems("my passwordpassword is long", EMAIL, "Ana").is_empty());
    }

    #[test]
    fn normalization_makes_two_spellings_one_password() {
        assert_eq!(normalized("caf\u{65}\u{301}"), normalized("caf\u{e9}"));
    }

    #[test]
    fn a_padded_range_line_is_no_match() {
        let body =
            "00D4F6E8FA6EECAD2A3AA415EEC418D38EC:2\r\n011053FD0102E94D6AE2F8B83D76FAF94F6:0\r\n";
        assert!(in_range(body, "00D4F6E8FA6EECAD2A3AA415EEC418D38EC"));
        assert!(in_range(body, "00d4f6e8fa6eecad2a3aa415eec418d38ec"));
        assert!(!in_range(body, "011053FD0102E94D6AE2F8B83D76FAF94F6"));
        assert!(!in_range(body, "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF"));
    }
}
