//! A station's job in this session: claim, heartbeat, submit.

use super::*;

/// What `claim` leaves in its folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claimed {
    pub job: Job,
    pub job_token: String,
    pub lease_seconds: i64,
    pub server: String,
    pub email: String,
}

/// The folder a claim lives in by default: `~/.cache/thrum/claims/<KEY>-<station>`.
pub fn claim_dir(key: &str, station: &str) -> PathBuf {
    home()
        .join(".cache/thrum/claims")
        .join(format!("{key}-{station}"))
}

/// Take `station`'s job on `key` into this session: the job, the earlier artifacts, the
/// conversation's files and the prompt land in `dir`. Returns the prompt's path.
pub async fn claim(
    config: &Config,
    key: &str,
    station: &str,
    dir: &Path,
) -> anyhow::Result<PathBuf> {
    let api = Api::from(config);
    let answer = api
        .post(
            &format!("/items/{key}/claim"),
            json!({ "station": station }),
        )
        .await?;
    // The secrets staff let sessions have: a file only this user reads, never
    // claim.json or the prompt.
    let env: BTreeMap<String, String> =
        serde_json::from_value(answer["env"].clone()).unwrap_or_default();
    let claimed = Claimed {
        job: serde_json::from_value(answer["job"].clone()).context("the board sent no job")?,
        job_token: answer["job_token"]
            .as_str()
            .context("no job token")?
            .to_owned(),
        lease_seconds: answer["lease_seconds"].as_i64().unwrap_or(0),
        server: config.server.clone(),
        email: config.email.clone(),
    };
    std::fs::create_dir_all(dir)?;
    let claim_file = dir.join("claim.json");
    replace_private(&claim_file, &serde_json::to_vec_pretty(&claimed)?)?;
    let secrets_file = dir.join(SECRETS_FILE);
    let _ = std::fs::remove_file(&secrets_file);
    if !env.is_empty() {
        write_private(&secrets_file, secrets_env(&env).as_bytes())?;
    }
    let leased = leased(&claimed, dir);
    let board = Board::new(&claimed.server, &config.token);
    let mut earlier = Vec::new();
    for id in &claimed.job.readable_artifacts {
        earlier.push(board.artifact(&leased, *id).await?);
    }
    let mut saved = attachments::Saved::new();
    let messages = claimed
        .job
        .conversation
        .as_ref()
        .map(|c| c.messages.clone())
        .unwrap_or_default();
    attachments::fetch(
        &board,
        &leased,
        &messages,
        &dir.join("attachments"),
        &mut saved,
    )
    .await;
    let job = &claimed.job;
    let v3 = job.schema == thrum_protocol::JobSchema::V3;
    let mut text = prompt::build(job, &earlier, &[], &[]);
    text.push_str(&prompt::read_conversation(&messages, &saved));
    if let Some(spec) = job
        .approved
        .get(&thrum_protocol::StationKind::Spec)
        .and_then(|id| earlier.iter().find(|a| a.id == *id))
    {
        let spec_file = dir.join("spec.md");
        std::fs::write(&spec_file, &spec.body)?;
        let _ = writeln!(
            text,
            "# The approved spec\n\nAlso saved at {}.\n",
            spec_file.display()
        );
    }
    if job.station.kind == thrum_protocol::StationKind::Build {
        text.push_str(&branch_brief(job));
    }
    if !env.is_empty() {
        let names: Vec<&str> = env.keys().map(String::as_str).collect();
        let _ = writeln!(
            text,
            "# Secrets\n\n\
             Staff gave this station {}. They are in {}, readable by you alone; load them for the \
             commands that need them with `set -a; . {}; set +a`. Never print them, and never \
             put them in a file, a commit, a message or the artifact: `thrumctl submit` takes \
             their values out of the artifact anyway.\n",
            names.join(", "),
            secrets_file.display(),
            secrets_file.display()
        );
    }
    let _ = writeln!(
        text,
        "# Answering from this session\n\n\
         You took this job into a person's own Claude Code session; nobody else works on it \
         until you answer or the lease ({} h) runs out. Work in the person's own checkouts, \
         following each repository's rules. When you are done, answer with exactly one \
         artifact:\n\n\
         ```\nthrumctl submit {dir} --verdict <pass|fail|needs_human|error> --summary \"one paragraph\" \
         --body-file <markdown with the sections named in your task> [--link pull_request=<url>]...{parts}{next}{decisions}\n```\n\n\
         Before a long pause, keep the job with `thrumctl heartbeat {dir}`.{parts_note}{next_note}{decisions_note}",
        claimed.lease_seconds / 3600,
        dir = dir.display(),
        parts = if job.station.kind == thrum_protocol::StationKind::Spec {
            " [--parts-file parts.json]"
        } else {
            ""
        },
        next = if v3 {
            " [--next-model <haiku|sonnet|opus> --next-effort <low|medium|high|xhigh|max>]"
        } else {
            ""
        },
        parts_note = match (job.station.kind, v3) {
            (thrum_protocol::StationKind::Spec, true) => {
                "\n\nA parts file is a JSON array, only when the work needs more than one pull \
                 request: `[{\"title\", \"repository\", \"tasks\", \"after\": [{\"part\": 1, \
                 \"wait\": \"stack\" | \"merged\"}], \"thinking\": {\"model\", \"effort\"}}]`. \
                 `stack` (the default) builds on the earlier part: in its repository on its \
                 branch, targeting it; `merged` waits for its merge, only for what git cannot \
                 carry. `thinking` is that part's build."
            }
            (thrum_protocol::StationKind::Spec, false) => {
                "\n\nA parts file is a JSON array: `[{\"title\", \"repository\", \"tasks\", \
                 \"after\": [1]}]`, `after` naming the parts each waits for to be merged."
            }
            _ => "",
        },
        next_note = if v3 {
            "\n\nOn a pass you may set the next station's thinking (`--next-model`, \
             `--next-effort`): light for a small change, careful for a migration. The workflow \
             step caps it."
        } else {
            ""
        },
        decisions = if v3 {
            " [--decisions-file decisions.json]"
        } else {
            ""
        },
        decisions_note = if v3 {
            "\n\nWhen you need a person's choice, ask it as a decision with its options and your \
             recommendation, never only in prose: `--decisions-file` is a JSON array of \
             `{\"id\": \"short-kebab-case\", \"question\", \"why\"?, \"options\": [{\"label\", \
             \"effect\"?, \"recommended\"?: true}], \"other\"?: true}` (1 to 6 options, at most \
             one recommended, at most 10 decisions; `other`, the default, lets staff answer in \
             their own words). Ask as few as you can, and decide yourself what the repository's \
             rules, the lessons or the decisions already made settle. Ask them with \
             `--verdict needs_human` (a one-line Handover is enough): the item waits for \
             staff's answers, then this station runs again with them. A passing plan or spec \
             may also ask them: staff answer before they approve it."
        } else {
            ""
        }
    );
    let prompt_file = dir.join("prompt.md");
    std::fs::write(&prompt_file, text)?;
    Ok(prompt_file)
}

/// Where a build from a session commits, and what it builds on and targets.
pub(super) fn branch_brief(job: &Job) -> String {
    let branch = job
        .item
        .branch
        .clone()
        // A `job/v2` names no branch: the board that sends one built on `cairn/<key>`.
        .unwrap_or_else(|| format!("cairn/{}", job.item.key.to_string().to_lowercase()));
    let mut t = format!(
        "# The branch\n\nCommit on `{branch}` in every repository you change. When it is on the \
         remote already, continue it; otherwise make it from the branch below.\n\n"
    );
    let only = job.item.part_of.as_ref().map(|p| p.repository.as_str());
    for r in &job.item.repositories {
        if only.is_some_and(|o| o != r.name) {
            continue;
        }
        let _ = match &r.base {
            Some(base) => writeln!(
                t,
                "- {}: build on `{base}`, the branch of the part below this one; the draft pull \
                 request targets `{base}`. A new branch starts from `origin/{base}`; an existing \
                 one merges `origin/{base}` in (`git merge --no-ff`) when it has commits the \
                 branch lacks. Never rebase or force-push. On a conflict, stop and hand over \
                 unless the person resolves it with you.",
                r.name
            ),
            None => writeln!(
                t,
                "- {}: build on the up-to-date default branch; the draft pull request targets it.{}",
                r.name,
                if job.item.part_of.as_ref().is_some_and(|p| p.behind) {
                    " The part below was merged with new commits: merge the default branch in \
                     first (`git merge --no-ff`), never a rebase."
                } else {
                    ""
                }
            ),
        };
    }
    if let Some(p) = &job.item.part_of {
        if let Some(stack) = p.stack {
            let _ = writeln!(
                t,
                "\nTitle the pull request `[{} {}/{}] <title in the repository's convention>`.",
                p.repository, stack.index, stack.size
            );
        }
    }
    t.push('\n');
    t
}

/// The file a claim keeps its secrets in, beside claim.json.
pub const SECRETS_FILE: &str = "secrets.env";

/// `export NAME='value'` lines a shell sources; a `'` in a value is written `'\''`.
pub fn secrets_env(env: &BTreeMap<String, String>) -> String {
    env.iter()
        .map(|(k, v)| format!("export {k}='{}'\n", v.replace('\'', "'\\''")))
        .collect()
}

/// The values of a [`secrets_env`] file back.
pub fn read_secrets_env(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (name, quoted) = line.strip_prefix("export ")?.split_once('=')?;
            let inner = quoted.strip_prefix('\'')?.strip_suffix('\'')?;
            Some((name.to_owned(), inner.replace("'\\''", "'")))
        })
        .collect()
}

/// Write `bytes` to a new file only its owner reads.
pub(super) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

/// Replaces `path` with a file only its owner reads, from its first byte: a token never sits in
/// a file others can open, however briefly.
pub(super) fn replace_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => write_private(path, bytes),
    }
}

/// The claim as the runner's client takes it, with the claim's secrets, so what leaves is
/// redacted.
pub(super) fn leased(c: &Claimed, dir: &Path) -> Leased {
    let env = std::fs::read_to_string(dir.join(SECRETS_FILE))
        .map(|t| read_secrets_env(&t))
        .unwrap_or_default();
    Leased {
        job: c.job.clone(),
        job_token: c.job_token.clone(),
        lease_seconds: c.lease_seconds,
        env: SecretEnv(env.clone()),
        github_tokens: Default::default(),
        connections: Default::default(),
        redact: SecretEnv(env),
    }
}

pub fn read_claim(dir: &Path) -> anyhow::Result<Claimed> {
    let text = std::fs::read_to_string(dir.join("claim.json")).with_context(|| {
        format!(
            "{} holds no claim: run `thrumctl claim` first",
            dir.display()
        )
    })?;
    Ok(serde_json::from_str(&text)?)
}

/// Keep the claimed job a while longer.
pub async fn heartbeat(dir: &Path, config: &Config) -> anyhow::Result<()> {
    let c = read_claim(dir)?;
    Board::new(&c.server, &config.token)
        .heartbeat(&leased(&c, dir))
        .await
}

/// What a session answers.
#[derive(Debug, Clone)]
pub struct Answer {
    pub verdict: Verdict,
    pub summary: String,
    pub body: String,
    pub links: Vec<Link>,
    /// A spec that splits its item: its parts.
    pub parts: Vec<thrum_protocol::PartPlan>,
    pub model: Option<String>,
    /// The model and effort it asks of the next station on the item; a `v3` job
    /// and a pass only.
    pub next: Option<Thinking>,
    /// What it asks staff to choose; a `v3` job, with needs_human or on a passing
    /// plan or spec.
    pub decisions: Vec<Decision>,
    /// What a review found; a `v3` job only.
    pub findings: Vec<thrum_protocol::Finding>,
    /// The related item a triage rules this one a duplicate of; a `v3` job only.
    pub duplicate_of: Option<thrum_protocol::ItemKey>,
}

/// The artifact a session's answer makes for the claimed job.
pub fn artifact_of(c: &Claimed, answer: Answer) -> Artifact {
    let job = &c.job;
    let now = Utc::now();
    Artifact {
        schema: job.schema.artifact(),
        id: Uuid::new_v4(),
        job: job.id,
        item: job.item.key.clone(),
        column: job.column,
        step: job.step,
        station: StationRef {
            kind: job.station.kind,
            name: job.station.name.clone(),
            version: job.station.version.clone(),
        },
        runner: RunnerRef {
            kind: RunnerKind::Session,
            id: c.email.clone(),
            run_url: None,
        },
        model: answer.model.map(|name| thrum_protocol::ModelRef {
            name,
            settings: Default::default(),
        }),
        started_at: job.issued_at,
        finished_at: now.max(job.issued_at),
        verdict: answer.verdict,
        summary: answer.summary.trim().to_owned(),
        body: answer.body,
        files: Vec::new(),
        links: answer.links,
        parts: answer.parts,
        next: answer.next,
        decisions: answer.decisions,
        findings: answer.findings,
        duplicate_of: answer.duplicate_of,
        inputs: Inputs {
            item_digest: job.item.digest(),
            artifacts: job.readable_artifacts.clone(),
        },
        // A person's session reports no usage to the board.
        cost: Cost {
            tokens_in: 0,
            tokens_out: 0,
            usd_micros: 0,
        },
    }
}

/// Parse `kind=url` (`pull_request=https://…`).
pub fn parse_link(text: &str) -> anyhow::Result<Link> {
    let (kind, url) = text
        .split_once('=')
        .context("a link is kind=url, e.g. pull_request=https://github.com/o/r/pull/1")?;
    let kind: LinkKind = serde_json::from_value(Value::String(kind.trim().to_owned()))
        .with_context(|| format!("{kind:?} is not a link kind"))?;
    Ok(Link {
        kind,
        url: url
            .trim()
            .parse()
            .with_context(|| format!("{url:?} is not a URL"))?,
        title: None,
    })
}

/// Answer the claimed job; the flags the board noted. A malformed answer is refused here,
/// before it leaves, with every reason.
pub async fn submit(dir: &Path, config: &Config, answer: Answer) -> anyhow::Result<Vec<String>> {
    let c = read_claim(dir)?;
    let artifact = artifact_of(&c, answer);
    if let Err(errors) = artifact.validate() {
        let reasons: Vec<String> = errors.iter().map(ToString::to_string).collect();
        bail!("the artifact is malformed:\n- {}", reasons.join("\n- "));
    }
    match Board::new(&c.server, &config.token)
        .submit(&leased(&c, dir), &artifact)
        .await?
    {
        Submitted::Accepted { flags } => {
            let _ = std::fs::remove_file(dir.join("claim.json"));
            let _ = std::fs::remove_file(dir.join(SECRETS_FILE));
            Ok(flags)
        }
        Submitted::Refused { details } => {
            bail!(
                "the board refused the artifact:\n- {}",
                details.join("\n- ")
            )
        }
    }
}
