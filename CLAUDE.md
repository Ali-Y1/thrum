# thrum

One task store with a standard life cycle, an agent station on every move, one artifact per station
run. A Rust workspace (rules, protocol, board service, runner) and a React app in `web/`. The plan is
`docs/PLAN.md` (section 14 lists decisions, section 17 what is built); decisions are
`docs/decisions/ADR-NNNN`. English only,
in code, docs and artifacts. Push only when asked, never force-push `main`, and keep `.dev/` (accounts,
tokens, backups) out of the repository.

## Map

| Where | What |
|---|---|
| `crates/thrum-lifecycle` | `State`, `ActorKind`, `StationKind`, `StationStep`, `Workflow` (+ `validate`, `standard`), `plan_move`, the parts rules (`parent_follows`, `Until`) |
| `crates/thrum-protocol` | `Job`, `Artifact` (+ `validate`, `answers`), `ItemKey::scan`, `Sha256`, `required_sections`, `schema_files` |
| `crates/thrum-protocol/tests/common` | the fixtures, also written out as `schemas/examples/` |
| `crates/thrum-server/stations/` | the built-in station definitions, one Agent Skills folder per kind (`<kind>/SKILL.md`, frontmatter checked by `stations::check_skill`) |
| `crates/thrum-server` | `thrum serve`, grouped by feature: `board/engine.rs` applies the rules in transactions, `http/` is docs/api.md (`http/mcp/` the board as an MCP server, `http/oauth.rs` its sign-in), `store/` its SQL, `board/views.rs` the item JSON, `identity`, `automation`, `triage`, `integrations` the rest, `lib.rs::tick` the background work; one migration dir |
| `crates/thrum-runner` | `thrum-runner`: `client.rs` the runner protocol, `agent.rs` the agent adapters, `run.rs` one job to one artifact |
| `crates/thrum-cli` | `thrumctl`: the board from a terminal or a Claude Code session; `claim` + `submit` answer a station from a person's session |
| `plugins/thrum`, `.claude-plugin/marketplace.json` | the Claude Code plugin: `/board`, `/item`, `/build`, `/station`, `/approve`, `/sendback`, `/say` |
| `web/` | React (Vite, TypeScript, TanStack Query); `src/app`, `src/features/<feature>`, `src/shared`, `src/api` mirrors docs/api.md; `npm run build` → `web/dist` for `THRUM_APP_DIR` |
| `docs/api.md` | the HTTP contract; change it with the endpoint, and the app with it |
| `docs/decisions/` | one ADR per decision, from ADR-0093; how to write one is its README |
| `schemas/` | generated; the contract the app and other readers use |

## Gates

```
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace            # report the counts per binary, not "tests pass"
cd web && npm run typecheck && npm run lint && npm test
```

The server and runner tests need PostgreSQL with pgvector (`scripts/dev-pg.sh` says
how to add it): `scripts/dev-pg.sh start` (port 5440; `.cargo/config.toml` points `DATABASE_URL`
there). `sqlx::test` creates and drops a database
per test. Without the cluster those tests fail to connect; they are never skipped.

A change to a type in `thrum-protocol` or `thrum-lifecycle` changes `schemas/`: run
`THRUM_BLESS=1 cargo test -p thrum-protocol --test generated`, read the diff of `schemas/`,
commit it with the change. `generated` fails on a stale file.

## Rules

- One board per **org** (key prefix, members, runners, workflow); **projects** inside it group
  repositories and every item belongs to one; **spaces** are outside companies whose reporters
  see only their items, and an item without one is internal (named clients in
  earlier versions). A job checks out its
  item's project's repositories only.
- `thrum-lifecycle` stays pure: no I/O, no clock, no database. `thrum-protocol` depends on
  it, never the other way.
- One artifact per station run, a crashed run included (`error`). Agents never accept,
  verify, release or override; `Workflow::validate` refuses a workflow that lets them.
- Money is `u64` micro-dollars (`usd_micros`). No float holds a cost or a budget.
- The formats are `v2` (`v1` was retired before the tool shipped). From now on a change of
  meaning is a `v3` file beside the `v2` one, never an edit of `v2`. Parsing is strict
  (`deny_unknown_fields`), so an added field is a change too.
- Validation reports every problem at once (`Result<(), Vec<Error>>`), in a stable order,
  and tests assert the whole list.
- A behaviour, policy or format decision gets an ADR in `docs/decisions/` and a line in the plan's
  section 14 in the same commit.
- Server: every write happens in one transaction through `board/engine.rs` or a handler's own transaction, with handlers' SQL in `store/`; visibility is
  `Access::can_see` (staff see every item; reporters and testers their space's, never an
  internal one), and a hidden item is
  `not_found`, never `forbidden`. Secrets and tokens are stored hashed except the org
  HMAC secrets; never log request bodies or tokens.
- Authentication: no password, code or token is ever logged, stored in clear or put in
  a URL; session state in a browser is the `HttpOnly` cookie, never web storage; anything that
  changes what protects an account goes through `confirm_identity`; every guessable secret goes
  through `throttle.rs`.
- Runner: a job always ends in exactly one artifact; failures become `error` artifacts.
- Settings are `THRUM_*`, read through `thrum_protocol::env::var` (clap arguments through their
  `env`). Never `std::env::var("THRUM_…")` directly.
- An applied migration's file never changes, not even a comment: sqlx checks its checksum and
  the board refuses to start.

## Commits

Conventional Commits: `<type>(<scope>): <subject>`, header at most 100 characters, a body
saying why, `Decision: ADR-NNNN` when one applies, `Co-Authored-By` last. Types: feat, fix,
perf, refactor, docs, test, build, ci, chore, revert. Scopes: `lifecycle`, `protocol`,
`schemas`, `server`, `runner`, `cli`, `plugin`, `app`, `docs`, `repo`.
