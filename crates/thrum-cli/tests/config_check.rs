//! `thrumctl config check` reads a checkout's `.thrum/` and no board.

use std::path::{Path, PathBuf};
use std::process::Command;

fn checkout(files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("thrumctl-config-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    for (path, text) in files {
        let full = dir.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }
    dir
}

fn check(dir: &Path) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_thrumctl"))
        .args(["config", "check"])
        .arg(dir)
        .env("THRUM_URL", "http://127.0.0.1:9")
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn a_checkout_that_holds_exits_zero() {
    let dir = checkout(&[
        (".thrum/config.toml", "version = 1\n"),
        (".thrum/contract-paths", "src/ledger/\n"),
    ]);
    assert_eq!(check(&dir), (Some(0), "ok: .thrum/ holds\n".to_owned()));
}

#[test]
fn every_problem_is_a_line_and_the_exit_code_is_one() {
    let dir = checkout(&[
        (".thrum/config.toml", "version = 2\n"),
        (".thrum/contract-paths", "/\n"),
    ]);
    assert_eq!(
        check(&dir),
        (
            Some(1),
            ".thrum/config.toml: version: 2 is not a version this runner reads; write 1\n\
             .thrum/contract-paths:1: names no path\n"
                .to_owned()
        )
    );
}
