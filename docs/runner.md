# Running stations

A runner takes station jobs from the board and answers each with exactly one artifact. One
binary, `thrum-runner`, everywhere.

## On an attached device

1. Staff create a runner: `POST /api/v1/orgs/<KEY>/runners`
   `{ "name": "kim-laptop", "kind": "device", "labels": ["build", "stage-access"] }`.
   The answer carries the token once.
2. On the device:

   ```
   THRUM_SERVER=https://thrum.example THRUM_RUNNER_TOKEN=<token> THRUM_RUNNER_NAME=kim-laptop \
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
     -E THRUM_SERVER=… -E THRUM_RUNNER_TOKEN=… -E THRUM_RUNNER_NAME=kim-laptop \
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

One `${NAME}` in a command's args and env is not a secret: `${THRUM_OUT_DIR}`. The
runner fills it with the run's own directory: a job's `THRUM_OUT_DIR`, whose files are attached
to the answer; a chat turn's, a routine's or a check's working directory, whose files nobody
receives. A job's prompt then says, under "# Your connections", which connections save files
there and its full path, so the agent names each file by it. The board refuses it in an HTTP
server's url or headers.

#### A browser for verify

The verify station proves a change in the web app through a connection that starts Playwright's
MCP server on the runner, granted to `verify` only. The React app's Connections page has it as
the **Browser** preset; by hand, write this body to `browser.json` and run
`thrumctl connection set AC browser browser.json`:

```json
{
  "title": "Browser",
  "description": "A headless Chromium on the runner, to use stage's web app as a person would. Screenshots and recordings saved by their full path in THRUM_OUT_DIR are attached to your answer.",
  "template": "browser",
  "server": {
    "type": "stdio",
    "command": "npx",
    "args": ["-y", "@playwright/mcp@0.0.84", "--browser=chromium", "--headless", "--isolated",
             "--caps=devtools", "--snapshot-mode=none", "--output-dir=${THRUM_OUT_DIR}"],
    "env": {}
  },
  "grants": { "stations": [{ "station": "verify", "tools": [
    "browser_navigate", "browser_navigate_back", "browser_snapshot", "browser_find",
    "browser_click", "browser_hover", "browser_type", "browser_fill_form",
    "browser_select_option", "browser_press_key", "browser_handle_dialog", "browser_wait_for",
    "browser_tabs", "browser_resize", "browser_close", "browser_console_messages",
    "browser_network_requests", "browser_network_request", "browser_take_screenshot",
    "browser_start_video", "browser_stop_video", "browser_video_chapter"] }] }
}
```

- **The flags.** `@playwright/mcp@0.0.84` is pinned (published 2026-10-31); a newer one is a
  change of this body, checked again. `--browser=chromium` is Playwright's Chrome for Testing,
  not a Chrome installed on the host. `--isolated` starts every run signed out, with nothing
  kept on disk. `--caps=devtools` adds the video tools. `--snapshot-mode=none` gives the page's
  snapshot only when the agent asks (`browser_snapshot`), so no `page-*.yml` file lands among the
  evidence for every click. `--output-dir=${THRUM_OUT_DIR}`: a screenshot or video named by a full
  path in the job's `THRUM_OUT_DIR` is written there and attached; one named by its name alone
  lands in the agent's working directory and is not, and the server refuses a path outside
  both. The browser's console log
  (`console-<time>.log`) lands there too and is attached as text, redacted like any.
- **The tools.** Every tool to look, act, screenshot and record. Left out: `browser_evaluate`
  and `browser_run_code_unsafe` (code in the page or in the server's process),
  `browser_file_upload` and `browser_drop` (the host's files), the recording of a person's
  actions and the annotation tools (they wait for a person), tracing (a trace is a zip nobody
  reads in the apps). Then **Check now**: a runner with `--mcp-commands` starts the command and
  the catalog it finds holds the board to those names.
- **The runner's host**, once, as the runner's user (Node.js 18 or later on `PATH`; the
  browser and Playwright's ffmpeg, which records the videos, go to `~/.cache/ms-playwright`):
  `npx -y @playwright/mcp@0.0.84 install-browser chromium`. Its system libraries, as root:
  `sudo npx -y -p @playwright/mcp@0.0.84 playwright install-deps chromium`. A later version of
  the connection needs its own `install-browser`.
- **The runner** is started with `--mcp-commands` (`THRUM_RUNNER_MCP_COMMANDS=true`), else the
  board leaves the browser out of its verify jobs. Verify runs only the `--allow` commands, so
  give it what its steps need beside the build's and the check's (a list replaces the defaults):
  `--allow 'Bash(curl:*)'` for the API steps, and the exact `--allow 'Bash(printenv
  STAGE_USER)' --allow 'Bash(printenv STAGE_PASSWORD)'` so it can read the stage login it types.
  `thrumctl run KEY STATION --here` takes the same rules, one per line, from the
  person's `~/.config/thrum/allow`, or the `allow` beside `$THRUM_CONFIG` when that is set. It
  prints how many it uses and from where.
  The host's curl must be 8.3 or later (`curl --version`): the API steps send the secrets with
  curl's own variables (below).
- **The stage login** is two org secrets for verify, never in the connection's args
  or env: `thrumctl secret set AC STAGE_USER --station verify` and the same for
  `STAGE_PASSWORD`, each prompting for its value. They reach the verify agent's environment
  only, and the runner takes their values out of the artifact, its text files and its messages.
  Typing the password into a page puts it in the agent's context, so make it a stage-only
  account that can do what the Verification steps need and nothing in production.
- **The evidence.** Pictures show as thumbnails on the artifact's page and open as a
  slideshow: one at a time with what its file name says it shows (`02-refund-saved.png`
  reads "Step 2 · Refund saved"), the others an arrow key away. An item's page shows its last
  verify's pictures the same way, under **Evidence**. Recordings (`.webm`, `video/webm`) play on
  the artifact's page in the React app and are downloads in the Flutter app. A file over the
  board's 20 MB per file is left out, the others still go, and the artifact's body ends by
  naming it. A verify answered from a person's session saves its files in the claim folder's
  `out` directory, and `thrumctl submit` attaches them the same way.

#### What verify may run

- **Its own files.** Every job's agent gets `--add-dir <THRUM_OUT_DIR>`, so verify reads the
  screenshots it saved before it describes them.
- **The default branch.** Verify's git is the review's (`status`, `diff`, `log`, `show`) and
  `git fetch origin` exactly as written (`Bash(git fetch origin)`, and `Bash(git -C <checkout>
  fetch origin)` beside several checkouts): a fetch's options start commands
  (`--upload-pack=<command>`), so no `git fetch` with other arguments runs. For the same reason
  never give a runner `--allow 'Bash(git fetch:*)'`: it lets any command run.
- **A secret in a request.** Claude Code refuses a command that expands a variable (`$NAME`,
  `$(printenv NAME)`, a heredoc or a script reading it), so a station that runs commands and
  receives secrets gets a "# Your secrets" section naming them (never their values) and the one
  form that passes an allowed `curl` prefix: curl reads the secret from the environment itself
  and puts it in the body or a header, the command line holding only its name:

  ```
  curl -sS -c <job>/private/cookies.txt -H 'content-type: application/json' \
    --variable %STAGE_USER --variable %STAGE_PASSWORD \
    --expand-data '{"username":"{{STAGE_USER:json}}","password":"{{STAGE_PASSWORD:json}}"}' \
    https://<stage api>/login
  ```

  then `-b <job>/private/cookies.txt` on the calls after it, or `--variable %STAGE_TOKEN
  --expand-header 'Authorization: Bearer {{STAGE_TOKEN}}'` for a token. `<job>/private` is made
  for the run (mode 0700), is not attached and goes with the job's directory. The body and where
  to send it are the project's: write them in the project's context or its repository's root
  instructions, with the test data verify may create on stage.
- **Not the repository's commands.** Builds, tests and scripts are the check's and a person's
  own verification; verify is told not to run them.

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

### Feature map surveys

Every lease says `"flows": true`: the runner reads a job's feature map with its screens inside
screens, their actions and its flows, and reports them as `feature-map/v2`. A runner with
`--tasks` also takes a project's feature map surveys: its lease says `"surveys": true` by
itself (the board leases a survey only to a runner that also says `flows`). A survey reaches stage as a verify job does, so one whose settings
name no runner labels carries the workflow's verify step's (`stage-access` in the standard one)
and goes to a runner that verifies; the settings' `runner_labels` pick others (`thrumctl map
schedule ORG PROJECT --runner-labels …`, `none` for any runner with `--tasks`). The browser
granted to verify is usually a command, so that runner needs `--mcp-commands` and the browser's
install (Browser connection, above). The lease carries verify's connections and verify's
secrets; the runner writes the MCP config beside `work-dir/survey-<id>`, whose `out/` the
browser saves into, and runs Claude Code there with `--strict-mcp-config`, `--setting-sources
project`, `--disable-slash-commands`, `--tools Read,Glob,Bash`, `--add-dir <out>` and
`--allowedTools` the browser's tools and `Bash(printenv NAME)` for each secret, exactly, with
the survey's model, effort, budget and turn limit, for at most its `timeout_seconds`, and with
`--output-format stream-json --verbose`. A survey without a working browser says so: a lease
that brought no connection fails before any agent runs ("the survey got no browser", naming
`--mcp-commands` when the runner lacks it); a server Claude Code's `init` event reports `failed`
(or `connected` with no tools) fails the survey with that status ("the survey's browser did not
start on this runner") and is not asked again; a survey that reached no screen while every call
of its browser failed names the first error ("did not work on this runner", Playwright's missing
Chrome for one), redacted. The prompt gives the map's backlog first (what the last survey saw and did not open), then the
map as a tree with each screen's actions, a checklist to confirm on the way and never the
scope. An answer that is not the asked JSON is asked for once more; its screens are read
leniently into a `feature-map/v2` report (a field that does not hold is left out of its screen
and named in the report; the screen stays), the pictures they name are uploaded, its
`not_opened` goes with the report as the map's backlog, and everything is redacted of the
delivered values before it is sent.

A verify job's answer may carry `feature_map` (`{ screens, flows }`: the screens it used with the
actions it took, the data-changing ones included, and the flow it walked; a bare list of screens
reads too): the runner attaches what holds as `feature-map.json` (`feature-map/v2`) beside the
run's screenshots, leaving out what does not and naming it at the end of the artifact's body.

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
Claude Code's own `ANTHROPIC_*` and `CLAUDE_*` settings. No `THRUM_*` or `GITHUB_*`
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
part's `thrum/ac-11.1`). A new branch starts
from `origin/<target>`, the up-to-date default branch (a stacked part's base, below). An existing
branch on the remote is continued, and **catches up first**: when its target has
commits it lacks, the runner merges `origin/<target>` into it with `git merge --no-ff`, never a
rebase, and the prompt says so. The approved spec is written to `specs/<KEY>/spec.md` (a build
without one is refused, unless it fixes work built elsewhere, "A fix without a spec" below), and
the agent gets `THRUM_BRANCH`.

After a passing agent:

1. The runner commits the spec in every repository whose branch carries work its target lacks
   (its tree differs from `origin/<target>`'s), if the agent did not. That includes a branch an
   earlier run pushed whose pull request was never opened; a repository whose tree equals its
   target's (nothing done, or only the runner's merge) is left alone.
2. It pushes with `git push origin HEAD:refs/heads/<branch>`: never with force, never to
   the default branch. When the remote refuses it because the branch got commits there during
   the run (another run of the item pushed), the runner fetches the branch, merges
   `origin/<branch>` in with a merge commit and pushes once more.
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
- A merge that conflicts is handled as any build's merge (below).
- The pull request's title starts with the part's place in its repository's stack,
  `[api 2/2] <title>`, from the agent's `pull_request.title` or else the part's title; a title
  that already starts with `[… n/m]` is kept as it is. An item that is not a part keeps the
  agent's title, or `KEY: title`.
- Merge a stack bottom up, with merge commits: a squash merge of a lower pull request strands
  the ones above it.

**A merge that conflicts**, the target's before the agent or the branch's own on
pushing. The runner matches the conflicting files against `.thrum/contract-paths` read from the
default branch and the target (the list itself always counts):

- **No contract file, in a project with `agent_resolves_conflicts`** (the job says
  `agent_resolves_conflicts: true`): the merge stays in progress in the checkout. A merge before
  the agent puts "First: finish the merge" at the start of its brief: the repository, which
  branch was merged into which, the conflicting files, and how (keep both sides' intent, no
  marker, the gates, `git add`, `git commit --no-edit`; never abort, rebase, reset, amend or
  stash). One found on pushing resumes the agent's session once with "Pushing found new commits"
  (`THRUM_RESOLVE=1` for a plain agent, which gets the whole prompt again), and publishes again.
  The clone gets `core.editor true`, and the runner's git identity when it has none.
- **After the agent**, before anything is pushed, each such merge must be done: no `MERGE_HEAD`,
  no unmerged path, the branch's head before the merge still in its history, a merge commit
  after it with the merged commit as one of its two parents, and no line of the conflicting files
  at `HEAD` starting with `<<<<<<<` or `>>>>>>>`. Otherwise the run answers `needs_human` with
  the files and what was wrong, whatever the agent answered, and nothing is pushed.
- **A contract file conflicts, the setting is off, or a list cannot be read**: the merge is
  aborted and the run answers `needs_human` without the agent (on pushing, after it): the
  handover names the conflicting files, which are contract files, and the commands to resolve
  the merge by hand, then `thrumctl run KEY build`. Nothing is pushed; on pushing, the run's own
  commits are not kept, and the next build continues the branch the remote holds.

**History.** The runner clones with `--depth 50`, which is also single-branch, and fetches the
part's branch and its base at the same depth. A merge needs the two branches' merge base: when
it is not in the shallow clone (a stack forked further back than 50 commits), the runner
deepens the clone by 200 commits, then 1 000, then unshallows it, checking after each step. A
recent stack costs one shallow fetch; an old one costs at most the full history once.

**Related items and lessons**. A job may carry `related`; the prompt lists them
under "Related items in this org". The org's lessons are already in
`station.instructions`, and so is the ask for a `## Lesson` when the run carries feedback.

**A plan or a spec that waits for another item** answers with `"waits_for"`:
`[{ "key": "AC-40", "until": "merged" | "verified" | "released", "reason": "one line" }]`, on a
pass only. The answer format of both stations asks for it: the other items of the org whose work
this one builds on and that is not on the default branch yet. The board makes each a link the
agent set, which holds the item's build and its parts' builds, and shows staff the reason; a
wait it cannot apply is said on the item's timeline and the artifact stands. The item's prompt
already lists what it waits for under "Waits for". A malformed one (no reason, the item itself,
a station that may not) is caught by the runner's correction turn.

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
request that cannot be checked out is named in the prompt, and the agent says so. New commits
on the pull request while the item stands in Review cancel the column's runs (a leased check or
review is then refused when it answers) and start the check again on the new head.

**Feature files**. For a review, the runner lists the `.thrum/features/*.md` files
each pull request adds or changes (`git diff --name-only origin/<base>...HEAD`), reads the whole
directory at the head with `thrum_protocol::read_features`, and adds each problem of those files
(and of the index when it changed) as a `major` finding at its line, under `## Feature files` in
the body. A passing review then fails; a `v2` job is left as it was.

**CI on the head**. A check's agent has no GitHub token and no `gh`, so before it
starts the runner reads GitHub Actions for each pull request it checked out, at the commit at
`HEAD`:

```
GET {THRUM_GITHUB_API}/repos/{owner}/{name}/actions/runs?head_sha=<sha>&per_page=100
GET {THRUM_GITHUB_API}/repos/{owner}/{name}/actions/runs/{run}/jobs?filter=latest&per_page=100
GET {THRUM_GITHUB_API}/repos/{owner}/{name}/actions/jobs/{job}/logs
```

- A workflow started more than once on the commit counts by its newest run, per event. Of each
  run that ended `failure` or `timed_out` it reads the jobs, and of each failed job the steps
  that failed and the log: the first five failed jobs of a check, the last 4 MiB of each,
  GitHub's timestamps and the terminal colours taken out, saved as
  `checkouts/_thrum_ci/<repo>-pr<n>-job<id>.log` (the agent may `Read` and `Grep` it; it is not
  attached to the artifact).
- The prompt gets **"# CI on the pull request's head"**: per pull request, each failed job with
  its workflow, steps, run, attempt and page, the path of its log, and where it failed (the
  sixty lines before the log's first `##[error]`, back to the start of that step, the lines
  earlier in the step that read as failures, and later `##[error]` lines); then the runs that did
  not pass for another reason, those still running and how many passed.
- It reads with the token the lease carries for the repository (`github_tokens`: the org's GitHub
  App, `actions: read` only), else `THRUM_GITHUB_TOKEN` (or `GITHUB_TOKEN`), else, against
  `api.github.com`, the device's `gh auth token`; that token needs Actions read on the
  repository. Without one, or when GitHub refuses or fails, the prompt says the runner could not
  read CI and why, and the check goes on: it never fails for that.
- After the agent, whatever it answered, the runner appends `## Failed CI runs` (each failed job
  with its step and page and the last twelve lines of where its log failed) and `## CI not read`
  (each pull request it could not read, and why) to the artifact.

**Contract files**. For a review, the runner also lists the files of each pull request
that carry its repository's expensive contracts, so staff read those and the evidence before they
merge, not the whole diff. The repository names them in `.thrum/contract-paths`:

```
# Authorization: what a request may reach
crates/egret-authorization/**
crates/*/src/**/routes.rs
# Ledger posting and money
**/ledger_service.rs
crates/egret-calc-core/
# Migrations
*.sql
```

- One glob per line; blank lines and lines starting with `#` are ignored. A path is
  repository-relative. As in `.gitignore`: `*` matches within one path segment, `?` one character
  of it, `**` as a whole segment any number of segments; a pattern without a `/` (other than a
  trailing one) matches the name at any depth, one with a `/` from the root (a leading `/` only
  anchors); a trailing `/` matches what lies below the directory; a pattern naming a directory
  matches every file below it. No `!` negation and no `[…]` classes.
- **Read from the branch the pull request targets**: `git show origin/<base>:.thrum/contract-paths`,
  never from the pull request's head, so a pull request cannot drop its own files from the list.
  A change to `.thrum/contract-paths` itself is always listed.
- The changed files are `git diff --name-only --no-renames origin/<base>...HEAD` (a rename names
  both paths). The prompt gets `## Contract files this pull request touches` with the matching
  files per pull request, or `none`, or "the repository has no `.thrum/contract-paths`", or why
  the runner could not tell (a git error, a pull request it could not check out). None of these
  fails the review.
- After a review that stands (any verdict but `error`), the runner makes sure its body has
  `## Read before merging` naming every file it found: it appends the section with its list when
  the review left it out, and adds the files the review's own section does not name at its end.
  The review's own section may say, per file, what changed there and what to check. The section
  comes before `## GitHub review`.
- The runner also records what it found in the artifact, for the board's merge: a
  check's or a review's `pull_requests` lists each pull request it checked out, with the commit
  at its head and the branch it targets, and for a review the contract files above
  (`contract_files`: `touched` with the files, `no_list`, or `unknown` with why). The agent never
  writes it; an `error` artifact carries none. In a project with `merge_after_review` the board
  merges a pull request whose check and review read its current head and base and found no
  contract file.

**Rule files from the default branch**. For a check or a review, once a pull request's
head is checked out and its contract files and `.thrum/` findings are taken, the runner sets the
rule files in the work tree to their state on `origin/<default>`: `CLAUDE.md`, `CLAUDE.local.md` and
`AGENTS.md` at any depth, `.claude` at any depth, `.thrum/`, and what those files link to or
import. It writes them from git's objects and removes the ones only the
head has (`rules::take`). HEAD stays the pull request's commit and the index is untouched, so the
diff and `git show HEAD:<path>` still show what it changed, and Claude Code (`--setting-sources
project`) loads the merged rules and skills, never the pull request's. The prompt says so per
pull request, and so does each verifier's.

- No project hook runs in a check or a review (`--settings '{"disableAllHooks":true}'`).
- For a check, scripts and data stay the pull request's, so its gates test its code: a skill's own
  files and project files a rule file names, but not text, nor what a link at a rule path leads to.
- The rule files the pull request changes are listed in `## Read before merging` under "Process
  files (not applied to this review)", added by the runner when the review leaves them out, and
  recorded as contract files in `pull_requests[].contract_files`, so the board never merges them
  by itself.
- A pull request that cannot be checked out leaves the checkout on the default branch, clean.
- When the rule files cannot be taken, or that clean checkout cannot be had, no agent starts: the run is an `error` that says why.
- The clone's whole history is fetched first: a shallow one can show the wrong merge base. When it
  cannot be, more rule files are listed than changed, never fewer.
- A changed file that a hook's command names is listed too, though no hook runs here.
- When a pull request changes anything under `.thrum/`, `project::check` runs on its head commit
  before that (links under `.thrum/` are a problem, never followed), and each problem outside `features/` (those are the feature files' own findings) is a
  `major` finding under `## Project files`. `thrumctl config check` runs the same check on a
  checkout.

The review answers with `findings` beside its body (docs/api.md, "The review's fix loop"):
`[{ severity, repository?, file, line?, problem, fix }]`, `severity` one of `blocking`,
`major`, `minor`, `nit`. A blocking or major one makes it `fail`; the runner's correction turn
catches a pass that lists one.

**The verifier**. On a `job/v3` review the finder gets the step's seconds less
`min(seconds / 4, 600)` and 75% of its dollars; the runner clears any `verification` it wrote.
After a `fail` that stands (or a `needs_human` without decisions on a spent loop, with the
review's sections, read as the `fail` it is, the finder's own `## Handover` dropped), each of
its first 10 blocking or major findings is checked by a fresh agent run, at most 4 at once:

- Claude Code with no session, the review's read-only tools (`claude_args(Review, …,
  Session::None, …)`), no board MCP server or connections, `--max-budget-usd` for its share;
  an isolated environment holding only `THRUM_STATION=review` and `THRUM_VERIFY=1`; its cwd the
  checkout of the finding's repository on the pull request's head (beside the checkouts, with
  `git -C` rules, for a finding that names none of several).
- Its prompt is the runner's own: the repository, the branch the pull request targets and the
  finding's severity, place, problem and fix; never the finder's summary, body or other
  findings, nor the item. It answers `{"result": "confirmed" | "plausible" | "rejected",
  "reason"}`.
- The runner starts, in order, as many as each get at least 60 s and, with a dollar budget,
  $0.25 of what is left of the step (`MIN_VERIFY_SECONDS`, `MIN_VERIFY_USD_MICROS`), and splits
  it equally among them. The rest, and any whose head is not checked out, stay unverified and
  count, each listed in `## Verification` with why. A verifier that ran and crashed, timed out,
  hit its budget or answered nothing readable gives `plausible` with a reason starting `Not
  verified:`.
- Its cost and tokens are added to the artifact's. The feature-file findings and any
  past the cap stay unverified and count.
- A `fail` with no confirmed or unverified blocking or major finding left becomes a `pass`, its
  summary ending "The verifier confirmed none of its N blocking or major findings." (or, when
  no verifier answered, "None of its N blocking or major findings could be verified; they are
  posted as not confirmed."). The body gains `## Verification`, one line per verified finding.
  On GitHub such a pass reads the runner's line, not the finder's summary.

After a review that stands, the runner posts it on GitHub, once per pull request:

```
POST {THRUM_GITHUB_API}/repos/{owner}/{name}/pulls/{n}/reviews
{ "event": "COMMENT",
  "body": "**thrum review** of AC-1 · fail …",            // verdict, summary, findings without a line
  "comments": [{ "path": "src/a.rs", "line": 12, "side": "RIGHT",
                 "body": "**major**: what is wrong\n\n**Fix:** the change" }] }
```

- Never `APPROVE` or `REQUEST_CHANGES`: a person decides and merges. A rerun posts a new review;
  the runner never edits or deletes one.
- On an item with pull requests in several repositories, a finding goes to the one its
  `repository` names; one that names none goes in each review's body.
- A finding the verifier rejected is not posted; a plausible one reads `**minor** · not
  confirmed (reported as major)`; confirmed and unverified ones keep their severity.
- GitHub refuses a whole review when one comment's line is not in the diff (422); the runner
  then posts it again with every finding it shows in the body.
- It posts with the token the board handed out with the lease for that repository
  (`github_tokens`): a GitHub App installation token minted for this job, scoped to
  the job's repositories and to `pull_requests: write`, so the review appears as the app's bot,
  not as the runner's owner. The runner never writes it to disk, a log or the artifact, and an
  older board sends none. A repository without one falls back to `THRUM_GITHUB_TOKEN` (or
  `GITHUB_TOKEN`), else, against `api.github.com`, the device's `gh auth token`; that token
  needs `pull_requests: write` on the repository. Without any, nothing is posted, and the
  artifact says so. Builds keep the runner's own git credentials: the app's tokens are for
  the review (pull requests) and the check (Actions, read only) alone.
- Each review's URL is a link of the artifact (kind `other`) and is listed under
  `## GitHub review`; the board keeps it on the item.
- When the job's `auto_fix` says the project's rounds are spent (`rounds` = `max_rounds`), a
  review that still fails is answered as `needs_human`, with a `## Handover` listing the open
  blocking and major findings that count (confirmed or unverified); the item stays in Review for
  staff.

In a project with `auto_fix`, the board sends a failing review back to Build with its blocking
and major findings that count as the build's `feedback`. The build continues the branch as it is
(`origin/<branch>`), commits the fixes on top and pushes without force; its pull request is
found again (the 422 above), and on its pass the board moves the item back to Review.

**A fix without a spec**. Work built outside the board never had a spec
approved. When the job says `fix_without_spec: true`, the build writes no `specs/<KEY>/spec.md`
and commits none; the item's branch (the pull request's, which the board took at the move into
Review) is checked out from the remote and catches up with its target as any build's; "From the
runner" tells the agent that there is no approved spec and that it fixes what "Feedback from
review" names; a pull request the runner would open does not name a spec. The branch must be on
the remote of a repository the build works in, else the run is an `error` saying there is no
work to fix. Without the field, a build job with no approved spec ends in the `error` "the build
has no approved spec", as before.

### Scoring the review on known defects

`thrum-runner eval-review --repo <checkout> [-- <agent command…>]` replays the review station
on cases kept in the reviewed repository, `.thrum/review-eval/<id>.toml` (files under
`results/` are not read), and scores whether it catches each one's defect. It needs no board
and posts nothing.

```toml
id = "sign-flip"                 # kebab-case
title = "Show the statement's totals"
incident = "AC-12"               # optional
repository = "app"               # its name on the board
base = "<sha>"                   # the commit the pull request targets
head = "<sha>"                   # the pull request's head
contract = "What the reviewer had: the PR's title and body, or the directive."
defect = "The failure a reviewer had to state: a negative balance shows as positive."
expected = [{ file = "src/total.ts", lines = [12, 14] }]
```

Every case is read first; a malformed one is refused with its file and field, and no review
runs (exit 2). Per case the runner puts `head` and `base` on branches of a scratch remote of the
checkout (a commit the checkout lacks is fetched from its `origin` by its full SHA), and answers
a synthesised review `job/v3` the way a leased review is answered: the same clone (as deep as a
job's), checkout, prompt, agent run, correction, verifier and post-processing,
without the board's tools and without publishing. Findings are scored as GitHub would show
them: one the verifier rejected is neither judged nor noise (counted **rejected**, and kept in
`located` with its verification when at an expected place), a plausible one counts as minor. A finding whose file is an expected one and whose line is within an
expected range ± 5 (or that names no line) is **located**; the judge, one turn of the agent with
no tools (`--judge-model`, default `sonnet`, low effort), reads the case's `defect` and the
finding and answers whether it names the failure; an accepted one **catches** the case. A judge
that fails leaves the finding located, says so and counts it **unjudged**, neither a catch nor
noise. Every other finding not accepted counts as **other**, by severity.

Options: `--cases <dir>`, `--station <SKILL.md>` (to score a changed definition; the built-in
one by default), `--lessons <file>` (the org's accepted review lessons, one per line, blank and
`#` lines skipped, told as the board tells them; none by default) and `--context <file>` (the
org's and the project's root context, a TOML file with `org` and `project`, each Markdown;
none by default), `--model`, `--effort` (the review's; the standard review step's, else the
agent's default), `--repeat N` (each case's caught k/N counts its scored runs, errors said
beside), `--out result.json` (`review-eval/v1`: the definition's sha256, the model and effort
the review ran with, lessons and context, every run with each located finding, its
verification and the judge's reason, the findings the verifier rejected, costs in `usd_micros`, seconds), `--compare old.json` (per case, caught and other
blocking+major before and after), `--work-dir` (scratch space outside the checkout: the system's
temporary directory's `thrum-eval-review` by default; each eval works in a folder of its own
there and removes it), `--format`. Before any review is paid for, the runner fetches the
case's branches from the scratch remote as deep as a job's clone; a branch that cannot be
fetched, or a merge base out of that reach, makes the case `error` without a review. A run whose
review did not read the case's head (its checkout fell back to the default branch) is `error`
too, never scored. A case that cannot run (a missing commit, the checks above, a crashed agent)
is `error`, the others still run, and the exit code is 1.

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
are the repository's code, and a check or a review runs none of them. None of these reaches a station any more:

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
| build | also `Edit`, `Write` and `Bash`, with `--permission-mode acceptEdits`. Allowed: `git status`, `diff`, `log`, `show`, `add` and `commit`, the `--allow` commands and the repository's `.thrum/commands`. `git push` is refused |
| check | `Read`, `Grep`, `Glob`, and `Bash` for read-only git, the `--allow` commands and the repository's `.thrum/commands`. No `gh`: the runner reads CI for it |
| verify | as the check, and `git fetch origin` exactly as written |

Every job's agent may also read its own `THRUM_OUT_DIR` (`--add-dir`). A git command the policy
names alone (`git log`) takes any arguments (`Bash(git log:*)`); one it names with its arguments
(`git fetch origin`) runs only as written.

`--allow 'Bash(cargo test:*)'`, repeated, names the build and test commands. Without any, the
runner allows the usual cargo, flutter, dart, pnpm and npm build, lint and test commands.
A rule ending `:*` lets any argument through, so allow a command whose options run other
commands (`git fetch --upload-pack`) only exactly as written: `--allow 'Bash(git fetch origin)'`.
They run the repository's own code on the device, so attach a device only to repositories
you trust.

### Commands a repository allows

A repository lists the commands its build and check may run in `.thrum/commands`, so its gates
change with a merged pull request instead of a runner's start script. They are granted beside
the `--allow` ones (or the defaults); verify and the other stations read no list.

```
# The gates CI runs
python3 .claude/skills/rust-style/scripts/style_check.py --check
cargo test *
bash .claude/skills/deliver/scripts/migration_check.sh
```

- One command per line, blank lines and `#` comments left out. A line runs exactly as written
  (`Bash(<line>)`); one ending in ` *` (or `:*`) takes further arguments (`Bash(<line>:*)`).
- Plain words only: no quote, operator, `$`, backtick, `~`, redirection or pattern, no `*` but the
  last one (Claude Code reads it as a wildcard anywhere else), no `NAME=value` first. Put more in a
  script the repository holds and list the script.
- ` *` is refused for git, for programs that run a command or code their arguments give (`env`,
  `xargs`, `find`, `make`, `sed`, `awk`, `timeout`, …), for the network's (`curl`, `wget`, `ssh`,
  `rsync`, `docker`, …), for a shell, interpreter or package runner not followed by the script or
  package it runs (`python3 scripts/check.py *` stands, `python3 -m pytest *` does not), and for a
  toolchain or package manager not followed by a subcommand, or followed by one that installs or
  runs what its arguments name (`cargo test *` stands, `cargo *`, `cargo install *` and
  `pnpm dlx *` do not). Write those exactly. `sudo`, `doas`, `su`, `pkexec` and `runuser` are
  never granted, nor `git push` for the build.
- **Read from the default branch** on the remote (`git show origin/<default>:.thrum/commands`),
  never from the item's branch, a pull request's head or a stacked part's base: a build never
  grants itself a command.
- **Where it runs.** An agent inside one checkout gets that repository's lines as they are.
  Beside several checkouts, an exact line is granted as `cd <checkout> && <line>` (git as
  `git -C <checkout> …`), which runs in that checkout only; a ` *` line as itself, which Claude
  Code cannot bind to a directory, so it runs in any of them. The prompt's "Commands your
  repositories allow" shows each as the agent types it.
- **Refused lines are said**: the prompt lists them with their line number and why, and the
  artifact gets `## Commands not granted` with the same lines (and any list that could not be
  read), whatever its verdict.

**Where the agent starts.** Claude Code holds `cd <dir> && git …`, `git -C <dir> …` and a
command with a `NAME=value` prefix for an approval that no runner can give, so an agent that
starts beside the checkouts can run no git at all. The agent therefore starts inside the one
repository it works on: a part's repository, or the only one checked out. The other checkouts
and the attachments stay readable through `--add-dir`, and the prompt's "Where you work"
section says to run git and the gates there as plain commands. Set what the gates need in the
runner's environment (for example `DATABASE_URL`), not in the command.

### Feature upkeeps

Every lease that says `tasks` also says `upkeeps`. An upkeep checks out each repository of the
payload on its default branch (the runner's own credentials, as a job's checkout), runs the
agent beside them with the board's text, Read, Glob, Grep, Edit and Write (Edit and Write
allowed only under each `.thrum/features/`), verify's connections and `printenv` for each of
verify's secrets, then checks the checkouts itself:

- a file changed outside `.thrum/features/` blocks the run, and nothing is pushed;
- a changed feature file that does not hold (`read_features`) blocks it too;
- otherwise each repository that changed is committed on `thrum/features-upkeep-<date>`
  (`docs(features): keep the feature files up to date`), pushed (`--force-with-lease`), and a
  draft pull request opened with `--github-token`; never merged. Without a token or a GitHub
  name the branch is pushed and the run is blocked with why.

It reports once (`POST /runner/tasks/{id}/upkeep`): `changed` with the pull requests, `clean`
when nothing changed (also when the agent said otherwise), `blocked` with the runner's notes
under `## From the runner` in the report, and the agent's findings for staff.

## Verify's features

Every lease says `"features": true`. A verify job whose item's spec names features carries them
in full (`job/v3` `features`); the prompt gives the repositories' indexes, each named feature's
file, the sub-features to prove and their last results, and asks for `feature_results` in the
answer. The runner reads it leniently (`FeatureResults::salvage`: a sub-feature's result that
does not hold is left out and said), writes what holds to `$THRUM_OUT_DIR/feature-results.json`
(`feature-results/v1`), and makes the verdict follow it: a named sub-feature `failed` fails the
run, a pass with one not proved or not reported is `needs_human` with a `## Handover`; the body
gets `## Features` with each named sub-feature's result.

## Verify's doctor

A verify job may carry `doctor`: for each repository of the project whose doctor setting names
where stage says what it runs, the item's merged pull requests and their merge commits. Before
its agent runs, the runner:

1. reads each URL (`GET`, 10 seconds, `accept: application/json`) and takes the commit at the
   JSON pointer (7 to 64 hexadecimal digits);
2. in the repository's checkout, makes sure both commits are there (`git cat-file -e`, else
   `git fetch --depth=200 origin <sha>`) and asks `git merge-base --is-ancestor <merge>
   <deployed>`; a "no" from a shallow history is asked again after `git fetch --deepen=500`;
3. writes what it read to `$THRUM_OUT_DIR/doctor.json` (`doctor/v1`), attached with the run's
   files.

A merge stage does not run yet ends the run before any agent: an `error` artifact with cause
`not_deployed` ("Waiting for deploy of api#12 (stage runs 372c9eb)…"), nothing spent. The runner
keeps leasing: it is not its trouble; the board queues verify again 5 to 30 minutes later. What
the doctor could not read (no answer, no commit at the pointer, a commit the clone cannot find)
goes under `## Doctor` in the artifact's body, and verify runs.

## The agent

Without a command, the runner runs Claude Code (`claude -p --output-format json`) and records
its tokens, cost and model. Any other agent goes after `--`:

```
thrum-runner --format plain -- ./my-agent --flag
```

The agent reads the prompt on standard input. Its environment holds `THRUM_JOB_FILE` (the
job/v2 or job/v3 document), `THRUM_OUT_DIR` (every file written there is attached, up to 20 MB each), `THRUM_WORKDIR`
(the checkouts, with `--checkout`), `THRUM_ITEM_KEY` and `THRUM_STATION`, and the org secrets
the board gave this job (those naming its station kind, e.g. `STAGE_TOKEN` for
verify). Their values are taken out of the artifact, its text files and the agent's messages
(`[secret STAGE_TOKEN]`), as they are and base64-, hex-, URL- or JSON-encoded; a binary file
that holds one is refused, and the run answers `error` naming the file. Their values never
reach the prompt or the job file; a station that runs commands is told their names.
It answers with one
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

## When a run breaks

**The agent's own reason.** Claude Code writes its JSON result also when it exits non-zero; the
runner reads it, so the error says what Claude Code reported (`Claude Code reported an error:
Failed to authenticate: OAuth session expired and could not be refreshed`), then the last lines
of its standard error. What a run reports is redacted with the lease's secrets and the runner's
own `THRUM_GITHUB_TOKEN` and runner token. Git runs with `GIT_TERMINAL_PROMPT=0`: without
credentials a clone fails at once with git's reason.

**A cause.** The artifact names it (`artifact/v3` `cause`) when the runner can tell, from Claude
Code's error, its standard error and the runner's own git and file system, never from an answer
the agent gave:

- `agent_sign_in`: Claude Code could not authenticate (an expired or refused sign-in, an invalid
  key, "Credit balance is too low").
- `disk_full`: `ENOSPC`, "no space left on device", "disk is full".
- `repository_access`: the runner's clone was refused credentials (`could not read Username`,
  `Authentication failed`, `Repository not found`) or could not reach the host.
- `model_provider`: overloaded (`529`), rate or usage limits (`429`), the provider's `5xx`, a
  connection that failed.
- `time_budget`: the agent ran past the job's `budget.seconds`.
- `dollar_budget`: Claude Code stopped at the job's dollars: the runner passes what is left of
  `budget.usd_micros` as `--max-budget-usd` on every station run (none when it is 0).

**The runner's trouble** (the first four). The runner stops leasing, in every slot, tells the
board (`PUT /runner/health`, with the cause and the reason) and only then sends the artifact, so
the job the board queues again goes to another runner. It checks itself again after 1 minute,
then 2, 4, 8, 16 and every 30, and leases again once a check passes:

| Cause | Check |
|---|---|
| `agent_sign_in` | `claude auth status --json`, which reads the stored login without the network: signed out, or `loginExpiresAt` past, it waits on. A login other than the one that failed (someone signed in again) passes at once; the same one gets a probe, `claude -p` on haiku with no tools, one turn, at most $0.05. With an agent other than Claude Code it passes after the wait |
| `disk_full` | at least `--min-free-mb` (`THRUM_RUNNER_MIN_FREE_MB`, default 1024) free on the file systems of the work directory and the home directory, by `df -Pk` |
| `repository_access` | `git ls-remote <the repository that failed> HEAD`, 30 seconds at most |
| `model_provider` | none: it passes after the wait (a probe would spend, and add to the load) |

A runner that starts checks Claude Code's stored sign-in and its disk before its first lease and
tells the board what it found, so a restart clears an older report; `--job` (a GitHub Actions
run) skips it. The board shows staff each runner that cannot work, with what fixes it, above the
board (`GET /orgs/{key}/attention`). To fix the EC2 runner's sign-in: `claude auth login` as the
runner's user (or `claude setup-token` for a long-lived token); the runner resumes by itself at
its next check.

**A budget stop.** The board runs the station once more with half as much again (docs/api.md,
"Failed runs heal themselves"). Under the error the runner writes `## Progress`: the files the run
saved (attached) and, for a build, per repository, the commits the agent made and the files it
left uncommitted. Then it keeps a stopped build's work for the next run, off the branch:

- What the agent left uncommitted becomes one commit, `thrum: unfinished work of <key>`, made by
  the runner (`--no-verify`, its own identity), never pushed to a branch.
- The branch's head goes to `refs/thrum/unfinished/<branch>`, outside `refs/heads`: no pull
  request, branch list or changelog reads it. It is the runner's scratch, the one ref it writes
  with force.
- The next build of the branch fetches it when the remote branch (if there is one) is in its
  history: the agent's commits come back on the branch (`reset --hard` of a fresh clone), the
  target is merged in as before, and the uncommitted changes come back uncommitted
  (`cherry-pick --no-commit`, then unstaged). The brief says so, under "From the runner". Once
  the branch is pushed the runner deletes the ref. A ref that does not fit, a merge that leaves a
  conflict for the agent, or changes that no longer apply leave it where it is, and the brief
  says why.

The run that carries on (`job/v3` `continues`) is told first, under "# Your last run stopped at
its budget", what stopped the last one, its `## Progress`, and the budget it has now.
