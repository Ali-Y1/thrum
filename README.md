# thrum

<img src="docs/brand/thrum-icon.svg" alt="thrum logo: a t whose crossbar is a vibrating string" width="96">

A self-hosted task board where AI agents do the work between columns, and people stay in charge of
what ships.

A problem or request is filed once, by the person who has it, and the same item carries it through
planning, build, review, test and release. On every move an agent (a *station*) may run, on your own
machine or a GitHub runner, and each run leaves one artifact in a standard shape. Agents can draft a
plan, open a pull request and review it, but only people accept, verify and release.

- **One life cycle for every project:** Plan → Spec → Build → Review → Test → Ship → Close.
- **Reporters outside your company:** each space sees only its own items.
- **Your agents, your machines:** runners use Claude Code or your own command, on a device or in
  GitHub Actions.
- **A record of everything:** every station run leaves an artifact, a crashed run included.

> **Status:** early. It runs real work, but expect rough edges and changes before 1.0.

## Try it

You need Docker with the compose plugin. The first build takes several minutes.

```
git clone https://github.com/Ali-Y1/thrum.git && cd thrum
docker compose up --build -d
printf '%s\n' 'a-long-password-of-15-chars' | docker compose exec -T thrum \
  thrum create-user --email you@example.com --name You --admin
```

Open http://localhost:8080 and sign in, then create an org. This setup is plain HTTP on localhost, for
trying thrum only. Use [deploy/compose](deploy/compose/README.md) for a real host with HTTPS.

## Run a station

The board queues a job on each move, and a runner answers it. You need the
[Claude Code](https://claude.com/claude-code) CLI signed in on the machine, or your own agent command.
Create a runner in the app, keep its token, then:

```
cargo install --path crates/thrum-runner
thrum-runner --server http://localhost:8080 --token <runner token> --checkout
```

[docs/runner.md](docs/runner.md) covers services, GitHub Actions, budgets and secrets.

The built-in stations (`crates/thrum-server/stations/<kind>/SKILL.md`) assume one way of
working: a pull request per item, a staging environment where verify proves the change before a
release, and a Jira key on items imported from Jira. Staff replace any station's text for their
org in Settings → Stations (`PUT /orgs/{key}/stations/{station}`), and lessons add to it.

## From Claude Code

Drive the board from a session, and run a station there instead of on a runner:

```
cargo install --path crates/thrum-cli          # thrumctl
thrumctl login                                 # approve this terminal in the app
/plugin marketplace add Ali-Y1/thrum            # or a local path to this repository
/plugin install thrum@thrum
```

Commands include `/board`, `/item KEY`, `/new`, `/build KEY`, `/station KEY STATION`, `/approve KEY` and
`/sendback KEY STATION "what should change"`. See `plugins/thrum/skills/thrum/SKILL.md`.

## What it needs

PostgreSQL with pgvector. Optional services: a model provider through OpenRouter for sorting and board
chat, an embedding model for finding related items, and a GitHub App or token for pull requests.
[SECURITY.md](SECURITY.md) explains what leaves the board, and what to think about before pointing
agents at reports from outside.

## Layout

| Path | What |
|---|---|
| `crates/thrum-lifecycle` | the columns, an org's workflow and the move rules; pure, no I/O |
| `crates/thrum-protocol` | the wire standard: jobs, artifacts, item keys |
| `crates/thrum-server` | the board service: the HTTP API of [docs/api.md](docs/api.md) over PostgreSQL |
| `crates/thrum-runner` | the runner: station jobs on a device or in GitHub Actions |
| `crates/thrum-cli` | `thrumctl`, the board from a terminal |
| `plugins/thrum` | the Claude Code plugin |
| `web/` | the React app ([web/README.md](web/README.md)) |
| `schemas/` | JSON Schemas generated from the protocol types |

The name: a thrum is the steady hum of machinery at work.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Please report security problems as [SECURITY.md](SECURITY.md)
describes.

## License

[Apache-2.0](LICENSE).
