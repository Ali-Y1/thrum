//! The server's layers point inward: this fails on a dependency that points outward.

use std::fs;
use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Lines of `file` outside comments that hold `needle`.
fn uses(file: &Path, needle: &str) -> Vec<String> {
    fs::read_to_string(file)
        .unwrap()
        .lines()
        .filter(|line| !line.trim_start().starts_with("//") && line.contains(needle))
        .map(|line| format!("{}: {}", file.display(), line.trim()))
        .collect()
}

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

#[test]
fn only_http_knows_about_http() {
    let mut files = Vec::new();
    sources(&src(), &mut files);
    let root = src();
    let mut found = Vec::new();
    for file in &files {
        // `lib.rs` and `main.rs` wire the layers together.
        if file.starts_with(root.join("http")) || file == &root.join("lib.rs") {
            continue;
        }
        if file == &root.join("main.rs") {
            continue;
        }
        found.extend(uses(file, "axum"));
        found.extend(uses(file, "crate::http"));
    }
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn handlers_hold_no_sql() {
    let mut files = Vec::new();
    sources(&src().join("http"), &mut files);
    let found: Vec<String> = files
        .iter()
        .flat_map(|file| uses(file, "sqlx::query"))
        .collect();
    assert_eq!(found, Vec::<String>::new());
}
