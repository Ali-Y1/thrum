# Running stations

A runner takes station jobs from the board and answers each with exactly one artifact. One binary, `thrum-runner`, everywhere. Each variable below is read under its
`CAIRN_*` name too until every deployment has moved, with a warning.

## On an attached device

1. Staff create a runner: `POST /api/v1/orgs/<KEY>/runners`
   `{ "name": "ali-laptop", "kind": "device", "labels": ["build", "stage-access"] }`.
   The answer carries the token once.
2. On the device:

   ```
   THRUM_SERVER=https://thrum.example THRUM_RUNNER_TOKEN=<token> THRUM_RUNNER_NAME=ali-laptop \
     thrum-runner --checkout
   ```

   It waits on the board for work (a long-polled lease, `--wait-seconds`, default 25), so a
   job starts as soon as it is queued. It runs `--parallel` jobs at once (default 2): a
   conversation waits on a person and must not hold up the rest. It takes the oldest job its
   labels cover, heartbeats while it works, and removes the job's work directory afterwards.
   `--once` takes one job and exits (code 3 when there was none).

   To keep it online, run it as a service, for example a systemd user unit:

   ```
   systemd-run --user --unit=thrum-runner --property=Restart=always \
     --property=WorkingDirectory=$HOME/.cache/thrum-runner \
     -E THRUM_SERVER=… -E THRUM_RUNNER_TOKEN=… -E THRUM_RUNNER_NAME=ali-laptop \
     -E THRUM_GITHUB_TOKEN=… thrum-runner --checkout
   ```

A job asks for labels (`runner_labels` in the workflow); a runner takes it only when it
carries all of them. Pause one with `PATCH /orgs/<KEY>/runners/<id> { "paused": true }`.

## In GitHub Actions

Copy [templates/thrum-station.yml](templates/thrum-station.yml) into a project's
repository, create a runner of kind `github` (it gets the label `github`), and point the
org's dispatch at the workflow. Jobs labelled `github` are then started there with
`thrum-runner --job <id>`; the artifact records the Actions run.

## Conversations

A triage job carries the item's conversation. The runner asks the agent for its first
message and posts it. Then it waits for the person's answer, long-polling the board, and
hands the answer to the same agent session, one turn after another. Each turn the agent
answers `{"reply": "…"}` to carry on, or the final station output with its last `reply`.
A turn whose answer holds neither (a question written as prose) is never posted: the same
session is asked once for the JSON object, and a second such answer in that turn ends the run
as `error`.

When nobody answers within the job's idle limit (the org's `triage_idle_seconds`, else the
board's `THRUM_CHAT_IDLE_SECONDS`, default 600), the run ends as `needs_human` with the open question. The item then waits in
Plan for the reporter, and their next message runs the chat again.

Claude Code keeps one session for the run: `--session-id` on the first turn, `--resume`
after. A plain agent is started once per turn with the whole transcript in its prompt and
`THRUM_TURN` in its environment.

## Board tasks

A runner takes the board's tasks, work that belongs to no item, only when it is told to:
`--tasks` (or `THRUM_RUNNER_TASKS=true`; off by default). Its lease then says `"tasks": true`,
and the board answers with a task only when there is no job and no chat turn for it (docs/api.md,
"Board tasks"). A task carries its own token, which may only heartbeat, report on and finish
that task. The one kind so far is `related_judge`: the runner judges five items per
Claude Code run, in `work-dir/task-<id>` (empty, removed after), with no tools, one turn, the
task's `--model` and `--effort` and its share of `max_usd_micros` as `--max-budget-usd`, none of
the runner user's settings or skills; each run may take `--task-seconds`
(`THRUM_RUNNER_TASK_SECONDS`, default 600). It sends each run's verdicts as it goes. A run whose
answer is not the asked JSON is asked once more; a part that fails twice is skipped (the runner
logs the start of the answer). The task ends with its cost, or with why it failed when no part
was judged.

### Connections

A lease may carry connections: the org's MCP servers granted to the job's station kind, to a
chat of its owner's role, or named by a routine. The runner writes one MCP config per run,
owner-only (the board's own `thrum` server when the station has it, and the connections with
the lease's secrets put into their `${NAME}`s), allows the board's tools and exactly the
lease's tools, adds "# Your connections" to the prompt, and takes the secrets' values out of
what the run reports. A connection that is a command reaches only a runner started with
`--mcp-commands` (`THRUM_RUNNER_MCP_COMMANDS=true`; off by default): without it the board leaves
such connections out of its runs and gives it no command's check (a `connection_check` task,
which starts the command, asks it for its tools over stdio within `--task-seconds`, at most 60,
and sends them). The command must be on this host's `PATH`; it gets the agent's environment,
which keeps `PATH` and `HOME` but none of the runner's tokens, and its connection's variables.

### Routines

A routine's run is a task too, handed only to a runner told to run routines as well:
`--tasks --routines` (or `THRUM_RUNNER_ROUTINES=true`; off by default). A routine reaches
outside systems with the org's secrets on its own schedule, so the runner's owner opts in; give
such a runner a label and the routines that need it `runner_labels`. The lease carries the
connections the routine names (above); a routine whose connection is a command needs
`--mcp-commands` too. The runner writes the run's MCP config beside `work-dir/routine-<id>`
(empty), and removes both when the run ends. Claude Code runs there with
`--strict-mcp-config` and that config, `--setting-sources project`, `--disable-slash-commands`,
no built-in tool (`--tools ""`), `--allowedTools` the routine's tools, its model, effort, budget
and turn limit, for at most its `timeout_seconds`. An answer that is not the asked JSON is asked for once
more in the same session; the report and findings are redacted of the delivered values before
they are sent.

## Board chat turns

A runner takes the board chat's turns only when it is told to: `--chat` (or
`THRUM_RUNNER_CHAT=true`; off by default). Its lease then says `"chat": true`, and the board may
answer with a chat turn instead of a job (docs/api.md, "A turn"); a runner without it never
gets one, and `--job` never asks. The chat file's `runner_labels` pick which runners may take
turns, as a job's labels do. Each turn takes one of the `--parallel` slots.

A turn runs Claude Code in print mode, in a directory of its own that holds nothing (no
checkout): `work-dir/chat-<chat id>`. Its options come from the turn, never from the runner:

- `--model` and `--effort` the board chose (Jev's tier, else the chat file's default);
- `--max-budget-usd` from `max_usd_micros`, written from the integer micro-dollars without a
  float (`50000` is `0.05`); none when `max_usd_micros` is 0, a turn without a dollar ceiling
  (the board keeps the chat's and the day's caps); and `--max-turns` from `max_steps`;
- `--tools` the built-in tools the turn's `tools` name (`Bash` for `Bash(thrumctl:*)`; an
  `mcp__…` tool is not a built-in), and `--allowedTools` exactly the turn's `tools`;
  `--strict-mcp-config`, with `--mcp-config` naming only the board's own server when the turn's
  tools name `mcp__thrum__search_items` or `mcp__thrum__read_item` (below); `--setting-sources project`
  and `--disable-slash-commands`, so the runner's user's settings, hooks, plugins, skills and
  `~/.claude/CLAUDE.md` do not reach the turn (its sign-in does); never a flag that skips
  permissions, so anything else the agent tries is refused;
- `--session-id` for a new session, or `--resume` when the board names the session this runner
  kept for the chat (its record is `work-dir/chat-<chat id>.session`) and its directory is
  still there. Otherwise, or when Claude Code no longer has that session, the turn starts a new
  one with the chat's history in the prompt. A chat's directory and record are removed after a
  day unused, the longest `idle_seconds` a chat file allows.

The agent starts with almost none of the runner's environment: `PATH`, `HOME`, the user, shell,
locale and terminal, `TMPDIR`, `TZ`, the `XDG_*` directories, proxies and CA certificates, and
Claude Code's own `ANTHROPIC_*` and `CLAUDE_*` settings. No `THRUM_*`, `CAIRN_*` or `GITHUB_*`
variable of the runner and no org secret reaches it. It gets `THRUM_URL` (the turn's
`board_url`, else the runner's `THRUM_SERVER`), `THRUM_TOKEN` (the turn's chat token) and
`THRUM_CHAT_TURN`, so `thrumctl` acts as the chat's owner, read only, in the chat's org. Install
`thrumctl` on the runner's `PATH`.

**The board's tools.** By default a turn may use the stations' MCP server (`thrum-runner mcp`,
"Tools each station gets") with the chat token in place of a job's: `search_items` asks
`GET /orgs/{key}/search` (the items the chat's owner may see like a text, by meaning, identifiers
and words) and `read_item` asks `GET /items/{key}`, both answering as the owner. A chat gets no
`list_decisions` (staff's, and a job's endpoint). The config, holding the chat token, is written
readable by its owner only to `work-dir/chat-<chat id>.mcp.json`, beside the chat's directory so
that stays empty, and removed when the run ends (one a crash left is swept after a day). A plain
agent gets no MCP server.

The prompt holds the org's `instructions`, who the person is (name, role, space, what they
see), how to find items (`search_items` first, by meaning, and `read_item`, when the turn's tools
name them) and to read the rest (`thrumctl board ORG [-q words]`, `thrumctl show KEY`,
`thrumctl projects ORG`), the actions the person's role may propose with their JSON, the
history (on a new session; a resumed one gets what changed since its last answer), and the
person's message. Every write is proposed with `thrumctl chat propose TURN '<action>'`, and the
agent tells the person it is done only once they confirm it. The fixed part of the prompt is
[`crates/thrum-runner/src/chat.md`](../crates/thrum-runner/src/chat.md).

A turn always ends with exactly one reply: the agent's final text, the model that answered, its
cost (`cost_usd_micros`, from Claude Code's `total_cost_usd`) and the session to resume. A run
that fails to start, exits non-zero, stops at its budget or step limit, or runs past
`--chat-seconds` (`THRUM_RUNNER_CHAT_SECONDS`, default 300) still replies, with `error: true`, the
reason, and what it cost so far; the session is then not kept. The chat token is taken out of
the reply's body (`[secret THRUM_TOKEN]`), as org secrets are taken out of artifacts; `thrumctl
chat propose` takes it out of a proposal too. The runner heartbeats the turn while it runs.

A plain agent (`--format plain`) gets the same prompt and environment, every turn with the
history, and answers with its reply text on standard output.

## Screenshots, and the conversation at every station

Every job carries the item's conversation. Its files, mostly screenshots, are fetched into
`_thrum_attachments/` beside the checkouts, inside the agent's working directory. The
prompt names each one with its path, and Claude Code's Read tool shows pictures. Triage
talks in the conversation. Plan, spec, build and the rest read it as it stood at their
lease, so a ruling staff made there reaches them.

## Model and effort

A workflow step may set `model` (`opus`, `sonnet`, … or a full name) and `effort` (`low`,
`medium`, `high`, `xhigh`, `max`). Staff set them per station in Settings → Workflow. The
step's are the default and the ceiling: each station may set the next one's
thinking (`next` in its answer; a spec sets each part's build with `parts[].thinking`), the
board caps that ask at the step's, and staff override it per item with `thrumctl think`. The
job says what applies (`station.model`, `station.effort`) and who chose it
(`station.chosen_by`: `step`, `artifact` or `staff`; `station.capped` when an ask was held to
the step). The runner passes them to Claude Code as `--model` and `--effort`, and the artifact
records the effort in `model.settings`. A job that names neither runs at the runner's own
defaults: `--model` when the runner was started with one, otherwise the device's Claude Code
settings.

The prompt of a `job/v3` asks every station for an optional `next: { model?, effort? }`, on
a pass only: light for a one-line fix, careful for a migration. A `job/v2` (queued by an
earlier version) is asked in the `v2` shape and answered with `artifact/v2`, which has no `next`.

## Decisions

When a station needs a person's choice, it asks it as a decision: the prompt of a
`job/v3` tells every station to ask with options and its recommendation, never only in
prose, to ask as few as it can, and to decide itself what the repository's rules, the lessons
or the decisions already made settle. The answer's optional `decisions: [{ id, question,
why?, options: [{ label, effect?, recommended? }], other? }]` goes onto the `artifact/v3`
as given; the board refuses them outside a `needs_human` answer or a passing plan or spec,
and the runner asks the agent once to correct a malformed answer, as for any other problem.
A `needs_human` answer with decisions holds the item until staff answer them on the board;
the station then runs again with the answers as its feedback. A passing plan or spec with
decisions waits for their answers before staff approve it.

Every job carries the item's answered decisions (`job/v3` `decisions`, a part's parent's
included), and the prompt lists them under "## Decisions made". A `job/v2` is asked nothing
about decisions, and its answer's `decisions`, if any, are dropped.

A job on a member of an epic carries the epic (`job/v3` `epic`; a part's job its
item's): the prompt shows its key, title and goal and the epic's other members with their
columns under "## Epic", and tells the station to work on the item as one step towards the goal,
leaving the other members' work to them.

## The build station

The build station runs on a runner labelled `build` and `push`, started with `--checkout`.

Before the agent, every checkout is put on the job's branch (`item.branch`: `thrum/<key>`, a
part's `thrum/sb-11.1`; an item filed by an earlier version keeps `cairn/<key>`). An existing branch
on the remote is continued. The approved spec is written to `specs/<KEY>/spec.md`, and the
agent gets `THRUM_BRANCH`.

After a passing agent:

1. The runner commits the spec in every repository the agent changed, if the agent did not.
2. It pushes with `git push origin HEAD:refs/heads/<branch>`: never with force, never to
   the default branch.
3. It opens a **draft** pull request on GitHub for every repository with a `github` name,
   against the repository's `base` when the job names one, else its default branch. This uses
   `THRUM_GITHUB_TOKEN` (or `GITHUB_TOKEN` inside Actions) and `THRUM_GITHUB_API`. When the
   branch has an open pull request already, that one is linked again; the runner never
   retargets one (the board does, once the part below is merged).

The artifact links the pull requests; the item stays in Build until a pull request is ready
for review, which takes it to Review. With no
token, the branch is still pushed, and the artifact hands over to a person to open the pull
request.

**A part of a split item** branches only its own repository (`item.part_of.repository`).
The others are cloned as they are, for the agent to read, and nothing is pushed there. The spec
file starts with the part's tasks; the prompt says the part's share is those tasks only. A part
whose repository is not checked out fails at once and says which `--checkout` is missing.

**A stacked part**. While the part below it in its repository is unmerged, the job's
repository carries `base`, that part's branch:

- A new branch starts from `origin/<base>`, so the lower part's diff is already in the tree;
  the pull request targets `<base>`. A branch that is its own base, or the default branch, is
  refused.
- An existing branch is checked out, and when `<base>` has commits it lacks (the lower part's
  review sent it back), or the board marks the part `behind`, the runner merges
  `origin/<base>` (the default branch once the lower part is merged) into it with
  `git merge --no-ff` before the agent starts. Never a rebase, never a force push: every
  branch of a stack is a published pull request. The prompt says so, and that the merge
  happened.
- A merge that conflicts ends the run as `needs_human` without the agent: the handover names
  the conflicting files and the commands to resolve the merge by hand, then
  `thrumctl run KEY build`. Nothing is pushed.
- The pull request's title starts with the part's place in its repository's stack,
  `[api 2/2] <title>`, from the agent's `pull_request.title` or else the part's title; a title
  that already starts with `[… n/m]` is kept as it is. An item that is not a part keeps the
  agent's title, or `KEY: title`.
- Merge a stack bottom up, with merge commits: a squash merge of a lower pull request strands
  the ones above it.

**History.** The runner clones with `--depth 50`, which is also single-branch, and fetches the
part's branch and its base at the same depth. A merge needs the two branches' merge base: when
it is not in the shallow clone (a stack forked further back than 50 commits), the runner
deepens the clone by 200 commits, then 1 000, then unshallows it, checking after each step. A
recent stack costs one shallow fetch; an old one costs at most the full history once.

**Related items and lessons**. A job may carry `related`; the prompt lists them
under "Related items in this org". The org's lessons are already in
`station.instructions`, and so is the ask for a `## Lesson` when the run carries feedback.

**A spec that splits its item** answers with `"parts"`: at least two, each
`{title, repository, tasks, after, thinking?}`, the repository being one of the item's.
`after` is `[{ "part": n, "wait": "stack" | "merged" }]`: `stack`, the default, builds on the
earlier part (in the same repository, on its branch; in another, at once), `merged` waits for
its merge, for what git cannot carry. A bare number waits for a merge, as in `v2`.

## The check and the review

Both run on the pull request, not on the default branch. With `--checkout`, for each pull
request the item links on GitHub (a part: its own), the runner checks out its head in that
repository's checkout: the item's branch (`item.branch`) when the remote has it, else
`refs/pull/<n>/head`; the branch it targets (the repository's `base`, else the default branch)
is fetched as `origin/<base>`. The prompt names both and how to read the diff
(`git diff origin/<base>...HEAD`). With one such checkout, the agent starts inside it. A pull
request that cannot be checked out is named in the prompt, and the agent says so.

The review answers with `findings` beside its body (docs/api.md, "The review's fix loop"):
`[{ severity, repository?, file, line?, problem, fix }]`, `severity` one of `blocking`,
`major`, `minor`, `nit`. A blocking or major one makes it `fail`; the runner's correction turn
catches a pass that lists one.

After a review that stands, the runner posts it on GitHub, once per pull request:

```
POST {THRUM_GITHUB_API}/repos/{owner}/{name}/pulls/{n}/reviews
{ "event": "COMMENT",
  "body": "**thrum review** of SB-1 · fail …",            // verdict, summary, findings without a line
  "comments": [{ "path": "src/a.rs", "line": 12, "side": "RIGHT",
                 "body": "**major**: what is wrong\n\n**Fix:** the change" }] }
```

- Never `APPROVE` or `REQUEST_CHANGES`: a person decides and merges. A rerun posts a new review;
  the runner never edits or deletes one.
- On an item with pull requests in several repositories, a finding goes to the one its
  `repository` names; one that names none goes in each review's body.
- GitHub refuses a whole review when one comment's line is not in the diff (422); the runner
  then posts it again with every finding in the body.
- It posts with the token the board handed out with the lease for that repository
  (`github_tokens`): a GitHub App installation token minted for this job, scoped to
  the job's repositories and to `pull_requests: write`, so the review appears as the app's bot,
  not as the runner's owner. The runner never writes it to disk, a log or the artifact, and an
  older board sends none. A repository without one falls back to `THRUM_GITHUB_TOKEN` (or
  `GITHUB_TOKEN`), else, against `api.github.com`, the device's `gh auth token`; that token
  needs `pull_requests: write` on the repository. Without any, nothing is posted, and the
  artifact says so. Builds keep the runner's own git credentials: the app token is for the
  review only.
- Each review's URL is a link of the artifact (kind `other`) and is listed under
  `## GitHub review`; the board keeps it on the item.
- When the job's `auto_fix` says the project's rounds are spent (`rounds` = `max_rounds`), a
  review that still fails is answered as `needs_human`, with a `## Handover` listing the open
  blocking and major findings; the item stays in Review for staff.

In a project with `auto_fix`, the board sends a failing review back to Build with its blocking
and major findings as the build's `feedback`. The build continues the branch as it is
(`origin/<branch>`), commits the fixes on top and pushes without force; its pull request is
found again (the 422 above), and on its pass the board moves the item back to Review.

## Tools each station gets

The policy is `StationKind::tools()` in `thrum-lifecycle`, one place for the runner, which
enforces it, and the board, which shows it on each station's page.

With Claude Code, every run passes `--strict-mcp-config`, so none of the device's MCP
servers is available to the agent. Triage, plan, spec and review runs also pass, after the
options below, `--mcp-config` with the job's own `mcp.json` and `--allowedTools` for the
board's three tools: that one server, `thrum-runner mcp` with the job's token, is
the only one a station sees.

**What a station loads.** Every run, whatever the station and whether it starts a session or
resumes one, also passes `--setting-sources project`. A station loads the
repository's own `.claude/settings.json` and `.claude/` skills (such as acme' review
and rust-style skills), its `CLAUDE.md`, and Claude Code's built-in skills, and nothing of the
runner's OS user. The repository's settings may hold hooks of their own; like the gates, they
are the repository's code. None of these reaches a station any more:

- the user's `~/.claude/settings.json` and `~/.claude/settings.local.json`, the `env` they
  set included;
- their hooks, so no command of theirs runs inside a station;
- their installed plugins (an output style that rewrites replies, for one);
- their own skills, agents and commands, and `~/.claude/CLAUDE.md`;
- their `apiKeyHelper`.

The subscription sign-in still works: `--bare` would refuse it, which is why the runner does
not use it, and `--disable-slash-commands` would drop the repository's skills, so neither is
passed. A runner that relied on `env` or an `apiKeyHelper` in its user's settings sets them in
the runner's own environment instead (for example `ANTHROPIC_API_KEY` in the service unit).
This is always on; no setting turns it off.

| Station | Tools |
|---|---|
| triage, plan, spec, release, close | `Read`, `Grep`, `Glob` |
| review | `Read`, `Grep`, `Glob`, and `Bash` for read-only git only (`status`, `diff`, `log`, `show`): it reads the pull request's diff and runs nothing else |
| build | also `Edit`, `Write` and `Bash`, with `--permission-mode acceptEdits`. Allowed: `git status`, `diff`, `log`, `show`, `add` and `commit`, and the `--allow` commands. `git push` is refused |
| check, verify | `Read`, `Grep`, `Glob`, and `Bash` for read-only git and the `--allow` commands |

`--allow 'Bash(cargo test:*)'`, repeated, names the build and test commands. Without any, the
runner allows the usual cargo, flutter, dart, pnpm and npm build, lint and test commands.
They run the repository's own code on the device, so attach a device only to repositories
you trust.

**Where the agent starts.** Claude Code holds `cd <dir> && git …`, `git -C <dir> …` and a
command with a `NAME=value` prefix for an approval that no runner can give, so an agent that
starts beside the checkouts can run no git at all. The agent therefore starts inside the one
repository it works on: a part's repository, or the only one checked out. The other checkouts
and the attachments stay readable through `--add-dir`, and the prompt's "Where you work"
section says to run git and the gates there as plain commands. Set what the gates need in the
runner's environment (for example `DATABASE_URL`), not in the command.

## The agent

Without a command, the runner runs Claude Code (`claude -p --output-format json`) and records
its tokens, cost and model. Any other agent goes after `--`:

```
thrum-runner --format plain -- ./my-agent --flag
```

The agent reads the prompt on standard input. Its environment holds `THRUM_JOB_FILE` (the
job/v2 or job/v3 document), `THRUM_OUT_DIR` (every file written there is attached), `THRUM_WORKDIR`
(the checkouts, with `--checkout`), `THRUM_ITEM_KEY` and `THRUM_STATION`, each also under its
`CAIRN_*` name for a station file written before the rename, and the org secrets
the board gave this job (those naming its station kind, e.g. `STAGE_TOKEN` for
verify). Their values are taken out of the artifact, its text files and the agent's messages
(`[secret STAGE_TOKEN]`), as they are and base64-, hex-, URL- or JSON-encoded; a binary file
that holds one is refused, and the run answers `error` naming the file. They never reach the
prompt or the job file. It answers with one
JSON object:

```json
{ "verdict": "pass", "summary": "One paragraph.", "body": "## Directive\n…",
  "links": [{ "kind": "pull_request", "url": "https://…" }] }
```

The body carries the sections of the station's kind and verdict (`required_sections`).

**One correction.** An answer the board would refuse for its shape (a summary over 800
characters or of more than one paragraph, a missing section, a malformed `parts` or `next`)
is sent back to the agent once, with the exact reasons: Claude Code resumes the same session
(`--resume`); any other agent gets the whole prompt again with the reasons after it, and
`THRUM_RETRY=1`. An answer that holds no JSON object of the asked shape at all gets the same
one ask. Only a passing answer that stands is published (pushed, the pull request
opened, a conversation's last message said). The artifact counts both runs' tokens and cost.

When the agent fails to start, exits non-zero, runs past the job's time budget, or its
corrected answer is still malformed, the runner sends an `error` artifact saying so, so a run
always leaves one artifact.
