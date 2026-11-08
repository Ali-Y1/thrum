//! The forms a secret's value may take in what a run writes: as it is, base64
//! (standard and URL-safe, at each of the three byte alignments it can have inside a longer
//! encoded stream), hex, URL-encoded and JSON-escaped. Text has every form replaced by
//! `[secret NAME]`; a binary file that holds one is refused, since replacing bytes in it
//! would break it.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};

/// Values shorter than this are left alone: they would mangle ordinary text and hide
/// nothing.
pub const MIN_VALUE: usize = 4;

/// The shortest base64 fragment searched for: a shorter one matches ordinary text by chance.
const MIN_FRAGMENT: usize = 6;

/// One form of a value, with what it is called in a refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    pub kind: &'static str,
    pub text: String,
}

/// Every distinct form of `value`, longest first, so a form that contains another is taken
/// out whole.
pub fn forms(value: &str) -> Vec<Form> {
    let bytes = value.as_bytes();
    let mut out: Vec<Form> = Vec::new();
    let mut add = |kind: &'static str, text: String| {
        if !text.is_empty() && !out.iter().any(|f| f.text == text) {
            out.push(Form { kind, text });
        }
    };
    add("as it is", value.to_owned());
    // Whole encodings first, padded and not, then the fragments a value leaves inside a
    // longer stream at each alignment.
    for (kind, engine, padded) in [
        ("base64", &STANDARD_NO_PAD, &STANDARD),
        ("URL-safe base64", &URL_SAFE_NO_PAD, &URL_SAFE),
    ] {
        add(kind, padded.encode(bytes));
        add(kind, engine.encode(bytes));
        for shift in 0..3usize {
            let mut shifted = vec![0u8; shift];
            shifted.extend_from_slice(bytes);
            let encoded = engine.encode(&shifted);
            // The characters made of the value's bits alone: skip those that mix in the
            // leading bytes, and the last one when it is completed by padding bits.
            let start = (shift * 8).div_ceil(6);
            let end = shifted.len() * 8 / 6;
            if end > start && end - start >= MIN_FRAGMENT {
                add(kind, encoded[start..end].to_owned());
            }
        }
    }
    add("hex", hex(bytes, false));
    add("hex", hex(bytes, true));
    add("URL-encoded", percent(bytes, false, false));
    add("URL-encoded", percent(bytes, true, false));
    add("URL-encoded", percent(bytes, false, true));
    add("JSON-escaped", json_escaped(value, false));
    add("JSON-escaped", json_escaped(value, true));
    if value.contains('/') {
        add(
            "JSON-escaped",
            json_escaped(value, false).replace('/', "\\/"),
        );
        add(
            "JSON-escaped",
            json_escaped(value, true).replace('/', "\\/"),
        );
    }
    out.sort_by_key(|f| std::cmp::Reverse(f.text.len()));
    out
}

fn hex(bytes: &[u8], upper: bool) -> String {
    bytes
        .iter()
        .map(|b| {
            if upper {
                format!("{b:02X}")
            } else {
                format!("{b:02x}")
            }
        })
        .collect()
}

/// `encodeURIComponent`: everything but the unreserved characters as `%XX`; `form` writes a
/// space as `+` (a form body or a query), `lower` the hex digits in lower case.
fn percent(bytes: &[u8], lower: bool, form: bool) -> String {
    let mut out = String::new();
    for &b in bytes {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            b' ' if form => out.push('+'),
            _ if lower => out.push_str(&format!("%{b:02x}")),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The value inside a JSON string: as serde writes it, or with every character outside
/// ASCII as `\uXXXX` (surrogate pairs above the BMP), as `json.dumps` does.
fn json_escaped(value: &str, ascii: bool) -> String {
    let quoted = serde_json::to_string(value).expect("a string serializes");
    let inner = &quoted[1..quoted.len() - 1];
    if !ascii {
        return inner.to_owned();
    }
    let mut out = String::new();
    for c in inner.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

/// Every name and form of `secrets` worth searching for, longest form first.
pub fn table<'a>(secrets: impl Iterator<Item = (&'a String, &'a String)>) -> Vec<(&'a str, Form)> {
    let mut all: Vec<(&str, Form)> = secrets
        .filter(|(_, v)| v.len() >= MIN_VALUE)
        .flat_map(|(name, value)| forms(value).into_iter().map(move |f| (name.as_str(), f)))
        .collect();
    all.sort_by_key(|(_, f)| std::cmp::Reverse(f.text.len()));
    all
}

/// `text` with every form of every secret replaced by `[secret NAME]`.
pub fn text(table: &[(&str, Form)], text: &str) -> String {
    let mut out = text.to_owned();
    for (name, form) in table {
        if out.contains(form.text.as_str()) {
            out = out.replace(form.text.as_str(), &format!("[secret {name}]"));
        }
    }
    out
}

/// The first secret, and the form, that a binary file holds.
pub fn found_in<'a>(table: &'a [(&'a str, Form)], bytes: &[u8]) -> Option<(&'a str, &'a Form)> {
    table.iter().find_map(|(name, form)| {
        let needle = form.text.as_bytes();
        bytes
            .windows(needle.len())
            .any(|w| w == needle)
            .then_some((*name, form))
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const VALUE: &str = "tok/en+12 3?é";

    fn redacted(text_in: &str) -> String {
        let secrets = BTreeMap::from([("STAGE_TOKEN".to_owned(), VALUE.to_owned())]);
        text(&table(secrets.iter()), text_in)
    }

    fn assert_gone(form: &str) {
        let out = redacted(&format!("before {form} after"));
        assert!(out.contains("[secret STAGE_TOKEN]"), "{form}: {out}");
        assert!(!out.contains(form), "{form}: {out}");
    }

    #[test]
    fn as_it_is() {
        assert_eq!(redacted(&format!("x{VALUE}y")), "x[secret STAGE_TOKEN]y");
    }

    #[test]
    fn base64_whole_and_at_every_alignment() {
        for engine in [&STANDARD, &URL_SAFE, &STANDARD_NO_PAD, &URL_SAFE_NO_PAD] {
            assert_gone(&engine.encode(VALUE));
            // Inside a longer stream, the value starting at each of the three alignments.
            for prefix in ["", "a", "ab", "abc", "abcd"] {
                let stream = engine.encode(format!("{prefix}{VALUE}\nand more after it"));
                let out = redacted(&stream);
                assert!(
                    out.contains("[secret STAGE_TOKEN]"),
                    "{prefix:?}: {stream} → {out}"
                );
            }
        }
        // The value's own characters are gone, whatever is left of the stream around it.
        let stream = STANDARD.encode(format!("ab{VALUE}cd"));
        let out = redacted(&stream);
        let inner = &STANDARD_NO_PAD.encode(format!("\0\0{VALUE}"))[3..20];
        assert!(!out.contains(inner), "{out}");
    }

    #[test]
    fn hex_in_both_cases() {
        assert_gone(&hex(VALUE.as_bytes(), false));
        assert_gone(&hex(VALUE.as_bytes(), true));
    }

    #[test]
    fn url_encoded_as_a_component_and_a_form() {
        assert_gone("tok%2Fen%2B12%203%3F%C3%A9");
        assert_gone("tok%2fen%2b12%203%3f%c3%a9");
        assert_gone("tok%2Fen%2B12+3%3F%C3%A9");
    }

    #[test]
    fn json_escaped_as_serde_and_as_ascii() {
        let secrets = BTreeMap::from([("QUOTED".to_owned(), "a\"b\\c/d\né".to_owned())]);
        let t = table(secrets.iter());
        for form in [r#"a\"b\\c/d\né"#, r#"a\"b\\c/d\né"#, r#"a\"b\\c\/d\né"#] {
            let out = text(&t, &format!("{{\"v\": \"{form}\"}}"));
            assert_eq!(out, "{\"v\": \"[secret QUOTED]\"}", "{form}");
        }
    }

    #[test]
    fn short_values_and_unrelated_text_stay() {
        let secrets = BTreeMap::from([("PIN".to_owned(), "123".to_owned())]);
        assert!(table(secrets.iter()).is_empty());
        assert_eq!(redacted("nothing to see here"), "nothing to see here");
    }

    #[test]
    fn a_binary_file_names_what_it_holds() {
        let secrets = BTreeMap::from([("STAGE_TOKEN".to_owned(), VALUE.to_owned())]);
        let t = table(secrets.iter());
        let mut png = vec![0x89, b'P', b'N', b'G', 0xff, 0x00];
        assert_eq!(found_in(&t, &png), None);
        png.extend_from_slice(STANDARD.encode(VALUE).as_bytes());
        png.push(0xfe);
        let (name, form) = found_in(&t, &png).unwrap();
        assert_eq!((name, form.kind), ("STAGE_TOKEN", "base64"));
        let mut raw = vec![0xff, 0xfe];
        raw.extend_from_slice(VALUE.as_bytes());
        assert_eq!(found_in(&t, &raw).unwrap().1.kind, "as it is");
    }
}
