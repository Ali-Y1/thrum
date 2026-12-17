//! The environment under the product's name, `THRUM_*`.

/// The prefix of the variables the binaries read.
pub const PREFIX: &str = "THRUM_";

/// The value of `name`; empty counts as unset.
pub fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}
