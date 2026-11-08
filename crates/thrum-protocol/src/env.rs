//! The environment under the product's name, `THRUM_*`, and for a while the `CAIRN_*` name a
//! deployment from before the rename set (step 2).
//!
//! The name asked for wins. When it is unset (or empty) and its twin is set, the twin's value
//! is read and a warning names both, once per variable; when both are set to different values
//! for a `THRUM_*` name, the `CAIRN_*` one is ignored with a warning. The runner hands an
//! agent its variables under both names, so a station file written before the rename still
//! finds them. A later change removes the `CAIRN_*` names once every deployment
//! lists has moved.

use std::collections::BTreeSet;
use std::sync::Mutex;

/// The prefix of the variables the binaries read.
pub const PREFIX: &str = "THRUM_";
/// The prefix they had before the rename.
pub const LEGACY_PREFIX: &str = "CAIRN_";

/// `CAIRN_X` for `THRUM_X` and `THRUM_X` for `CAIRN_X`; `None` for any other name.
pub fn twin(name: &str) -> Option<String> {
    match name.strip_prefix(PREFIX) {
        Some(rest) => Some(format!("{LEGACY_PREFIX}{rest}")),
        None => name
            .strip_prefix(LEGACY_PREFIX)
            .map(|rest| format!("{PREFIX}{rest}")),
    }
}

/// The value of `name`, else of its [`twin`], with the warning that says which was read.
/// Empty counts as unset.
pub fn var(name: &str) -> Option<String> {
    let (value, warning) = resolve(name, |n| std::env::var(n).ok());
    if let Some(w) = warning {
        warn(w);
    }
    value
}

/// What [`var`] reads for `name` from `get`, and the warning it gives, if any.
fn resolve(name: &str, get: impl Fn(&str) -> Option<String>) -> (Option<String>, Option<String>) {
    let get = |n: &str| get(n).filter(|v| !v.is_empty());
    let own = get(name);
    let Some(twin) = twin(name) else {
        return (own, None);
    };
    match (own, get(&twin)) {
        (Some(own), Some(other)) if own != other && name.starts_with(PREFIX) => (
            Some(own),
            Some(format!(
                "{twin} is set but ignored: {name} is set too and wins."
            )),
        ),
        (Some(own), _) => (Some(own), None),
        (None, Some(other)) => (
            Some(other),
            Some(format!("{name} is not set; reading {twin} instead.")),
        ),
        (None, None) => (None, None),
    }
}

/// Whether `name` itself is set, not empty.
pub fn is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

/// Print `what` on standard error once per process, with what to do about it.
fn warn(what: String) {
    static WARNED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let first = WARNED
        .lock()
        .map(|mut seen| seen.insert(what.clone()))
        .unwrap_or(true);
    if first {
        eprintln!(
            "warning: {what} The CAIRN_* names are read only until every deployment has moved \
             to THRUM_*; rename the variable."
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twins_go_both_ways_and_only_for_the_two_prefixes() {
        assert_eq!(twin("THRUM_SERVER").as_deref(), Some("CAIRN_SERVER"));
        assert_eq!(
            twin("CAIRN_GITHUB_TOKEN").as_deref(),
            Some("THRUM_GITHUB_TOKEN")
        );
        assert_eq!(twin("GITHUB_TOKEN"), None);
        assert_eq!(twin("THRUMX"), None);
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |n| pairs.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone())
    }

    #[test]
    fn the_new_name_wins_and_the_old_one_is_read_with_a_warning() {
        let only_new = env(&[("THRUM_SERVER", "https://new")]);
        assert_eq!(
            resolve("THRUM_SERVER", only_new),
            (Some("https://new".to_owned()), None)
        );

        let only_old = env(&[("CAIRN_SERVER", "https://old")]);
        assert_eq!(
            resolve("THRUM_SERVER", only_old),
            (
                Some("https://old".to_owned()),
                Some("THRUM_SERVER is not set; reading CAIRN_SERVER instead.".to_owned())
            )
        );

        let both = env(&[
            ("THRUM_SERVER", "https://new"),
            ("CAIRN_SERVER", "https://old"),
        ]);
        assert_eq!(
            resolve("THRUM_SERVER", both),
            (
                Some("https://new".to_owned()),
                Some(
                    "CAIRN_SERVER is set but ignored: THRUM_SERVER is set too and wins.".to_owned()
                )
            )
        );

        let same = env(&[
            ("THRUM_SERVER", "https://new"),
            ("CAIRN_SERVER", "https://new"),
        ]);
        assert_eq!(
            resolve("THRUM_SERVER", same),
            (Some("https://new".to_owned()), None)
        );

        let empty_new = env(&[("THRUM_SERVER", ""), ("CAIRN_SERVER", "https://old")]);
        assert_eq!(
            resolve("THRUM_SERVER", empty_new).0.as_deref(),
            Some("https://old")
        );

        assert_eq!(resolve("THRUM_SERVER", env(&[])), (None, None));
    }

    #[test]
    fn an_old_name_a_stored_setting_asks_for_reads_the_new_one() {
        // An org's dispatch filed before the rename names CAIRN_GITHUB_TOKEN.
        let renamed = env(&[("THRUM_GITHUB_TOKEN", "t")]);
        assert_eq!(
            resolve("CAIRN_GITHUB_TOKEN", renamed),
            (
                Some("t".to_owned()),
                Some(
                    "CAIRN_GITHUB_TOKEN is not set; reading THRUM_GITHUB_TOKEN instead.".to_owned()
                )
            )
        );
        let both = env(&[("THRUM_GITHUB_TOKEN", "new"), ("CAIRN_GITHUB_TOKEN", "old")]);
        assert_eq!(
            resolve("CAIRN_GITHUB_TOKEN", both),
            (Some("old".to_owned()), None)
        );
        assert_eq!(
            resolve("GITHUB_TOKEN", env(&[("THRUM_GITHUB_TOKEN", "t")])),
            (None, None)
        );
    }
}
