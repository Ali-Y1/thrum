use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

/// An item's key: its org's prefix and a number, `AC-12`. A part of an item adds a dot and
/// its number, `AC-12.1`; it is never taken from the org's counter. Branch names
/// and commit trailers carry it, which is how a forge event finds its item.
///
/// Keys order by org, then number, then part: `AC-12` < `AC-12.1` < `AC-12.2` < `AC-13`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ItemKey {
    org: String,
    number: u64,
    part: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("{0:?}: a key is an org prefix, a dash and a number, like AC-12")]
    Shape(String),
    #[error("{0:?}: an org prefix is 2 to 10 capitals or digits, starting with a capital")]
    Org(String),
    #[error("{0:?}: the number starts at 1, with no leading zero")]
    Number(String),
    #[error("{0:?}: a part is a dot and a number from 1, with no leading zero, like AC-12.1")]
    Part(String),
}

const ORG_MAX: usize = 10;
/// Keeps every number inside a `u64`.
const NUMBER_MAX_DIGITS: usize = 18;
/// Keeps every part number inside a `u32`.
const PART_MAX_DIGITS: usize = 9;

impl ItemKey {
    pub fn new(org: &str, number: u64) -> Result<ItemKey, KeyError> {
        if !is_org(org) {
            return Err(KeyError::Org(org.to_owned()));
        }
        if number == 0 || number.to_string().len() > NUMBER_MAX_DIGITS {
            return Err(KeyError::Number(number.to_string()));
        }
        Ok(ItemKey {
            org: org.to_owned(),
            number,
            part: None,
        })
    }

    /// The key of this item's part `number`: `AC-12` and 1 give `AC-12.1`. A part has no
    /// parts of its own.
    pub fn part_key(&self, number: u32) -> Result<ItemKey, KeyError> {
        if self.part.is_some() || number == 0 || number.to_string().len() > PART_MAX_DIGITS {
            return Err(KeyError::Part(format!("{self}.{number}")));
        }
        Ok(ItemKey {
            part: Some(number),
            ..self.clone()
        })
    }

    pub fn org(&self) -> &str {
        &self.org
    }

    /// The item's number in its org; for a part, its parent's (`AC-12.1` gives 12).
    pub fn number(&self) -> u64 {
        self.number
    }

    /// The part's number, `AC-12.1` gives 1; `None` for an item's own key.
    pub fn part(&self) -> Option<u32> {
        self.part
    }

    pub fn is_part(&self) -> bool {
        self.part.is_some()
    }

    /// The key of the item this part belongs to, `AC-12.1` gives `AC-12`; `None` for an
    /// item's own key.
    pub fn parent(&self) -> Option<ItemKey> {
        self.part.map(|_| ItemKey {
            part: None,
            ..self.clone()
        })
    }

    /// Every key in `text`, in order of appearance: a branch name (`fix/AC-12-totals`), a
    /// commit trailer (`Refs: AC-12`), a pull request title. Case is exact — `ac-12` is not
    /// a key — and a key must stand alone: `xSB-12` and `AC-12a` hold none. Strings such as
    /// `UTF-8` do match; the board keeps only keys of orgs it knows.
    ///
    /// A dot and digits after the number make a part key: `thrum/AC-12.1` holds `AC-12.1`,
    /// not `AC-12`. A dot not followed by a digit ends the key (`see AC-12.` holds `AC-12`),
    /// and a part that is not well formed or does not stand alone (`AC-12.0`, `AC-12.01`,
    /// `AC-12.1a`) holds none.
    pub fn scan(text: &str) -> Vec<ItemKey> {
        let bytes = text.as_bytes();
        let mut keys = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let starts_word = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if starts_word && bytes[i].is_ascii_uppercase() {
                if let Some((key, end)) = key_at(bytes, i) {
                    keys.push(key);
                    i = end;
                    continue;
                }
            }
            i += 1;
        }
        keys
    }
}

/// A key starting at `start`, and the index just past it.
fn key_at(bytes: &[u8], start: usize) -> Option<(ItemKey, usize)> {
    let prefix_len = bytes[start..]
        .iter()
        .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        .count();
    let dash = start + prefix_len;
    if !(2..=ORG_MAX).contains(&prefix_len) || bytes.get(dash) != Some(&b'-') {
        return None;
    }
    let digits_start = dash + 1;
    let digits_len = bytes[digits_start..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let number_end = digits_start + digits_len;
    if digits_len == 0 || digits_len > NUMBER_MAX_DIGITS || bytes[digits_start] == b'0' {
        return None;
    }
    // A dot and a digit start a part; any other dot is the text's own.
    let part_digits = if bytes.get(number_end) == Some(&b'.')
        && bytes.get(number_end + 1).is_some_and(u8::is_ascii_digit)
    {
        let from = number_end + 1;
        let len = bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if len > PART_MAX_DIGITS || bytes[from] == b'0' {
            return None;
        }
        Some(from..from + len)
    } else {
        None
    };
    let end = part_digits.as_ref().map_or(number_end, |p| p.end);
    if bytes.get(end).is_some_and(u8::is_ascii_alphanumeric) {
        return None;
    }
    // Every slice is ASCII, checked above.
    let ascii = |range: std::ops::Range<usize>| std::str::from_utf8(&bytes[range]).ok();
    let org = ascii(start..dash)?;
    let number = ascii(digits_start..number_end)?.parse().ok()?;
    let part = match part_digits {
        Some(range) => Some(ascii(range)?.parse().ok()?),
        None => None,
    };
    Some((
        ItemKey {
            org: org.to_owned(),
            number,
            part,
        },
        end,
    ))
}

/// A number from 1 with no leading zero, of at most `max_digits` digits.
fn is_number(s: &str, max_digits: usize) -> bool {
    !s.is_empty()
        && s.len() <= max_digits
        && !s.starts_with('0')
        && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_org(s: &str) -> bool {
    (2..=ORG_MAX).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_uppercase())
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

impl FromStr for ItemKey {
    type Err = KeyError;

    fn from_str(s: &str) -> Result<ItemKey, KeyError> {
        let (org, number) = s
            .split_once('-')
            .ok_or_else(|| KeyError::Shape(s.to_owned()))?;
        if !is_org(org) {
            return Err(KeyError::Org(s.to_owned()));
        }
        let (number, part) = match number.split_once('.') {
            Some((number, part)) => (number, Some(part)),
            None => (number, None),
        };
        if !is_number(number, NUMBER_MAX_DIGITS) {
            return Err(KeyError::Number(s.to_owned()));
        }
        let number = number.parse().map_err(|_| KeyError::Number(s.to_owned()))?;
        let part = match part {
            Some(p) if is_number(p, PART_MAX_DIGITS) => {
                Some(p.parse().map_err(|_| KeyError::Part(s.to_owned()))?)
            }
            Some(_) => return Err(KeyError::Part(s.to_owned())),
            None => None,
        };
        Ok(ItemKey {
            org: org.to_owned(),
            number,
            part,
        })
    }
}

impl fmt::Display for ItemKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.org, self.number)?;
        match self.part {
            Some(part) => write!(f, ".{part}"),
            None => Ok(()),
        }
    }
}

impl TryFrom<String> for ItemKey {
    type Error = KeyError;

    fn try_from(s: String) -> Result<ItemKey, KeyError> {
        s.parse()
    }
}

impl From<ItemKey> for String {
    fn from(key: ItemKey) -> String {
        key.to_string()
    }
}

impl JsonSchema for ItemKey {
    fn schema_name() -> Cow<'static, str> {
        "ItemKey".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "An org prefix, a dash and a number: AC-12. A part adds a dot and its number: AC-12.1.",
            "pattern": "^[A-Z][A-Z0-9]{1,9}-[1-9][0-9]{0,17}(\\.[1-9][0-9]{0,8})?$"
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> ItemKey {
        s.parse().unwrap()
    }

    #[test]
    fn parse_and_print() {
        let k = key("AC-12");
        assert_eq!((k.org(), k.number()), ("AC", 12));
        assert_eq!(k.to_string(), "AC-12");
        assert_eq!(ItemKey::new("AD2", 7).unwrap(), key("AD2-7"));
    }

    #[test]
    fn refuse_malformed() {
        for bad in [
            "",
            "AC",
            "AC-",
            "ac-12",
            "S-12",
            "2B-12",
            "AC-0",
            "AC-012",
            "AC-12a",
            "AC--1",
            "ABCDEFGHIJK-1",
            "AC-1234567890123456789",
            "AC-12.",
            "AC-12.0",
            "AC-12.01",
            "AC-12.1a",
            "AC-12.1.2",
            "AC-.1",
            "AC-12.1234567890",
        ] {
            assert!(bad.parse::<ItemKey>().is_err(), "{bad:?} parsed");
        }
        assert!(ItemKey::new("AC", 0).is_err());
        assert!(ItemKey::new("ac", 1).is_err());
        assert!(matches!(
            "AC-12.0".parse::<ItemKey>(),
            Err(KeyError::Part(_))
        ));
    }

    #[test]
    fn part_keys() {
        let p = key("AC-11.1");
        assert_eq!((p.org(), p.number(), p.part()), ("AC", 11, Some(1)));
        assert!(p.is_part());
        assert_eq!(p.to_string(), "AC-11.1");
        assert_eq!(p.parent(), Some(key("AC-11")));
        assert_eq!(key("AC-11").part_key(1).unwrap(), p);
        assert!(!key("AC-11").is_part());
        assert_eq!(key("AC-11").parent(), None);
        assert!(p.part_key(2).is_err());
        assert!(key("AC-11").part_key(0).is_err());
        assert!(key("AC-11") < key("AC-11.1"));
        assert!(key("AC-11.2") < key("AC-11.10"));
        assert!(key("AC-11.10") < key("AC-12"));
        assert_eq!(serde_json::to_string(&p).unwrap(), "\"AC-11.1\"");
        assert_eq!(serde_json::from_str::<ItemKey>("\"AC-11.1\"").unwrap(), p);
    }

    #[test]
    fn scan_reads_part_keys() {
        assert_eq!(ItemKey::scan("thrum/AC-11.1"), [key("AC-11.1")]);
        assert_eq!(ItemKey::scan("feature/AC-11.1-totals"), [key("AC-11.1")]);
        assert_eq!(
            ItemKey::scan("[api 1/2] fix(import): x (AC-11.1)"),
            [key("AC-11.1")]
        );
        assert_eq!(
            ItemKey::scan("Refs: AC-11.2, AC-11"),
            [key("AC-11.2"), key("AC-11")]
        );
        // A trailing dot is the sentence's.
        assert_eq!(ItemKey::scan("Fixed in AC-11."), [key("AC-11")]);
        assert_eq!(ItemKey::scan("AC-11.x"), [key("AC-11")]);
        assert_eq!(ItemKey::scan("AC-11.1."), [key("AC-11.1")]);
        for none in [
            "AC-11.0",
            "AC-11.01",
            "AC-11.1a",
            "thrum/ac-11.1",
            "xSB-11.1",
        ] {
            assert!(ItemKey::scan(none).is_empty(), "{none:?}");
        }
    }

    #[test]
    fn scan_branches_trailers_and_titles() {
        assert_eq!(ItemKey::scan("fix/AC-12-totals"), [key("AC-12")]);
        assert_eq!(
            ItemKey::scan("Refs: AC-12 [1.2]\nFixes: OPS-709"),
            [key("AC-12"), key("OPS-709")]
        );
        assert_eq!(
            ItemKey::scan("[api 2/3] fix(ticket): AC-3, AC-41"),
            [key("AC-3"), key("AC-41")]
        );
        assert_eq!(ItemKey::scan("feat_SB-5"), [key("AC-5")]);
    }

    #[test]
    fn scan_skips_what_is_not_a_key() {
        for none in [
            "fix/ac-12-totals",
            "xSB-12",
            "9SB-12",
            "AC-12a",
            "AC-012",
            "S-1",
            "release v1.2.3",
            "",
        ] {
            assert!(ItemKey::scan(none).is_empty(), "{none:?}");
        }
        assert_eq!(
            ItemKey::scan("fix/AC-1-AC-2-both"),
            [key("AC-1"), key("AC-2")]
        );
    }

    #[test]
    fn serde_uses_the_string_form() {
        let json = serde_json::to_string(&key("AC-12")).unwrap();
        assert_eq!(json, "\"AC-12\"");
        assert!(serde_json::from_str::<ItemKey>("\"ac-12\"").is_err());
    }
}
