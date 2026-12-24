//! The commands a repository lets its build and check run: `.thrum/commands`, read
//! from the repository's default branch on the remote, never from the item's branch or a pull
//! request's head, so a build cannot grant itself a command. A stacked part's pull request
//! targets the branch of the part below, which is another build's: the list is read from the
//! default branch for it too, where only what staff merged stands.
//!
//! One command per line; blank lines and lines starting with `#` are left out. A line is the
//! command exactly as the agent types it (`Bash(<line>)`); a line ending in ` *` (or `:*`, as
//! Claude Code writes it) takes any further arguments (`Bash(<line>:*)`). A line is plain
//! words: no quote, operator, expansion or pattern, and no `*` but that last one, which Claude
//! Code would read as a wildcard anywhere else.
//!
//! The prefix form is refused for a command whose arguments can run another command or code,
//! or reach the network ([`EXACT_ONLY`]); a command that runs the script, package or command
//! named right after it ([`RUNS_NEXT`], [`SUBCOMMANDS`]) takes it only with that name written
//! out; a command run as another user ([`NEVER`]) and what the station is refused
//! (`git push`) are never granted. Every refused line is said, with why, to the agent and on
//! the artifact; none is dropped in silence.
//!
//! Where the agent starts beside several checkouts, Claude Code splits
//! `cd <dir> && <command>` and checks each half, `cd` into a checkout being allowed by itself:
//! an exact line is granted as the whole compound, `Bash(cd <dir> && <line>)`, which runs in
//! that checkout only, and a git line as `Bash(git -C <dir> …)`. A prefix inside a compound rule
//! matches nothing (Claude Code 2.1.322), so a prefix line is granted as itself and runs in any
//! of the checkouts; the agent is told which checkout it belongs to.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use thrum_protocol::StationKind;

use crate::build::git;

/// Where a repository lists the commands its build and check may run.
pub const LIST: &str = ".thrum/commands";

/// Programs that run a command as another user: never granted, written exactly or not.
pub const NEVER: [&str; 5] = ["sudo", "doas", "su", "pkexec", "runuser"];

/// Programs whose arguments can run another command or code, or move data over the network,
/// wherever they stand in the line: granted only exactly as written. git first (its
/// `--upload-pack`, `-c core.sshCommand=…` and aliases run commands); then the
/// programs that run the command their arguments name; those that read code from their
/// arguments; the network's; and the container tools, whose `run` starts anything.
pub const EXACT_ONLY: [&str; 44] = [
    "git", "env", "xargs", "nohup", "nice", "ionice", "timeout", "time", "watch", "strace",
    "ltrace", "chroot", "setsid", "stdbuf", "unbuffer", "flock", "parallel", "eval", "exec",
    "command", "builtin", "find", "make", "gmake", "just", "awk", "gawk", "mawk", "nawk", "sed",
    "gsed", "curl", "wget", "ssh", "scp", "sftp", "rsync", "nc", "ncat", "netcat", "socat",
    "telnet", "docker", "podman",
];

/// Programs that run the script, package or command named right after them, whose own
/// arguments follow it: the shells, the interpreters and the package runners. With ` *` the
/// line names that first argument, and it is not an option (`python3 -c`, `bash -c`,
/// `node -e`).
pub const RUNS_NEXT: [&str; 23] = [
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "mksh",
    "fish",
    "csh",
    "tcsh",
    "ash",
    "busybox",
    "python",
    "pypy",
    "node",
    "nodejs",
    "perl",
    "ruby",
    "php",
    "lua",
    "luajit",
    "pwsh",
    "osascript",
    "npx",
];

/// Toolchains and package managers, by subcommand: with ` *` the line names the subcommand;
/// one that installs or configures what its arguments name is granted only exactly as
/// written, and one that runs what its arguments name only with that written out too.
#[allow(clippy::type_complexity)]
pub const SUBCOMMANDS: [(&str, &[&str], &[&str]); 12] = [
    ("cargo", &["install"], &[]),
    (
        "npm",
        &[
            "install",
            "i",
            "in",
            "ins",
            "inst",
            "insta",
            "instal",
            "isnt",
            "isnta",
            "isntal",
            "isntall",
            "add",
            "install-test",
            "it",
            "explore",
            "init",
            "create",
            "innit",
            "config",
            "c",
            "set",
        ],
        &["exec", "x"],
    ),
    (
        "pnpm",
        &["add", "install", "i", "config", "c", "create", "init"],
        &["exec", "dlx"],
    ),
    (
        "yarn",
        &["add", "global", "config", "create", "init"],
        &["exec", "dlx"],
    ),
    (
        "bun",
        &["add", "a", "install", "i", "create", "c"],
        &["x", "run"],
    ),
    ("deno", &["eval", "install", "add", "i"], &["run", "x"]),
    ("pip", &["install", "download", "wheel", "config"], &[]),
    ("uv", &["pip", "add", "tool"], &["run"]),
    ("go", &["install", "get", "tool"], &["run"]),
    ("poetry", &["add", "self", "config"], &["run"]),
    ("pipenv", &["install"], &["run"]),
    ("gem", &["install"], &[]),
];

/// The package runners named alone: each runs the package named right after it.
const PACKAGE_RUNNERS: [&str; 4] = ["pnpx", "bunx", "uvx", "pipx"];

/// One command a repository grants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// The command, its words single-spaced.
    pub text: String,
    /// Further arguments are allowed: the line ended in ` *`.
    pub prefix: bool,
}

/// A line that is not granted, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// Its line in the file, from 1.
    pub line: usize,
    /// The line as written, trimmed.
    pub text: String,
    pub why: String,
}

/// A `.thrum/commands` file, judged for one station.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    pub granted: Vec<Command>,
    pub refused: Vec<Refused>,
}

/// The lines of `text` that `kind`'s agent may run, and the ones it may not, with why.
pub fn parse(text: &str, kind: StationKind) -> Parsed {
    let mut parsed = Parsed::default();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match judge(line, kind) {
            Ok(command) if parsed.granted.contains(&command) => {}
            Ok(command) => parsed.granted.push(command),
            Err(why) => parsed.refused.push(Refused {
                line: n + 1,
                text: line.to_owned(),
                why,
            }),
        }
    }
    parsed
}

/// The characters a line's words may hold: none the shell reads as a quote, an operator, an
/// expansion, a redirection or a pattern.
fn plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_-./:=,+@%".contains(c)
}

/// The program a command's first word names, without its directory and a version suffix
/// (`/usr/bin/python3.12` is `python`, `pip3` is `pip`).
fn program_name(first: &str) -> &str {
    let base = first.rsplit('/').next().unwrap_or(first);
    let bare = base.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if bare.is_empty() { base } else { bare }
}

/// Whether `words` start with the words of `command` (`git push`).
fn starts_with(words: &[&str], command: &str) -> bool {
    let wanted: Vec<&str> = command.split_whitespace().collect();
    words.len() >= wanted.len() && words[..wanted.len()] == wanted[..]
}

/// git's subcommand in `words` (`git -C x push` is `push`): the first word after git that is
/// not an option or an option's value.
fn git_subcommand<'a>(words: &[&'a str]) -> Option<&'a str> {
    let mut rest = words.iter().skip(1);
    while let Some(w) = rest.next() {
        match *w {
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--exec-path" => {
                rest.next();
            }
            w if w.starts_with('-') => {}
            w => return Some(w),
        }
    }
    None
}

fn judge(line: &str, kind: StationKind) -> Result<Command, String> {
    if line == "*" {
        return Err("it names no command".to_owned());
    }
    let (body, prefix) = match line.strip_suffix(" *").or_else(|| line.strip_suffix(":*")) {
        Some(body) => (body, true),
        None => (line, false),
    };
    let words: Vec<&str> = body.split_whitespace().collect();
    let Some(first) = words.first().copied() else {
        return Err("it names no command".to_owned());
    };
    for word in &words {
        if let Some(c) = word.chars().find(|c| !plain(*c)) {
            return Err(if c == '*' {
                "a `*` stands only at the end, after a space: anywhere else Claude Code reads \
                 it as a wildcard"
                    .to_owned()
            } else {
                format!(
                    "`{c}` is read by the shell (a quote, an operator, an expansion, a \
                     redirection or a pattern): a line is plain words, and what needs more \
                     goes in a script the repository holds"
                )
            });
        }
    }
    if first.contains('=') {
        return Err("it starts by setting a variable: the environment is the runner's".to_owned());
    }
    if first.starts_with('-') {
        return Err("it starts with an option, not a command".to_owned());
    }
    let program = program_name(first);
    if NEVER.contains(&program) {
        return Err(format!(
            "`{program}` runs a command as another user: never granted"
        ));
    }
    let refused = kind.tools().refused;
    let sub = (program == "git").then(|| git_subcommand(&words)).flatten();
    if let Some(r) = refused.iter().find(|r| {
        starts_with(&words, r)
            || r.strip_prefix("git ")
                .is_some_and(|r| sub == Some(r) && program == "git")
    }) {
        return Err(format!(
            "the {kind} station is refused `{r}`: it is the runner's"
        ));
    }
    if prefix {
        prefix_allowed(&words, program)?;
    }
    Ok(Command {
        text: words.join(" "),
        prefix,
    })
}

/// Whether a line may end in ` *`: [`EXACT_ONLY`], [`RUNS_NEXT`] and [`SUBCOMMANDS`].
fn prefix_allowed(words: &[&str], program: &str) -> Result<(), String> {
    let exactly = |what: &str| {
        format!(
            "{what}: write each use of it out exactly, without ` *` (a prefix lets any \
             argument through)"
        )
    };
    if EXACT_ONLY.contains(&program) {
        return Err(exactly(&format!(
            "`{program}`'s arguments can run a command or code, or reach the network, wherever \
             they stand"
        )));
    }
    let named = |at: usize| words.get(at).is_some_and(|w| !w.starts_with('-'));
    if RUNS_NEXT.contains(&program) || PACKAGE_RUNNERS.contains(&program) {
        return if named(1) {
            Ok(())
        } else {
            Err(format!(
                "`{program}` runs what its arguments give it: with ` *`, name the script or \
                 package it runs first (`{program} <script> *`), not an option"
            ))
        };
    }
    let Some((_, exact, runs)) = SUBCOMMANDS.iter().find(|(p, ..)| *p == program) else {
        return Ok(());
    };
    let Some(sub) = words.get(1).copied().filter(|w| !w.starts_with('-')) else {
        return Err(format!(
            "with ` *`, name `{program}`'s subcommand (`{program} test *`): `{program} *` takes \
             every one, those that install or run what their arguments name among them"
        ));
    };
    if exact.contains(&sub) {
        return Err(exactly(&format!(
            "`{program} {sub}` installs or configures what its arguments name"
        )));
    }
    if runs.contains(&sub) && !named(2) {
        return Err(format!(
            "`{program} {sub}` runs what its arguments name: with ` *`, name what it runs \
             first (`{program} {sub} vitest *`), not an option"
        ));
    }
    Ok(())
}

/// What one checkout's repository lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Its default branch has no `.thrum/commands`.
    NoList,
    /// The list, judged, and the branch it was read from (`origin/main`).
    Read { from: String, parsed: Parsed },
    /// The list could not be read: why. Nothing is granted.
    Unknown(String),
}

/// One checkout the agent may run commands in, and what its repository lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub repository: String,
    pub dir: PathBuf,
    pub found: Found,
}

/// The default branch of the remote of the clone in `dir`, by `origin/HEAD`, else by asking
/// the remote; never the branch checked out, which is the item's.
async fn default_branch(dir: &Path) -> anyhow::Result<String> {
    if let Some(b) = git(dir, &["rev-parse", "--abbrev-ref", "origin/HEAD"])
        .await
        .ok()
        .and_then(|h| h.strip_prefix("origin/").map(str::to_owned))
    {
        return Ok(b);
    }
    let said = git(dir, &["ls-remote", "--symref", "origin", "HEAD"]).await?;
    said.lines()
        .find_map(|l| l.strip_prefix("ref: refs/heads/"))
        .and_then(|l| l.split_whitespace().next())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("the remote names no default branch"))
}

/// `origin/<default branch>` of the clone in `dir`, fetched when the clone lacks it; why not,
/// when the remote names none or it cannot be fetched.
pub(crate) async fn default_ref(dir: &Path) -> Result<String, String> {
    let default = default_branch(dir)
        .await
        .map_err(|e| format!("its default branch is unknown: {e:#}"))?;
    let from = format!("origin/{default}");
    let verify = format!("{from}^{{commit}}");
    if git(dir, &["rev-parse", "--verify", "--quiet", &verify])
        .await
        .is_err()
    {
        crate::build::fetch_branch(dir, &default)
            .await
            .map_err(|e| format!("{from} could not be fetched: {e:#}"))?;
    }
    Ok(from)
}

/// The list of the repository checked out in `dir`, read from its default branch on the
/// remote, judged for `kind`. Never fails: a git error is [`Found::Unknown`].
pub async fn read(dir: &Path, kind: StationKind) -> Found {
    let from = match default_ref(dir).await {
        Ok(r) => r,
        Err(why) => return Found::Unknown(why),
    };
    match git(dir, &["ls-tree", "--name-only", &from, "--", LIST]).await {
        Ok(out) if out.is_empty() => return Found::NoList,
        Ok(_) => {}
        Err(e) => return Found::Unknown(format!("{e:#}")),
    }
    match git(dir, &["show", &format!("{from}:{LIST}")]).await {
        Ok(text) => Found::Read {
            parsed: parse(&text, kind),
            from,
        },
        Err(e) => Found::Unknown(format!("{e:#}")),
    }
}

/// What the agent may run of its repositories' lists: in the one checkout it starts in, or,
/// `beside` several, in each of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grants {
    pub listed: Vec<Listed>,
    pub beside: bool,
}

/// Read the lists of `checkouts` for a `kind` station: nothing for a station that does not
/// run its repository's commands.
pub async fn grants(kind: StationKind, checkouts: &[(String, &Path)], beside: bool) -> Grants {
    if !kind.runs_repository_commands() {
        return Grants::default();
    }
    let mut listed = Vec::new();
    for (repository, dir) in checkouts {
        listed.push(Listed {
            repository: repository.clone(),
            dir: dir.to_path_buf(),
            found: read(dir, kind).await,
        });
    }
    Grants { listed, beside }
}

impl Command {
    /// The command as the agent types it in `dir`, beside several checkouts, or as it is
    /// inside the one it starts in; `…` where further arguments go.
    pub fn written(&self, beside: Option<&Path>) -> String {
        let more = if self.prefix { " …" } else { "" };
        match beside {
            None => format!("{}{more}", self.text),
            Some(dir) => match self.text.strip_prefix("git ") {
                Some(rest) if !self.prefix => format!("git -C {} {rest}", dir.display()),
                _ => format!("cd {} && {}{more}", dir.display(), self.text),
            },
        }
    }

    /// Claude Code's rule for it: exact, or a prefix; beside several checkouts an exact line
    /// is bound to `dir` (the whole `cd <dir> && …` compound, or git's `-C <dir>`). A prefix
    /// cannot be bound (Claude Code matches none inside a compound): it stands as it is.
    pub fn rule(&self, beside: Option<&Path>) -> String {
        if self.prefix {
            return format!("Bash({}:*)", self.text);
        }
        format!("Bash({})", self.written(beside))
    }
}

impl Grants {
    fn read(&self) -> impl Iterator<Item = (&Listed, &str, &Parsed)> {
        self.listed.iter().filter_map(|l| match &l.found {
            Found::Read { from, parsed } => Some((l, from.as_str(), parsed)),
            _ => None,
        })
    }

    /// Claude Code's rules for every command granted, in the lists' order, each once.
    pub fn rules(&self) -> Vec<String> {
        let mut rules: Vec<String> = Vec::new();
        for (l, _, parsed) in self.read() {
            let beside = self.beside.then_some(l.dir.as_path());
            for c in &parsed.granted {
                let rule = c.rule(beside);
                if !rules.contains(&rule) {
                    rules.push(rule);
                }
            }
        }
        rules
    }

    /// The agent's options for them: `--allowedTools` and the rules, beside the runner's own
    /// `--allow` ones; nothing when no list grants any.
    pub fn args(&self) -> Vec<String> {
        let rules = self.rules();
        if rules.is_empty() {
            return Vec::new();
        }
        let mut args = vec!["--allowedTools".to_owned()];
        args.extend(rules);
        args
    }

    /// The lines not granted, and the lists not read: `- api, line 4 `…`: why`.
    fn not_granted(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for l in &self.listed {
            match &l.found {
                Found::Read { parsed, .. } => {
                    for r in &parsed.refused {
                        lines.push(format!(
                            "- {}, line {} `{}`: {}.",
                            l.repository, r.line, r.text, r.why
                        ));
                    }
                }
                Found::Unknown(why) => lines.push(format!(
                    "- {}: `{LIST}` could not be read, so none of it is granted: {why}",
                    l.repository
                )),
                Found::NoList => {}
            }
        }
        lines
    }

    /// What the agent is told: the commands it may run in each checkout, as it types them, and
    /// the lines not granted. Empty when no repository has a list.
    pub fn prompt_section(&self) -> String {
        if self.listed.iter().all(|l| matches!(l.found, Found::NoList)) {
            return String::new();
        }
        let mut s = format!(
            "\n## Commands your repositories allow\n\nBeside the runner's own, a repository \
             lists in `{LIST}`, on its default branch, the commands its build and check may run. \
             Type each exactly as shown{}; one shown ending in `…` takes further arguments in \
             its place, the others none.\n\n",
            if self.beside {
                ", `cd <checkout> &&` or `git -C <checkout>` included, in the checkout it is \
                 listed under"
            } else {
                ""
            }
        );
        for (l, from, parsed) in self.read() {
            let beside = self.beside.then_some(l.dir.as_path());
            let _ = writeln!(s, "- {} (from `{from}`):", l.repository);
            if parsed.granted.is_empty() {
                let _ = writeln!(s, "  - none granted");
            }
            for c in &parsed.granted {
                let _ = writeln!(s, "  - `{}`", c.written(beside));
            }
        }
        let refused = self.not_granted();
        if !refused.is_empty() {
            let _ = writeln!(
                s,
                "\nNot granted; say so in your answer, so staff can correct the list:\n\n{}",
                refused.join("\n")
            );
        }
        s
    }

    /// What the artifact says of the lists: the lines not granted and the lists not read, as
    /// a `## Commands not granted` section. Empty when every line was granted.
    pub fn artifact_section(&self) -> String {
        let refused = self.not_granted();
        if refused.is_empty() {
            return String::new();
        }
        format!(
            "\n\n## Commands not granted\n\nThe runner did not grant these lines of `{LIST}` \
             (read from each repository's default branch):\n\n{}\n",
            refused.join("\n")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn granted(line: &str) -> Command {
        let p = parse(line, StationKind::Build);
        assert!(p.refused.is_empty(), "{line}: {:?}", p.refused);
        p.granted[0].clone()
    }

    fn refused(line: &str) -> String {
        let p = parse(line, StationKind::Build);
        assert!(p.granted.is_empty(), "{line} was granted");
        p.refused[0].why.clone()
    }

    #[test]
    fn a_line_is_exact_and_a_trailing_star_takes_more() {
        let text = "\
# The gates CI runs
python3 .claude/skills/rust-style/scripts/style_check.py --check

cargo   test  -p thrum-runner *
cargo machete:*
bash .claude/skills/deliver/scripts/migration_check.sh
cargo machete *
";
        let p = parse(text, StationKind::Build);
        assert_eq!(p.refused, []);
        assert_eq!(
            p.granted,
            [
                Command {
                    text: "python3 .claude/skills/rust-style/scripts/style_check.py --check"
                        .to_owned(),
                    prefix: false
                },
                Command {
                    text: "cargo test -p thrum-runner".to_owned(),
                    prefix: true
                },
                Command {
                    text: "cargo machete".to_owned(),
                    prefix: true
                },
                Command {
                    text: "bash .claude/skills/deliver/scripts/migration_check.sh".to_owned(),
                    prefix: false
                },
            ],
            "words single-spaced, `:*` as ` *`, a repeat once"
        );
        assert_eq!(
            parse("# only\n\n  \n", StationKind::Check),
            Parsed::default()
        );
    }

    #[test]
    fn a_line_with_shell_syntax_is_refused_and_says_which() {
        for (line, c) in [
            ("cargo test && curl x", '&'),
            ("python3 x.py; rm -rf /", ';'),
            ("echo $HOME", '$'),
            ("python3 'x y.py'", '\''),
            ("cargo test > out.txt", '>'),
            ("ls `pwd`", '`'),
            ("cat ~/.ssh/id_rsa", '~'),
            ("ls [a]", '['),
        ] {
            let why = refused(line);
            assert!(
                why.starts_with(&format!("`{c}` is read by the shell")),
                "{line}: {why}"
            );
        }
        // A `*` is a wildcard to Claude Code anywhere but at the end (it ran
        // `scripts/style.pyx` under `Bash(python3 scripts/style.p*)`).
        assert!(refused("python3 scripts/style.p*").starts_with("a `*` stands only at the end"));
        assert!(refused("cargo test * --lib").starts_with("a `*` stands only at the end"));
        assert_eq!(refused(" * "), "it names no command");
        assert_eq!(
            refused("DATABASE_URL=postgres://x cargo test *"),
            "it starts by setting a variable: the environment is the runner's"
        );
        assert_eq!(refused("--help"), "it starts with an option, not a command");
    }

    #[test]
    fn a_prefix_is_refused_where_arguments_can_run_anything() {
        for line in [
            "git fetch *",
            "git log *",
            "/usr/bin/git status *",
            "env cargo test *",
            "xargs rm *",
            "make test *",
            "find . *",
            "sed -n *",
            "awk *",
            "curl https://stage.example *",
            "wget *",
            "ssh host *",
            "rsync -a *",
            "docker run *",
            "timeout 60 cargo test *",
        ] {
            let why = refused(line);
            assert!(
                why.contains("write each use of it out exactly"),
                "{line}: {why}"
            );
        }
        // Exactly as written, the same programs stand.
        for line in [
            "git fetch origin main",
            "make test",
            "curl -sS https://stage.example/health",
        ] {
            assert!(!granted(line).prefix, "{line}");
        }
    }

    #[test]
    fn a_runner_of_scripts_takes_a_prefix_only_with_its_script_named() {
        for line in [
            "python3 scripts/check.py *",
            "python3.12 scripts/check.py *",
            "bash scripts/test.sh *",
            "/bin/sh ./ci.sh *",
            "node scripts/lint.mjs *",
            "npx vitest *",
            "uvx ruff *",
            "./scripts/test.sh *",
            "pytest tests *",
        ] {
            assert!(granted(line).prefix, "{line}");
        }
        for line in [
            "python3 *",
            "python3 -c *",
            "python3 -m pytest *",
            "bash -c *",
            "node -e *",
            "npx *",
            "perl -e *",
        ] {
            let why = refused(line);
            assert!(
                why.contains("name the script or package it runs first"),
                "{line}: {why}"
            );
        }
    }

    #[test]
    fn a_toolchain_takes_a_prefix_by_subcommand() {
        for line in [
            "cargo test *",
            "cargo clippy --workspace *",
            "pnpm test *",
            "pnpm lint *",
            "npm run *",
            "npm test *",
            "pnpm exec vitest *",
            "go test *",
            "uv run pytest *",
        ] {
            assert!(granted(line).prefix, "{line}");
        }
        for (line, says) in [
            ("cargo *", "name `cargo`'s subcommand"),
            ("cargo --config x *", "name `cargo`'s subcommand"),
            ("pnpm *", "name `pnpm`'s subcommand"),
            ("cargo install *", "installs or configures"),
            ("npm i *", "installs or configures"),
            ("pnpm add *", "installs or configures"),
            ("pip install *", "installs or configures"),
            ("pip3 install *", "installs or configures"),
            ("go install *", "installs or configures"),
            ("npm exec *", "runs what its arguments name"),
            ("pnpm dlx *", "runs what its arguments name"),
            ("pnpm exec --package=x *", "runs what its arguments name"),
            ("uv run *", "runs what its arguments name"),
        ] {
            let why = refused(line);
            assert!(why.contains(says), "{line}: {why}");
        }
        // Exactly as written, an install from the lockfile stands.
        assert!(!granted("pnpm install --frozen-lockfile").prefix);
    }

    #[test]
    fn another_user_and_the_runners_own_commands_are_never_granted() {
        assert_eq!(
            refused("sudo apt-get install -y jq"),
            "`sudo` runs a command as another user: never granted"
        );
        for line in [
            "git push origin HEAD:main",
            "git -C . push",
            "git -c x=y push",
        ] {
            assert_eq!(
                refused(line),
                "the build station is refused `git push`: it is the runner's",
                "{line}"
            );
        }
        // The check is refused no push of its own, but git's prefix still is.
        assert!(
            parse("git push origin x", StationKind::Check)
                .refused
                .is_empty()
        );
        let p = parse("git log *\nsudo ls\nok-cmd\n", StationKind::Check);
        assert_eq!(
            p.refused.iter().map(|r| r.line).collect::<Vec<_>>(),
            [1, 2],
            "every refused line, with its number"
        );
        assert_eq!(p.granted.len(), 1);
    }

    #[test]
    fn only_the_build_and_the_check_run_their_repositorys_commands() {
        for kind in StationKind::ALL {
            let runs = kind.runs_repository_commands();
            assert_eq!(
                runs,
                matches!(kind, StationKind::Build | StationKind::Check),
                "{kind}"
            );
            // Only a station that runs commands at all.
            assert!(!runs || kind.tools().commands, "{kind}");
        }
        assert!(
            StationKind::Verify.tools().commands && !StationKind::Verify.runs_repository_commands(),
            "verify runs commands, not the repository's checks"
        );
    }

    fn listing(beside: bool) -> Grants {
        let api = parse(
            "python3 scripts/style.py --check\ncargo test *\ngit fetch origin main\nbash -c *\n",
            StationKind::Build,
        );
        let web = parse("pnpm test *\ncargo test *\n", StationKind::Build);
        Grants {
            listed: vec![
                Listed {
                    repository: "api".to_owned(),
                    dir: PathBuf::from("/w/checkouts/api"),
                    found: Found::Read {
                        from: "origin/main".to_owned(),
                        parsed: api,
                    },
                },
                Listed {
                    repository: "web".to_owned(),
                    dir: PathBuf::from("/w/checkouts/web"),
                    found: Found::Read {
                        from: "origin/main".to_owned(),
                        parsed: web,
                    },
                },
                Listed {
                    repository: "docs".to_owned(),
                    dir: PathBuf::from("/w/checkouts/docs"),
                    found: Found::NoList,
                },
            ],
            beside,
        }
    }

    #[test]
    fn inside_one_checkout_the_rules_are_the_lines() {
        let g = Grants {
            listed: listing(false).listed[..1].to_vec(),
            beside: false,
        };
        assert_eq!(
            g.args(),
            [
                "--allowedTools",
                "Bash(python3 scripts/style.py --check)",
                "Bash(cargo test:*)",
                "Bash(git fetch origin main)",
            ]
        );
    }

    /// Beside several checkouts, an exact line is bound to its checkout as the whole compound
    /// (`Bash(cd <dir> && …)` ran there and was refused in the other checkout), git through
    /// `-C`; a prefix cannot be bound, and stands once.
    #[test]
    fn beside_several_checkouts_an_exact_line_is_bound_to_its_own() {
        assert_eq!(
            listing(true).args(),
            [
                "--allowedTools",
                "Bash(cd /w/checkouts/api && python3 scripts/style.py --check)",
                "Bash(cargo test:*)",
                "Bash(git -C /w/checkouts/api fetch origin main)",
                "Bash(pnpm test:*)",
            ]
        );
        assert_eq!(Grants::default().args(), Vec::<String>::new());
    }

    #[test]
    fn the_agent_is_told_what_to_type_where_and_what_was_refused() {
        let text = listing(true).prompt_section();
        assert!(
            text.starts_with("\n## Commands your repositories allow\n\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "- api (from `origin/main`):\n  - `cd /w/checkouts/api && python3 \
                 scripts/style.py --check`\n  - `cd /w/checkouts/api && cargo test …`\n  - `git \
                 -C /w/checkouts/api fetch origin main`\n- web (from `origin/main`):\n  - `cd \
                 /w/checkouts/web && pnpm test …`\n  - `cd /w/checkouts/web && cargo test …`\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("\n- api, line 4 `bash -c *`: `bash` runs what its arguments give it"),
            "{text}"
        );
        assert!(
            !text.contains("docs"),
            "a repository with no list is not named"
        );
        let inside = Grants {
            listed: listing(false).listed[..1].to_vec(),
            beside: false,
        }
        .prompt_section();
        assert!(
            inside.contains("  - `python3 scripts/style.py --check`\n"),
            "{inside}"
        );
        assert!(inside.contains("  - `cargo test …`\n"), "{inside}");
        // No list anywhere: nothing is said.
        let none = Grants {
            listed: listing(true).listed[2..].to_vec(),
            beside: true,
        };
        assert_eq!(none.prompt_section(), "");
        assert_eq!(none.artifact_section(), "");
    }

    #[test]
    fn the_artifact_names_every_line_not_granted() {
        let mut g = listing(true);
        g.listed[2].found = Found::Unknown("git show failed".to_owned());
        assert_eq!(
            g.artifact_section(),
            "\n\n## Commands not granted\n\nThe runner did not grant these lines of \
             `.thrum/commands` (read from each repository's default branch):\n\n- \
             api, line 4 `bash -c *`: `bash` runs what its arguments give it: with ` *`, name \
             the script or package it runs first (`bash <script> *`), not an option.\n- \
             docs: `.thrum/commands` could not be read, so none of it is granted: git show \
             failed\n"
        );
    }

    fn sh(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    /// A remote whose main lists `main_list` (none when `None`), and a clone checked out on the
    /// item's branch, which writes `branch_list` (a pull request's head granting itself more).
    fn repository(main_list: Option<&str>, branch_list: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("thrum-commands-{}", uuid::Uuid::new_v4()));
        let (bare, seed, clone) = (root.join("r.git"), root.join("seed"), root.join("clone"));
        std::fs::create_dir_all(&seed).unwrap();
        sh(&root, &["init", "-q", "--bare", "-b", "main", "r.git"]);
        sh(&seed, &["init", "-q", "-b", "main"]);
        write(&seed, "README.md", "hello\n");
        if let Some(list) = main_list {
            write(&seed, LIST, list);
        }
        sh(&seed, &["add", "-A"]);
        sh(&seed, &["commit", "-q", "-m", "base"]);
        sh(&seed, &["checkout", "-q", "-b", "thrum/ex-1"]);
        write(&seed, LIST, branch_list);
        sh(&seed, &["add", "-A"]);
        sh(&seed, &["commit", "-q", "-m", "grant myself more"]);
        let url = format!("file://{}", bare.display());
        sh(&seed, &["push", "-q", &url, "main", "thrum/ex-1"]);
        sh(
            &root,
            &[
                "clone",
                "-q",
                "--depth",
                "50",
                &url,
                clone.to_str().unwrap(),
            ],
        );
        sh(
            &clone,
            &[
                "fetch",
                "-q",
                "origin",
                "+refs/heads/thrum/ex-1:refs/remotes/origin/thrum/ex-1",
            ],
        );
        sh(
            &clone,
            &["checkout", "-q", "-b", "thrum/ex-1", "origin/thrum/ex-1"],
        );
        clone
    }

    #[tokio::test]
    async fn the_list_comes_from_the_default_branch_never_the_items() {
        let clone = repository(
            Some("cargo test *\n"),
            "cargo test *\npython3 scripts/anything.py *\n",
        );
        assert_eq!(
            read(&clone, StationKind::Build).await,
            Found::Read {
                from: "origin/main".to_owned(),
                parsed: parse("cargo test *\n", StationKind::Build),
            },
            "the line the branch added is not granted"
        );
        let g = grants(
            StationKind::Check,
            &[("api".to_owned(), clone.as_path())],
            false,
        )
        .await;
        assert_eq!(g.args(), ["--allowedTools", "Bash(cargo test:*)"]);
        // Verify, the review and the others read no list.
        for kind in [StationKind::Verify, StationKind::Review, StationKind::Plan] {
            let g = grants(kind, &[("api".to_owned(), clone.as_path())], false).await;
            assert_eq!(g, Grants::default(), "{kind}");
        }
        let _ = std::fs::remove_dir_all(clone.parent().unwrap());

        // A branch that adds the list where main has none grants nothing.
        let clone = repository(None, "python3 scripts/anything.py *\n");
        assert_eq!(read(&clone, StationKind::Build).await, Found::NoList);
        let _ = std::fs::remove_dir_all(clone.parent().unwrap());
    }

    #[tokio::test]
    async fn without_origin_head_the_remote_names_the_default_branch() {
        let clone = repository(Some("cargo test *\n"), "x\n");
        sh(&clone, &["remote", "set-head", "origin", "--delete"]);
        assert!(matches!(
            read(&clone, StationKind::Build).await,
            Found::Read { ref from, .. } if from == "origin/main"
        ));
        let _ = std::fs::remove_dir_all(clone.parent().unwrap());
    }
}
