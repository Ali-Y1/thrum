//! A commit's files read from git's objects, never from the work tree: a link, a filter or an
//! odd name there cannot change what is read.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::build::git;

/// One entry of a commit's tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub mode: String,
    pub oid: String,
    /// As git holds it: any bytes but NUL, `/`-separated.
    pub name: Vec<u8>,
}

impl Entry {
    pub fn path(&self) -> &Path {
        Path::new(OsStr::from_bytes(&self.name))
    }

    /// A regular file: not a symbolic link, not a submodule.
    pub fn is_file(&self) -> bool {
        self.mode.starts_with("100")
    }
}

/// Every entry of `rev`, folders walked, below `paths` when any is given.
pub async fn list(dir: &Path, rev: &str, paths: &[&str]) -> anyhow::Result<Vec<Entry>> {
    let mut args = vec!["ls-tree", "-r", "-z", "--full-tree", rev, "--"];
    args.extend(paths);
    let out = raw(dir, &args).await?;
    out.split(|b| *b == 0)
        .filter(|l| !l.is_empty())
        .map(|line| {
            let odd = || anyhow::anyhow!("git ls-tree said {}", String::from_utf8_lossy(line));
            let tab = line.iter().position(|b| *b == b'\t').ok_or_else(odd)?;
            let head = String::from_utf8_lossy(&line[..tab]);
            let mut words = head.split(' ');
            let (Some(mode), Some(_), Some(oid)) = (words.next(), words.next(), words.next())
            else {
                return Err(odd());
            };
            Ok(Entry {
                mode: mode.to_owned(),
                oid: oid.to_owned(),
                name: line[tab + 1..].to_vec(),
            })
        })
        .collect()
}

/// The bytes of a blob, no filter applied.
pub async fn blob(dir: &Path, oid: &str) -> anyhow::Result<Vec<u8>> {
    raw(dir, &["cat-file", "blob", oid]).await
}

/// What git says, byte for byte.
pub async fn raw(dir: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let out = tokio::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .await?;
    anyhow::ensure!(
        out.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(out.stdout)
}

/// The entries by name.
pub fn by_name(entries: Vec<Entry>) -> BTreeMap<Vec<u8>, Entry> {
    entries.into_iter().map(|e| (e.name.clone(), e)).collect()
}

/// The paths two trees do not hold alike.
pub fn differing(a: &BTreeMap<Vec<u8>, Entry>, b: &BTreeMap<Vec<u8>, Entry>) -> BTreeSet<Vec<u8>> {
    a.keys()
        .chain(b.keys())
        .filter(|p| a.get(*p) != b.get(*p))
        .cloned()
        .collect()
}

/// The paths HEAD changes since it left `target`, by the trees themselves: no attribute or
/// submodule setting hides one. Against every merge base, as `git diff <target>...HEAD` reads
/// one of several, picked by dates an author sets; and against `target` itself in a shallow
/// clone, which may not hold them all.
///
/// # Errors
/// The two share no commit here, or a tree could not be read.
pub async fn changed(dir: &Path, target: &str) -> anyhow::Result<BTreeSet<Vec<u8>>> {
    let bases = git(dir, &["merge-base", "--all", target, "HEAD"]).await?;
    let mut against: Vec<&str> = bases.lines().collect();
    if git(dir, &["rev-parse", "--is-shallow-repository"]).await? == "true" {
        against.push(target);
    }
    let head = by_name(list(dir, "HEAD", &[]).await?);
    let mut out = BTreeSet::new();
    for rev in against {
        out.extend(differing(&by_name(list(dir, rev, &[]).await?), &head));
    }
    Ok(out)
}
