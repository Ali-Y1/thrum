# thrum — plan: one task store, one standard life cycle

Goal: a problem or a request is written down **once, by the person who has it**, and the same
record carries it to stage, through a tester's verification, and into a release. A reporter
sees only their own space's items. At every move between columns an agent may run,
on an attached device or on a GitHub runner, and leaves one artifact in a standard shape, so
the whole life cycle reads the same for every item and every project.

**Status: a plan, partly decided.** Section 14 lists what is decided, section 15 what is open and
section 17 what is built. Details still marked *to tune* are first drafts. Dated entries are history,
and name the apps and settings of their day.

---

## 1. The problem

| Area | What goes wrong |
|---|---|
| Intake | Reports arrive as a title and a screenshot, and a developer reconstructs what was meant |
| Board | Statuses are moved by hand and drift from what actually happened |
| Verification | Nobody owns the step from "shipped to dev" to done |
| Reporter's view | A reporter needs a seat in the tracker, which shows everyone's reports |
| Agents | Agent work is tracked apart from people's and leaves no record in a fixed shape |

## 2. What was looked at

| Option | Why not |
|---|---|
| Keep the existing tracker, fix the workflow | Reporters need seats or a second product, and intake cannot capture context from the product |
| An agent-company platform as the board | Its unit is a company and its employees, not a delivery life cycle |
| GitHub Issues / Projects | Access is to the whole repository; no per-company scoping; reporters are not GitHub users |
| Hosted trackers with agents | Paid per seat, a migration, and the agent is theirs: it does not read a repository's own rules or data |
| Two systems, synchronised | Rejected outright: two places to manage one task, and the sync is what rots |
| A module inside one product | Serves that product alone: the stations, the artifact standard and the board cannot be used elsewhere |

## 3. Direction

**thrum is its own product: a Rust service and a web app. It is the only place a task
lives, for every project.** Everything else is an event source, an executor or a
reporter's entry point, never a second store.

| Thing | Role | Holds tasks |
|---|---|---|
| Board service (Rust) | projects, organizations, items, transitions, stations, artifacts, runs | **yes, only here** |
| Board app (React, in the browser) | every human view: reporter, tester, staff | no |
| Runner (Rust binary) | runs a station's job on an attached device or inside a GitHub Actions job | no |
| Each product (acme-web, Ledgerly, …) | the *Report a problem* button, which captures context and hands the report over | no |
| GitHub | forge: pull requests, checks, releases. Its events move an item's status | no |
| Jira | read-only history after a one-time import | retired |

What is **not** built: pull requests, CI, releases. The board records runs and links to them.

Why its own product: one life cycle, one set of stations and one artifact shape for every
project; the reporter still files from inside the product they use, with its context
captured; the data stays on the operator's servers under the operator's retention rules. What it costs:
identity, roles and organization scoping are built again instead of borrowed from
acme, and each product needs a signed handoff (section 11).

**Language: English only for now** — the app, the stations' questions and the artifacts.

## 4. Who uses it

An **org** (Globex, acme) is one board: its members, runners, columns and stations.
A **project** inside it (gym, ledgerly) groups one or more repositories; every item belongs
to one. A **space** is an outside company that reports into the org, for example a
acme tenant company ("Sam is a reporter in the Initech space"); an item staff file
without a space is *internal* (earlier versions called it a client).

| Who | Sees | Does |
|---|---|---|
| Reporter (a space's user) | their space's items | reports from inside the product, answers questions, follows the status |
| Tester (a space's user, or staff) | items in *Test* for their space | signs the verification on stage: passes it (**Ship**) or fails it back to **Build** with a note |
| Staff | every item of their orgs, internal ones included | triages, accepts, replies, moves, overrides a gate, starts a station |
| Agent (a station on a runner) | one item, its artifacts and the project's repositories | asks, defines, labels, links, writes artifacts; never accepts, verifies or releases |
| Device owner | the runners they attached | attaches, labels, pauses or detaches a device |

## 5. Life cycle

Seven columns. A column runs its
stations in order; people decide what leaves it.

| Column | Its stations, in order | Left when | Moved by |
|---|---|---|---|
| Plan | triage (the live chat that validates the report), plan | staff approve the plan → Spec | staff |
| Spec | spec | staff approve the spec → Build | staff |
| Build | build (branch, spec file, draft pull request) | the pull request is ready → Review | forge, or staff by hand |
| Review | check (the repository's gates), review | merged → Test (main runs on stage); back to draft → Build | forge, or staff |
| Test | verify | a tester passes it → Ship, or fails it → Build with the reason as the build's feedback | tester, staff |
| Ship | release (changelog, client note) | the release is tagged → Close as done | forge, or staff |
| Close | close, for an item that will not be done | — | staff close from any open column with a reason (won't do) |

A station that does not pass holds the item in its column; the card says so, and staff run
it again, send it back with feedback, or skip it with a reason. What used to be a column
(Needs info, Moving, Failed) is a mark on the card.

A release is cut when nothing in *Test* that matters is unverified. *To tune:* whether an
unverified item blocks the release PR or only shows on it.

## 6. The issue is a contract

One shape for the reporter, the agent, the developer and the tester:

- **Directive**: what should be true afterwards, and what is out of scope.
- **Context**: where it happens, with pointers, not copies.
- **Verification**: how a tester proves it on stage.

Captured by the product's *Report a problem* button without asking: app version and API
version (`GET /api/v1/version` in acme), organization, page address, the document on
screen, the request id of the last failed call, the user's role, language and browser. *To
tune:* the exact list, and what must never be captured (form contents, amounts).

## 7. Columns, moves and stations — the standard

A project's workflow (`workflow/v2`, `schemas/workflow.v2.json`) lists each column's stations
and every move between columns; the same configuration applies to every item. Filing puts an
item in Plan, and Plan's stations start.

| Move field | Meaning |
|---|---|
| `from`, `to` | the two columns |
| `moved_by` | who may make the move: `reporter`, `tester`, `staff`, `forge`; never an agent |
| `requires` | station kinds of `from` whose latest artifact must have passed: how *approve the plan* waits for a plan |
| `reason` | a person must say why; it becomes the feedback of the first station of `to` |

Each station step (`stations.<column>[i]`):

| Field | Meaning |
|---|---|
| `station` | `triage`, `plan`, `spec`, `build`, `check`, `review`, `verify`, `release` or `close`; a kind runs in one column |
| `runner_labels` | the labels a runner must carry (`build`, `stage-access`, …); none means any runner |
| `budget` | tokens, seconds and micro-dollars for one run |
| `model`, `effort` | the model and how hard it thinks; the runner's default when absent |

The workflow is refused when an agent may move an item, a station kind runs in two columns, a
column is unreachable from Plan, a dead end, or cannot lead on to Close, and on the shape
errors (`thrum-lifecycle`).

The standard workflow (`Workflow::standard()`, `schemas/examples/workflow.standard.json`):

| Column | Station | Artifact body | Who still decides |
|---|---|---|---|
| Plan | triage: a live conversation | Directive, Context, Verification, Severity; or Questions | its pass starts the plan |
| Plan | plan | Approach, Files, Risks, Size | staff approve: Plan → Spec needs a passed plan |
| Spec | spec | Why, Requirements (given / when / then), Design, Tasks, Verification; parts | staff approve: Spec → Build needs a passed spec |
| Build | build, runner labels `build` and `push` | Changes, Tests, and the draft pull request links | the developer marks the pull request ready |
| Review | check, runner label `build` | Gates, Diff summary, and the pull request link | staff skip it with a reason, or new commits run it again |
| Review | review | Findings, Contracts | developer merges |
| Test | verify, runner label `stage-access` | Steps, Evidence, a suggested verdict | the tester passes or fails it |
| Ship | release | Changelog, Client note | the release PR's merge |
| Close | close, won't do only | Reason | staff |

Every kind with verdict `needs_human` carries a Handover section (triage may carry Questions
instead), and verdict `error` an Error section. *To tune:* the budgets and labels, and which
other moves gate.

The triage station is described in section 9. It is the first one worth having and can run
before the board has a polished app.

## 8. The artifact — the standard

Every station run produces **exactly one artifact**, in one versioned envelope
(`artifact/v1`, `schemas/artifact.v1.json`, generated from `thrum-protocol`). A run that
crashes still produces one, with verdict `error`.

| Field | Meaning |
|---|---|
| `id`, `schema` | the artifact's id and `artifact/v1` |
| `job` | the job the run answered |
| `item`, `transition` | the item's key; `from` and `to` |
| `station` | name and version of the station definition |
| `runner` | kind (`device` or `github`), runner id, the GitHub run link when there is one |
| `model` | the model and its settings; absent only when the run broke before one was chosen |
| `started_at`, `finished_at` | timestamps |
| `verdict` | `pass`, `fail`, `needs_human` or `error` |
| `summary` | one paragraph, at most 800 characters, English, shown on the card |
| `body` | Markdown whose level-two headings are the fixed sections of that station's kind and verdict (section 7) |
| `files` | name, media type, sha256 for each attachment (screenshots, logs, reports) |
| `links` | pull request, commit, run, release, related items |
| `inputs` | SHA-256 of the item snapshot the job carried, and the earlier artifacts the station read |
| `cost` | tokens in and out; money in micro-dollars (1 USD = 1 000 000), never a float |

The board refuses an artifact that names another job, item, move or station, read a
different version of the item, or read an artifact the job did not allow; it records and
flags one that overran its tokens, money, time or deadline (`Artifact::answers`).

An item's timeline is its artifacts in order, so the whole life cycle of any item — what was
asked, planned, changed, reviewed, verified and released — reads the same way everywhere.
Release notes are built from the `release-note` artifacts of the items a release carried.

## 9. The triage station

Runs when an item is submitted and when its reporter answers.

- **Reads**: the text, the screenshots, the captured context, the project's repositories,
  the specs and decisions.
- **Writes**: a `triage` artifact: the three contract sections, a suggested severity, labels
  (`money`, `client-blocked`, the module), likely duplicates, its confidence; or up to three
  concrete questions in plain English, with no code in them.
- **Hands over to a person** after two rounds of questions, and always for money,
  security, anything across modules, or low confidence.
- **Never**: accepts an item, writes code, touches production, reads another space's
  data. Reading stage data for the reporter's space is *to tune*: if allowed,
  identifiers and metadata only, every read logged.

This is the step that removes the "title and a screenshot" problem.

**A conversation, not a form (2026-10-18).** Triage talks with the reporter as
soon as the item is filed: the runner keeps one agent session for the conversation, posts each
reply to the item and waits for the reporter's next message. It ends with the contract (the
plan, Plan's next station, starts), with a hand-over to staff, or, when the
reporter goes quiet, waiting in Plan until they write again. **Send back** reruns a station of
the item's column with staff's comment as the job's feedback.

## 10. Runners and jobs

The board owns the job queue. A station run is a **job** (`job/v1`): the item snapshot, the
station definition, the artifacts it may read, the scopes it may use, the budget and a
deadline. A runner takes a job, runs the station, uploads one artifact and reports the end.

- **Runner**: one Rust binary, the same everywhere. On an **attached device** (the
  developer's laptop, a homelab or cloud machine) it is enrolled once with a token, carries
  labels, and pulls jobs that match them. In **GitHub Actions** a workflow runs
  `runner --once --job <id>` on a hosted or self-hosted runner; the board starts that
  workflow through `workflow_dispatch`.
- **Lease**: a job is leased to one runner with a heartbeat; a lost runner's job goes back
  to the queue, and after the retries the artifact is `error` and the move needs a person.
- **Scopes**: the job credential can read the one item and its artifacts and write one
  artifact and comments on that item, nothing else. Repository access comes from the
  runner's own checkout, not from the board.
- **Worktree per job** on a device, one job at a time per device unless its owner raises it.
- **Cost**: tokens and USD on every artifact, summed per project, with a monthly cap that
  stops new jobs once reached.

**The build station (2026-10-18).** Once staff approve the spec, a runner carrying
`build` and `push` checks the repositories out on the branch `thrum/<key>` (`cairn/<key>` for
an item filed by an earlier version), writes the approved spec to `specs/<KEY>/spec.md`, lets the
agent edit, test and commit with a restricted tool set, pushes the branch itself (explicit
refspec, never force, never the default branch) and opens a **draft** pull request. A person
reviews and merges. Runners wake at once (a long-polled lease, woken by PostgreSQL
notifications) and run several jobs at a time, so a conversation does not hold up the rest.

## 11. Shape of the build (sketch, to tune)

- **Board service (Rust)**: projects, organizations, users and roles; items with `kind`
  (bug, feature, task) and a parent for epics; comments (author: user, staff or agent);
  transitions and the state machine that refuses illegal moves; stations; jobs and
  runners; artifacts with their files in object storage; links. *To tune:* whether it shares
  acme' stack (axum, sqlx, PostgreSQL) and crates such as authentication.
- **Events in**: a signed webhook endpoint for GitHub (branch pushed, pull request opened
  or merged, release published), matched to an item by its key in the branch name or a
  commit trailer.
- **Handoff from a product**: the *Report a problem* button posts the report and its
  captured context with a short-lived token signed by the product (who, which space),
  and opens the item in the board app. *To tune:* whether reporters then sign in to the
  board on their own, or the product's sign-in is trusted (OIDC).
- **Board app**: *My issues*, the item with its
  timeline of artifacts and comments, Verify / Fail when it is on stage, staff list and board,
  gate overrides, runners and their runs, cost per project; notifications on a status change.
- **Runner (Rust)**: section 10.
- **acme-web**: the Report button only.

## 12. Privacy and safety

- A report, its screenshots and its artifacts can be personal data of the product's users.
  The board is a separate system that processes them: an operator lists it in their record of
  processing, and their retention and erasure must reach it, not only the product.
- The handoff carries what the report needs and nothing else; never form contents or
  amounts unless section 6 decides otherwise.
- An agent receives one item, not an organization. What it may read beyond the item is a
  decision (section 9), not a default.
- A runner on an attached device keeps nothing after the job: the worktree and downloaded
  files are removed when the artifact is uploaded.
- No request bodies, tokens or personal data in runner logs.
- The webhook endpoint verifies GitHub's signature; job credentials are scoped as in
  section 10.

## 13. Order

The first build went in the order of the standards, the board service, the runner with triage,
the app, the handoff, the other stations and the import. Section 17 lists each step as it was
built.

## 14. Decided

One row per ruling. From ADR-0093 on, each has its record in [decisions](decisions/README.md).

| Date | Ruling |
|---|---|
| 2026-10-07 | One task store; GitHub as the forge; Jira read-only after an import; Paperclip not used |
| 2026-10-17 | An agent may run on every move between columns, on an attached device or a GitHub runner |
| 2026-10-17 | Every station run leaves one artifact in one standard shape; the life cycle is standard for every item |
| 2026-10-17 | The board is its own product, serving every project, not a module of the acme API |
| 2026-10-17 | Backend in Rust, app in Flutter, used by everyone (reporters, testers, staff); products keep only the Report button |
| 2026-10-17 | Runners: one Rust runner binary, on attached devices and inside GitHub Actions; the board owns the queue |
| 2026-10-17 | English only for now |
| 2026-10-17 | Named **cairn**; its own product; one repository (Rust workspace + Flutter app + schemas) |
| 2026-10-17 | Same stack as acme for the board (axum, sqlx, PostgreSQL), no shared crates (open point 14) |
| 2026-10-17 | A transition carries a list of station steps, gates before advisory ones; a station sits on the move that starts its work; filing is intake, advisory only (chosen while building step 1, *to confirm*) |
| 2026-10-18 | Filing starts a live validation conversation between the reporter and the agent, on a runner kept online; then a plan the maintainer reviews, a spec the maintainer reviews (cairn's own, openspec-like), and the build station |
| 2026-10-18 | The spec is kept in cairn and committed with the code under `specs/<KEY>/` in the build's pull request |
| 2026-10-18 | The build station pushes its own branch and opens a draft pull request; never main, never a merge, never a force-push |
| 2026-10-19 | Reporters attach screenshots and files in the conversation and when filing; every station reads the conversation; model and effort are set per station |
| 2026-10-19 | A station can run in a person's own Claude Code session through cairnctl and the cairn plugin (`/build AC-1`), without a runner |
| 2026-10-19 | Work that needs several pull requests in order is split into parts, each an item with its own life cycle; the spec proposes them, approving it files them; a part's build starts when what it waits for is reached (by hand until a webhook); each link names what it waits for; the parent follows its parts |
| 2026-10-19 | Insights focus on delivery, features, pull requests and commits, read from GitHub with the board's read token; no cost |
| 2026-10-19 | Each station is a file a project may edit (built-in under `crates/thrum-server/stations/`); a run that carried feedback proposes a lesson, staff approve it, and the station follows it from then on (CrewAI's training, with a person deciding); triage, plan and spec see related items of the same organization |
| 2026-10-19 | Seven columns, plan, spec, build, review, test, ship, close; each runs its stations in order, and a column may hold several; the chat is inside Plan; Ship waits for the release and Close is the end; a failed test goes back to Build; no gates |
| 2026-10-20 | Staff give a runner a new token (the old one stops at once) or remove it (what it held is queued again) |
| 2026-10-20 | One board per org (what was a project); projects inside it group one or more repositories and every item belongs to one; what was an organization is a client, optional (an item without one is internal); a job checks out only its project's repositories |
| 2026-10-20 | Repositories and items move between projects (items with their parts), refused when it would strand a part or a queued job; an empty project can be removed, the last one never; an org can be renamed |
| 2026-10-20 | A project's slug can be renamed, keeping its items and repositories |
| 2026-10-20 | Parts are rows of their item, keyed `AC-11.1`; they build as a stack (a later part branches from and targets the earlier one's branch) unless the spec says `merged`; each station sets the next one's model and effort, the workflow step being the default and the ceiling; formats `artifact/v3` and `job/v3` beside `v2` (proposed) |
| 2026-10-20 | What was a client is a **space**, because "client" already means a shop's customer in acme; only the name changes: routes, fields, tables, the app and cairnctl |
| 2026-10-20 | A React web app (`web/`) beside the Flutter app, at parity with it, on the same contract, hash routes and stored names; the board serves either from `CAIRN_APP_DIR` (proposed) |
| 2026-10-21 | **Epics** live in cairn, not Jira: an item of kind `epic` groups items of one project under one goal, each member keeping its own life cycle; membership is its own link, never a part; an epic runs no stations, is open until every member is closed, then done, and staff may close it as won't do; staff only; a member's job carries the epic as context (`job/v3` `epic`) (proposed) |
| 2026-10-21 | A station that needs a person's choice asks staff a **decision** (question, options, its recommendation) instead of prose: blocking on needs_human (answering the last one runs the station again), open on a passing plan or spec (answered before approval); staff only; later stations read the answers; an answer may propose a lesson; a Decisions tab in both apps (proposed) |
| 2026-10-22 | An **epic may have a space**: that space's reporters and testers see it read only, with the members they already see and a progress counted over those alone; an internal epic stays staff only; a space epic holds its space's items and internal ones; staff set or clear any item's space (`PUT /items/{key}/space`, `cairnctl space`), a part following its item (proposed) |
| 2026-10-22 | **"Needs you" depends on who is looking**: the board decides it per request from the reader's access and says who an item waits on (`waiting.on`: reporter, staff, tester); staff are needed for held stations and approvals, a reporter for the chat's questions, a tester for the test, and staff or a tester also for the questions on an item they filed; epic progress and member groups count it per reader; a "Needs you" filter in both apps and `cairnctl board --needs-you` (proposed) |
| 2026-10-23 | A **release closes what its commits contain**: the commits since the previous release's tag are matched against the merge commits of the pull requests items and parts link, every match is linked, and an item in Ship closes once every repository it touches is released (a parent follows its parts; outside Ship, linked only); the history sync reads releases too. A project may **ship on verify** (`ship_on_verify`): a passing verification moves the item Test → Ship; on for acme only (proposed) |
| 2026-10-23 | **Org secrets**: staff set them in the board (write-only, AES-256-GCM under the host's `THRUM_SECRETS_KEY`); a lease carries, as environment variables of that run, only the secrets naming the job's station kind and its org or project; a session's claim only those staff allow; values are taken out of what a run reports, as they are or encoded (base64, hex, URL, JSON), and a binary file holding one is refused; the master key rotates in place (`THRUM_SECRETS_KEY_PREVIOUS`, then a rekey); the board's GitHub token may be an org secret; the webhook and handoff secrets can be rotated or, for an older org, shown once; every set, rotation, deletion and delivery is an org event; stage tokens are low-privilege test-company tokens (proposed) |
| 2026-10-23 | **cairn is renamed thrum**, because the name is used by several agent tools for software work; step 1 renames the repository and the crates (`thrum-*`), step 2 the binaries, environment, plugin, image and deployments (proposed) |
| 2026-10-23 | Step 2 of the rename: binaries `thrum`, `thrum-runner`, `thrumctl`; settings `THRUM_*`, with the `CAIRN_*` twin read for one release and a warning; new items build on `thrum/<key>`, items filed before keep `cairn/<key>` (migration 0018); the image; plugin `thrum@thrum`; the apps' stored names, the notification channels and applied migrations keep cairn; a compose host from before keeps its volumes and database with two `.env` lines (proposed) |
| 2026-10-26 | **The review station is the only reviewer, with a fix loop**: it reviews the item's (each part's) pull request on its head, under the repository's CLAUDE.md and `.claude/skills/review/SKILL.md`, and lists findings by severity (blocking, major, minor, nit) on the board; the runner posts them on GitHub as one `COMMENT` review with inline comments and links it. In a project with `auto_fix` (`auto_fix_max_rounds`, default 3; on for acme only), a blocking or major finding sends the item back to Build with them as feedback, the build fixes them on the same branch and its pass brings it back to Review; after the last round the review answers needs_human and holds it for staff; a staff move or send-back starts the count again. The CI "Claude PR Review" workflows go once it is deployed (proposed) |
| 2026-10-26 | **GitHub through the board's own GitHub App**, connected per org instead of a personal token: staff click Connect GitHub (or `thrumctl github connect`), install the app on a GitHub account, and sign in with GitHub once so the board can check they reach that installation; the board mints installation tokens (RS256 JWT, kept until five minutes before expiry) for the history sync, releases, merges, retargeting and a dispatch without its own token, falling back to `THRUM_GITHUB_TOKEN` per repository; each repository is read on its own and its error shown; one app webhook routed by installation; a review lease carries a token scoped to its repositories and pull requests write, so the review posts as the app (proposed) |
| 2026-10-28 | **A problem found once an item shipped is a follow-up**: a shipped item is never reopened; "Report a problem with this" on an item in Ship or closed as done (not Test, not won't do) files a bug that points at it, in its project, space and epic, with a line in both conversations; anyone who sees it and may file does it; the follow-up's stations read what the origin shipped as and judge regression or new (proposed) |
| 2026-10-28 | **The board searches, filters by several marks and sorts, and marks a priority as Jira does**: `q` (every word in the key, title or body), `priority` and `kind` (any of several), `label` (all of several), `sort` (priority, newest, oldest, updated, key) on the list; priority filters and order staff only, a reporter's list newest first; every staff card carries a Jira-style priority mark (proposed) |
| 2026-10-28 | **The board sorts an item with Jev**: a board-run `sort` station (never in a column, never leased) asks Jev on OpenRouter for the type and module labels (set at confidence ≥ 0.85, else an open decision with the two likeliest), the priority once triage has passed, and a complexity that sets the model and effort of plan, spec, build and review; at filing, before each of those four stations and by hand; a per-org sort file, none = never sorted; staff's own marks are pinned; `THRUM_OPENROUTER_KEY` is a board's own secret |
| 2026-10-28 | **The sort learns from staff's corrections**: corrected marks, answered sort decisions and items closed with the sort's marks are kept as examples (`sort_examples`); a tuning run (10+ new corrections, at most daily, or by hand) has a text model on OpenRouter draft the next sort file (wording and thresholds only), replays the examples through Jev with the current file and the draft, and proposes it only when it scores higher without more regressions than fixes; staff accept (optionally edited), reject, or it goes stale |
| 2026-10-29 | **A board chat**: a separate Chat entry where a person asks the board about the items they may see and proposes filings and changes they confirm; each turn runs on a runner (Claude Code) with a chat token that reads as its owner in the chat's org only and writes nothing but its own proposals and reply; Jev picks the turn's tier from the org's chat file, whose models are priced and capped when it is saved (default Claude Sonnet 5.5 at medium); a per-user daily cap, a per-turn ceiling and the org's monthly cap (which now counts chat spend); an org without a chat file has no chat (proposed) |
| 2026-10-29 | **Timeouts are settings, not code**: the sort file says how long a sort waits for Jev (`timeout_seconds`, 1–60, default 20; a plan, spec, build or review waits for its sort that + 10 s) and a tuning run for its drafting call (`tuner_timeout_seconds`, 10–600, default 180), neither changed by a draft; each org sets how long its triage conversation waits for a person (`triage_idle_seconds`, 60–86 400, `PATCH /orgs/{key}`), the host's `THRUM_CHAT_IDLE_SECONDS` being only the default (proposed) |
| 2026-10-29 | **Stations run without the runner user's own Claude Code setup**: every Claude Code run for a station (each kind, fresh, a conversation's turns, the corrective resume) passes `--setting-sources project` beside `--strict-mcp-config`, always on; it loads the repository's `.claude/` settings and skills, its `CLAUDE.md` and the built-ins, and none of the runner user's settings and their `env`, hooks, plugins, skills, `~/.claude/CLAUDE.md` or `apiKeyHelper`; `--bare` (refuses the subscription sign-in) and `--disable-slash-commands` (drops the repository's skills) are not used; a runner that needs `env` or an API key sets it in its own environment (proposed) |
| 2026-10-29 | **Stations follow the open agent standards in layers, and related items are found by meaning too**: repository context in `AGENTS.md`, org and project root context on the board, a station as an Agent Skills folder, tools through an MCP server, every search limited by who asks in the query (a reporter's job sees its own space only), nothing changes a station unproved by its golden set; first step: one vector per item (title, body, latest passing spec/plan/close/triage summary) in pgvector from any OpenAI-compatible embedding service, English only, hosted or local left open (`THRUM_EMBEDDINGS_URL`/`_MODEL`/`_KEY`/`_MIN_SIMILARITY`), an embedded item's related items by meaning only (the nearest five above the floor, or none), full-text search only for an item without a vector, found again when a job is leased |
| 2026-10-29 | **Related items tune themselves and nobody sees them**: a periodic run (weekly once 20 items changed, or on demand) has a text model judge the candidates of recent items, scores every floor with and without identifiers first, and proposes the best for staff to accept or reject; the progress shows in Settings → Search; the item page's "Similar items" and its ✓/✗ are removed |
| 2026-10-29 | **Staff keep a root context for the org and each project**, lean Markdown every job carries first ("What this org knows"); the board drafts the org's next version at most daily from items closed, decisions answered and lessons accepted, and staff accept, edit or reject it; nothing reaches a station unreviewed |
| 2026-10-29 | **A station's agent may search the board itself**: three tools on an MCP server the runner starts per job with the job's token, for triage, plan, spec and review, each answer limited to the job's scope; device MCP servers still never reach an agent |
| 2026-10-29 | **A station is an Agent Skills file**: frontmatter naming its tools, inputs, output and decisions, checked by the board against what the station is granted; the agent reads only the text after it; references and a cascade guard wait for a need |
| 2026-11-05 | **Connections and forms**: an org's MCP servers (a Grafana, a GitHub) are saved once as connections, their tokens as org secrets they name, checked for their tools, and granted to station kinds, the chat by role and routines, each with every tool or some; commands start only on runners with `--mcp-commands`. Every JSON-backed setting is a form with Upload JSON and Download JSON (proposed) |
| 2026-11-05 | **Routines: scheduled agent runs that belong to no item and may lead to items**: an org's routine (staff only) runs on a cron schedule as a board task on a runner that says `--routines`, reaches outside systems (logs, traces, errors) only through the MCP servers it names with the org secrets marked for routines, and answers a report and findings; each finding is proposed, deduplicated against what the routine found before and shown beside the org's items like it, and staff file it, add it to an item or dismiss it; nothing is filed by itself (proposed) |
| 2026-11-05 | **The item page has three tabs, not six**: Overview holds the description, contract, parts and decisions (open ones first), Conversation stays, Activity holds the stations, Thinking and the timeline; a longer tab rather than more of them (proposed) |
| 2026-11-04 | **A terminal signs in through the app, for weeks**: `thrumctl login` shows a code and the app's address, the person approves it there (password, and a code without a recent factor), and the terminal holds a device session that ends 14 days unused or 90 days after approval, cannot touch the account's security or add people, runners or credentials to an org, and keeps its token in the system keyring; the hour-idle, day-long session stays for browsers |
| 2026-10-31 | **Authentication follows NIST SP 800-63B-4 and OWASP**: a product handoff signs in only accounts with no other way in; passwords of at least 15 characters, blocklisted and checked against breaches; durable throttling; passkeys, TOTP and recovery codes; sessions of 24 hours, one hour idle, in an `HttpOnly` cookie in browsers |
| 2026-10-30 | **Chat limits are per member, per chat, not per turn**: a chat turn has no dollar ceiling of its own (a heavy turn failed at $0.33); the chat file sets defaults for how many messages a person may send in one chat (30), what one chat may cost ($2) and the daily cap, staff set each per member (empty = the default, 0 = none) in Settings → Members or `thrumctl chat limits`; a chat at either limit takes no more messages; a turn's ceiling is what the chat and the day have left (proposed) |
| 2026-10-31 | **The item page reads in blocks and starts with what it needs**: a framed header with the life cycle, a Next step box as the one place to act, tabs that open on what needs the reader, a side column of properties edited in place, every section a bordered panel; the board takes the same borders (proposed) |
| 2026-10-31 | **Settings read as grouped pages, not ten tabs**: a side nav in four groups, a one-line purpose on each page, explanations folded, the workflow as a pipeline, quiet row actions, and short motion that reduced-motion turns off (proposed) |
| 2026-10-28 | **A duplicate is a triage outcome, not a refused report**: every report is an item and triage decides, after asking the reporter "is this the same as <title>?"; a triage names `duplicate_of` (one of its related items), and by the original's standing the board closes the report as won't do with the link (open or won't do), copying its evidence to the original and posting the original's moves to the report's conversation, or links it as a possible regression for staff (done); staff rule with `PUT /items/{key}/duplicate-of`; a match outside the space is an open decision for staff, never shown to the reporter; the search across spaces by meaning only, at 0.85 (revised 2026-10-29 onto) |
| 2026-10-27 | **Priority and labels**: staff give an item a priority (urgent, high, normal, low; a part runs at its parent's) and labels; the board lists urgent first and filters by label, the cards show both, runners take the most urgent job first; reporters and testers read neither; triage does not propose a priority yet (proposed) |
| 2026-10-26 | **The triage and the plan find the work that already exists**: before they run, the runner searches each repository of the item for open pull requests and branches carrying the item's key or its Jira key (or that it links), checks their heads out beside the checkout for the agent to read with the files each pull request changes, and lists the other open pull requests by title; the triage links what it finds, the plan plans on top of it and asks staff to adopt, finish or close and redo it; the board keeps a triage's or plan's pull request links; the Jira import links open pull requests whose title carries the Jira key, and a re-import links the ones opened since (proposed) |
| 2026-10-29 | **Epic members stand in the board's columns by each reader's choice**: per user and per epic, in the columns (the default, tagged with the epic in its colour) or grouped on the epic's card, with "All in columns" / "Group all" and a count at a column's foot of what grouped epics hide there; the filter bar picks one epic (`?epic=AC-25`, the board of that epic alone) or none; `ItemSummary.in_columns`, `PUT /me/epic-board` |
| 2026-11-07 | **Source folders by feature, and a server whose layers point inward**, in stages; PostgreSQL stays without a trait |
| 2026-11-07 | **Open source under Apache-2.0**, from a cleaned snapshot with fresh history; the React app only, and the Flutter app moves to a private repository |
| 2026-12-25 | **A phone signs in by scanning a code and stays signed in**: the web app's Sign in a phone page shows a QR code (the board's address and a single-use pairing secret, no credential), the phone asks with it and its person approves the request with `Confirm`, and the phone holds a `phone` session: a 15-minute access token and a refresh token turned over on every use, a spent one ending the session (bar a 30-second retry while the new pair is unused), 90 days idle and a year overall; terminals keep their device session; the browser's sign-in has no Server field |

## 15. Open, to tune

1. Whether the triage station may read stage data, and which.
2. Whether an unverified item blocks a release.
3. What the report button captures, and what it must not.
4. Whether features and epics move here at the same time as bugs.
5. Reporter identity: the board's own accounts, or the product's sign-in trusted (OIDC).
6. Which transitions are `gate` and which `advisory` by default.
7. Where artifact files are stored and for how long.
8. What an attached device may hold (repository checkouts, secrets, stage access) and who
   may attach one.
9. A person's move to closed now needs a reason; whether other moves (failed, a gate
   override already does) should too.
10. How GitHub's events reach a board that runs on a laptop: a public webhook URL (a
   tunnel) or the board polling GitHub. Until then nothing after a build moves by itself,
   and staff drop a part's wait by hand.

## 16. Sources

- ASDLC (asdlc.io): the spec, the work item as a contract, review of requirements before
  code, workflow as code. Most of it is already here under other names; this plan supplies
  the missing requirement review (section 9), the item contract (section 6) and, since
  2026-10-17, one artifact per step (section 8).

## 17. Built

| Step | Where | State |
|---|---|---|
| 1, the standards | `crates/thrum-lifecycle` (states, workflow, validation, move and gate rules), `crates/thrum-protocol` (`job/v1`, `artifact/v1`, item keys, digests, body sections), `schemas/` (generated, with examples) | done 2026-10-17; 41 tests |
| 2, board service | `crates/thrum-server` (API of `docs/api.md`, PostgreSQL), webhook in, handoff, cost cap, lease expiry, GitHub dispatch | done 2026-10-17; 24 tests on real databases |
| 3, runner and triage | `crates/thrum-runner`, `docs/runner.md`, `docs/templates/cairn-station.yml`; built-in station instructions in the server | done 2026-10-17; 7 tests, and one live triage by Claude Code on item CA-1 |
| 4, board app | `app/` (Flutter: web, Android, Linux), served by the board itself with `CAIRN_APP_DIR` | done 2026-10-17; 58 widget and model tests, and checked live in Chrome against the board: sign-in, board, item, artifact, accept, close reason, runners |
| 5, Report button in acme-web | cairn: the handoff answers with a link that opens the item (`CAIRN_PUBLIC_URL`). | done 2026-10-18, local branches, not pushed. API: 5 unit, 2 HTTP-level, clippy clean; web: 5 node tests, no new type errors (73 before and after), boundaries clean. Live: the API's own signature accepted by this board (CA-2); in a browser, the button filed CA-3 and its link opened the item here, signed in |
| 6, the other stations | instructions and body sections for plan, check, review, verify, release, close are built in; their agents are whatever the runner runs | built with step 3 |
| 7, Jira import; skills read the board | `cairn import-jira` | done 2026-10-18. |
| validate → plan → spec → build | lifecycle: Validated and Specified, the spec and build stations, `requires`; protocol: the conversation, approvals and feedback in `job/v1`, the build's pull request link; server: migration 0002 (messages, approvals, PostgreSQL wake-ups), long-polled conversation and lease, send back, `GET /workflows/standard`; runner: the conversation loop, the build's branch, spec file, push and draft pull request, tools per station, `--parallel`; app: the conversation panel, plan and spec review, the new columns, workflow reset | done 2026-10-18. 96 Rust tests (lifecycle 20, protocol 27, server 37, runner 12) and 64 Flutter tests, clippy and analyze clean. Live on CA-5 with Claude Code: filed as the reporter in the browser, a three-turn conversation (replies in 8–40 s) validated it with a contract naming the files, the plan and the spec followed at once and were approved or shown for review in the app; triage $0.67, plan $0.73, spec $0.94. The build is proven end to end against a local remote and a stand-in GitHub (runner e2e), not live: CA's repository is the cairn working tree itself, so the live runner carries no `push` label |
| parts and waits | lifecycle: `Until`, `parent_follows`, `part_follows`; protocol: `parts` on a passing spec, `part_of`, `parts` and `blocked_by` in `job/v1`; server: migration 0006 (`items.parent_id`, `items.part`, `item_blockers`), filing parts on approval or by hand, links between items, a parent that follows its parts, the forge finding a part by its pull request; runner: a part branches only its repository; cairnctl `split`, `block`, `unblock`, `submit --parts-file`; plugin 0.2.0; app: parts and waits on cards and items | done 2026-10-19. Rust 118 tests (lifecycle 27, protocol 29, server 44, runner 15, cli 3), Flutter 75, clippy and analyze clean |
| seven columns | lifecycle: seven columns, stations in order per column, moves with reasons, outcomes; protocol v2; server: migration 0007 (live data moved), skip, held stations, waits; runner, cli, plugin 0.3.0; app: the columns, the step row, the parts dependency graph | done 2026-10-19. Rust 117 tests, Flutter 83; migration checked on v1 data and on the live board (AC-1 into Build, artifacts and workflow v2) |
| station files, lessons, related items | server: `stations/*.md`, migration 0008 (definitions, lessons, `jobs.lesson_ids`, items full-text), the lesson loop, related items, stations and lessons API; runner: related items in the prompt; cairnctl `lessons`, `lesson`, `station`; plugin `/cairn:lessons` | done 2026-10-19. Rust 124 tests, clippy clean |
| epics | lifecycle: `check_membership` (every broken rule, in order), `EpicState`, `plan_epic_move`, `Progress`; protocol: `job/v3` `epic` (v2 files unchanged); server: migration 0014 (`items.epic_id`, an epic's NULL column, won't do in `outcome`), `BoardKind`, filing an epic, `PUT`/`DELETE /items/{key}/epic` (a move between epics with a reason), `close`/`open` moves, `?epic=KEY\|none`, `ItemSummary.epic` and `progress`, the epic's `members`, epic_* on both timelines, project moves, jobs carrying the epic, epics hidden from reporters and testers; runner: "## Epic" in the prompt; cairnctl `epic new\|add\|remove\|close\|reopen`, `show EPIC`, epic cards on `board`; plugin 0.8.0 `/cairn:epic` | done 2026-10-21 on branch `feat/epics`. Rust 218 tests (lifecycle 39 with 6 new; protocol 46 with 2 new; server 102 with 10 in `epics` and the 0014 migration test; runner 24 with 1 new e2e; cli 7 with 1 new), clippy clean, `job.v2.json` and `artifact.v2.json` byte-identical; the React and Flutter apps are built beside it |
| release by commits, ship on verify | server: migration 0016 (`forge_merges`, `forge_releases`, `projects.ship_on_verify`, on for AC's acme project), `releases.rs` (compare since the previous tag, merge commits learnt from events, the sync or GitHub, `release` links and `released` events, close in Ship once every repository is released, close on entering Ship), the webhook's `release` without key scanning, the history sync reading releases, ship on verify after a passing verification, `PATCH` project `ship_on_verify`; both apps decode `ship_on_verify` | done 2026-10-23 on branch `feat/release-close`. Rust 244 tests (server 125 with 7 in `releases` and the 0016 migration test), clippy clean, `schemas/` unchanged; Flutter 225, web 157 |
| org secrets | server: migration 0017 (`secrets`, `org_events`, `orgs.webhook_secret_shown`), `vault.rs` (AES-256-GCM under `THRUM_SECRETS_KEY`, row-bound associated data, delivery per station kind and project, board-own lookup), `GET/PUT/DELETE /orgs/{key}/secrets[/{name}]`, `GET /orgs/{key}/events`, `POST /orgs/{key}/webhook-secret/reveal\|rotate`, `env` on the lease and the claim, GitHub tokens and `token_env` read per org; runner: the lease's secrets in the agent's environment only, values redacted from the artifact, its text files and messages; cairnctl `secret list\|set\|delete\|log\|webhook`, a claim's `secrets.env` (0600); both apps: a Secrets tab | built 2026-10-23 on branch `feat/org-secrets`. Rust 250 tests (server 30 unit with 3 new, `secrets` 8 new; runner 10 unit with 1 new, e2e 16 with 1 new; cli 7 with 1 new), clippy clean, `schemas/` unchanged; React 161 (4 new), Flutter 229 (4 new), typecheck, lint and analyze clean |
| the rename to thrum | step 1: the repository and the crates `thrum-*`; step 2: the binaries `thrum`, `thrum-runner`, `thrumctl`, `THRUM_*` settings with the `CAIRN_*` twin read for one release (`thrum_protocol::env`, `thrum_runner::legacy_env`), `X-Thrum-Signature`, migration 0018 (items filed before keep `cairn/<key>`), `~/.config/thrum`, the image, the compose host (`COMPOSE_PROJECT_NAME`/`THRUM_DB` keep a cairn host's data), plugin 0.10.0 `thrum@thrum`, `thrum_app`, `thrum-web`; migrations 0014 and 0015 restored byte for byte | step 2 on branch `refactor/thrum-runtime-names`, 2026-10-23, not pushed. Rust 243 tests (236 before; 7 new: `env` 3, `legacy_env` 1, the old `cli.json` 1, the runner binary on `CAIRN_*` settings 1, migration 0018 1), clippy clean; Flutter 225, analyze clean; web 157, typecheck and lint clean; `docker compose config` checked for a new host and a cairn one. Not deployed: rollout |
| review fix loop | protocol: `Finding`, `Severity`, `artifact/v3` `findings` (verdict follows severity), `job/v3` `auto_fix`, examples `job.v3.review.json` and `artifact.v3.review.json`; lifecycle: the review reads git (read-only); server: migration 0019 (`projects.auto_fix`, `auto_fix_max_rounds`, on for AC's acme project), `auto_fix.rs` (rounds since a person's move or a send-back, Review → Build with the findings as feedback, Build → Review on the build's pass, `auto_fix_exhausted`), GitHub review links kept, `PATCH` project `auto_fix`; runner: `review.rs` (check and review on the pull request's head, one `COMMENT` review per pull request with inline comments and a 422 fallback, the spent loop answers needs_human), findings in the answer format; cli `submit --findings-file`; plugin 0.11.0; both apps decode `auto_fix` | built 2026-10-26 on branch `feat/review-fix-loop`, not deployed. Rust 298 tests (lifecycle 42; protocol 57 with 4 new and 1 unit; server 149 with `auto_fix` 8 new, 1 unit, the 0019 migration test; runner 41 with 4 unit and 1 e2e new; cli 9), clippy clean, `schemas/` regenerated (v3 only); Flutter 232, web 169 after merging main (1 new each), analyze, typecheck and lint clean |
| GitHub App | server: migration 0020 (`github_installations`, `repositories.sync_error`), `github_app.rs` (app settings per org then host, RS256 JWT via aws-lc-rs, installation tokens kept until 5 min before expiry, credential per repository, review tokens), `routes/github.rs` (`GET /orgs/{key}/github`, `POST …/github/connect`, `DELETE …/github/installations/{id}`, setup and sign-in callbacks), `POST /forge/github-app`, history sync per repository with its error, releases, merges, retarget and dispatch on the app; runner: the lease's `github_tokens` post the review; thrumctl `github status\|connect\|disconnect`; plugin 0.12.0; both apps: a GitHub settings tab with Connect, Disconnect, Read now and the return from GitHub | built 2026-10-26 on branch `feat/github-app`, not deployed. Rust 314 tests (server unit 36 with 5 new, `github_app` 9 new; runner unit 24 with 1 new), clippy clean, `schemas/` unchanged; web 182 (13 new), Flutter 248 (16 new), typecheck, lint and analyze clean |
| priority and labels | server: migration 0021 (`items.priority`, `priority_rank()`, GIN index on `labels`), `marks.rs`, `PUT /items/{key}/priority`, `POST /items/{key}/labels`, `priority` and `labels` on filing and in `ItemSummary` (staff only), `?label=` and `?priority=` on the list, the list and the lease ordered by priority, Jira import maps the priority; thrumctl `priority`, `label`, marks on the board and in `show`; React: priority tag and label chips on cards, a label filter, Set priority and Edit labels on the item page, timeline entries; Flutter unchanged | built 2026-10-27 on `main` |
| existing work | runner: `existing.rs` (keys: the item's, a part's parent's, `jira_key`; whole-key matching; one page of open pull requests and `git ls-remote --heads` per repository; heads of up to three pull requests and three branches checked out as detached worktrees beside the checkout; each found pull request's files; the prompt's "Work that may already exist"), for triage and plan only; server: a triage's or plan's `pull_request` links are kept on the item (not on `error`), the Jira import links open pull requests whose title carries the Jira key from `forge_pull_requests`, a re-import the ones opened since; stations: triage links what it finds, plan plans on top of it with an adopt / finish / redo decision, both search themselves in a session | built 2026-10-26 on branch `claude/musing-ishizaka-63a4c5`, not deployed. Rust 306 tests (lifecycle 42; protocol 57; server 152 with 1 unit, `import` 1 and `stations` 1 new; runner 46 with 3 unit and 1 e2e new; cli 9), clippy clean, `schemas/` unchanged; no app change |
| follow-ups | lifecycle: `check_follow_up`, `may_follow_up`; protocol: `job/v3` `follows_up` (`FollowsUp`), example `job.v3.follow-up.json`; server: migration 0022 (`items.follows_up_id`), `follow_ups.rs`, `POST /items/{key}/follow-ups`, `follows_up`, `follow_ups` and `can_follow_up` on `Item`, the `follow_up` timeline entry (both ends visible); runner: "## Follows up" in the brief; thrumctl `followup`, follow-up lines in `show`; plugin `/thrum:followup` (0.14.0); React and Flutter: "Report a problem with this", the prefilled form, "Follow-up of", the follow-ups list, the timeline entry | built 2026-10-28 on branch `claude/feat-follow-ups-aab28e`, not deployed |
| board find | server: `GET /orgs/{key}/items` `q`, multi `priority` / `label` / `kind`, `sort`, one 422 for every refused value, staff-only marks; React: Jira-style `PriorityIcon` on every staff card and the item page, search box, sort, label picker, priority and kind chips, Clear filters, all in the address; thrumctl `board --q --priority --label --kind --sort`; plugin 0.15.0 | built 2026-10-28 on branch `feat/board-find` |
| sort with Jev | lifecycle: `StationKind::Sort` (board-run, not in `ALL`), `PlacedStation` (the nine kinds `workflow/v2` and the `v2` formats name), `Workflow::validate` refuses `sort` in a column or a move's `requires`; protocol: `RunnerKind::Board` (sort artifacts only), `ChosenBy::Sort`, `## Answers`, open decisions on a passing sort, `v2` refuses `sort`/`board`; server: migration 0023 (`sort_definitions`, `jobs.sort_hold_until`, `jobs.sort_claimed_at`), `sort.rs` (file + validation, Jev call within 20 s outside a transaction, done job + board artifact, pins, labels/priority/thinking with `by: "sort"`, unsure group → open decision), sort at filing (spawned), plan/spec/build/review jobs held ≤ 30 s and let go by `sort::run_pending` (every second), `GET\|PUT /orgs/{key}/sort`, `POST /items/{key}/sort`, answering a sort decision sets the label as staff, sort artifacts and entries staff only; thrumctl `sort show\|set\|run`; React: Settings → Sort, item "Sort with Jev", timeline `The sort …` with confidence, `chosen by the sort`; plugin 0.16.0; `docs/examples/sort-example.json` | built 2026-10-28 on branch `feat/jev-sort` |
| sort tuning | server: migration 0024 (`artifacts.sort_state`, `sort_examples`, `sort_proposals`), a passing sort's artifact carries `state.json` (also kept in `artifacts.sort_state`, so a correction copies it inside its own transaction), `examples.rs` (`corrected` from labels, priority and thinking changed by a person over the sort's, `answered` from a sort decision, `confirmed` when an item closes done; a confirmation never replaces a correction), `tuning.rs` (trigger at 10 new corrections/answers since the last proposal, one a day per org from the background tick; tuner on OpenRouter chat completions `THRUM_OPENROUTER_CHAT_API` with structured output, `structure_problems` + the file's validation, one retry; replay of every correction and answer and up to 200 confirmations, balanced, 8 Jev calls at once; `judge`: higher agreement and confirmed regressions ≤ corrected fixes; `sort_tuned` org event with its cost), `POST /orgs/{key}/sort/tune` (202), `GET /orgs/{key}/sort/proposals`, `PATCH …/{id}` (accept, edited too, or reject; stale 409), saving the sort file makes open proposals stale, `Sort.open_proposals`, the sort decision's lesson refusal says the answer is kept; sort file `tuner_model`, `tuning`; thrumctl `sort tune\|proposals\|accept\|reject`; React: Settings → Sort proposals (score table, regressions, reasons, line diff, accept, edit, reject, tune now) and a count on the Sort tab; plugin 0.17.0 (`/lessons` covers proposals) | built 2026-10-28 on branch `feat/sort-tuning` |
| board chat | server: migration 0035 (`chat_definitions`, `chats`, `chat_messages`, `chat_turns`, `chat_proposals`, `runners.chat_seen_at`, `thrum_chat` notifications, a queued turn wakes the org's leases), `chat.rs` (the chat file, strict, every problem at once, prices as decimal strings to micro-dollars, the time zone checked against PostgreSQL; turns, Jev's `score` over the tiers outside the message's transaction within `jev.timeout_seconds`, else the default; daily and monthly caps refuse with a `board` line; lease, heartbeat, proposals checked against the owner's role, reply; confirm runs the action in a savepoint through the `routes/items.rs` functions the endpoints use, with the owner's access at that moment; expiry from `lib.rs::tick`: a lost lease retried once, then `The assistant did not answer.`, an unclaimed turn after `queue_seconds`, undecided proposals), `routes/chat.rs` (`GET\|PUT /orgs/{key}/chat`, `/orgs/{key}/chats`, `/chats/{id}` + messages long poll + confirm/reject, `/runner/chat-turns/{id}/heartbeat\|proposals\|reply`), `POST /runner/lease` `chat: true` (a turn before jobs of priority normal or lower, after an urgent or high one queued earlier), chat token accepted by `Session` on `GET` only (else 403 `the chat may only propose`) and narrowed to its org by `db::access`, `/me` and `/orgs`; `db::month_spend` counts chat turns and their Jev calls; `docs/examples/chat-example.json`; search by meaning: `GET /orgs/{key}/search` (identifiers, then meaning at the floor, else words, over the caller's view: `related::search_visible`, `embeddings::query_vector`), the file's default `tools` the board's `mcp__thrum__search_items` and `mcp__thrum__read_item` and `Bash(thrumctl:*)`; runner: `--chat` / `THRUM_RUNNER_CHAT` (off by default) asks for turns, `chat.rs` runs one in an empty per-chat directory with the turn's model, effort, `--max-budget-usd` (from micros, no float), `--max-turns`, `--tools`/`--allowedTools` exactly the turn's, `--resume` of the session it kept for the chat (else a new one with the history), an isolated environment (`THRUM_URL`, `THRUM_TOKEN` = the chat token, no runner token or org secret), heartbeats, and exactly one reply (cost, model, session; a crash, budget or step limit or `--chat-seconds` timeout as `error`), the token redacted; the board's search and read through `thrum-runner mcp` on the chat token (`mcp::Reach::Chat`, `chat_config`, an owner-only `chat-<id>.mcp.json` beside the chat's directory, `--mcp-config` beside `--strict-mcp-config`, no `list_decisions`); prompt `src/chat.md` (search first, thrumctl for the rest); thrumctl: `THRUM_URL` + `THRUM_TOKEN` win over the sign-in, `chat show|set ORG FILE|--clear`, `chat propose TURN ACTION` (the token redacted, the 422 reason printed), `projects ORG`; plugin 0.22.0 | server built 2026-10-29 on branch `feat/chat`; runner and thrumctl on `feat/chat-runner`; React separately |
| configurable timeouts | server: migration 0036 (`orgs.triage_idle_seconds`), `SortFile.timeout_seconds` / `tuner_timeout_seconds` (validated with the file, `structure_problems` refuses a draft that changes them, the tuner's prompt and schema keep them), `sort::ask` waits the file's time for the whole answer with the request's own timeout (no longer the client's 20 s), the held job's `sort_hold_until` = the file's time + 10 s, a stale sort claim retaken after 90 s, the tuner call's timeout from the file (`the tuner did not answer within N s`); `OrgRow.triage_idle_seconds`, `db::triage_idle_seconds` read by `engine::issue` (lease and claim) and `GET /items/{key}/messages`; `PATCH /orgs/{key}` `{ name?, triage_idle_seconds? }` (null clears, every problem at once), `OrgDetail.triage_idle_seconds` + `triage_idle_default_seconds`; React: Settings → Spaces org card "Triage waits …" (empty = the board default), Settings → Sort help names the two fields; Flutter unchanged (lenient decoding) | built 2026-10-29 on branch `feat/configurable-timeouts` |
| stations without the runner user's setup | runner: `agent::ISOLATION` (`--strict-mcp-config --setting-sources project`) first in every `claude_args`, so `run.rs` (each station, the corrective resume) and `conversation.rs` (first and resumed turns) carry it; unit test over every station kind × session × thinking, the e2e Claude-format run asserts it on the fresh run and the resume; `docs/runner.md` "What a station loads" | built 2026-10-29 on branch `fix/station-isolation` |
| station standard and memory (step 1) | server: migration 0026 (`CREATE EXTENSION vector`, `item_embeddings`: item, org, model, `content_md5`, vector of any size), `embeddings.rs` (OpenAI-compatible call within 20 s outside a transaction, `THRUM_EMBEDDINGS_URL` + `_MODEL` or off, `_KEY` an org secret or the host's, up to 32 stale items every 15 s and each item right after filing, a failure pauses the refresh 60 s), `related.rs` (one `SCOPE` predicate for both searches; an item with a vector gets the nearest 5 vectors of its own model and size at or above `THRUM_EMBEDDINGS_MIN_SIMILARITY` (0.70, measured on AC), else the full-text 5), related items found again when a job is leased or claimed; deploy: `pgvector/pgvector:0.8.7-pg18-trixie`, README "Moving the database to pgvector"; dev cluster needs pgvector | built 2026-10-29 on branch `feat/station-memory` |
| conversation and health | server: the item text embedded also holds the last 4,000 characters of what reporters, testers and staff wrote in its conversation (`item_text!`, shared by the refresh and the count); `embeddings::Health` (pause, failing orgs), `embeddings_failed` / `embeddings_recovered` org events on each change, `GET /orgs/{key}/embeddings` (staff: on, model, floor, items, embedded, paused until, failing); Flutter and React Settings → Search, the two events' lines in the secrets log | built 2026-10-29 on branch `feat/station-memory-quality` |
| similar items and marks | server: migration 0028 (`related_marks`: item, related item, verdict related/not related, source staff/duplicate/cited/import, by), `related::similar` (the job's related items with their similarity, staff's marks for staff), `related::mark`, `related::cited` (a passing plan or spec naming a related key, `AC-1` not `AC-12` or `AC-1.2`), the duplicate close marks the pair; `GET /items/{key}/related`, `PUT /items/{key}/related/{other}` (staff); thrumctl `related KEY [--related\|--not-related\|--unmark OTHER]`; plugin 0.19.0; React and Flutter: "Similar items" on the item page with "N% alike", staff ✓/✗ | built 2026-10-29 on branch `feat/similar-items` |
| the eval | server: `eval.rs` (import of `import` marks, at most 5,000, unknown keys listed; a pair's verdict staff's else any related; per search over judged items: given, judged given, right, found share, left empty, unjudged pairs never held against it), `POST /orgs/{key}/related/marks`, `GET /orgs/{key}/related/eval?floor=…`; thrumctl `eval ORG [--floor]`, `import-marks ORG FILE`; plugin 0.20.0; checked on AC's 125 items and the 40 marks: the eval table | built 2026-10-29 on branch `feat/related-eval` |
| shared identifiers | server: `related::identifiers` (keys `OPS-645`, codes of six or more with a digit, `repo#n`; never the item's own key; at most 10), `naming` (items naming one, or the item's own key, or whose key is one, in the same scope, most shared first), ahead of the meaning or words list in `best`; AC eval at 0.70: found 0.45 → 0.51, right 0.457 → 0.453 | built 2026-10-29 on branch `feat/related-identifiers` |
| plans and specs in sections | protocol: `RelatedItem.excerpt { section, text }` (`job/v3` in place, ≤ 600 characters, refused in v2), `Excerpt`, `EXCERPT_MAX_CHARS`, `JobError::ExcerptTooLong`; server: migration 0029 (`artifact_chunks`: artifact, section, item, model, excerpt, vector), `embeddings::sections` (non-empty level-two sections, else the summary), the refresh embeds up to 8 latest passing plans and specs and drops the item's earlier one's, `related::nearest_sections`, `find(…, sections)` for plan and spec jobs at lease; runner: "From its spec · Design: …" under a related item | built 2026-10-29 on branch `feat/related-sections` |
| connections and forms | server: migration 0042 (`connections`, task kind `connection_check`, `board_tasks.needs_commands`, `secrets.connections`, `routine_runs.started_at`), `connections.rs` (the body and its checks, grants, delivery in the lease, the HTTP check over MCP's streamable HTTP, the command's check as a task), `routes/connections.rs`, `POST /runner/tasks/{id}/catalog`, leases of jobs, chat turns and tasks carry `connections`; routines name connections; runner: `--mcp-commands`, `connections.rs` (one MCP config per run with the board's server and the connections, their tools allowed, "# Your connections" in the prompt, redaction), the stdio check; thrumctl: `connection list\|show\|set\|rm\|check`, `secret set --connections`; React: form kit (`forms.tsx`), Connections pages with presets, routine form, routines redesigned (cards, figures, inbox with filters, tabs, run table, run page), chat and sort files as forms; Flutter: chat file as a form | built 2026-11-05 on branch `feat/routines`, not pushed |
| routines | server: migration 0041 (`routines`, `routine_runs`, `routine_findings`, board task kind `routine`, `secrets.routines`), `routines.rs` (the body and its checks, cron in an IANA zone via `croner` and `chrono-tz`, runs due in the tick, skipped runs, the lease's secrets, the report, repeats, filing, adding, dismissing, matches by the org search), `routes/routines.rs`, `POST /runner/tasks/{id}/report`, routine spend in `month_spend`; runner: `--routines` (`THRUM_RUNNER_ROUTINES`), `routine.rs` (the run's MCP config with the delivered secrets, owner-only and removed after, no built-in tool, one JSON answer asked once more, redacted); thrumctl: `routine list\|show\|set\|pause\|resume\|rm\|run\|report\|findings\|file\|attach\|dismiss`, `secret set --routines`; React: Routines menu entry with the waiting count, the routines page with waiting findings, the routine page (JSON editor, run now, pause, delete, runs), the run page (report, findings with File, Add to, Dismiss), the routines mark on Secrets. Flutter later | built 2026-11-05 on branch `feat/routines`, not pushed |
| three item tabs | React and Flutter: the item page's tabs as Overview, Conversation, Activity (Details when narrow), the decisions a panel in Overview, the former `?tab=` values mapped in the React app; Flutter: a timeline artifact's station name ellipsized on a phone | built 2026-11-05 on branch `feat/fewer-item-tabs` |
| device sign-in | server: migration 0040 (`sessions.kind` `sign_in`\|`device`, `sessions.name`, `device_grants`, `auth_events` kinds `device_approved`/`device_denied`), `routes/device.rs` (`POST /auth/device`, `/auth/device/token`, `GET /auth/device/{code}`, `…/approve` with `Confirm`, `…/deny`), `auth.rs` (`alive` per kind, `device_may`, `new_device_session`; `end_sessions` drops approved grants), `THRUM_DEVICE_IDLE_DAYS`/`THRUM_DEVICE_MAX_DAYS`, `/me/sessions` with `kind` and `name`; thrumctl: `login` by device grant (opens the browser, `--no-browser`, `--name`), `login --password`, `logout`, the token in the system keyring (`keyring` 3, D-Bus vendored; `THRUM_KEYRING=off`), else the file; plugin 0.24.0; React and Flutter: the `/#/device` approval page, terminals on the security page | built 2026-11-04 on branch `feat/device-login`, not pushed |
| the settings' layout | React and Flutter: the side nav with its sliding pill (a row of links when narrow), `Fold`, `Stat`, `Panel` on every settings page, the workflow's pipeline; React: hover actions, entrance animations, the `@media` block left open in `styles.css` closed; Flutter: `Rise`, the page's `AnimatedSwitcher` | built 2026-10-31 on branch `feat/item-page-redesign` |
| the item page's layout | React and Flutter: `Panel`, `Tabs`/tab header, `Clamp`, the life cycle, the Next step box, the side column (a Details tab under 1100 px), properties edited in their row, a ⋯ menu; borders as `--border`/`panelBorder`; the epic page in panels; the board's columns bordered with a coloured top and a header strip | built 2026-10-31 on branch `feat/item-page-redesign` |
| authentication | server: migration 0039 (`sessions` id, last use, address, factor time; `login_throttle`, `auth_events`, `user_totp`, `recovery_codes`, `passkeys`, `passkey_registrations`, `mfa_tickets`), `passwords.rs`, `throttle.rs`, `mfa.rs`, `routes/mfa.rs`, `auth.rs` (cookie, CSRF, client address, idle and overall limits), `routes/auth.rs`, security headers in `routes/mod.rs`; `thrum reset-password`, `disable-mfa`, `unlock`; `rekey-secrets` seals seeds; CLI: second factor at `thrumctl login`; apps: two-step sign-in, a security page, no token in web storage |
| chat limits per member | server: migration 0038 (`chat_member_limits`, NULL = the chat file's default, 0 = none), `chat.rs` (`Limits.max_messages_per_chat`/`max_usd_micros_per_chat`, `max_usd_micros_per_turn` default 0 and valid, `OwnLimits::over`, `member_limits`, `usage`, `chat_full`, `turn_ceiling`; `today` takes the member's daily cap; `post` refuses a full chat with a `board` line), `routes/chat.rs` (`GET\|PUT /orgs/{key}/members/{user_id}/chat-limits`, `limits` in `GET /orgs/{key}/chats`, `Chat.person_messages`/`spent_usd_micros`); runner: no `--max-budget-usd` for a turn of 0; thrumctl: `chat limits ORG EMAIL --messages --chat-usd --daily-usd --default`; plugin 0.23.0; React and Flutter: the chat's "N of M messages · $x of $y", the composer closed at a limit, a member's chat limits in Settings → Members | built 2026-10-30 on branch `feat/chat-member-limits` |
| board tasks on runners | server: migration 0037 (`board_tasks` with a queued notify, `related_tunings.task_id`/`started_by`/`scoring_at`), `board_tasks.rs` (`queue`, `lease` last after jobs and chat turns for a runner that asks `tasks`, own hashed token, `leased`, `heartbeat`, `finish`, `expire` requeues at most 3 times or expires after `queue_seconds`), `related_tuning::prepare` queues one `related_judge` task, `record` keeps verdicts as `judge` marks, `finish_due` scores or fails on the tick, no OpenRouter call; routes `POST /runner/tasks/{id}/heartbeat\|verdicts\|finish`, lease `tasks`; runner: `--tasks`/`THRUM_RUNNER_TASKS`, `--task-seconds`, `tasks.rs` (5 items per Claude Code run, no tools, one turn, verdicts as it goes); React and Flutter: "Waiting for a runner…" | built 2026-10-29 on branch `feat/related-judge-runner` (stacked on #44) |
| related items tune themselves | server: migration 0031 (`related_marks.source` + `judge`, `related_settings`, `related_tunings` with one running per org), `related::tuned` (the org's floor and identifier rule, else the board's) read by `find`, `similar`, the eval's default and the Search status, `related::candidates`, `eval::run` over (floor, identifiers first) with `Score::f1`, `related_tuning.rs` (`due`/`run_due` weekly at 20 changed, `start`, `run`: sample 40, judge per item on OpenRouter, score, `choose` by F1 with the 0.02 margin and 10 related pairs, `related_tuned` event, stopped runs failed after 15 minutes, `decide`), `context::chat_json` shared with the root context; routes `GET /orgs/{key}/related/tuning`, `POST …/related/tune`, `PATCH …/related/tunings/{id}`; `GET /items/{key}/related` staff only, `PUT /items/{key}/related/{other}` removed; thrumctl `tune ORG [--start \| --accept ID \| --reject ID]`, `related KEY` without marks; plugin 0.22.0; React and Flutter: "Similar items" removed, Settings → Search "Tuning" with progress, proposal and history | built 2026-10-29 on branch `feat/related-tuning` |
| root context | protocol: `job/v3` `context { org, project }` (refused in v2, ≤ 8,000 characters, `ContextTooLong`, never both empty); server: migration 0030 (`context_documents`, `context_proposals`), `context.rs` (`latest`, `save` makes open proposals stale, `for_job`, `material`, the OpenRouter draft with reasons, `run` with a `context_proposed` event, `due`/`run_due` daily at 5 things since, `decide`), routes `GET\|PUT /orgs/{key}/context`, `PUT …/projects/{slug}/context`, `POST …/context/propose`, `GET …/context/proposals`, `PATCH …/{id}`; runner: "# What this org knows" first, `AGENTS.md` named; thrumctl `context`; plugin 0.21.0; React and Flutter: Settings → Context | built 2026-10-29 on branch `feat/root-context` |
| station tools | server: `related::search` (identifiers, the text's own vector, words), `related::readable`, routes `GET /runner/jobs/{id}/search\|items/{key}\|decisions` (job token, `read_item`, triage/plan/spec/review); runner: `mcp.rs` (`thrum-runner mcp`, JSON-RPC over stdio, three tools, the board through `JobBoard`), `agent::mcp_args`, the job's owner-only `mcp.json`, "# The board's tools" in the prompt | built 2026-10-29 on branch `feat/station-tools` |
| stations as skills | lifecycle: `BOARD_TOOLS`, `StationKind::uses_board_tools`, `decides_on_pass` (protocol re-exports `BOARD_TOOLS`); server: `stations/<kind>/SKILL.md` for all ten kinds, `stations::split_frontmatter`, `parse_skill`, `check_skill`, `definition_problems` (PUT refuses with the list), `instructions` strips the frontmatter; runner and board read the one board-tools rule | built 2026-10-29 on branch `feat/station-skills` |
| duplicates | lifecycle: `check_duplicate`, `ruling`; protocol: `artifact/v3` `duplicate_of` (triage, fail or needs_human, one of the job's related items), examples `job.v3.duplicate.json`, `artifact.v3.duplicate.json`; server: migration 0027 (`items.duplicate_of_id`), `duplicates.rs` (close as won't do through `engine::board_move`, evidence note, updates on the original's moves, possible regression as a follow-up, `duplicate_suspected`, open board decisions about matches outside the space), `related.rs` leaves out the item's original and closed duplicates, `across` by meaning at 0.85, `PUT /items/{key}/duplicate-of`, `duplicate_of` and `duplicates` on `Item`; runner: `duplicate_of` in a triage's answer; thrumctl `submit --duplicate-of`; triage station; plugin 0.18.0 (`/station` names `--duplicate-of`); React and Flutter: the duplicate badge and link, "Also reported by", the timeline entries | built 2026-10-28 on branch `claude/duplicate-detection-195478`, ported 2026-10-29 onto on branch `feat/duplicates` |
| epic members in columns | server: migration 0025 (`epic_board_views`, per user and epic, no row = in the columns), `ItemSummary.in_columns` (an epic's, the reader's choice; null for other items), `PUT /me/epic-board` (1–200 keys, order kept, every bad key listed as "no epic you can read", nothing stored on a refusal, no event); thrumctl `board` spreads or groups by the choice, `--epic KEY\|none`, `epic columns\|group KEY… [--all]`; plugin 0.18.0; React and Flutter: epic picker in the filter bar (`?epic=`), "In columns" switch per epic card, "All in columns" / "Group all", "+N in AC-…" at a column's foot, the epic tag on members' cards (filters on click), six colour slots by key; Flutter reads `?epic=` at start only and puts the lane's two buttons in a menu below 600 px | built 2026-10-29 on branch `feat/epic-board-view` |
| phone sign-in | server: migration 0060 (`sessions.kind` `phone`, `refresh_hash`, `access_expires_at`, `refreshed_at`, `access_used`, `spent_refresh_tokens`, `device_pairings`, `device_grants.pairing_id`, `mfa_tickets.phone`, `auth_events` kind `refresh_reused`), `identity/phone.rs` (phone sessions, `refresh` with reuse detection and the lost-answer retry, pairings and their QR text), `http/pairing.rs` (`POST /me/pairings`, `GET /me/pairings/{id}`, `POST /auth/refresh`), `http/device.rs` (`pairing` on `/auth/device`, a pairing's grant its person's alone, a phone session from `/auth/device/token`), `/auth/login` and `/auth/mfa` with `phone`, `rotate_session` turns a phone's refresh token, `throttle::PAIRING`, `THRUM_PHONE_IDLE_DAYS`/`THRUM_PHONE_MAX_DAYS`; React: the `/#/phone` page (Sign in a phone, from the account menu: the QR code drawn by `QrCode`, the pairing watched every 2 s, the request approved with `Confirm` or denied, a new code once one expires), phones on the security page, the sign-in without a Server field (`VITE_THRUM_URL`, else the page's origin) | built 2026-12-25; server `tests/phone.rs` (12), React `phone.test.tsx` (5) |
