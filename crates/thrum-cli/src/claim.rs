//! A station's job in this session: claim, heartbeat, submit.

use super::*;

/// What a plan or spec says its item's build waits for, from a JSON file: an array
/// of `{key, until, reason}`; `until` left out waits for a merge.
pub fn read_waits(path: &Path) -> anyhow::Result<Vec<thrum_protocol::WaitAsk>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Ask {
        key: thrum_protocol::ItemKey,
        #[serde(default = "merged")]
        until: thrum_protocol::Until,
        reason: String,
    }
    fn merged() -> thrum_protocol::Until {
        thrum_protocol::Until::Merged
    }
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let asks: Vec<Ask> = serde_json::from_str(&text).with_context(|| {
        format!(
            "{} is not a JSON array of waits {{key, until?: merged|verified|released, reason}}",
            path.display()
        )
    })?;
    Ok(asks
        .into_iter()
        .map(|a| thrum_protocol::WaitAsk {
            key: a.key,
            until: a.until,
            reason: a.reason,
        })
        .collect())
}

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

/// The directory of a claim whose files its answer attaches: a session's
/// `THRUM_OUT_DIR`, as a runner's job has one.
pub const OUT_DIR: &str = "out";

/// Make the claim's [`OUT_DIR`] ready for `job`: empty when what it holds was saved for another
/// job (a claim nobody answered), kept when this job is claimed again.
fn prepare_out_dir(dir: &Path, job: uuid::Uuid) -> anyhow::Result<PathBuf> {
    let out = dir.join(OUT_DIR);
    let same_job = read_claim(dir).is_ok_and(|c| c.job.id == job);
    if !same_job && out.exists() {
        std::fs::remove_dir_all(&out).with_context(|| format!("emptying {}", out.display()))?;
    }
    std::fs::create_dir_all(&out)?;
    Ok(out)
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
            // The session's prompt reads the map's flows and nested screens.
            json!({ "station": station, "flows": true, "features": true,
                    "connections": RUN_HERE.iter().any(|k| k.as_str() == station) }),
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
    // Before the new claim replaces the old one: whose files `out/` holds is read from it.
    let out_dir = prepare_out_dir(dir, claimed.job.id)?;
    let claim_file = dir.join("claim.json");
    replace_private(&claim_file, &serde_json::to_vec_pretty(&claimed)?)?;
    let secrets_file = dir.join(SECRETS_FILE);
    let _ = std::fs::remove_file(&secrets_file);
    if !env.is_empty() {
        write_private(&secrets_file, secrets_env(&env).as_bytes())?;
    }
    let connections_file = dir.join(CONNECTIONS_FILE);
    let _ = std::fs::remove_file(&connections_file);
    if answer["connections"].is_object() {
        write_private(
            &connections_file,
            &serde_json::to_vec_pretty(&answer["connections"])?,
        )?;
    }
    for why in answer["connections_withheld"]
        .as_array()
        .into_iter()
        .flatten()
    {
        eprintln!("Connection left out: {}", why.as_str().unwrap_or("?"));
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
    // Work built outside the board, sent back to be fixed, has no spec.
    if job.fix_without_spec {
        let _ = writeln!(
            text,
            "# No approved spec\n\nThis item was built outside the board and has no approved \
             spec: there are no Tasks. Fix what \"Feedback from review\" names, on its branch \
             as it stands, with new commits on top; the contract and the pull requests under \
             Links say what the work is. Do not redo or widen it.\n"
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
    // A session's job attaches its files as a runner's does.
    let _ = writeln!(
        text,
        "# Files to attach\n\n\
         In this session THRUM_OUT_DIR is {out}: save there every file your answer should \
         carry (a screenshot that proves a step, a log), named as your task says. `thrumctl \
         submit` attaches them to your artifact, where the board shows the pictures as a \
         slideshow, in the order of their names. Never post evidence in the item's \
         conversation instead, and never leave it only in this session's own folders.\n",
        out = out_dir.display()
    );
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
    // A plan and a spec may say what the item's build waits for.
    if v3
        && matches!(
            job.station.kind,
            thrum_protocol::StationKind::Plan | thrum_protocol::StationKind::Spec
        )
    {
        let _ = writeln!(
            text,
            "\n\nWhen this item builds on work of another item of the org that is not on the \
             default branch yet, add `--waits-file <file>` on a pass: a JSON array of \
             `{{\"key\": \"AC-40\", \"until\": \"merged\" | \"verified\" | \"released\", \
             \"reason\": \"one line: what of it this item builds on\"}}`. The board holds this \
             item's build, and its parts', until each gets there, and shows staff the wait with \
             your reason. Check first where that item stands (`thrumctl show <key>`) and that \
             what you need is not there already."
        );
    }
    // A verify reports what it proved of the features its job names; a spec names those its
    // change touches.
    if job.station.kind == thrum_protocol::StationKind::Verify
        && job
            .features
            .as_ref()
            .is_some_and(|f| !f.to_prove().is_empty())
    {
        let _ = writeln!(
            text,
            "\n\nAdd `--feature-results-file <file>` with what you proved of each sub-feature \
             under \"Prove\" above: `{{\"features\": [{{\"id\", \"repository\", \
             \"sub_features\": [{{\"id\", \"status\": \"proved\" | \"failed\" | \
             \"unreachable\" | \"not_run\", \"entry_points\": [...], \"evidence\": [file \
             names you attach], \"requests\": [...], \"second_view\"?, \"reason\"?}}]}}], \
             \"notes\"?: [{{\"feature\", \"kind\": \"drift\" | \"gotcha\", \"text\"}}]}}`. \
             Your verdict follows it: a failed sub-feature fails it, and a pass needs every one \
             proved."
        );
    }
    if job.station.kind == thrum_protocol::StationKind::Spec && job.features.is_some() {
        let _ = writeln!(
            text,
            "\n\nOn a pass, add `--features-file <file>`: a JSON array of `{{\"id\", \
             \"repository\"?, \"change\": \"add\" | \"change\" | \"remove\" | \"uses\", \
             \"sub_features\"?: [...]}}`, every feature your change touches; verify proves those \
             sub-features."
        );
    }
    // A verify says what it saw of the app's screens.
    if job.station.kind == thrum_protocol::StationKind::Verify {
        let _ = writeln!(
            text,
            "\n\nAdd `--feature-map-file <file>` with what you saw of each screen you visited, \
             so the project's feature map stays right: a JSON array of `{{\"slug\", \
             \"reached\": true, \"title\"?, \"area\"?, \"url\"?: \"/path/from/the/app's/base\", \
             \"menu\"?: [label], \"summary\"?, \"notes\"?, \"fields\"?: [label], \
             \"actions\"?: [label], \"shortcuts\"?: [{{\"keys\", \"does\"}}], \"api\"?: \
             [{{\"method\", \"path\"}}]}}` (the map's slug for a screen it has; a new one with a \
             title), and `{{\"slug\", \"reached\": false, \"reason\"}}` for one you could not \
             reach as the map says. Labels, never values of the data you saw."
        );
    }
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
                "- {}: build on the up-to-date default branch; the draft pull request targets it. \
                 A new branch starts from `origin/<default>`; an existing one merges it in \
                 first (`git merge --no-ff`) when it is behind, never a rebase.",
                r.name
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

/// The file a claim keeps the station's connections in, for [`run_here`].
pub const CONNECTIONS_FILE: &str = "connections.json";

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

/// The claim as the runner's client takes it, with the claim's secrets and connections, so what
/// leaves is redacted.
pub(super) fn leased(c: &Claimed, dir: &Path) -> Leased {
    let env = std::fs::read_to_string(dir.join(SECRETS_FILE))
        .map(|t| read_secrets_env(&t))
        .unwrap_or_default();
    let connections: Connections = std::fs::read(dir.join(CONNECTIONS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut redact = env.clone();
    redact.extend(connections.env.0.clone());
    Leased {
        job: c.job.clone(),
        job_token: c.job_token.clone(),
        lease_seconds: c.lease_seconds,
        env: SecretEnv(env.clone()),
        github_tokens: Default::default(),
        connections,
        redact: SecretEnv(redact),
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

/// Whether `dir` holds a claim the board still leases to this session: a session
/// claims a station when it starts the work, so the board shows it running, and `post`
/// answers that job when the work is done. `false` when the folder holds no claim, or one the
/// board no longer leases (it lapsed, was sent or given back, or was answered from elsewhere):
/// the next claim of the folder replaces it. Holding it renews it. A board that cannot be
/// reached is an error, not a lost claim.
pub async fn holds_claim(dir: &Path, config: &Config) -> anyhow::Result<bool> {
    if !dir.join("claim.json").is_file() {
        return Ok(false);
    }
    match heartbeat(dir, config).await {
        Ok(()) => Ok(true),
        Err(e) if e.downcast_ref::<reqwest::Error>().is_some() => Err(e),
        Err(_) => Ok(false),
    }
}

/// Where [`run_here`] works inside the claim's folder.
const RUN_DIR: &str = "run";

/// Forget an answered claim: its token, its secrets, its files, which are the artifact's now, and
/// what a stopped [`run_here`] left.
fn end_claim(dir: &Path) {
    for name in ["claim.json", SECRETS_FILE, CONNECTIONS_FILE] {
        let _ = std::fs::remove_file(dir.join(name));
    }
    for name in [OUT_DIR, RUN_DIR] {
        let _ = std::fs::remove_dir_all(dir.join(name));
    }
}

/// The stations that judge the work: on an item driven from a session they run in a session of
/// their own, never in the one that wrote it.
pub const RUN_HERE: [StationKind; 3] =
    [StationKind::Check, StationKind::Review, StationKind::Verify];

/// The person's own allow rules, beside the sign-in: one per line, `#` starts a comment.
pub const ALLOW_FILE: &str = "allow";

fn default_allowed() -> Vec<String> {
    thrum_runner::agent::DEFAULT_ALLOWED
        .iter()
        .map(|rule| (*rule).to_owned())
        .collect()
}

/// What an agent started here may run, and in words where that comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowedHere {
    pub rules: Vec<String>,
    pub from: String,
}

/// What an agent started here may run: `given`, else the rules in `file`, else a runner's own
/// defaults. As with a runner's `--allow`, rules replace the defaults.
pub fn allowed_here(given: Vec<String>, file: &Path) -> anyhow::Result<AllowedHere> {
    if !given.is_empty() {
        return Ok(AllowedHere {
            rules: given,
            from: "given with --allow".to_owned(),
        });
    }
    let path = file.display();
    let defaults = |why: String| AllowedHere {
        rules: default_allowed(),
        from: format!("a runner's defaults, as {why}"),
    };
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(defaults(format!("there is no {path}")));
        }
        Err(e) => return Err(e).with_context(|| format!("reading {path}")),
    };
    let rules: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect();
    Ok(if rules.is_empty() {
        defaults(format!("{path} names none"))
    } else {
        AllowedHere {
            rules,
            from: format!("from {path}"),
        }
    })
}

/// How [`run_here`] starts its agent and reaches GitHub.
#[derive(Debug, Clone)]
pub struct Here {
    pub agent: AgentSpec,
    /// The commands its agent may run, as a runner's `--allow`.
    pub allowed: Vec<String>,
    pub github_api: String,
    /// Else `gh`'s own login.
    pub github_token: Option<String>,
}

impl Default for Here {
    fn default() -> Here {
        Here {
            agent: AgentSpec::claude(None),
            allowed: default_allowed(),
            github_api: "https://api.github.com".to_owned(),
            github_token: None,
        }
    }
}

/// Run `station` on `key` on this machine as a runner does: the runner's own code, in
/// fresh checkouts, with an agent that starts knowing nothing of this session. Answers the job
/// `dir` holds, else claims it first. A run that broke before it answered leaves the claim, so
/// running it again starts it over on the same job. One at a time per `dir`.
pub async fn run_here(
    config: &Config,
    key: &str,
    station: &str,
    dir: &Path,
    here: Here,
) -> anyhow::Result<Outcome> {
    let kind: StationKind = serde_json::from_value(Value::String(station.to_owned()))
        .with_context(|| format!("{station:?} is not a station"))?;
    if !RUN_HERE.contains(&kind) {
        bail!(
            "--here runs the check, the review and the verify; the {station} is worked with the \
             person: `thrumctl claim {key} {station}`"
        );
    }
    std::fs::create_dir_all(dir)?;
    // Held until this returns, or the process ends.
    let lock = std::fs::File::create(dir.join("run.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            bail!("the {station} of {key} is already running here: wait for it")
        }
        Err(std::fs::TryLockError::Error(e)) => return Err(e).context("locking the claim"),
    }
    if !holds_claim(dir, config).await? {
        claim(config, key, station, dir).await?;
    }
    // A claim taken again after it lapsed keeps them too.
    let saved = dir.join(OUT_DIR);
    if std::fs::read_dir(&saved).is_ok_and(|mut files| files.next().is_some()) {
        bail!(
            "{} holds files this session saved for its own answer, which a fresh session does \
             not send: move them away, or answer with `thrumctl submit {}`",
            saved.display(),
            dir.display()
        );
    }
    // What a run that was stopped left would fail this one, or pass for its evidence.
    let work_dir = dir.join(RUN_DIR);
    if work_dir.exists() {
        std::fs::remove_dir_all(&work_dir)
            .with_context(|| format!("emptying {}", work_dir.display()))?;
    }
    let c = read_claim(dir)?;
    let leased = leased(&c, dir);
    let cfg = RunnerConfig {
        server: c.server.clone(),
        token: config.token.clone(),
        name: c.email.clone(),
        kind: RunnerKind::Session,
        agent: here.agent,
        checkout: true,
        work_dir,
        run_url: None,
        parallel: 1,
        wait_seconds: 0,
        allowed: here.allowed,
        github_api: here.github_api,
        github_token: here.github_token,
        chat: false,
        chat_seconds: 1,
        tasks: false,
        task_seconds: 1,
        routines: false,
        mcp_commands: true,
        health: Default::default(),
        min_free_mb: 0,
    };
    let outcome = thrum_runner::run_leased(&cfg, leased).await?;
    end_claim(dir);
    Ok(outcome)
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
    /// A fix round's review: a status for each of the job's `last_review.findings`.
    pub previous_findings: Vec<thrum_protocol::PreviousFinding>,
    /// The related item a triage rules this one a duplicate of; a `v3` job only.
    pub duplicate_of: Option<thrum_protocol::ItemKey>,
    /// The items a passing plan or spec says the item's build waits for; a `v3`
    /// job only.
    pub waits_for: Vec<thrum_protocol::WaitAsk>,
    /// The features a passing spec's change touches; a `v3` job only.
    pub features: Vec<thrum_protocol::FeatureChange>,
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
            fresh: false,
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
        previous_findings: answer.previous_findings,
        duplicate_of: answer.duplicate_of,
        waits_for: answer.waits_for,
        features: answer.features,
        cause: None,
        // Only a runner records what it checked out: a person's session reads its own.
        pull_requests: Vec::new(),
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
    submit_with_map(dir, config, answer, None).await
}

/// [`submit`], a verify attaching `feature_map` ([`feature_map_file`]'s bytes) as
/// `feature-map.json`, which the board merges into the project's map.
pub async fn submit_with_map(
    dir: &Path,
    config: &Config,
    answer: Answer,
    feature_map: Option<Vec<u8>>,
) -> anyhow::Result<Vec<String>> {
    submit_with_files(dir, config, answer, feature_map, None).await
}

/// [`submit_with_map`], a verify also attaching what it proved of the job's features
/// ([`feature_results_file`]) as `feature-results.json`: the verdict follows it, as
/// a runner's does.
pub async fn submit_with_files(
    dir: &Path,
    config: &Config,
    answer: Answer,
    feature_map: Option<Vec<u8>>,
    feature_results: Option<thrum_protocol::FeatureResults>,
) -> anyhow::Result<Vec<String>> {
    let c = read_claim(dir)?;
    let mut artifact = artifact_of(&c, answer);
    let mut attach: Vec<(&str, Vec<u8>)> = Vec::new();
    if c.job.station.kind == thrum_protocol::StationKind::Verify {
        thrum_runner::follow_features(&mut artifact, &c.job, feature_results.as_ref(), &[]);
    }
    if let Some(r) = &feature_results {
        if c.job.station.kind != thrum_protocol::StationKind::Verify {
            bail!("only a verify attaches feature results");
        }
        attach.push((
            thrum_protocol::FEATURE_RESULTS_FILE,
            serde_json::to_vec_pretty(r)?,
        ));
    }
    let mut reasons: Vec<String> = match artifact.validate() {
        Ok(()) => Vec::new(),
        Err(errors) => errors.iter().map(ToString::to_string).collect(),
    };
    // A fix round's statuses answer the job's last review, or the board refuses them.
    reasons.extend(
        artifact
            .previous_findings_problems(&c.job)
            .iter()
            .map(ToString::to_string),
    );
    if !reasons.is_empty() {
        bail!("the artifact is malformed:\n- {}", reasons.join("\n- "));
    }
    let board = Board::new(&c.server, &config.token);
    let leased = leased(&c, dir);
    if let Some(bytes) = feature_map {
        if c.job.station.kind != thrum_protocol::StationKind::Verify {
            bail!("only a verify attaches a feature map");
        }
        attach.push((thrum_protocol::FEATURE_MAP_FILE, bytes));
    }
    // The files the session saved for its answer, as a runner attaches a job's.
    let out_dir = dir.join(OUT_DIR);
    if out_dir.is_dir() {
        for (name, flag) in [
            (thrum_protocol::FEATURE_MAP_FILE, "--feature-map-file"),
            (
                thrum_protocol::FEATURE_RESULTS_FILE,
                "--feature-results-file",
            ),
        ] {
            let file = out_dir.join(name);
            if file.is_file() {
                bail!(
                    "{} is checked before it is attached: pass it with `{flag} {}` and take it \
                     out of {}",
                    name,
                    file.display(),
                    out_dir.display()
                );
            }
        }
        match thrum_runner::upload_outputs(&board, &leased, &out_dir).await? {
            Ok((files, too_big)) => {
                artifact.files.extend(files);
                if !too_big.is_empty() {
                    artifact.body.push_str(&format!(
                        "\n\nNot attached (over the board's {} MB per file): {}.\n",
                        thrum_runner::FILE_LIMIT / (1024 * 1024),
                        too_big.join(", ")
                    ));
                }
            }
            // A binary file that holds a secret refuses them all.
            Err(reason) => bail!("{reason}"),
        }
    }
    for (name, bytes) in attach {
        let bytes = leased
            .redact
            .screen(name, bytes)
            .map_err(anyhow::Error::msg)?;
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let sha256 = thrum_protocol::Sha256::of(&bytes);
        board
            .upload(&leased, name, "application/json", bytes)
            .await?;
        artifact.files.push(thrum_protocol::FileRef {
            name: name.to_owned(),
            media_type: "application/json".to_owned(),
            sha256,
            bytes: size,
        });
    }
    match board.submit(&leased, &artifact).await? {
        Submitted::Accepted { flags } => {
            end_claim(dir);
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
